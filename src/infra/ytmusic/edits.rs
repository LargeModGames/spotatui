//! The changes of the library. They run one after the other.

use std::future::Future;
use std::time::Duration;

use anyhow::{Context, Result};
use ytmusic::model::{LikeStatus, Privacy, Track};
use ytmusic::{Duplicates, Error, PlaylistEdit, PlaylistId, SetVideoId, VideoId};

use super::account::OWNER;
use super::map;
use super::service::Request;
use crate::core::app::App;
use crate::core::plugin_api::{PlaylistInfo, SavedAlbumInfo};
use crate::infra::network::IoEvent;

/// The server refuses the edits of a new playlist for up to 20 seconds.
const NEW_PLAYLIST_WAITS: [Duration; 3] = if cfg!(test) {
  [Duration::ZERO; 3]
} else {
  [
    Duration::from_secs(2),
    Duration::from_secs(6),
    Duration::from_secs(12),
  ]
};

pub async fn toggle_like(request: &Request, uri: &str) -> Result<()> {
  let liked = request.app.lock().await.liked_song_ids_set().contains(uri);
  set_like(request, uri, !liked).await
}

/// Rate a song as liked or not, whatever its rating is now.
pub async fn set_like(request: &Request, uri: &str, like: bool) -> Result<()> {
  let id = map::song_id(uri).context("not a YouTube Music song")?;
  let status = if like {
    LikeStatus::Liked
  } else {
    LikeStatus::Indifferent
  };
  settle(|| request.client().rate_song(&id, status)).await?;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if like {
    app.liked_song_ids_set_mut().insert(uri.to_string());
  } else {
    app.liked_song_ids_set_mut().remove(uri);
  }
  app.liked_state_epoch = app.liked_state_epoch.wrapping_add(1);
  request.service.remember_change(uri, like);
  let liked_songs = map::playlist_uri(&PlaylistId::liked_songs());
  request.service.forget_pages(&liked_songs);
  Ok(())
}

pub async fn save_show(request: &Request, uri: &str, save: bool) -> Result<()> {
  let id = map::show_id(uri).context("not a YouTube Music show")?;
  settle(|| request.client().save_playlist(&id, save)).await?;
  if let Some(mut app) = request.library().await {
    request.service.remember_change(uri, save);
    let show = super::podcasts::known_show(&app, uri);
    if save {
      app.saved_show_ids_set_mut().insert(uri.to_string());
    } else {
      app.saved_show_ids_set_mut().remove(uri);
    }
    if let Some(page) = app.library_mut().saved_shows.pages.first_mut() {
      page.items.retain(|s| s.id.as_deref() != Some(uri));
      if let Some(show) = show.filter(|_| save) {
        page.items.insert(0, show);
      }
      page.limit = page.items.len() as u32;
      page.total = page.limit;
    }
  }
  Ok(())
}

pub async fn save_album(request: &Request, uri: &str, save: bool) -> Result<()> {
  let id = map::album_id(uri).context("not a YouTube Music album")?;
  let album = request.client().album(&id).await?.album;
  let list = album
    .playlist_id
    .as_ref()
    .context("this album cannot be saved")?;
  settle(|| request.client().save_playlist(list, save)).await?;
  if let Some(mut app) = request.library().await {
    request.service.remember_change(uri, save);
    let row = SavedAlbumInfo {
      album: map::album(&album),
      ..Default::default()
    };
    app.show_saved_album(row, save);
  }
  Ok(())
}

pub async fn follow_artists(request: &Request, uris: &[String], follow: bool) -> Result<()> {
  for uri in uris {
    let id = map::artist_id(uri).context("not a YouTube Music artist")?;
    let page = request.client().artist(&id).await?;
    settle(|| request.client().set_subscribed(&page.subscribe_id, follow)).await?;
    if let Some(mut app) = request.library().await {
      request.service.remember_change(uri, follow);
      app.show_followed_artist(map::artist(&page.artist), follow);
    }
  }
  Ok(())
}

pub async fn save_playlist(request: &Request, uri: &str) -> Result<()> {
  let id = map::playlist_id(uri).context("not a YouTube Music playlist")?;
  settle(|| request.client().save_playlist(&id, true)).await?;
  let cache = request.service.playlist(&id);
  let page = request.client().playlist(&id).await;
  if let Some(mut app) = request.library().await {
    request.service.remember_change(uri, true);
    match page {
      Ok(page) => {
        cache.remember_first(page.tracks, page.playlist.track_count);
        show_playlist(&mut app, map::playlist(&page.playlist));
      }
      Err(_) => app.dispatch(IoEvent::GetPlaylists),
    }
  }
  Ok(())
}

