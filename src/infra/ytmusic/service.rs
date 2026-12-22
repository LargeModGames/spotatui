//! The one YouTube Music client of the process, with what the app must keep
//! between two calls: the session file, the page tokens and the row identities.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::sync::{mpsc, Mutex};
use ytmusic::model::{Continuation, LikeStatus, Track};
use ytmusic::{SetVideoId, YtMusic};

use super::credentials::SessionFile;
use crate::core::app::{App, LibraryGuard, LockLibrary};
use crate::core::source::Source;
use crate::infra::network::IoEvent;

/// How long the lists of the server can still show the state before a change.
const LAG: Duration = Duration::from_secs(60);

/// What is known about one list of the account or the catalog.
#[derive(Default)]
struct ListState {
  /// The token of the page that starts at each offset.
  tokens: HashMap<u32, Continuation>,
  /// The identity of each playlist row that a page showed.
  rows: HashMap<u32, SetVideoId>,
}

pub struct Service {
  client: YtMusic,
  /// `None` without a config folder. It stores nothing then.
  credentials: Option<SessionFile>,
  /// Rises with each sign-in, sign-out and channel switch.
  account: AtomicU64,
  lists: SyncMutex<HashMap<String, ListState>>,
  playlists: SyncMutex<super::pages::Recent>,
  /// The track URIs whose rating the server told already.
  rated: SyncMutex<HashSet<String>>,
  /// When the user changed each item, and whether it is in the library now.
  changed: SyncMutex<HashMap<String, (Instant, bool)>>,
  /// The changes go out one after the other, in the order of the user.
  changes: mpsc::UnboundedSender<(Request, IoEvent)>,
  /// Held by a running change and by a switch of the account, so that all calls
  /// of a change go to the account that it is for.
  turn: Mutex<()>,
  pub(super) reading_shows: Mutex<()>,
  pub(super) prefetching: Mutex<()>,
  pub(super) catalog: super::catalog::Catalog,
  pub(super) sign_in: super::account::SignInSlot,
}

impl Service {
  fn start(client: YtMusic, credentials: Option<SessionFile>) -> Arc<Self> {
    let (changes, queue) = mpsc::unbounded_channel();
    let service = Arc::new(Self {
      client,
      credentials,
      account: AtomicU64::new(0),
      lists: SyncMutex::default(),
      playlists: SyncMutex::default(),
      rated: SyncMutex::default(),
      changed: SyncMutex::default(),
      changes,
      turn: Mutex::default(),
      reading_shows: Mutex::default(),
      prefetching: Mutex::default(),
      catalog: Default::default(),
      sign_in: Default::default(),
    });
    super::dispatch::spawn_change_worker(queue);
    service.keep_session_stored();
    service
  }

  /// A client that talks to a mock server and keeps its session in `file`.
  #[cfg(test)]
  pub(crate) fn mock(
    base_url: &str,
    session: Option<ytmusic::auth::Session>,
    file: &std::path::Path,
  ) -> Arc<Self> {
    let client = YtMusic::builder()
      .base_url(base_url)
      .visitor_id(Some("visitor".to_string()))
      .session(session)
      .build()
      .unwrap();
    let (file, _) = SessionFile::open(file.to_path_buf());
    file.store_account(&client).unwrap();
    Self::start(client, Some(file))
  }

  pub fn client(&self) -> &YtMusic {
    &self.client
  }

  /// Stores the cookies that the server rotates, until the client is dropped.
  fn keep_session_stored(self: &Arc<Self>) {
    let mut changes = self.client.session_changes();
    let service = Arc::downgrade(self);
    tokio::spawn(async move {
      while changes.changed().await.is_ok() {
        let Some(service) = service.upgrade() else {
          return;
        };
        log_failure(service.store(SessionFile::store_cookies).await);
      }
    });
  }

  /// Stores the account that the user chose: after a sign-in or a switch.
  pub(super) async fn store_session(self: &Arc<Self>) {
    log_failure(self.store(SessionFile::store_account).await);
  }

  /// The error names the file that still has the session.
  pub(super) async fn store_sign_out(self: &Arc<Self>) -> Result<()> {
    self.store(SessionFile::store_sign_out).await
  }

  async fn store(self: &Arc<Self>, write: fn(&SessionFile, &YtMusic) -> Result<()>) -> Result<()> {
    let service = Arc::clone(self);
    tokio::task::spawn_blocking(move || match &service.credentials {
      Some(file) => write(file, &service.client),
      None => Ok(()),
    })
    .await?
  }

  /// Starts a new account state: the answers of the old one land nowhere.
  pub(crate) fn new_account(&self) {
    self.account.fetch_add(1, Ordering::SeqCst);
    self.lists().clear();
    *self.playlists() = Default::default();
    self.rated().clear();
    self.changed().clear();
    self.catalog.forget_pages();
  }

