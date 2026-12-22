use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tokio::sync::Mutex;
use ytmusic::model::{Item, Privacy, Track, TrackKind};
use ytmusic::{
  Duplicates, Error, PlaylistEdit, PlaylistId, SearchFilter, SetVideoId, VideoId, YtMusic,
};

use super::{PlaylistRead, SyncClient};
use crate::core::app::App;
use crate::core::playlist_sync::{is_personal_list, pick_candidate_within, SyncReason, SyncTrack};
use crate::core::source::Source;
use crate::infra::ytmusic::{account, map, service, Request};

/// Removals per call.
const WRITE_CHUNK: usize = 50;
/// More pages than a playlist can have: such a list has no end.
const MAX_PAGES: usize = 200;
/// The waits until a new playlist opens.
const OPEN_WAITS: [Duration; 4] = [
  Duration::from_millis(250),
  Duration::from_secs(1),
  Duration::from_secs(2),
  Duration::from_secs(4),
];
/// So many refused songs and no accepted one: the playlist takes none, it is full.
const FULL_AFTER: usize = 5;

/// The playlists of the signed-in YouTube Music account as a sync endpoint.
pub(crate) struct YouTubeMusicClient {
  request: Request,
  /// The guest side of the client, for the searches.
  catalog: YtMusic,
}

/// Every entry of a playlist, and whether the account can edit it.
struct Entries {
  owned: bool,
  tracks: Vec<Track>,
}

impl YouTubeMusicClient {
  pub(crate) async fn open(app: &Arc<Mutex<App>>) -> Result<Self> {
    let service = service(app).await.context("YouTube Music did not start")?;
    if !service.client().is_signed_in() {
      return Err(anyhow!(SyncReason::YouTubeMusicNotSignedIn));
    }
    Ok(Self {
      request: Request::new(app, &service),
      catalog: service.client().guest(),
    })
  }

  /// Every page of a playlist, or an error: a list without its last page is no list.
  async fn entries(&self, id: &PlaylistId) -> Result<Entries, Error> {
    let client = self.request.client();
    let page = client.playlist(id).await?;
    if !page.owned {
      // With an ended session the server shows a shared list as a guest sees it.
      client.account().await?;
    }
    let mut tracks = page.tracks.items;
    let mut next = page.tracks.next;
    for _ in 0..MAX_PAGES {
      let Some(token) = next else {
        return Ok(Entries {
          owned: page.owned,
          tracks,
        });
      };
      let page = client.playlist_next(&token).await?;
      tracks.extend(page.items);
      next = page.next;
    }
    Err(Error::Shape("playlist without an end"))
  }

  async fn search(
    &self,
    query: &str,
    target: &SyncTrack,
    tolerance_ms: u64,
  ) -> Result<Option<SyncTrack>> {
    // Hundreds of searches must not fill the search history of the account.
    let page = match self.catalog.search(query, SearchFilter::Songs).await {
      Ok(page) => page,
      Err(e) => return Err(self.explain(e).await),
    };
    let mut found: Vec<SyncTrack> = page
      .items
      .iter()
      .filter_map(|item| match item {
        Item::Track(song) if song.available => {
          Some(sync_track(song, song.video_id.as_ref()?.to_string()))
        }
        _ => None,
      })
      .collect();
    Ok(pick_candidate_within(target, &found, tolerance_ms).map(|index| found.swap_remove(index)))
  }

  /// The failure as the report shows it. An ended session also signs the app out.
  async fn explain(&self, error: Error) -> anyhow::Error {
    if error.needs_sign_in() {
      account::check_session(&self.request).await;
      return anyhow!(SyncReason::YouTubeMusicSignInEnded);
    }
    match error {
      Error::RateLimited { .. } => error.into(),
      _ if error.is_transient() => anyhow!(SyncReason::Unreachable {
        source: Source::YouTubeMusic,
        error: error.to_string(),
      }),
      _ => error.into(),
    }
  }

  /// Runs one change to its end, on the account that the sync started with.
  async fn change<T>(&self, change: impl Future<Output = Result<T, Error>>) -> Result<T> {
    let turn = self.request.service.turn().await;
    if !self.request.is_current() {
      return Err(anyhow!(SyncReason::YouTubeMusicAccountChanged));
    }
    let result = change.await;
    drop(turn);
    match result {
      Ok(value) => Ok(value),
      Err(e) => Err(self.explain(e).await),
    }
  }