/// Delete an own playlist, or take another one out of the library.
pub async fn remove_playlist(request: &Request, uri: &str) -> Result<()> {
  let id = map::playlist_id(uri).context("not a YouTube Music playlist")?;
  let Some(app) = request.library().await else {
    return Ok(());
  };
  let own = app
    .all_playlists()
    .iter()
    .any(|playlist| playlist.uri == uri && playlist.owner_id.as_deref() == Some(OWNER));
  drop(app);
  let result = if own {
    let is_new = request.service.recent_change(uri) == Some(true);
    remove_own(request, &id, is_new).await
  } else {
    settle(|| request.client().save_playlist(&id, false)).await
  };
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if let Err(e) = result {
    if is_unsure(&e) || matches!(e, Error::NotFound) {
      app.dispatch(IoEvent::GetPlaylists);
    }
    return Err(e.into());
  }
  request.service.remember_change(uri, false);
  request.service.forget_list(uri);
  app.forget_playlist_pin(uri);
  change_sidebar(&mut app, |playlists| {
    playlists.retain(|playlist| playlist.uri != uri);
  });
  Ok(())
}

pub async fn add_to_playlist(request: &Request, playlist: &str, track: &str) -> Result<()> {
  let id = map::playlist_id(playlist).context("not a YouTube Music playlist")?;
  let video = map::video_id(track).context("not a YouTube Music song")?;
  let present = add_song(request, playlist, &id, &video).await?;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  let name = app
    .all_playlists()
    .iter()
    .find(|row| row.uri == playlist)
    .map(|row| row.name.clone());
  let strings = &app.strings().status.infra;
  let message = match (&present, &name) {
    (Some(song), name) => {
      strings.youtube_already_added(song, name.as_deref().unwrap_or("YouTube Music"))
    }
    (None, Some(name)) => strings.playlist_added_named(name),
    (None, None) => strings.playlist_added.to_string(),
  };
  if present.is_none() {
    app.mark_playlist_track_pages_stale(playlist);
    if app.is_current_route_playlist_track_table_for(playlist) {
      app.reload_playlist_tracks(playlist.to_string());
    }
  }
  app.set_status_message(message, 3);
  Ok(())
}

/// Remove the row at `position`, and no other row of the same track.
pub async fn remove_from_playlist(
  request: &Request,
  playlist: &str,
  track: &str,
  position: usize,
) -> Result<()> {
  let id = map::playlist_id(playlist).context("not a YouTube Music playlist")?;
  let video = map::video_id(track).context("not a YouTube Music song")?;
  let entry = find_row(request, &id, &video, position).await?;
  if let Some(entry) = &entry {
    remove_row(request, &id, entry, &video).await?;
  }
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  app.mark_playlist_track_pages_stale(playlist);
  app.reload_playlist_tracks(playlist.to_string());
  let strings = &app.strings().status.infra;
  if entry.is_some() {
    app.set_status_message(strings.playlist_removed, 3);
  } else {
    app.set_error_status_message(strings.ytmusic_playlist_changed, 6);
  }
  Ok(())
}

pub async fn create_playlist(request: &Request, name: &str, tracks: &[String]) -> Result<()> {
  let videos = tracks
    .iter()
    .map(|track| map::video_id(track).context("not a YouTube Music song"))
    .collect::<Result<Vec<_>>>()?;
  let created = request
    .client()
    .create_playlist(name, "Created with spotatui", Privacy::Private, &videos)
    .await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  let id = match created {
    Ok(id) => id,
    Err(e) => {
      if is_unsure(&e) {
        app.dispatch(IoEvent::GetPlaylists);
      }
      return Err(e.into());
    }
  };
  let uri = map::playlist_uri(&id);
  request.service.remember_change(&uri, true);
  let owner = app
    .user()
    .as_ref()
    .and_then(|user| user.display_name.clone());
  let playlist = PlaylistInfo {
    id: Some(uri.clone()),
    uri,
    name: name.to_string(),
    owner: owner.unwrap_or_default(),
    owner_id: Some(OWNER.to_string()),
    track_count: videos.len() as u32,
    collaborative: false,
    public: Some(false),
    image_url: None,
    generated_name: None,
  };
  show_playlist(&mut app, playlist);
  let message = app.strings().status.infra.playlist_created(name);
  app.set_status_message(message, 4);
  Ok(())
}

/// The server can have applied the change: only its answer is missing.
fn is_unsure(error: &Error) -> bool {
  match error {
    Error::Network(e) => !e.is_connect(),
    Error::Timeout | Error::Shape(_) => true,
    Error::Http { status, .. } => *status >= 500,
    _ => false,
  }
}

/// Send a change that gives the same result when it goes out twice. After a
/// lost answer it goes out once more, so the end state is known.
async fn settle<F: Future<Output = ytmusic::Result<()>>>(
  change: impl Fn() -> F,
) -> ytmusic::Result<()> {
  match change().await {
    Err(e) if is_unsure(&e) => change().await,
    result => result,
  }
}

/// Change the playlists of the sidebar. A list that is on its way from the
/// server can be older than the change, so it does not land. When the sidebar
/// has only the first page of that list, it reads the list again.
fn change_sidebar(app: &mut App, change: impl FnOnce(&mut Vec<PlaylistInfo>)) {
  let count = app.all_playlists().len();
  let is_whole = app
    .playlists()
    .as_ref()
    .is_some_and(|first| first.next.is_none() || first.items.len() < count);
  app.change_flat_playlists(change);
  if !is_whole {
    app.dispatch(IoEvent::GetPlaylists);
  }
}