  fn lists(&self) -> MutexGuard<'_, HashMap<String, ListState>> {
    self
      .lists
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  fn playlists(&self) -> MutexGuard<'_, super::pages::Recent> {
    self.playlists.lock().unwrap_or_else(|e| e.into_inner())
  }

  pub(crate) fn playlist(&self, id: &ytmusic::PlaylistId) -> Arc<super::pages::Playlist> {
    self.playlists().get(id)
  }

  fn rated(&self) -> MutexGuard<'_, HashSet<String>> {
    self
      .rated
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  fn changed(&self) -> MutexGuard<'_, HashMap<String, (Instant, bool)>> {
    self
      .changed
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  /// Most playlist rows already carried their rating. Keep them out of the
  /// event pump, including the rows shown again when a later page arrives.
  pub(crate) fn retain_unrated_songs(&self, ids: &mut Vec<String>) {
    let rated = self.rated();
    ids.retain(|id| id.starts_with("ytmusic:track:") && !rated.contains(id));
  }

  /// The tracks of `uris` with no known rating. They count as rated from now on.
  pub(super) fn take_unrated(&self, uris: &[String]) -> Vec<String> {
    let mut rated = self.rated();
    uris
      .iter()
      .filter(|uri| rated.insert(uri.to_string()))
      .cloned()
      .collect()
  }

  /// Ask for these ratings again the next time.
  pub(super) fn forget_ratings(&self, uris: &[String]) {
    let mut rated = self.rated();
    for uri in uris {
      rated.remove(uri);
    }
  }

  /// Remember that the user put `uri` into the library, or took it out.
  pub fn remember_change(&self, uri: &str, added: bool) {
    let mut changed = self.changed();
    changed.retain(|_, (at, _)| at.elapsed() < LAG);
    changed.insert(uri.to_string(), (Instant::now(), added));
  }

  /// Whether `uri` is in the library after a change that the lists of the
  /// server cannot show yet. Goes before what they tell.
  pub fn recent_change(&self, uri: &str) -> Option<bool> {
    let changed = self.changed();
    let (at, added) = changed.get(uri)?;
    (at.elapsed() < LAG).then_some(*added)
  }

  /// The rows of a server list that can be older than the last changes of the
  /// user. `shown` has the new ones that the list does not have yet.
  pub fn with_recent_changes<T: Clone>(
    &self,
    listed: Vec<T>,
    shown: &[T],
    uri: impl Fn(&T) -> Option<&str>,
  ) -> Vec<T> {
    let change = |row: &T| uri(row).and_then(|uri| self.recent_change(uri));
    let is_missing =
      |row: &&T| change(row) == Some(true) && listed.iter().all(|other| uri(other) != uri(row));
    let mut rows: Vec<_> = shown.iter().filter(is_missing).cloned().collect();
    rows.extend(listed.into_iter().filter(|row| change(row) != Some(false)));
    rows
  }

  /// Remember how to read the page of `list` that starts at `offset`. `None`
  /// when no page starts there.
  pub fn remember_page(&self, list: &str, offset: u32, token: Option<Continuation>) {
    let mut lists = self.lists();
    let tokens = &mut lists.entry(list.to_string()).or_default().tokens;
    match token {
      Some(token) => tokens.insert(offset, token),
      None => tokens.remove(&offset),
    };
  }

  /// The preceding page must also be fetched again or its cached answer
  /// would keep sending the same rejected token on every retry.
  pub(super) fn refuse_page(&self, list: &str, offset: u32) {
    self.playlists().forget(list);
    self.remember_page(list, offset, None);
  }

  pub(super) fn earlier_token(&self, list: &str, offset: u32, token: &Continuation) -> bool {
    self.lists().get(list).is_some_and(|state| {
      state
        .tokens
        .iter()
        .any(|(at, old)| *at <= offset && old == token)
    })
  }

  /// The last known page of `list` that starts at or before `offset`.
  pub fn nearest_page(&self, list: &str, offset: u32) -> Option<(u32, Continuation)> {
    let lists = self.lists();
    let tokens = lists.get(list)?.tokens.iter();
    tokens
      .filter(|(start, _)| **start <= offset)
      .max_by_key(|(start, _)| **start)
      .map(|(start, token)| (*start, token.clone()))
  }

  /// Remember the identities of the playlist rows from `offset` on. The first
  /// page starts the list over.
  pub fn remember_rows<'a>(
    &self,
    playlist: &str,
    offset: u32,
    rows: impl IntoIterator<Item = Option<&'a SetVideoId>>,
  ) {
    let mut lists = self.lists();
    let state = lists.entry(playlist.to_string()).or_default();
    if offset == 0 {
      state.rows.clear();
    }
    for (position, row) in (offset..).zip(rows) {
      match row {
        Some(row) => state.rows.insert(position, row.clone()),
        None => state.rows.remove(&position),
      };
    }
  }

  pub fn row(&self, playlist: &str, position: u32) -> Option<SetVideoId> {
    self.lists().get(playlist)?.rows.get(&position).cloned()
  }

  /// Forget the pages and rows of a list that changed.
  pub fn forget_list(&self, list: &str) {
    self.playlists().forget(list);
    self.lists().remove(list);
  }

  /// Forget the page tokens of a list that changed. The rows stay known,
  /// because the screen shows them until a new page lands.
  pub(crate) fn forget_pages(&self, list: &str) {
    self.playlists().forget(list);
    if let Some(state) = self.lists().get_mut(list) {
      state.tokens.clear();
    }
  }

  pub(super) fn send_change(&self, request: Request, event: IoEvent) {
    let _ = self.changes.send((request, event));
  }

  pub(crate) async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
    self.turn.lock().await
  }
}