  async fn own_playlist(&self, wanted: &str) -> Result<Option<String>, Error> {
    let client = self.request.client();
    let mut page = client.library_playlists().await?;
    for _ in 0..MAX_PAGES {
      let own = page.items.iter().find_map(|playlist| {
        let uri = map::playlist_uri(&playlist.id);
        let is_own = playlist.owned == Some(true);
        (is_own && super::is_wanted(wanted, &uri, &playlist.title)).then_some(uri)
      });
      if own.is_some() {
        return Ok(own);
      }
      let Some(token) = page.next else {
        return Ok(None);
      };
      page = client.library_playlists_next(&token).await?;
    }
    Err(Error::Shape("library without an end"))
  }

  /// A new playlist can be "not found" for some seconds.
  async fn wait_until_open(&self, id: &PlaylistId) {
    for wait in OPEN_WAITS {
      let page = self.request.client().playlist(id).await;
      if !matches!(page, Err(Error::NotFound)) {
        return;
      }
      tokio::time::sleep(wait).await;
    }
  }

  async fn send_adds(&self, id: &PlaylistId, videos: &[VideoId]) -> Result<(), Error> {
    let edits: Vec<PlaylistEdit> = videos
      .iter()
      .map(|video| PlaylistEdit::Add {
        video: video.clone(),
        duplicates: Duplicates::Refuse,
      })
      .collect();
    let client = self.request.client();
    client.edit_playlist(id, &edits).await.map(|_| ())
  }

  /// The videos that the server refused. After a failure the list tells what became
  /// of the edit, so no video is sent a second time while it can be there.
  async fn add_videos(&self, id: &PlaylistId, videos: &[VideoId]) -> Result<Vec<VideoId>, Error> {
    let Err(failure) = self.send_adds(id, videos).await else {
      return Ok(Vec::new());
    };
    let refused = is_refusal(&failure);
    if !refused && !is_unclear(&failure) {
      return Err(failure);
    }
    let list = self.entries(id).await?;
    let is_listed = |video: &VideoId| {
      let mut listed = list
        .tracks
        .iter()
        .filter_map(|entry| entry.video_id.as_ref());
      listed.any(|known| known == video)
    };
    let missing: Vec<&VideoId> = videos.iter().filter(|video| !is_listed(video)).collect();
    if missing.is_empty() {
      return Ok(Vec::new());
    }
    if !refused || !list.owned {
      return Err(failure);
    }
    // One bad video makes the server refuse all of them.
    let mut bad = Vec::new();
    for video in &missing {
      match self.send_adds(id, std::slice::from_ref(video)).await {
        Ok(()) => {}
        Err(e) if is_refusal(&e) => bad.push(VideoId::clone(video)),
        Err(e) => return Err(e),
      }
    }
    if bad.len() >= FULL_AFTER && bad.len() == missing.len() {
      return Err(failure);
    }
    Ok(bad)
  }

  async fn remove_rows(&self, id: &PlaylistId, keys: &[String]) -> Result<(), Error> {
    let list = self.entries(id).await?;
    if !list.owned {
      return Err(Error::Rejected);
    }
    let rows = last_rows(&list.tracks, keys)?;
    for chunk in rows.chunks(WRITE_CHUNK) {
      let edits: Vec<PlaylistEdit> = chunk
        .iter()
        .map(|(entry, video)| PlaylistEdit::Remove {
          entry: entry.clone(),
          video: video.clone(),
        })
        .collect();
      let Err(failure) = self.request.client().edit_playlist(id, &edits).await else {
        continue;
      };
      let still_there = |entries: &[Track]| {
        let mut rows = entries
          .iter()
          .filter_map(|entry| entry.set_video_id.as_ref());
        rows.any(|row| chunk.iter().any(|(gone, _)| gone == row))
      };
      if !is_unclear(&failure) || still_there(&self.entries(id).await?.tracks) {
        return Err(failure);
      }
    }
    Ok(())
  }
}

impl SyncClient for YouTubeMusicClient {
  async fn find_playlist(&self, wanted: &str) -> Result<Option<String>> {
    match self.own_playlist(&title_of(wanted)).await {
      Ok(found) => Ok(found),
      Err(e) => Err(self.explain(e).await),
    }
  }