fn show_playlist(app: &mut App, playlist: PlaylistInfo) {
  change_sidebar(app, |playlists| {
    match playlists.iter_mut().find(|row| row.uri == playlist.uri) {
      Some(row) => *row = playlist,
      None => playlists.insert(0, playlist),
    }
  });
}

/// Delete the playlist when its page tells that it is own.
async fn remove_own(request: &Request, id: &PlaylistId, is_new: bool) -> ytmusic::Result<()> {
  let client = request.client();
  let mut waits = NEW_PLAYLIST_WAITS.into_iter();
  let page = loop {
    match (client.playlist(id).await, waits.next()) {
      // The server has no page of a new playlist yet.
      (Err(Error::NotFound), Some(wait)) if is_new && request.is_current() => {
        tokio::time::sleep(wait).await
      }
      (page, _) => break page?,
    }
  };
  if !page.owned {
    return settle(|| client.save_playlist(id, false)).await;
  }
  match client.delete_playlist(id).await {
    Err(e) if is_unsure(&e) => match client.playlist(id).await {
      Err(Error::NotFound) => Ok(()),
      _ => Err(e),
    },
    result => result,
  }
}

/// Add one copy of a song. Gives the title when the playlist already has it.
async fn add_song(
  request: &Request,
  playlist: &str,
  id: &PlaylistId,
  video: &VideoId,
) -> ytmusic::Result<Option<String>> {
  let edit = [PlaylistEdit::Add {
    video: video.clone(),
    duplicates: Duplicates::Refuse,
  }];
  let mut waits = NEW_PLAYLIST_WAITS.into_iter();
  let mut answer_lost = false;
  loop {
    let error = match request.client().edit_playlist(id, &edit).await {
      Ok(_) => return Ok(None),
      Err(error) => error,
    };
    match &error {
      Error::Rejected => {
        let mut present = None;
        walk(request, id, |_, row| {
          if row.video_id.as_ref() == Some(video) {
            present = Some(row.title.clone());
          }
          present.is_some()
        })
        .await?;
        return match present {
          Some(_) if answer_lost => Ok(None),
          Some(title) => Ok(Some(title)),
          None => Err(error),
        };
      }
      // The server refuses a second copy, so the edit can go out again.
      e if is_unsure(e) && !answer_lost => answer_lost = true,
      Error::Http {
        status: 400 | 409, ..
      } if request.service.recent_change(playlist) == Some(true) => match waits.next() {
        Some(wait) => tokio::time::sleep(wait).await,
        None => return Err(error),
      },
      _ => return Err(error),
    }
  }
}

/// Visit the rows of a playlist as the server has them now, until `visit` gives true.
async fn walk(
  request: &Request,
  id: &PlaylistId,
  mut visit: impl FnMut(usize, &Track) -> bool,
) -> ytmusic::Result<()> {
  let mut page = request.client().playlist(id).await?.tracks;
  let mut tokens = super::PageTokens::default();
  let mut position = 0;
  loop {
    for row in &page.items {
      if visit(position, row) {
        return Ok(());
      }
      position += 1;
    }
    let Some(next) = page.next else {
      return Ok(());
    };
    tokens.visit(&next)?;
    page = request.client().playlist_next(&next).await?;
  }
}

/// The row that the user means: the one that the screen showed. When no page
/// showed it, the row at `position`, if the playlist has the song only there.
async fn find_row(
  request: &Request,
  id: &PlaylistId,
  video: &VideoId,
  position: usize,
) -> ytmusic::Result<Option<SetVideoId>> {
  let shown = request.shown_row.as_ref();
  let mut copies = 0;
  let mut meant = None;
  walk(request, id, |at, row| {
    if row.video_id.as_ref() != Some(video) {
      return false;
    }
    copies += 1;
    if shown.map_or(at == position, |_| row.set_video_id.as_ref() == shown) {
      meant = row.set_video_id.clone();
    }
    shown.is_some() && meant.is_some()
  })
  .await?;
  Ok(meant.filter(|_| shown.is_some() || copies == 1))
}