fn log_failure(stored: Result<()>) {
  if let Err(e) = stored {
    log::warn!("[ytmusic] cannot store the session: {e:#}");
  }
}

/// The service of `app`. The first call reads the session file.
pub async fn service(app: &Arc<Mutex<App>>) -> Option<Arc<Service>> {
  if let Some(service) = app.lock().await.youtube_music() {
    return Some(service);
  }
  let opened = tokio::task::spawn_blocking(|| -> Result<(YtMusic, Option<SessionFile>)> {
    let path = crate::core::paths::ytmusic_credentials_path();
    let (file, stored) = path.map(SessionFile::open).unzip();
    let stored = stored.unwrap_or_default();
    let client = YtMusic::builder()
      .session(stored.session)
      .visitor_id(stored.visitor_id)
      .build()?;
    Ok((client, file))
  })
  .await;
  let mut guard = app.lock().await;
  if let Some(service) = guard.youtube_music() {
    return Some(service);
  }
  match opened
    .map_err(anyhow::Error::from)
    .and_then(|result| result)
  {
    Ok((client, file)) => {
      let service = Service::start(client, file);
      guard.set_youtube_music(Arc::clone(&service));
      Some(service)
    }
    Err(e) => {
      super::report_error(&mut guard, &e);
      None
    }
  }
}

/// Take over the ratings that came with `tracks`, unless the user changed one after `epoch`.
pub fn note_likes(app: &mut App, tracks: &[Track], epoch: u64) {
  if app.liked_state_epoch != epoch {
    return;
  }
  let service = app.youtube_music();
  for track in tracks {
    if track.kind == ytmusic::model::TrackKind::Episode {
      continue;
    }
    let (Some(id), Some(like)) = (&track.video_id, track.like) else {
      continue;
    };
    let uri = super::map::track_uri(id);
    if let Some(service) = &service {
      service.rated().insert(uri.clone());
    }
    let change = service.as_ref().and_then(|s| s.recent_change(&uri));
    if change.unwrap_or(like == LikeStatus::Liked) {
      app.liked_song_ids_set_mut().insert(uri);
    } else {
      app.liked_song_ids_set_mut().remove(&uri);
    }
  }
}

/// One request of the app, bound to the account that it started with.
pub struct Request {
  pub app: Arc<Mutex<App>>,
  pub service: Arc<Service>,
  account: u64,
  /// The identity of the playlist row to remove, when the screen shows it.
  pub(super) shown_row: Option<SetVideoId>,
  /// The number of this search among the searches of its kind.
  pub(super) search: u64,
}

impl Request {
  pub fn new(app: &Arc<Mutex<App>>, service: &Arc<Service>) -> Self {
    Self {
      app: Arc::clone(app),
      service: Arc::clone(service),
      account: service.account.load(Ordering::SeqCst),
      shown_row: None,
      search: 0,
    }
  }

  /// The request for `event`, made in the order of the user. Other changes and
  /// pages can move the rows before its turn, so it keeps which row the user means.
  pub(super) async fn for_event(
    app: &Arc<Mutex<App>>,
    service: &Arc<Service>,
    event: &IoEvent,
  ) -> Self {
    let mut request = Self::new(app, service);
    match event {
      IoEvent::RemoveTrackFromPlaylistAtPosition(playlist, track, position) => {
        let app = app.lock().await;
        if app.shows_playlist_row(playlist, track, *position) {
          request.shown_row = service.row(playlist, *position as u32);
        }
      }
      IoEvent::GetSearchResults(..) => request.search = service.catalog.searches.start(),
      IoEvent::SearchTracksForPlaylist(_) => {
        request.search = service.catalog.playlist_searches.start();
      }
      _ => {}
    }
    request
  }

  pub fn client(&self) -> &YtMusic {
    &self.service.client
  }

  /// Whether the account is still the one that the request started with.
  pub fn is_current(&self) -> bool {
    self.service.account.load(Ordering::SeqCst) == self.account
  }