  async fn create_playlist(&self, name: &str) -> Result<String> {
    let title = title_of(name);
    let client = self.request.client();
    let create = async {
      let created = client
        .create_playlist(&title, "Created with spotatui", Privacy::Private, &[])
        .await;
      match created {
        Ok(id) => {
          self.wait_until_open(&id).await;
          Ok(map::playlist_uri(&id))
        }
        // The playlist can exist although its answer was lost.
        Err(failure) if is_unclear(&failure) => match self.own_playlist(&title).await {
          Ok(Some(uri)) => Ok(uri),
          _ => Err(failure),
        },
        Err(failure) => Err(failure),
      }
    };
    self.change(create).await
  }

  async fn read_playlist(&self, playlist_uri: &str) -> Result<PlaylistRead> {
    match self.entries(&playlist_id(playlist_uri)?).await {
      Ok(entries) => Ok(playlist_read(&entries.tracks)),
      Err(e) => Err(self.explain(e).await),
    }
  }

  async fn resolve(&self, target: &SyncTrack, tolerance_ms: u64) -> Result<Option<SyncTrack>> {
    let full = super::song_query(target, &target.title);
    let short = super::catalog_query(target);
    let found = self.search(&full, target, tolerance_ms).await?;
    if found.is_some() || short == full {
      return Ok(found);
    }
    self.search(&short, target, tolerance_ms).await
  }

  async fn add(&self, playlist_uri: &str, tracks: &[SyncTrack]) -> Result<Vec<String>> {
    let id = playlist_id(playlist_uri)?;
    let videos = tracks
      .iter()
      .map(|track| VideoId::new(&track.key))
      .collect::<Result<Vec<_>, Error>>()?;
    let refused = self.change(self.add_videos(&id, &videos)).await;
    self.request.service.forget_list(playlist_uri);
    Ok(refused?.into_iter().map(String::from).collect())
  }

  /// Removes entries by their own identity, as a fresh and complete read tells it.
  async fn remove(&self, playlist_uri: &str, keys: &[String]) -> Result<()> {
    let id = playlist_id(playlist_uri)?;
    let result = self.change(self.remove_rows(&id, keys)).await;
    self.request.service.forget_list(playlist_uri);
    result
  }
}

/// The server can have applied the change.
fn is_unclear(error: &Error) -> bool {
  match error {
    Error::RateLimited { .. } => false,
    Error::Shape(_) => true,
    other => other.is_transient(),
  }
}

/// The server answered that it did not apply the change.
fn is_refusal(error: &Error) -> bool {
  match error {
    Error::Rejected | Error::NotFound => true,
    Error::Http { status, .. } => (400..500).contains(status),
    _ => false,
  }
}

/// The server accepts no title with an angle bracket.
fn title_of(name: &str) -> String {
  name.replace('<', "\u{2039}").replace('>', "\u{203a}")
}

fn playlist_id(uri: &str) -> Result<PlaylistId> {
  if is_personal_list(uri) {
    return Err(anyhow!(SyncReason::PersonalList));
  }
  map::playlist_id(uri).with_context(|| format!("not a YouTube Music playlist: {uri}"))
}

fn sync_track(track: &Track, key: String) -> SyncTrack {
  SyncTrack {
    key,
    isrc: None,
    title: track.title.clone(),
    artist: track
      .artists
      .first()
      .map(|artist| artist.name.clone())
      .unwrap_or_default(),
    other_artists: track
      .artists
      .iter()
      .skip(1)
      .map(|artist| artist.name.clone())
      .collect(),
    duration_ms: track.duration.map(|length| length.as_millis() as u64),
  }
}

fn playlist_read(entries: &[Track]) -> PlaylistRead {
  let mut read = PlaylistRead::default();
  for (position, entry) in entries.iter().enumerate() {
    match (&entry.video_id, &entry.set_video_id) {
      (Some(id), _) if entry.kind == TrackKind::Episode => {
        read.not_syncable.push(sync_track(entry, id.to_string()));
      }
      (Some(id), _) => read.tracks.push(sync_track(entry, id.to_string())),
      (None, Some(row)) => read.lost.push(sync_track(entry, row.to_string())),
      (None, None) => read
        .lost
        .push(sync_track(entry, format!("entry {position}"))),
    }
  }
  read
}