/// Remove one row. A refusal or a lost answer is no failure when the row is gone.
async fn remove_row(
  request: &Request,
  id: &PlaylistId,
  entry: &SetVideoId,
  video: &VideoId,
) -> ytmusic::Result<()> {
  let edit = [PlaylistEdit::Remove {
    entry: entry.clone(),
    video: video.clone(),
  }];
  let error = match request.client().edit_playlist(id, &edit).await {
    Ok(_) => return Ok(()),
    Err(error) => error,
  };
  if !is_unsure(&error) && !matches!(error, Error::Rejected) {
    return Err(error);
  }
  let mut is_there = false;
  walk(request, id, |_, row| {
    is_there |= row.set_video_id.as_ref() == Some(entry);
    is_there
  })
  .await?;
  if is_there {
    return Err(error);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};
  use std::sync::Arc;

  use serde_json::{json, Value};

  use super::super::dispatch::route;
  use super::super::service::Service;
  use super::super::testing::{account_menu, Answer, Mock};
  use super::*;
  use crate::core::app::{ActiveBlock, RouteId, TrackTableContext};
  use crate::core::pagination::{CursorPaged, Paged};
  use crate::core::test_helpers::playlist_info;

  const SONG: &str = "ytmusic:track:song";
  const LIST: &str = "ytmusic:playlist:PLown";

  fn columns(header: Value, sections: Value) -> Value {
    json!({ "contents": { "twoColumnBrowseResultsRenderer": {
      "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [header] } } } }],
      "secondaryContents": { "sectionListRenderer": { "contents": sections } },
    } } })
  }

  /// A playlist page with one row for each video id and row id.
  fn playlist_page(owned: bool, rows: &[(&str, &str)]) -> Value {
    let title =
      json!({ "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Gym" }] } } });
    let header = if owned {
      json!({ "musicEditablePlaylistDetailHeaderRenderer": { "header": title } })
    } else {
      title
    };
    let rows: Vec<Value> = rows
      .iter()
      .map(|(video, row)| {
        json!({ "musicResponsiveListItemRenderer": {
          "playlistItemData": { "videoId": video, "playlistSetVideoId": row },
          "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": {
            "text": { "runs": [{ "text": format!("Title of {video}") }] },
          } }],
        } })
      })
      .collect();
    let shelf = json!([{ "musicPlaylistShelfRenderer": { "contents": rows } }]);
    columns(header, shelf)
  }

  fn done() -> Answer {
    Ok(json!({ "status": "STATUS_SUCCEEDED" }))
  }

  fn refused() -> Answer {
    Ok(json!({ "status": "STATUS_FAILED" }))
  }

  fn endpoints(mock: &Mock) -> Vec<String> {
    mock.requests().into_iter().map(|(name, _)| name).collect()
  }

  /// The sidebar has the own list `LIST` and the saved list `PLother`.
  async fn show_lists(mock: &Mock) {
    let mut app = mock.app.lock().await;
    *app.playlists_mut() = Some(Default::default());
    change_sidebar(&mut app, |lists| {
      *lists = vec![
        playlist_info(LIST, "Gym", OWNER, false),
        playlist_info("ytmusic:playlist:PLother", "Theirs", "Ann", false),
      ];
    });
    for list in app.all_playlists_mut() {
      list.uri = list.id.clone().unwrap();
    }
  }

  async fn sidebar(mock: &Mock) -> Vec<String> {
    let app = mock.app.lock().await;
    let items = app.get_playlist_display_items();
    let lists = items
      .iter()
      .filter_map(|item| app.get_playlist_for_item(item));
    lists.map(|list| list.name.clone()).collect()
  }

  async fn status(mock: &Mock) -> String {
    let app = mock.app.lock().await;
    app.status_message().unwrap_or_default().to_string()
  }

  #[tokio::test]
  async fn a_heart_follows_only_an_accepted_like() {
    let refuses = Arc::new(AtomicUsize::new(0));
    let answer = Arc::clone(&refuses);
    let mock = Mock::signed_in(move |endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      _ if answer.load(Ordering::SeqCst) == 1 => Err(403),
      _ => Ok(json!({})),
    })
    .await;
    let request = mock.request();
    let liked = async || mock.app.lock().await.liked_song_ids_set().contains(SONG);
    let epoch = request.liked_epoch().await;

    toggle_like(&request, SONG).await.unwrap();
    assert!(liked().await);
    assert_ne!(request.liked_epoch().await, epoch);
    refuses.store(1, Ordering::SeqCst);
    assert!(toggle_like(&request, SONG).await.is_err());
    assert!(liked().await);
    refuses.store(0, Ordering::SeqCst);
    toggle_like(&request, SONG).await.unwrap();
    assert!(!liked().await);
    let sent = endpoints(&mock);
    assert_eq!(sent.first().unwrap(), "like/like");
    assert_eq!(sent.last().unwrap(), "like/removelike");
  }

  #[tokio::test]
  async fn a_like_with_a_lost_answer_is_sent_once_more() {
    let calls = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, _| match calls.fetch_add(1, Ordering::SeqCst) {
      0 => Err(503),
      _ => Ok(json!({})),
    })
    .await;
    toggle_like(&mock.request(), SONG).await.unwrap();
    assert_eq!(endpoints(&mock), ["like/like", "like/like"]);
    assert!(mock.app.lock().await.liked_song_ids_set().contains(SONG));
  }

  #[tokio::test]
  async fn an_album_is_saved_by_its_audio_playlist_and_shown_at_once() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(columns(
        json!({ "musicResponsiveHeaderRenderer": {
          "title": { "runs": [{ "text": "Record" }] },
          "buttons": [{ "musicPlayButtonRenderer": { "playNavigationEndpoint": {
            "watchPlaylistEndpoint": { "playlistId": "OLAK5uy_audio" },
          } } }],
        } }),
        json!([]),
      )),
      _ => Ok(json!({})),
    })
    .await;
    let uri = "ytmusic:album:MPREb_a";
    let shown = async || {
      let app = mock.app.lock().await;
      let rows = &app.library().saved_albums.pages[0].items;
      let names: Vec<_> = rows.iter().map(|row| row.album.name.clone()).collect();
      (names, app.saved_album_ids_set().contains(uri))
    };
    mock
      .app
      .lock()
      .await
      .store_saved_albums_page(Paged::default(), true);

    save_album(&mock.request(), uri, true).await.unwrap();
    assert_eq!(shown().await, (vec!["Record".to_string()], true));
    save_album(&mock.request(), uri, false).await.unwrap();
    assert_eq!(shown().await, (vec![], false));
    let targets: Vec<_> = mock
      .requests()
      .into_iter()
      .filter(|(endpoint, _)| endpoint != "browse")
      .map(|(endpoint, body)| (endpoint, body["target"]["playlistId"].clone()))
      .collect();
    assert_eq!(
      targets,
      [
        ("like/like".to_string(), json!("OLAK5uy_audio")),
        ("like/removelike".to_string(), json!("OLAK5uy_audio")),
      ]
    );
  }

  #[tokio::test]
  async fn an_artist_is_followed_by_the_channel_of_the_subscribe_button() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(json!({ "header": { "musicImmersiveHeaderRenderer": {
        "title": { "runs": [{ "text": "Band" }] },
        "subscriptionButton": { "subscribeButtonRenderer": { "channelId": "UCsubscribe" } },
      } } })),
      _ => Ok(json!({})),
    })
    .await;
    let uris = ["ytmusic:artist:UCpage".to_string()];
    mock
      .app
      .lock()
      .await
      .library_mut()
      .saved_artists
      .add_pages(CursorPaged::default());

    follow_artists(&mock.request(), &uris, true).await.unwrap();
    {
      let app = mock.app.lock().await;
      assert!(app.followed_artist_ids_set().contains(&uris[0]));
      assert_eq!(app.saved_artists_flattened()[0].name, "Band");
    }
    let (endpoint, body) = mock.requests().pop().unwrap();
    assert_eq!(endpoint, "subscription/subscribe");
    assert_eq!(body["channelIds"], json!(["UCsubscribe"]));

    follow_artists(&mock.request(), &uris, false).await.unwrap();
    let app = mock.app.lock().await;
    assert!(app.followed_artist_ids_set().is_empty());
    assert!(app.saved_artists_flattened().is_empty());
  }

  #[tokio::test]
  async fn only_a_playlist_that_the_page_calls_own_is_deleted() {
    for (uri, owned, change) in [
      (LIST, true, "playlist/delete"),
      (LIST, false, "like/removelike"),
      ("ytmusic:playlist:PLother", true, "like/removelike"),
    ] {
      let mock = Mock::signed_in(move |endpoint, _| match endpoint {
        "browse" => Ok(playlist_page(owned, &[])),
        _ => done(),
      })
      .await;
      show_lists(&mock).await;
      remove_playlist(&mock.request(), uri).await.unwrap();
      assert_eq!(endpoints(&mock).pop().unwrap(), change);
      assert_eq!(sidebar(&mock).await.len(), 1);
    }
  }

  #[tokio::test]
  async fn a_playlist_that_is_still_there_stays_in_the_sidebar() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(true, &[])),
      _ => Err(503),
    })
    .await;
    show_lists(&mock).await;
    assert!(remove_playlist(&mock.request(), LIST).await.is_err());
    assert_eq!(sidebar(&mock).await, ["Gym", "Theirs"]);
    let deletes = endpoints(&mock);
    let deletes = deletes.iter().filter(|name| *name == "playlist/delete");
    assert_eq!(deletes.count(), 1);
  }

  #[tokio::test]
  async fn a_deleted_playlist_with_a_lost_answer_leaves_the_sidebar() {
    let deleted = Arc::new(AtomicUsize::new(0));
    let mock = Mock::signed_in(move |endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      "browse" if deleted.load(Ordering::SeqCst) == 0 => Ok(playlist_page(true, &[])),
      "browse" => Ok(json!({})),
      _ => {
        deleted.store(1, Ordering::SeqCst);
        Err(503)
      }
    })
    .await;
    show_lists(&mock).await;
    remove_playlist(&mock.request(), LIST).await.unwrap();
    assert_eq!(sidebar(&mock).await, ["Theirs"]);
  }

  #[tokio::test]
  async fn a_new_playlist_is_deleted_when_the_server_is_ready() {
    let reads = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      "playlist/create" => Ok(json!({ "playlistId": "PLnew", "status": "STATUS_SUCCEEDED" })),
      "browse" if reads.fetch_add(1, Ordering::SeqCst) < 2 => Ok(json!({})),
      "browse" => Ok(playlist_page(true, &[])),
      _ => done(),
    })
    .await;
    show_lists(&mock).await;
    let request = mock.request();
    create_playlist(&request, "Road", &[]).await.unwrap();
    remove_playlist(&request, "ytmusic:playlist:PLnew")
      .await
      .unwrap();
    assert_eq!(endpoints(&mock).pop().unwrap(), "playlist/delete");
    assert_eq!(sidebar(&mock).await, ["Gym", "Theirs"]);
  }

  #[tokio::test]
  async fn the_delete_of_a_new_playlist_ends_its_waits_after_a_sign_out() {
    let service = Arc::new(std::sync::OnceLock::<Arc<Service>>::new());
    let signed_out = Arc::clone(&service);
    let mock = Mock::signed_in(move |endpoint, _| {
      if endpoint == "browse" {
        signed_out.get().unwrap().new_account();
      }
      Ok(json!({}))
    })
    .await;
    assert!(service.set(Arc::clone(&mock.service)).is_ok());
    show_lists(&mock).await;
    mock.service.remember_change(LIST, true);
    remove_playlist(&mock.request(), LIST).await.unwrap();
    let calls = endpoints(&mock);
    assert_eq!(calls.iter().filter(|name| *name == "browse").count(), 1);
  }

  #[tokio::test]
  async fn an_old_playlist_that_is_gone_is_read_one_time() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      _ => Ok(json!({})),
    })
    .await;
    show_lists(&mock).await;
    assert!(remove_playlist(&mock.request(), LIST).await.is_err());
    let calls = endpoints(&mock);
    assert_eq!(calls.iter().filter(|name| *name == "browse").count(), 1);
  }

  #[tokio::test]
  async fn a_saved_playlist_of_another_account_shows_in_the_sidebar() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(false, &[])),
      _ => Ok(json!({})),
    })
    .await;
    show_lists(&mock).await;
    save_playlist(&mock.request(), "ytmusic:playlist:PLnew")
      .await
      .unwrap();
    assert_eq!(sidebar(&mock).await, ["Gym", "Gym", "Theirs"]);
    let app = mock.app.lock().await;
    assert_eq!(app.all_playlists()[0].uri, "ytmusic:playlist:PLnew");
    assert_eq!(app.all_playlists()[0].owner_id, None);
  }

  #[tokio::test]
  async fn a_song_that_is_already_there_is_not_added_again() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(true, &[("other", "R1"), ("song", "R2")])),
      _ => refused(),
    })
    .await;
    show_lists(&mock).await;
    let request = mock.request();
    for _ in 0..2 {
      add_to_playlist(&request, LIST, SONG).await.unwrap();
      assert_eq!(status(&mock).await, "\"Title of song\" is already in Gym");
    }
    for (endpoint, body) in mock.requests() {
      if endpoint != "browse" {
        let edit = json!([{ "action": "ACTION_ADD_VIDEO", "addedVideoId": "song" }]);
        assert_eq!(body["actions"], edit);
      }
    }
  }

  #[tokio::test]
  async fn a_repeated_token_never_proves_that_a_playlist_row_is_unique() {
    use super::super::testing::{next_playlist_page, playlist_page};
    let visits = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, _| match visits.fetch_add(1, Ordering::SeqCst) {
      0 => Ok(playlist_page(&["a"], Some("second"))),
      1 => Ok(next_playlist_page(&["b"], Some("second"))),
      _ => Err(400),
    })
    .await;
    let id = map::playlist_id(LIST).unwrap();
    let result = walk(&mock.request(), &id, |_, _| false).await;
    assert!(matches!(result, Err(Error::Shape(_))));
    assert_eq!(mock.requests().len(), 2);
  }

  #[tokio::test]
  async fn an_add_with_a_lost_answer_makes_no_second_copy() {
    let edits = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(true, &[("song", "R1")])),
      _ if edits.fetch_add(1, Ordering::SeqCst) == 0 => Err(503),
      _ => refused(),
    })
    .await;
    show_lists(&mock).await;
    add_to_playlist(&mock.request(), LIST, SONG).await.unwrap();
    assert_eq!(status(&mock).await, "Added to Gym");
  }

  #[tokio::test]
  async fn a_song_goes_into_a_new_playlist_when_the_server_is_ready() {
    let edits = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |endpoint, _| match endpoint {
      "playlist/create" => Ok(json!({ "playlistId": "PLnew", "status": "STATUS_SUCCEEDED" })),
      _ if edits.fetch_add(1, Ordering::SeqCst) < 2 => Err(409),
      _ => done(),
    })
    .await;
    show_lists(&mock).await;
    let request = mock.request();
    create_playlist(&request, "Road", &[]).await.unwrap();
    add_to_playlist(&request, "ytmusic:playlist:PLnew", SONG)
      .await
      .unwrap();
    assert_eq!(status(&mock).await, "Added to Road");
  }

  #[tokio::test]
  async fn an_add_that_an_old_playlist_refuses_goes_out_one_time() {
    let mock = Mock::signed_in(|_, _| Err(409)).await;
    show_lists(&mock).await;
    let added = add_to_playlist(&mock.request(), LIST, SONG).await;
    assert!(added.is_err());
    assert_eq!(endpoints(&mock), ["browse/edit_playlist"]);
  }

  fn asks_for_playlists(mock: &Mock) -> bool {
    let is_ask =
      |event| matches!(event, IoEvent::YtMusic(event) if matches!(*event, IoEvent::GetPlaylists));
    mock.events.try_iter().any(is_ask)
  }

  #[tokio::test]
  async fn a_change_between_two_pages_of_the_playlists_reads_them_again() {
    let mock =
      Mock::signed_in(|_, _| Ok(json!({ "playlistId": "PLnew", "status": "STATUS_SUCCEEDED" })))
        .await;
    show_lists(&mock).await;
    for (rows_of_first_page, is_cut) in [(2, true), (1, false)] {
      {
        let mut app = mock.app.lock().await;
        let mut items = app.all_playlists().clone();
        items.truncate(rows_of_first_page);
        *app.playlists_mut() = Some(Paged {
          items,
          next: Some("more".to_string()),
          ..Default::default()
        });
      }
      create_playlist(&mock.request(), "Road", &[]).await.unwrap();
      assert_eq!(asks_for_playlists(&mock), is_cut, "{rows_of_first_page}");
    }
  }

  #[tokio::test]
  async fn a_playlist_stays_when_the_account_changed() {
    let mock = Mock::signed_in(|_, _| Ok(json!({}))).await;
    show_lists(&mock).await;
    let request = mock.request();
    mock.service.new_account();
    remove_playlist(&request, LIST).await.unwrap();
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_new_playlist_is_private_and_own() {
    let mock =
      Mock::signed_in(|_, _| Ok(json!({ "playlistId": "PLnew", "status": "STATUS_SUCCEEDED" })))
        .await;
    show_lists(&mock).await;
    let request = mock.request();
    create_playlist(&request, "Road", &[SONG.to_string()])
      .await
      .unwrap();
    assert_eq!(sidebar(&mock).await, ["Road", "Gym", "Theirs"]);
    let (_, body) = mock.requests().pop().unwrap();
    assert_eq!(body["privacyStatus"], "PRIVATE");
    assert_eq!(body["videoIds"], json!(["song"]));
    let app = mock.app.lock().await;
    let new = &app.all_playlists()[0];
    assert_eq!(new.id.as_deref(), Some("ytmusic:playlist:PLnew"));
    assert_eq!(new.owner_id.as_deref(), Some(OWNER));
    assert_eq!(new.track_count, 1);
  }

  #[tokio::test]
  async fn a_failed_create_shows_no_playlist_and_is_not_repeated() {
    let mock = Mock::signed_in(|_, _| Err(503)).await;
    show_lists(&mock).await;
    assert!(create_playlist(&mock.request(), "Road", &[]).await.is_err());
    assert_eq!(sidebar(&mock).await, ["Gym", "Theirs"]);
    assert_eq!(endpoints(&mock), ["playlist/create"]);
    assert!(asks_for_playlists(&mock));
  }

  /// A playlist that the server really changes, with the rows that it has now.
  async fn playlist_on_server(rows: &[(&str, &str)]) -> (Mock, Rows) {
    let rows = rows
      .iter()
      .map(|(video, row)| (video.to_string(), row.to_string()));
    let rows = Rows::new(rows.collect::<Vec<_>>().into());
    let server = Arc::clone(&rows);
    let mock = Mock::signed_in(move |endpoint, body| {
      let mut rows = server.lock().unwrap();
      match endpoint {
        "browse" => {
          let rows: Vec<_> = rows.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
          Ok(playlist_page(true, &rows))
        }
        "browse/edit_playlist" => {
          let edit = &body["actions"][0];
          let before = rows.len();
          match edit["addedVideoId"].as_str() {
            Some(video) => rows.push((video.to_string(), "Rnew".to_string())),
            None => rows.retain(|(_, row)| edit["setVideoId"] != *row),
          }
          if rows.len() == before {
            refused()
          } else {
            done()
          }
        }
        _ => Ok(json!({})),
      }
    })
    .await;
    (mock, rows)
  }

  type Rows = Arc<std::sync::Mutex<Vec<(String, String)>>>;

  /// The table shows `rows` as the whole playlist.
  async fn show_rows(mock: &Mock, rows: &[(&str, &str)]) {
    let row = |&(video, row): &(&str, &str)| {
      let mut track = Track::default();
      track.video_id = Some(VideoId::new(video).unwrap());
      track.set_video_id = Some(SetVideoId::new(row).unwrap());
      track
    };
    let rows: Vec<_> = rows.iter().map(row).collect();
    let mut app = mock.app.lock().await;
    app.reset_playlist_tracks_view(LIST.to_string(), TrackTableContext::MyPlaylists);
    app.track_table.tracks = map::tracks(&rows);
    app.playlist_track_positions = Some((0..rows.len()).collect());
    let identities = rows.iter().map(|row| row.set_video_id.as_ref());
    mock.service.remember_rows(LIST, 0, identities);
  }

  /// The same with a search in the playlist, whose rows stay after a removal.
  async fn show_found_rows(mock: &Mock, rows: &[(&str, &str)]) {
    show_rows(mock, rows).await;
    mock.app.lock().await.active_playlist_track_filter = Some("o".to_string());
  }

  async fn ask_to_remove(mock: &Mock, video: &str, position: usize) {
    let track = format!("ytmusic:track:{video}");
    let event = IoEvent::RemoveTrackFromPlaylistAtPosition(LIST.to_string(), track, position);
    route(&mock.app, event).await;
  }

  fn left(rows: &Rows) -> Vec<String> {
    rows
      .lock()
      .unwrap()
      .iter()
      .map(|(_, row)| row.clone())
      .collect()
  }

  const TWICE: &[(&str, &str)] = &[("song", "R1"), ("other", "R2"), ("song", "R3")];

  #[tokio::test]
  async fn a_second_removal_of_a_row_that_is_gone_keeps_the_other_copy() {
    let (mock, rows) = playlist_on_server(TWICE).await;
    show_found_rows(&mock, TWICE).await;
    for _ in 0..2 {
      ask_to_remove(&mock, "song", 0).await;
      mock.after_changes().await;
      assert_eq!(left(&rows), ["R2", "R3"]);
    }
    assert_eq!(
      status(&mock).await,
      "The playlist changed in the meantime, so nothing was removed. Try again"
    );
  }

  #[tokio::test]
  async fn a_removal_takes_the_row_that_was_on_screen_when_the_user_asked() {
    let list = &[
      ("a", "R1"),
      ("b", "R2"),
      ("x", "R3"),
      ("c", "R4"),
      ("x", "R5"),
    ];
    let asked = [("a", 0), ("b", 1), ("x", 2)];
    // One after the other in a table that does not reload.
    let (mock, rows) = playlist_on_server(list).await;
    show_found_rows(&mock, list).await;
    for (video, position) in asked {
      ask_to_remove(&mock, video, position).await;
      mock.after_changes().await;
    }
    assert_eq!(left(&rows), ["R4", "R5"]);
    // All at once, with a reload before the first one.
    let (mock, rows) = playlist_on_server(list).await;
    show_rows(&mock, list).await;
    for (video, position) in asked {
      ask_to_remove(&mock, video, position).await;
    }
    show_rows(&mock, &list[2..]).await;
    mock.after_changes().await;
    assert_eq!(left(&rows), ["R4", "R5"]);
  }

  #[tokio::test]
  async fn a_removal_by_the_place_on_the_server_works_beside_an_old_table() {
    let list = &[("a", "R1"), ("b", "R2"), ("c", "R3")];
    let (mock, rows) = playlist_on_server(list).await;
    show_found_rows(&mock, list).await;
    for video in ["a", "b"] {
      ask_to_remove(&mock, video, 0).await;
      mock.after_changes().await;
    }
    assert_eq!(left(&rows), ["R3"]);
  }

  #[tokio::test]
  async fn a_removal_after_an_add_still_knows_the_rows_on_screen() {
    let (mock, rows) = playlist_on_server(TWICE).await;
    show_rows(&mock, TWICE).await;
    let new = "ytmusic:track:new".to_string();
    let add = IoEvent::AddTrackToPlaylist(LIST.to_string(), new);
    route(&mock.app, add).await;
    mock.after_changes().await;
    ask_to_remove(&mock, "song", 2).await;
    mock.after_changes().await;
    assert_eq!(left(&rows), ["R1", "R2", "Rnew"]);
  }

  #[tokio::test]
  async fn a_row_that_is_not_clear_stays() {
    // A row that left the list, and rows that no page showed.
    for (shown, video, position) in [
      (&[("song", "R9")][..], "song", 0),
      (&[("song", "R2")], "song", 0),
      (&[], "song", 2),
      (&[], "song", 1),
      (&[], "other", 0),
      (&[], "none", 1),
    ] {
      let (mock, rows) = playlist_on_server(TWICE).await;
      show_rows(&mock, shown).await;
      ask_to_remove(&mock, video, position).await;
      mock.after_changes().await;
      assert_eq!(left(&rows).len(), 3, "{shown:?} {video} {position}");
    }
  }

  #[tokio::test]
  async fn a_row_that_no_page_showed_goes_when_it_is_the_only_copy_at_its_place() {
    let (mock, rows) = playlist_on_server(TWICE).await;
    ask_to_remove(&mock, "other", 1).await;
    mock.after_changes().await;
    assert_eq!(left(&rows), ["R1", "R3"]);
    assert_eq!(status(&mock).await, "Removed from playlist");
  }

  #[tokio::test]
  async fn a_refused_removal_keeps_the_rows_of_the_open_playlist() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(true, &[("song", "R1")])),
      _ => refused(),
    })
    .await;
    {
      let mut app = mock.app.lock().await;
      app.reset_playlist_tracks_view(LIST.to_string(), TrackTableContext::MyPlaylists);
      app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
      let mut track = Track::default();
      track.video_id = map::video_id(SONG);
      app.track_table.tracks = map::tracks(&[track]);
    }
    let request = mock.request();
    assert!(remove_from_playlist(&request, LIST, SONG, 0).await.is_err());
    assert_eq!(mock.app.lock().await.track_table.tracks.len(), 1);
    assert!(mock.events.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_removal_reads_the_open_playlist_again() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "browse" => Ok(playlist_page(true, &[("song", "R1")])),
      _ => done(),
    })
    .await;
    {
      let mut app = mock.app.lock().await;
      app.reset_playlist_tracks_view(LIST.to_string(), TrackTableContext::MyPlaylists);
      app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    }
    remove_from_playlist(&mock.request(), LIST, SONG, 0)
      .await
      .unwrap();
    let mut events = mock.events.try_iter();
    assert!(events.any(|event| matches!(event, IoEvent::YtMusic(event)
      if matches!(&*event, IoEvent::GetPlaylistItems(uri, 0) if uri == LIST))));
  }
}