  /// Changes with each like and unlike. Read it before a call, for [`note_likes`].
  pub async fn liked_epoch(&self) -> u64 {
    self.app.lock().await.liked_state_epoch
  }

  /// Locks the app with the YouTube Music library in its live fields. `None`
  /// after a sign-out or a channel switch: the answer belongs to nobody then.
  pub async fn library(&self) -> Option<LibraryGuard<'_>> {
    let guard = self.app.lock_library(Source::YouTubeMusic).await;
    self.is_current().then_some(guard)
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::Mock;
  use super::*;
  use crate::core::plugin_api::PlaylistInfo;
  use crate::core::test_helpers::playlist_info;
  use ytmusic::VideoId;

  fn track(id: &str, like: Option<LikeStatus>) -> Track {
    let mut track = Track::default();
    track.video_id = Some(VideoId::new(id).unwrap());
    track.like = like;
    track
  }

  #[tokio::test]
  async fn ratings_are_taken_over_until_the_user_changes_one() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    let epoch = mock.request().liked_epoch().await;
    let mut app = mock.app.lock().await;
    app
      .liked_song_ids_set_mut()
      .insert("ytmusic:track:b".to_string());
    let rows = [
      track("a", Some(LikeStatus::Liked)),
      track("b", Some(LikeStatus::Indifferent)),
      track("c", None),
    ];
    note_likes(&mut app, &rows, epoch);
    let liked: Vec<_> = app.liked_song_ids_set().iter().cloned().collect();
    assert_eq!(liked, ["ytmusic:track:a"]);
    let uris = ["a", "b", "c"].map(|id| format!("ytmusic:track:{id}"));
    assert_eq!(mock.service.take_unrated(&uris), [uris[2].clone()]);
    assert!(mock.service.take_unrated(&uris).is_empty());

    app.liked_state_epoch += 1;
    note_likes(&mut app, &[track("c", Some(LikeStatus::Liked))], epoch);
    assert_eq!(app.liked_song_ids_set().len(), 1);
  }

  #[tokio::test]
  async fn an_old_rating_of_the_server_does_not_undo_a_new_like() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    mock.service.remember_change("ytmusic:track:a", true);
    mock.service.remember_change("ytmusic:track:b", false);
    let mut app = mock.app.lock().await;
    let epoch = app.liked_state_epoch;
    let old_rows = [
      track("a", Some(LikeStatus::Indifferent)),
      track("b", Some(LikeStatus::Liked)),
    ];
    note_likes(&mut app, &old_rows, epoch);
    let liked: Vec<_> = app.liked_song_ids_set().iter().cloned().collect();
    assert_eq!(liked, ["ytmusic:track:a"]);
  }

  #[tokio::test]
  async fn an_old_list_of_the_server_does_not_undo_a_change_of_the_playlists() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    let lists = |names: &[&str]| -> Vec<PlaylistInfo> {
      let list = |name: &&str| PlaylistInfo {
        uri: format!("ytmusic:playlist:{name}"),
        ..playlist_info(name, name, "ytmusic:me", false)
      };
      names.iter().map(list).collect()
    };
    for (uri, added) in [("new", true), ("saved", true), ("deleted", false)] {
      let uri = format!("ytmusic:playlist:{uri}");
      mock.service.remember_change(&uri, added);
    }
    let listed = lists(&["saved", "deleted", "from another device"]);
    let shown = lists(&["new", "saved", "removed on another device"]);
    let merged = mock
      .service
      .with_recent_changes(listed, &shown, |row| Some(&row.uri));
    assert_eq!(merged, lists(&["new", "saved", "from another device"]));
  }

  #[tokio::test]
  async fn a_changed_list_forgets_its_pages_and_rows() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let service = &mock.service;
    let row = SetVideoId::new("row").unwrap();
    service.remember_page("list", 100, Some(Continuation::from_token("next")));
    service.remember_rows("list", 100, [Some(&row), None]);
    assert!(service.nearest_page("list", 100).is_some());
    assert_eq!(service.row("list", 100), Some(row));
    assert_eq!(service.row("list", 101), None);
    service.forget_pages("list");
    assert!(service.nearest_page("list", 100).is_none());
    assert!(service.row("list", 100).is_some());
    service.forget_list("list");
    assert_eq!(service.row("list", 100), None);
  }

  #[tokio::test]
  async fn a_first_page_drops_the_rows_of_a_longer_list() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let service = &mock.service;
    let rows = ["a", "b", "c"].map(|id| SetVideoId::new(id).unwrap());
    service.remember_rows("list", 0, rows.iter().map(Some));
    service.remember_rows("list", 0, rows[..1].iter().map(Some));
    assert_eq!(service.row("list", 0).as_ref(), Some(&rows[0]));
    assert_eq!(service.row("list", 2), None);
  }
}