/// The last entry of each key. An earlier copy is from the user.
fn last_rows(entries: &[Track], keys: &[String]) -> Result<Vec<(SetVideoId, VideoId)>, Error> {
  let mut rows = Vec::with_capacity(keys.len());
  for key in keys {
    let held = entries.iter().rev().find_map(|entry| {
      let video = entry.video_id.as_ref()?;
      (video.as_str() == key).then_some((entry.set_video_id.as_ref(), video))
    });
    match held {
      Some((Some(row), video)) => rows.push((row.clone(), video.clone())),
      Some((None, _)) => return Err(Error::Shape("playlist entry without an identity")),
      None => {}
    }
  }
  Ok(rows)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::playlist_sync::store::{self, PlaylistSyncFile};
  use crate::core::playlist_sync::{Endpoint, LinkOutcome, SyncReport};
  use crate::infra::playlist_sync::{run::run_all, SyncClients};
  use crate::infra::ytmusic::testing::{account_menu, Answer, Mock};
  use serde_json::{json, Value};
  use std::sync::Mutex as SyncMutex;

  /// More than one page for the longer lists of the tests.
  const PAGE: usize = 3;
  const ROAD: &str = "ytmusic:playlist:PLroad";
  const GYM: &str = "ytmusic:playlist:PLgym";

  #[derive(Clone)]
  struct Row {
    entry: String,
    video: Option<String>,
    title: String,
    kind: &'static str,
  }

  struct Playlist {
    id: String,
    title: String,
    owned: bool,
    rows: Vec<Row>,
  }

  /// The account on the server.
  #[derive(Default)]
  struct Account {
    playlists: Vec<Playlist>,
    /// The videos that the server adds to no playlist.
    banned: Vec<&'static str>,
    /// Applies the next change, and loses the answer.
    lose_answer: bool,
    /// Fails each change without an effect.
    broken: bool,
    /// Has no second page for any list.
    no_next_page: bool,
    /// The reads until a playlist opens.
    hidden_reads: usize,
    ended: bool,
    ends_at_search: bool,
    /// The only title that the catalog finds.
    only_song: Option<&'static str>,
    entries: usize,
  }

  type Shared = Arc<SyncMutex<Account>>;

  impl Account {
    fn row(&mut self, video: &str) -> Row {
      self.entries += 1;
      Row {
        entry: format!("SET{}", self.entries),
        video: Some(video.to_string()),
        title: format!("Song {video}"),
        kind: "MUSIC_VIDEO_TYPE_ATV",
      }
    }

    fn with(mut self, uri: &str, title: &str, videos: &[&str]) -> Self {
      let rows = videos.iter().map(|video| self.row(video)).collect();
      self.playlists.push(Playlist {
        id: uri.rsplit(':').next().unwrap().to_string(),
        title: title.to_string(),
        owned: true,
        rows,
      });
      self
    }

    fn list(&mut self, id: &str) -> Option<&mut Playlist> {
      self.playlists.iter_mut().find(|list| list.id == id)
    }

    fn videos(&mut self, uri: &str) -> Vec<String> {
      let id = uri.rsplit(':').next().unwrap();
      let rows = self.list(id).unwrap().rows.iter();
      rows.filter_map(|row| row.video.clone()).collect()
    }

    fn answer(&mut self, endpoint: &str, body: &Value) -> Answer {
      self.ended |= self.ends_at_search && endpoint == "search";
      if self.ended {
        return Err(401);
      }
      match endpoint {
        "account/account_menu" => Ok(account_menu("Ann")),
        "browse" => self.browse(body),
        "search" => {
          let query = body["query"].as_str().unwrap();
          let is_known = |title| query == format!("Ann {title}");
          let known = self.only_song.is_none_or(is_known);
          Ok(found(if known { query } else { "Another" }))
        }
        "playlist/create" => self.change(|account| {
          let title = body["title"].as_str().unwrap();
          let id = format!("PLnew{}", account.playlists.len());
          *account = std::mem::take(account).with(&id, title, &[]);
          json!({ "status": "STATUS_SUCCEEDED", "playlistId": id })
        }),
        "browse/edit_playlist" => self.change(|account| {
          let status = match account.edit(body) {
            Some(()) => "STATUS_SUCCEEDED",
            None => "STATUS_FAILED",
          };
          json!({ "status": status })
        }),
        _ => Err(400),
      }
    }

    fn change(&mut self, apply: impl FnOnce(&mut Self) -> Value) -> Answer {
      if self.broken {
        return Err(500);
      }
      let answer = apply(self);
      match std::mem::take(&mut self.lose_answer) {
        true => Err(500),
        false => Ok(answer),
      }
    }

    /// Applies all actions, or none.
    fn edit(&mut self, body: &Value) -> Option<()> {
      let id = body["playlistId"].as_str().unwrap();
      let mut rows = self.list(id).filter(|list| list.owned)?.rows.clone();
      for action in body["actions"].as_array().unwrap() {
        let is_video = |row: &Row, key: &str| row.video.as_deref() == action[key].as_str();
        match action["action"].as_str().unwrap() {
          "ACTION_ADD_VIDEO" => {
            let video = action["addedVideoId"].as_str().unwrap();
            let is_known = rows.iter().any(|row| is_video(row, "addedVideoId"));
            if is_known || self.banned.contains(&video) {
              return None;
            }
            rows.push(self.row(video));
          }
          _ => {
            let is_entry = |row: &Row| {
              Some(row.entry.as_str()) == action["setVideoId"].as_str()
                && is_video(row, "removedVideoId")
            };
            let index = rows.iter().position(is_entry)?;
            rows.remove(index);
          }
        }
      }
      self.list(id)?.rows = rows;
      Some(())
    }

    fn browse(&mut self, body: &Value) -> Answer {
      if let Some(token) = body["continuation"].as_str() {
        if self.no_next_page {
          return Err(400);
        }
        let (id, from) = token.split_once('+').unwrap();
        let rows = self.rows_from(id, from.parse().unwrap());
        return Ok(json!({ "onResponseReceivedActions": [
          { "appendContinuationItemsAction": { "continuationItems": rows } }
        ] }));
      }
      let id = body["browseId"].as_str().unwrap();
      if id == "FEmusic_liked_playlists" {
        let cards: Vec<Value> = self.playlists.iter().map(card).collect();
        return Ok(
          json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [
          { "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
            { "gridRenderer": { "items": cards } }
          ] } } } }
        ] } } }),
        );
      }
      if self.hidden_reads > 0 {
        self.hidden_reads -= 1;
        return Ok(json!({}));
      }
      let id = id.trim_start_matches("VL");
      let Some(owned) = self.list(id).map(|list| list.owned) else {
        return Ok(json!({}));
      };
      let header = json!({ "musicResponsiveHeaderRenderer": { "title": { "runs": [] } } });
      let header = match owned {
        true => json!({ "musicEditablePlaylistDetailHeaderRenderer": { "header": header } }),
        false => header,
      };
      let rows = self.rows_from(id, 0);
      Ok(json!({ "contents": { "twoColumnBrowseResultsRenderer": {
        "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": {
          "contents": [header]
        } } } }],
        "secondaryContents": { "sectionListRenderer": { "contents": [
          { "musicPlaylistShelfRenderer": { "contents": rows } }
        ] } }
      } } }))
    }

    fn rows_from(&mut self, id: &str, from: usize) -> Vec<Value> {
      let list = self.list(id).unwrap();
      let end = (from + PAGE).min(list.rows.len());
      let mut rows: Vec<Value> = list.rows[from..end].iter().map(song).collect();
      if end < list.rows.len() {
        rows.push(
          json!({ "continuationItemRenderer": { "continuationEndpoint": {
          "continuationCommand": { "token": format!("{id}+{end}") }
        } } }),
        );
      }
      rows
    }
  }

  fn song(row: &Row) -> Value {
    let column = |text: &str| {
      json!({ "musicResponsiveListItemFlexColumnRenderer": {
        "text": { "runs": [{ "text": text }] }
      } })
    };
    json!({ "musicResponsiveListItemRenderer": {
      "flexColumns": [column(&row.title), column("Ann")],
      "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": {
        "text": { "runs": [{ "text": "3:01" }] }
      } }],
      "overlay": { "musicItemThumbnailOverlayRenderer": { "content": { "musicPlayButtonRenderer": {
        "playNavigationEndpoint": { "watchEndpoint": { "watchEndpointMusicSupportedConfigs": {
          "watchEndpointMusicConfig": { "musicVideoType": row.kind }
        } } }
      } } } },
      "playlistItemData": { "videoId": row.video, "playlistSetVideoId": row.entry },
    } })
  }

  /// The one song with the title "Song x" for the query "Ann Song x".
  fn found(query: &str) -> Value {
    let title = query.trim_start_matches("Ann ");
    let id = title.trim_start_matches("Song ").split(' ').next();
    let row = Row {
      entry: String::new(),
      video: id.map(str::to_string),
      title: title.to_string(),
      kind: "MUSIC_VIDEO_TYPE_ATV",
    };
    json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [
      { "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
        { "musicShelfRenderer": { "contents": [song(&row)] } }
      ] } } } }
    ] } } })
  }

  fn card(list: &Playlist) -> Value {
    let editor = json!({ "menuNavigationItemRenderer": { "navigationEndpoint": {
      "playlistEditorEndpoint": { "playlistId": list.id }
    } } });
    json!({ "musicTwoRowItemRenderer": {
      "title": { "runs": [{ "text": list.title }] },
      "navigationEndpoint": { "browseEndpoint": {
        "browseId": format!("VL{}", list.id),
        "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
          "pageType": "MUSIC_PAGE_TYPE_PLAYLIST"
        } }
      } },
      "menu": { "menuRenderer": { "items": if list.owned { vec![editor] } else { vec![] } } },
    } })
  }

  async fn server(account: Account) -> (Mock, Shared) {
    let shared = Shared::new(SyncMutex::new(account));
    let server = Arc::clone(&shared);
    let mock =
      Mock::signed_in(move |endpoint, body| server.lock().unwrap().answer(endpoint, body)).await;
    (mock, shared)
  }

  fn target(key: &str) -> SyncTrack {
    SyncTrack {
      key: key.to_string(),
      isrc: None,
      title: format!("Song {key}"),
      artist: "Ann".to_string(),
      other_artists: Vec::new(),
      duration_ms: Some(181_000),
    }
  }

  fn calls_of(mock: &Mock, endpoint: &str) -> usize {
    let requests = mock.requests();
    requests.iter().filter(|(name, _)| name == endpoint).count()
  }

  const EDIT: &str = "browse/edit_playlist";

  struct Clients(Arc<Mutex<App>>);

  impl SyncClients for Clients {
    type Client = YouTubeMusicClient;

    async fn open(&self, _endpoint: &Endpoint) -> Result<YouTubeMusicClient> {
      YouTubeMusicClient::open(&self.0).await
    }
  }

  /// A link from the "road" playlist to the "gym" playlist, with these pairs.
  fn linked(dir: &tempfile::TempDir, pairs: &[&str]) -> std::path::PathBuf {
    let endpoint = |uri: &str| Endpoint {
      source: Source::YouTubeMusic,
      playlist_uri: uri.to_string(),
      name: "Road".to_string(),
    };
    let mut file = PlaylistSyncFile::default();
    file.link(endpoint(ROAD), endpoint(GYM));
    for key in pairs {
      file.links[0].mirrors[0].record_match(key, key);
    }
    let path = dir.path().join("playlist_sync.yml");
    store::save(&path, &file).unwrap();
    path
  }

  async fn sync(mock: &Mock, path: &std::path::Path) -> SyncReport {
    let clients = Clients(Arc::clone(&mock.app));
    run_all(&clients, &mock.app, path, None, false, true).await
  }

  #[tokio::test]
  async fn a_read_has_every_page_and_tells_what_cannot_sync() {
    let mut account = Account::default().with(ROAD, "Road", &["a", "b", "c", "d", "e"]);
    let rows = &mut account.playlists[0].rows;
    rows[1].video = None;
    rows[3].kind = "MUSIC_VIDEO_TYPE_PODCAST_EPISODE";
    let (mock, _) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let read = client.read_playlist(ROAD).await.unwrap();

    assert_eq!(read.keys(), ["a", "c", "e"]);
    assert_eq!(read.tracks[0], target("a"));
    assert_eq!(read.not_syncable[0].key, "d");
    assert_eq!(read.lost[0].key, "SET2");
  }

  #[tokio::test]
  async fn a_run_adds_the_new_song_and_removes_the_last_entry_of_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::default().with(ROAD, "Road", &["a", "b"]).with(
      GYM,
      "Gym",
      &["mine", "old", "a", "old"],
    );
    let (mock, shared) = server(account).await;
    let path = linked(&dir, &["a", "old"]);

    let report = sync(&mock, &path).await;

    assert_eq!(report.links[0].outcome, LinkOutcome::Ran);
    assert_eq!((report.added(), report.removed()), (1, 1));
    assert_eq!(
      shared.lock().unwrap().videos(GYM),
      ["mine", "old", "a", "b"]
    );
  }

  #[tokio::test]
  async fn a_list_without_its_last_page_removes_nothing_on_either_side() {
    let keys = ["a", "b", "c", "d"];
    for broken in [ROAD, GYM] {
      let dir = tempfile::tempdir().unwrap();
      let short = |uri: &str| if uri == broken { &keys[..] } else { &keys[..1] };
      let mut account =
        Account::default()
          .with(ROAD, "Road", short(ROAD))
          .with(GYM, "Gym", short(GYM));
      account.no_next_page = true;
      let (mock, _) = server(account).await;
      let path = linked(&dir, &keys);

      let report = sync(&mock, &path).await;

      assert!(report.failed());
      assert_eq!(calls_of(&mock, EDIT), 0);
      let saved = store::load(&path).unwrap();
      assert_eq!(saved.links[0].mirrors[0].matches.len(), keys.len());
    }
  }

  #[tokio::test]
  async fn a_sync_writes_nothing_to_another_account() {
    let (mock, _) = server(Account::default().with(GYM, "Gym", &["a"])).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();
    mock.service.new_account();

    for refused in [
      client.create_playlist("Road").await.map(|_| ()),
      client.add(GYM, &[target("b")]).await.map(|_| ()),
      client.remove(GYM, &["a".to_string()]).await,
    ] {
      assert!(matches!(
        refused.unwrap_err().downcast_ref(),
        Some(SyncReason::YouTubeMusicAccountChanged)
      ));
    }
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn an_ended_session_signs_out_and_removes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account {
      ended: true,
      ..Account::default().with(GYM, "Gym", &["a"])
    };
    let (mock, _) = server(account).await;
    let path = linked(&dir, &["a"]);

    let ended = sync(&mock, &path).await;
    assert_eq!(
      ended.links[0].outcome,
      LinkOutcome::Failed(SyncReason::YouTubeMusicSignInEnded)
    );
    assert!(!mock.app.lock().await.youtube_music_account().signed_in);

    let later = sync(&mock, &path).await;
    assert_eq!(
      later.links[0].outcome,
      LinkOutcome::Skipped(SyncReason::YouTubeMusicNotSignedIn)
    );
    assert_eq!(calls_of(&mock, EDIT), 0);
    assert_eq!(
      store::load(&path).unwrap().links[0].mirrors[0]
        .matches
        .len(),
      1
    );
  }

  #[tokio::test]
  async fn a_session_that_ends_during_the_searches_stops_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account {
      ends_at_search: true,
      ..Account::default()
        .with(ROAD, "Road", &["a", "b", "c"])
        .with(GYM, "Gym", &["old"])
    };
    let (mock, _) = server(account).await;
    let path = linked(&dir, &["old"]);

    let report = sync(&mock, &path).await;

    assert_eq!(
      report.links[0].outcome,
      LinkOutcome::Failed(SyncReason::YouTubeMusicSignInEnded)
    );
    assert_eq!((calls_of(&mock, "search"), calls_of(&mock, EDIT)), (1, 0));
  }

  #[tokio::test]
  async fn a_search_uses_the_full_title_and_then_the_short_one() {
    for (title, only_song, searches) in [
      ("Song a - Radio Edit", "Song a - Radio Edit", 1),
      ("Song a - Radio Edit", "Song a", 2),
      ("Song a", "Song b", 1),
    ] {
      let account = Account {
        only_song: Some(only_song),
        ..Account::default()
      };
      let (mock, _) = server(account).await;
      let client = YouTubeMusicClient::open(&mock.app).await.unwrap();
      let wanted = SyncTrack {
        title: title.to_string(),
        ..target("a")
      };

      let hit = client.resolve(&wanted, 4_000).await.unwrap();

      let expected = title.starts_with(only_song).then_some(only_song);
      assert_eq!(hit.as_ref().map(|hit| hit.title.as_str()), expected);
      assert_eq!(calls_of(&mock, "search"), searches, "{title}");
    }
  }

  #[tokio::test]
  async fn a_rate_limit_stops_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::signed_in(|_, _| Err(429)).await;
    let report = sync(&mock, &linked(&dir, &["a"])).await;
    assert!(report.error.is_some());
    assert_eq!(mock.requests().len(), 1);
  }

  #[tokio::test]
  async fn a_lost_answer_does_not_add_a_song_twice() {
    let mut account = Account::default().with(GYM, "Gym", &[]);
    account.lose_answer = true;
    let (mock, shared) = server(account).await;
    mock.service.remember_page(
      GYM,
      100,
      Some(ytmusic::model::Continuation::from_token("x")),
    );
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let refused = client.add(GYM, &[target("a"), target("b")]).await.unwrap();

    assert!(refused.is_empty());
    assert_eq!(shared.lock().unwrap().videos(GYM), ["a", "b"]);
    assert_eq!(calls_of(&mock, EDIT), 1);
    assert!(mock.service.nearest_page(GYM, 100).is_none());
  }

  #[tokio::test]
  async fn a_failed_add_or_removal_is_an_error_and_is_not_sent_again() {
    let mut account = Account::default().with(GYM, "Gym", &["old"]);
    account.broken = true;
    let (mock, shared) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let added = client.add(GYM, &[target("a")]).await.unwrap_err();
    assert!(matches!(
      added.downcast_ref(),
      Some(SyncReason::Unreachable { .. })
    ));
    let old = ["old".to_string()];
    assert!(client.remove(GYM, &old).await.is_err());
    assert_eq!(calls_of(&mock, EDIT), 2);
    assert_eq!(shared.lock().unwrap().videos(GYM), ["old"]);
  }

  #[tokio::test]
  async fn one_refused_song_does_not_stop_the_others() {
    let mut account = Account::default().with(GYM, "Gym", &["b"]);
    account.banned = vec!["bad"];
    let (mock, shared) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let songs = ["a", "b", "bad", "c"].map(target);
    assert_eq!(client.add(GYM, &songs).await.unwrap(), ["bad"]);
    assert_eq!(shared.lock().unwrap().videos(GYM), ["b", "a", "c"]);
  }

  #[tokio::test]
  async fn a_playlist_that_takes_no_song_at_all_is_a_failure() {
    let mut account = Account::default().with(GYM, "Gym", &["a"]);
    account.banned = vec!["b", "c", "d", "e", "f"];
    let (mock, _) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let songs = ["b", "c", "d", "e", "f"].map(target);
    assert!(client.add(GYM, &songs).await.is_err());
  }

  #[tokio::test]
  async fn a_new_playlist_is_ready_for_the_first_read() {
    let account = Account {
      hidden_reads: 1,
      ..Account::default()
    };
    let (mock, _) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let uri = client.create_playlist("Gym").await.unwrap();
    assert_eq!(client.read_playlist(&uri).await.unwrap().keys().len(), 0);
  }

  #[tokio::test]
  async fn a_playlist_of_another_account_takes_no_change() {
    let mut account = Account::default().with(GYM, "Gym", &["a"]);
    account.playlists[0].owned = false;
    let (mock, _) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    assert_eq!(client.find_playlist("Gym").await.unwrap(), None);
    assert!(client.add(GYM, &[target("b")]).await.is_err());
    assert!(client.remove(GYM, &["a".to_string()]).await.is_err());
    assert_eq!(calls_of(&mock, EDIT), 1);
  }

  #[tokio::test]
  async fn a_lost_answer_does_not_create_a_playlist_twice() {
    let account = Account {
      lose_answer: true,
      ..Account::default()
    };
    let (mock, shared) = server(account).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();

    let uri = client.create_playlist("Love <3").await.unwrap();

    assert_eq!(uri, "ytmusic:playlist:PLnew0");
    let named = client.find_playlist("love <3").await.unwrap();
    assert_eq!(named.as_deref(), Some(uri.as_str()));
    assert_eq!(client.find_playlist(&uri).await.unwrap(), Some(uri));
    assert_eq!(shared.lock().unwrap().playlists.len(), 1);
    assert_eq!(calls_of(&mock, "playlist/create"), 1);
  }

  #[tokio::test]
  async fn a_guest_and_a_personal_list_have_a_clear_reason() {
    let guest = Mock::guest(|_, _| Err(400)).await;
    let closed = YouTubeMusicClient::open(&guest.app).await.err().unwrap();
    assert_eq!(
      closed.downcast_ref(),
      Some(&SyncReason::YouTubeMusicNotSignedIn)
    );

    let (mock, _) = server(Account::default()).await;
    let client = YouTubeMusicClient::open(&mock.app).await.unwrap();
    let liked = client
      .read_playlist("ytmusic:playlist:LM")
      .await
      .unwrap_err();
    assert_eq!(liked.downcast_ref(), Some(&SyncReason::PersonalList));
    assert!(mock.requests().is_empty());
  }
}
