//! The library of the signed-in account: playlists, liked songs, albums, artists and history.

use std::future::Future;
use std::time::Duration;

use anyhow::{Context, Result};
use ytmusic::model::{Continuation, Page, Playlist, Track};
use ytmusic::{PlaylistId, SortOrder};

use super::service::{note_likes, Request};
use super::{map, needs_sign_in};
use crate::core::app::{App, LockLibrary, PluginDataKind};
use crate::core::pagination::{CursorPaged, Paged};
use crate::core::plugin_api::{PlayableInfo, PlaylistInfo, SavedAlbumInfo};
use crate::core::source::Source;

/// The lists of the page tokens that are not a playlist.
const ALBUMS: &str = "library:albums";
const ARTISTS: &str = "library:artists";
/// `Paged::next` of a page that is not the last one.
const MORE: &str = "more";
/// The ids of one rating call.
const RATINGS_PER_CALL: usize = 50;
/// The time between two looks at a page that another request reads.
const PAGE_WAIT: Duration = Duration::from_millis(100);

/// The rows of a server list from `offset` on, up to the end of a server page.
struct Rows<T> {
  items: Vec<T>,
  offset: u32,
  has_more: bool,
  /// The length that the header of the list tells. It can be wrong.
  count: Option<u32>,
}

impl<T> Rows<T> {
  fn end(&self) -> u32 {
    self.offset + self.items.len() as u32
  }

  /// The page of the app. `total` is the best known length of the list until now.
  fn paged<U>(&self, total: Option<u32>, map: impl Fn(u32, &T) -> U) -> Paged<U> {
    let end = self.end();
    Paged {
      items: (self.offset..)
        .zip(&self.items)
        .map(|(position, item)| map(position, item))
        .collect(),
      offset: self.offset,
      limit: self.items.len() as u32,
      total: if self.has_more {
        self.count.or(total).unwrap_or(0).max(end)
      } else {
        end
      },
      next: self.has_more.then(|| MORE.to_string()),
      previous: None,
    }
  }
}

/// `None` when the account changed during the call: the answer belongs to nobody then.
fn of_account<T>(request: &Request, answer: ytmusic::Result<T>) -> Result<Option<T>> {
  if !request.is_current() {
    return Ok(None);
  }
  Ok(Some(answer?))
}

/// Whether the server refused a page token. A lost connection, a rate limit or
/// an ended session tells nothing about the token.
fn is_refused(error: &anyhow::Error) -> bool {
  error
    .downcast_ref::<ytmusic::Error>()
    .is_some_and(|e| !e.is_transient() && !e.needs_sign_in())
}

/// Reads the rows of `list` from `offset` on. The server knows no offsets, so
/// this goes from the last known page to the page that has the row. `read` gets
/// `None` for the first page and tells the length of the list when it knows it.
async fn read_at<T, R>(
  request: &Request,
  list: &str,
  offset: u32,
  read: impl Fn(Option<Continuation>) -> R,
) -> Result<Option<Rows<T>>>
where
  R: Future<Output = ytmusic::Result<(Page<T>, Option<u32>)>>,
{
  let known = match offset {
    0 => None,
    _ => request.service.nearest_page(list, offset),
  };
  let (mut start, mut token) = known.map_or((0, None), |(start, token)| (start, Some(token)));
  let mut count = None;
  let mut seen = std::collections::HashSet::new();
  loop {
    let answer = of_account(request, read(token.clone()).await);
    if token.is_some() && answer.as_ref().is_err_and(is_refused) {
      // The next try comes from an earlier page.
      request.service.refuse_page(list, start);
    }
    let Some((page, length)) = answer? else {
      return Ok(None);
    };
    count = count.or(length);
    let next = page.next.filter(|next| {
      !request.service.earlier_token(list, start, next) && seen.insert(next.clone())
    });
    let end = start + page.items.len() as u32;
    request.service.remember_page(list, end, next.clone());
    if end > offset || next.is_none() {
      let before = offset.saturating_sub(start) as usize;
      return Ok(Some(Rows {
        items: page.items.into_iter().skip(before).collect(),
        offset,
        has_more: next.is_some(),
        count,
      }));
    }
    (start, token) = (end, next);
  }
}

async fn playlist_rows(
  request: &Request,
  id: &PlaylistId,
  offset: u32,
) -> Result<Option<Rows<Track>>> {
  let playlist = request.service.playlist(id);
  let read = |token| playlist.read(request.client(), token);
  read_at(request, &map::playlist_uri(id), offset, read).await
}

/// A later page that fails stays away until the user scrolls to it. Only the
/// end of the session is an error of the request.
fn later_page(answer: Result<Option<u32>>) -> Result<Option<u32>> {
  match answer {
    Err(e) if !needs_sign_in(&e) => {
      log::warn!("[ytmusic] a later page is missing: {e:#}");
      Ok(None)
    }
    answer => answer,
  }
}

/// The sidebar playlists: `IoEvent::GetPlaylists`.
pub async fn playlists(request: &Request) -> Result<()> {
  // The liked songs have their own row.
  let infos = |playlists: &[Playlist]| -> Vec<PlaylistInfo> {
    let liked = PlaylistId::liked_songs();
    let playlists = playlists.iter().filter(|playlist| playlist.id != liked);
    playlists.map(map::playlist).collect()
  };
  let newest = |listed: Vec<PlaylistInfo>, app: &App| {
    request
      .service
      .with_recent_changes(listed, app.all_playlists(), |row| Some(&row.uri))
  };
  let Some(page) = of_account(request, request.client().library_playlists().await)? else {
    return Ok(());
  };
  let mut playlists = infos(&page.items);
  let mut next = page.next;
  let refresh = {
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    let items = newest(playlists.clone(), &app);
    let count = items.len() as u32;
    let first_page = Paged {
      items,
      limit: count,
      total: count,
      next: next.as_ref().map(|_| MORE.to_string()),
      ..Default::default()
    };
    app.is_loading = false;
    app.begin_playlists_refresh(first_page, next.is_some())
  };
  let mut tokens = super::PageTokens::default();
  while let Some(token) = next {
    let answer = match tokens.visit(&token) {
      Ok(()) => request.client().library_playlists_next(&token).await,
      Err(e) => Err(e),
    };
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    if !app.is_current_playlists_refresh(&refresh) {
      return Ok(());
    }
    match answer {
      Ok(page) => {
        playlists.extend(infos(&page.items));
        next = page.next;
      }
      Err(e) => {
        app.abort_playlists_refresh(refresh);
        return later_page(Err(e.into())).map(|_| ());
      }
    }
  }
  if let Some(mut app) = request.library().await {
    let playlists = newest(playlists, &app);
    app.finish_playlists_refresh(refresh, playlists, None, None);
  }
  Ok(())
}

impl Rows<Track> {
  fn table_page(&self, total: Option<u32>) -> Paged<(u32, PlayableInfo)> {
    self.paged(total, |position, track| {
      (position, PlayableInfo::Track(map::row(track)))
    })
  }
}

/// Restore the contiguous prefix synchronously. A cold open still goes through
/// the pump. The table keeps server order even if the last visit ended on a filter.
pub fn show_recent_playlist(app: &mut App, uri: &str) -> bool {
  let (Some(id), Some(service)) = (map::playlist_id(uri), app.youtube_music()) else {
    return false;
  };
  let playlist = service.playlist(&id);
  let Some((mut page, count)) = playlist.cached(&None) else {
    return false;
  };
  app.with_library(Source::YouTubeMusic, |app| {
    let mut offset = 0;
    let mut seen = std::collections::HashSet::new();
    loop {
      let next = page.next.filter(|token| seen.insert(token.clone()));
      let rows = Rows {
        items: page.items,
        offset,
        has_more: next.is_some(),
        count,
      };
      // read_at skips empty intermediate pages.
      if rows.items.is_empty() && next.is_some() {
        break;
      }
      note_likes(app, &rows.items, app.liked_state_epoch);
      service.remember_rows(
        uri,
        offset,
        rows.items.iter().map(|t| t.set_video_id.as_ref()),
      );
      offset = rows.end();
      service.remember_page(uri, offset, next.clone());
      app
        .playlist_track_pages
        .upsert_page_by_offset(rows.table_page(count));
      let Some((following, _)) = next.and_then(|token| playlist.cached(&Some(token))) else {
        break;
      };
      page = following;
    }
    if app.playlist_track_pages.pages.is_empty() {
      return false;
    }
    app.pending_playlist_open = None;
    app.set_playlist_tracks_to_table_continuous();
    app.get_playlist_tracks_next();
    true
  })
}

/// One page of the open playlist: `IoEvent::GetPlaylistItems`. The later pages follow.
pub async fn playlist_page(request: &Request, uri: &str, offset: u32) -> Result<()> {
  let id = map::playlist_id(uri).context("not a YouTube Music playlist")?;
  let generation = request.app.lock().await.playlist_tracks_prefetch_generation;
  let mut next = load_playlist_page(request, &id, generation, offset, true).await?;
  request.app.lock().await.is_loading = false;
  while let Some(offset) = next {
    let begun = request
      .app
      .lock()
      .await
      .begin_playlist_tracks_prefetch(uri, offset, generation);
    if !begun {
      break;
    }
    next = later_page(load_playlist_page(request, &id, generation, offset, false).await)?;
  }
  Ok(())
}

/// Shows the page at `offset` and gives the offset of the next page to read.
/// `asked` is the page that the user waits for.
async fn load_playlist_page(
  request: &Request,
  id: &PlaylistId,
  generation: u64,
  offset: u32,
  asked: bool,
) -> Result<Option<u32>> {
  let uri = map::playlist_uri(id);
  // A request can still be waiting on the pump when another playlist opens.
  // Its offset must never clear the new table's in-flight mark.
  let same_table = |app: &App| {
    app.playlist_tracks_prefetch_generation == generation
      && app.playlist_track_table_id.as_deref() == Some(uri.as_str())
  };
  let epoch = {
    let app = request.app.lock().await;
    if !request.is_current() || !same_table(&app) {
      return Ok(None);
    }
    app.liked_state_epoch
  };
  let answer = playlist_rows(request, id, offset).await;
  let mut app = request.app.lock_library(Source::YouTubeMusic).await;
  if !same_table(&app) {
    return Ok(None);
  }
  if asked {
    app.end_playlist_tracks_read(&uri, offset);
  } else {
    app.playlist_tracks_prefetch_in_flight.remove(&offset);
  }
  let Some(rows) = answer?.filter(|_| request.is_current()) else {
    return Ok(None);
  };
  note_likes(&mut app, &rows.items, epoch);
  let total = app
    .playlist_track_pages
    .pages
    .first()
    .map(|page| page.total);
  let page = rows.table_page(total);
  let Some(index) = app.store_playlist_tracks_page(&uri, generation, page) else {
    return Ok(None);
  };
  let identities = rows.items.iter().map(|track| track.set_video_id.as_ref());
  request.service.remember_rows(&uri, offset, identities);
  Ok(app.next_missing_playlist_tracks_offset(index))
}

/// Runs `apply` as soon as every page of the open playlist is in the cache, and
/// reads the pages that are not. `None` when `wanted` ends before that.
async fn with_all_pages<T>(
  request: &Request,
  uri: &str,
  wanted: impl Fn(&App) -> bool,
  apply: impl FnOnce(&mut App) -> T,
) -> Result<Option<T>> {
  let id = map::playlist_id(uri).context("not a YouTube Music playlist")?;
  loop {
    let Some(mut app) = request.library().await else {
      return Ok(None);
    };
    if !wanted(&app) {
      return Ok(None);
    }
    let (offset, begun) = if app.playlist_track_pages.stale {
      (0, app.begin_playlist_tracks_reload())
    } else {
      let Some(offset) = app.playlist_track_pages.first_missing_offset() else {
        return Ok(Some(apply(&mut app)));
      };
      let generation = app.playlist_tracks_prefetch_generation;
      let opens = offset == 0 && app.pending_playlist_open.as_deref() == Some(uri);
      let begun = !opens && app.begin_playlist_tracks_prefetch(uri, offset, generation);
      (offset, begun)
    };
    let generation = app.playlist_tracks_prefetch_generation;
    drop(app);
    if begun {
      load_playlist_page(request, &id, generation, offset, false).await?;
    } else {
      tokio::time::sleep(PAGE_WAIT).await;
    }
  }
}

/// All rows of a playlist that match `query`.
pub async fn search_playlist(request: &Request, uri: &str, query: &str) -> Result<()> {
  if query.trim().is_empty() {
    if let Some(mut app) = request.library().await {
      app.clear_playlist_track_filter();
    }
    return Ok(());
  }
  let wanted = |app: &App| app.playlist_track_search_is_current(uri, query);
  let search = |app: &mut App| {
    if app.try_search_playlist_tracks_from_cached_pages(uri, query) {
      let count = app.track_table.tracks.len();
      let strings = app.strings();
      let message = strings
        .status
        .infra
        .playlist_search_matches(count, query, "");
      app.set_status_message(message, 3);
    }
  };
  let searched = with_all_pages(request, uri, wanted, search).await;
  // A search that a change of the account stopped ends here too.
  let unfinished = request
    .app
    .lock()
    .await
    .fail_playlist_track_search(uri, query);
  match searched {
    Err(e) if unfinished => Err(e),
    _ => Ok(()),
  }
}

/// All rows of a playlist in the sort order of the user.
pub async fn sort_playlist(request: &Request, uri: &str) -> Result<()> {
  let mut app = request.app.lock().await;
  if !app.playlist_sort_fetch_in_flight.insert(uri.to_string()) {
    return Ok(());
  }
  drop(app);
  let wanted = |app: &App| app.is_playlist_track_table_active_for(uri);
  let sort = |app: &mut App| app.try_sort_playlist_tracks_from_cached_pages(uri);
  let sorted = with_all_pages(request, uri, wanted, sort).await;
  let mut app = request.app.lock().await;
  app.playlist_sort_fetch_in_flight.remove(uri);
  sorted.map(|_| ())
}

/// One page of the liked songs. The later pages follow.
pub async fn liked_songs(request: &Request, offset: Option<u32>) -> Result<()> {
  let Some(app) = request.library().await else {
    return Ok(());
  };
  let generation = app.saved_tracks_prefetch_generation;
  drop(app);
  let mut next = load_liked_songs(request, generation, offset.unwrap_or(0)).await?;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  app
    .plugin_data_generations
    .bump(PluginDataKind::SavedTracks);
  app.is_loading = false;
  drop(app);
  while let Some(offset) = next {
    let Some(mut app) = request.library().await else {
      break;
    };
    if !app.begin_saved_tracks_prefetch(offset, generation) {
      break;
    }
    drop(app);
    next = later_page(load_liked_songs(request, generation, offset).await)?;
  }
  Ok(())
}

/// Shows the liked songs from `offset` on and gives the offset of the next page to read.
async fn load_liked_songs(request: &Request, generation: u64, offset: u32) -> Result<Option<u32>> {
  let liked = PlaylistId::liked_songs();
  loop {
    let epoch = request.liked_epoch().await;
    let answer = playlist_rows(request, &liked, offset).await;
    let Some(mut app) = request.library().await else {
      return Ok(None);
    };
    if app.saved_tracks_prefetch_generation != generation {
      return Ok(None);
    }
    if answer.is_ok() && app.liked_state_epoch != epoch {
      // The user changed a like during the read, so the page can be from before it.
      continue;
    }
    app.saved_tracks_prefetch_in_flight.remove(&offset);
    let Some(rows) = answer? else {
      return Ok(None);
    };
    note_likes(&mut app, &rows.items, epoch);
    let total = app
      .library()
      .saved_tracks
      .pages
      .first()
      .map(|page| page.total);
    let mut page = rows.paged(total, |_, track| map::row(track));
    page.items = request
      .service
      .with_recent_changes(page.items, &[], |row| row.uri.as_deref());
    let total = page.total;
    let index = app.store_saved_tracks_page(page);
    // The first page tells the length of the list to the frontends.
    if let Some(first) = app.saved_tracks_mut().pages.first_mut() {
      first.total = total;
    }
    return Ok(app.next_missing_saved_tracks_offset(index));
  }
}

/// Which of the tracks are liked. The lists of the account bring their ratings
/// with them, so this asks only for the rest.
pub async fn check_likes(request: &Request, uris: &[String]) -> Result<()> {
  let Some(app) = request.library().await else {
    return Ok(());
  };
  if !app.youtube_music_account().signed_in {
    return Ok(());
  }
  let liked = app.liked_song_ids_set();
  let unknown: Vec<String> = uris
    .iter()
    .filter(|uri| uri.starts_with("ytmusic:track:") && !liked.contains(*uri))
    .cloned()
    .collect();
  drop(app);
  let mut waiting = request.service.take_unrated(&unknown);
  while !waiting.is_empty() {
    let batch = &waiting[..waiting.len().min(RATINGS_PER_CALL)];
    let ids: Vec<_> = batch.iter().filter_map(|uri| map::song_id(uri)).collect();
    let epoch = request.liked_epoch().await;
    let answer = request.client().tracks(&ids).await;
    let Some(mut app) = request.library().await else {
      request.service.forget_ratings(&waiting);
      return Ok(());
    };
    match answer {
      // The user changed a like during the call: ask again.
      Ok(_) if app.liked_state_epoch != epoch => {}
      // A row with no rating tells nothing, so it takes no like away.
      Ok(tracks) => {
        note_likes(&mut app, &tracks, epoch);
        waiting.drain(..batch.len());
      }
      Err(e) => {
        request.service.forget_ratings(&waiting);
        let e = e.into();
        if needs_sign_in(&e) {
          return Err(e);
        }
        let strings = app.strings();
        let message = strings.status.infra.liked_check_failed(&e.to_string());
        app.set_status_message(message, 5);
        break;
      }
    }
  }
  Ok(())
}

/// One page of the saved albums.
pub async fn albums(request: &Request, offset: Option<u32>) -> Result<()> {
  let offset = offset.unwrap_or(0);
  let client = request.client();
  let read = |token: Option<Continuation>| async move {
    let page = match token {
      Some(token) => client.library_albums_next(&token).await?,
      None => client.library_albums(SortOrder::Recent).await?,
    };
    Ok((page, None))
  };
  let Some(rows) = read_at(request, ALBUMS, offset, read).await? else {
    return Ok(());
  };
  if let Some(mut app) = request.library().await {
    // The server gives no save date.
    let mut page = rows.paged(None, |_, album| SavedAlbumInfo {
      album: map::album(album),
      added_at: String::new(),
    });
    let shown = app.library().saved_albums.pages.first();
    let shown = shown
      .filter(|_| offset == 0)
      .map_or(&[][..], |page| &page.items);
    page.items = request
      .service
      .with_recent_changes(page.items, shown, |row| row.album.uri.as_deref());
    app.store_saved_albums_page(page, offset == 0);
    app
      .plugin_data_generations
      .bump(PluginDataKind::SavedAlbums);
  }
  Ok(())
}

/// One page of the subscribed artists. The cursor `after` is the count of the
/// artists before the page.
pub async fn artists(request: &Request, after: Option<String>) -> Result<()> {
  let offset = match &after {
    Some(after) => after.parse().context("not a cursor of YouTube Music")?,
    None => 0,
  };
  let Some(app) = request.library().await else {
    return Ok(());
  };
  let generation = app.saved_artists_prefetch_generation();
  drop(app);
  let client = request.client();
  let read = |token: Option<Continuation>| async move {
    let page = match token {
      Some(token) => client.library_artists_next(&token).await?,
      None => client.library_artists(SortOrder::Recent).await?,
    };
    Ok((page, None))
  };
  let answer = read_at(request, ARTISTS, offset, read).await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if answer.is_err() && app.saved_artists_prefetch_generation() == generation {
    app.clear_saved_artists_in_flight();
  }
  if let Some(rows) = answer? {
    let shown = app.library().saved_artists.pages.first();
    let shown = shown
      .filter(|_| offset == 0)
      .map_or(&[][..], |page| &page.items);
    let items = request.service.with_recent_changes(
      rows.items.iter().map(map::artist).collect(),
      shown,
      |row| row.uri.as_deref(),
    );
    let ids = items.iter().filter_map(|artist| artist.id.clone());
    app.followed_artist_ids_set_mut().extend(ids);
    let page = CursorPaged {
      limit: items.len() as u32,
      items,
      next: rows.has_more.then(|| MORE.to_string()),
      cursor_after: rows.has_more.then(|| rows.end().to_string()),
      total: None,
    };
    app.store_saved_artists_page(generation, after.as_deref(), page);
  }
  Ok(())
}

/// The listening history. `open` shows its screen.
pub async fn history(request: &Request, open: bool) -> Result<()> {
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  // The home page asks for the history of a guest too.
  if !open && !app.youtube_music_account().signed_in {
    return Ok(());
  }
  let read = app.begin_recently_played_read();
  let epoch = app.liked_state_epoch;
  drop(app);
  let answer = request.client().history().await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if answer.is_err() && app.recently_played_read_is_stale(read) {
    return Ok(());
  }
  let tracks: Vec<Track> = answer?.into_iter().flat_map(|group| group.tracks).collect();
  note_likes(&mut app, &tracks, epoch);
  let items = map::tracks(&tracks);
  let album = items.first().and_then(|track| track.album_id.clone());
  let count = items.len() as u32;
  let history = CursorPaged {
    items,
    limit: count,
    total: Some(count),
    ..Default::default()
  };
  app.store_recently_played(read, history, None, album, open);
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};
  use std::sync::Arc;
  use std::sync::OnceLock;

  use serde_json::{json, Value};

  use super::super::service::Service;
  use super::super::test_answers;
  use super::super::testing::{Answer, Mock};
  use super::*;
  use crate::core::app::{RouteId, TrackTableContext};
  use crate::core::sort::{SortField, SortOrder as Order, SortState};
  use crate::infra::network::IoEvent;

  const LIST: &str = "ytmusic:playlist:PLlist";

  /// A song row of a playlist. The rows of one song differ by `entry`.
  fn song(id: &str, entry: &str) -> Value {
    json!({ "musicResponsiveListItemRenderer": {
      "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
        "text": format!("Song {id}"),
        "navigationEndpoint": { "watchEndpoint": { "videoId": id } }
      }] } } }],
      "playlistItemData": { "videoId": id, "playlistSetVideoId": entry },
      "menu": { "menuRenderer": { "topLevelButtons": [
        { "likeButtonRenderer": { "likeStatus": "INDIFFERENT" } }
      ] } }
    } })
  }

  fn deleted(entry: &str) -> Value {
    json!({ "musicResponsiveListItemRenderer": {
      "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
        { "text": "Song deleted" }
      ] } } }],
      "playlistItemData": { "playlistSetVideoId": entry }
    } })
  }

  fn first_songs(rows: Vec<Value>, next: Option<&str>) -> Answer {
    Ok(test_answers::playlist_of_rows("List", rows, next))
  }

  fn later_songs(rows: Vec<Value>, next: Option<&str>) -> Answer {
    Ok(test_answers::next_rows(rows, next))
  }

  fn card(kind: &str, id: &str, own: bool) -> Value {
    let name = format!("Name {}", id.trim_start_matches("VL"));
    test_answers::card(kind, id, &name, own)
  }

  fn cards(kind: &str, ids: &[&str]) -> Vec<Value> {
    ids.iter().map(|id| card(kind, id, false)).collect()
  }

  fn section_page(section: Value) -> Answer {
    Ok(
      json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [
      { "tabRenderer": { "selected": true, "content": {
        "sectionListRenderer": { "contents": [section] }
      } } }
    ] } } }),
    )
  }

  fn grid(items: Vec<Value>, next: Option<&str>) -> Value {
    let next = next.map(|token| json!({ "nextContinuationData": { "continuation": token } }));
    json!({ "items": items, "continuations": next.into_iter().collect::<Vec<_>>() })
  }

  fn first_cards(items: Vec<Value>, next: Option<&str>) -> Answer {
    section_page(json!({ "gridRenderer": grid(items, next) }))
  }

  fn later_cards(items: Vec<Value>, next: Option<&str>) -> Answer {
    Ok(json!({ "continuationContents": { "gridContinuation": grid(items, next) } }))
  }

  fn empty_notice() -> Answer {
    section_page(json!({ "itemSectionRenderer": { "contents": [
      { "messageRenderer": { "text": { "runs": [{ "text": "Nothing here" }] } } }
    ] } }))
  }

  /// The page token of a call, or the id of a first page.
  fn target(body: &Value) -> &str {
    let text = |key| body.get(key).and_then(Value::as_str);
    text("continuation")
      .or(text("browseId"))
      .unwrap_or_default()
  }

  fn targets(mock: &Mock) -> Vec<String> {
    let requests = mock.requests();
    requests
      .iter()
      .map(|(_, body)| target(body).to_string())
      .collect()
  }

  /// Three pages with one song twice and a deleted entry.
  fn three_pages(body: &Value) -> Answer {
    match target(body) {
      "VLPLlist" => first_songs(vec![song("a", "s1"), deleted("s2")], Some("two")),
      "two" => later_songs(vec![song("b", "s3"), song("a", "s4")], Some("three")),
      "three" => later_songs(vec![song("c", "s5")], None),
      _ => Err(400),
    }
  }

  async fn open_list(mock: &Mock) {
    let mut app = mock.app.lock().await;
    app.open_playlist_tracks(LIST.to_string(), TrackTableContext::MyPlaylists);
  }

  fn table_ids(app: &App) -> Vec<&str> {
    let tracks = app.track_table.tracks.iter();
    tracks
      .map(|track| {
        track
          .id
          .as_deref()
          .map_or("-", |id| &id["ytmusic:track:".len()..])
      })
      .collect()
  }

  fn playlist_ids(app: &App) -> Vec<&str> {
    let playlists = app.all_playlists().iter();
    playlists
      .map(|playlist| &playlist.uri["ytmusic:playlist:".len()..])
      .collect()
  }

  /// An answer that comes after the account changed.
  fn switching(
    answer: impl Fn(&Value) -> Answer + Send + Sync + 'static,
  ) -> (
    Arc<OnceLock<Arc<Service>>>,
    impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
  ) {
    let slot = Arc::new(OnceLock::<Arc<Service>>::new());
    let service = Arc::clone(&slot);
    let answer = move |_: &str, body: &Value| {
      if let (Some(service), "two") = (service.get(), target(body)) {
        service.new_account();
      }
      answer(body)
    };
    (slot, answer)
  }

  #[tokio::test]
  async fn the_playlists_keep_the_server_order_without_the_liked_songs() {
    let mock = Mock::signed_in(|_, body| match target(body) {
      "FEmusic_liked_playlists" => first_cards(
        vec![
          card("PLAYLIST", "VLLM", false),
          card("PLAYLIST", "VLPLown", true),
        ],
        Some("two"),
      ),
      "two" => later_cards(cards("PLAYLIST", &["VLPLb"]), Some("three")),
      "three" => later_cards(cards("PLAYLIST", &["VLPLa"]), None),
      _ => Err(400),
    })
    .await;

    playlists(&mock.request()).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(playlist_ids(&app), ["PLown", "PLb", "PLa"]);
    let owners: Vec<_> = app
      .all_playlists()
      .iter()
      .map(|playlist| playlist.owner_id.as_deref())
      .collect();
    assert_eq!(owners, [Some("ytmusic:me"), None, None]);
    assert_eq!(app.playlist_folder_items().len(), 3);
  }

  #[tokio::test]
  async fn a_cycle_on_the_sidebar_does_not_replace_a_complete_library() {
    let calls = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, _| match calls.fetch_add(1, Ordering::SeqCst) {
      0 => first_cards(cards("PLAYLIST", &["VLPLsaved"]), None),
      1 => first_cards(cards("PLAYLIST", &["VLPLa"]), Some("two")),
      2 => later_cards(cards("PLAYLIST", &["VLPLb"]), Some("three")),
      3 => later_cards(cards("PLAYLIST", &["VLPLc"]), Some("two")),
      _ => Err(400),
    })
    .await;
    for _ in 0..2 {
      playlists(&mock.request()).await.unwrap();
    }
    assert_eq!(mock.requests().len(), 4);
    assert_eq!(playlist_ids(&*mock.app.lock().await), ["PLsaved"]);
  }

  #[tokio::test]
  async fn a_failed_later_page_keeps_the_complete_old_playlists() {
    let reads = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, body| match target(body) {
      "FEmusic_liked_playlists" => first_cards(cards("PLAYLIST", &["VLPLa"]), Some("two")),
      _ if reads.fetch_add(1, Ordering::SeqCst) == 1 => {
        later_cards(cards("PLAYLIST", &["VLPLb"]), None)
      }
      _ => Err(400),
    })
    .await;

    // The second read is the only complete one.
    for expected in [&["PLa"][..], &["PLa", "PLb"], &["PLa", "PLb"]] {
      playlists(&mock.request()).await.unwrap();
      assert_eq!(playlist_ids(&*mock.app.lock().await), expected);
    }
    let app = mock.app.lock().await;
    let partial = app.strings().status.infra.playlist_refresh_partial;
    assert_eq!(app.status_message(), Some(partial));
  }

  #[tokio::test]
  async fn an_empty_library_is_not_a_failure() {
    let mock = Mock::signed_in(|_, _| empty_notice()).await;
    let request = mock.request();
    playlists(&request).await.unwrap();
    albums(&request, None).await.unwrap();
    artists(&request, None).await.unwrap();
    history(&request, true).await.unwrap();

    let app = mock.app.lock().await;
    assert!(app.all_playlists().is_empty());
    assert_eq!(app.library().saved_albums.pages.len(), 1);
    assert!(!app.current_saved_artists_has_more());
    assert_eq!(app.recently_played.as_ref().unwrap().items.len(), 0);
    assert_eq!(app.get_current_route().id, RouteId::RecentlyPlayed);
    assert_eq!(app.status_message(), None);
  }

  #[tokio::test]
  async fn empty_liked_songs_are_a_complete_list() {
    let mock = Mock::signed_in(|_, _| {
      Ok(
        json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [
        { "tabRenderer": { "selected": true, "content": { "sectionListRenderer": { "contents": [
          { "itemSectionRenderer": { "contents": [
            { "messageRenderer": { "text": { "runs": [{ "text": "No songs" }] } } }
          ] } }
        ] } } } }
      ] } } }),
      )
    })
    .await;
    liked_songs(&mock.request(), None).await.unwrap();
    let app = mock.app.lock().await;
    assert!(app.library().saved_tracks.is_complete());
  }

  #[tokio::test]
  async fn a_playlist_has_one_row_for_each_entry_of_the_server() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;

    playlist_page(&mock.request(), LIST, 0).await.unwrap();

    let app = mock.app.lock().await;
    assert!(!mock
      .events
      .try_iter()
      .any(|e| matches!(e, IoEvent::YtMusic(event)
      if matches!(*event, IoEvent::CurrentUserSavedTracksContains(_)))));
    assert_eq!(table_ids(&app), ["a", "-", "b", "a", "c"]);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 1, 2, 3, 4]));
    assert_eq!(app.current_playlist_track_total(), Some(5));
    assert!(!app.current_playlist_has_more_tracks());
    assert!(app.playlist_track_pages.is_complete());
    assert_eq!(app.pending_playlist_open, None);
    assert_eq!(app.track_table.tracks[1].name, "Song deleted");
    assert!(!app.track_table.tracks[1].is_playable);
    let rows: Vec<_> = (0..6)
      .map(|position| mock.service.row(LIST, position))
      .map(|row| row.map(|row| row.as_str().to_string()))
      .collect();
    let expected = ["s1", "s2", "s3", "s4", "s5"].map(|row| Some(row.to_string()));
    assert_eq!(rows, [&expected[..], &[None]].concat());
  }

  #[tokio::test]
  async fn reopening_a_recent_playlist_shows_its_original_rows_without_another_read() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    let mut app = mock.app.lock().await;
    assert!(app.try_search_playlist_tracks_from_cached_pages(LIST, "song a"));
    app.open_playlist_tracks(
      "ytmusic:playlist:PLother".to_string(),
      TrackTableContext::MyPlaylists,
    );
    while mock.events.try_recv().is_ok() {}
    app.open_playlist_tracks(LIST.to_string(), TrackTableContext::MyPlaylists);
    assert_eq!(table_ids(&app), ["a", "-", "b", "a", "c"]);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 1, 2, 3, 4]));
    assert!(app.playlist_track_pages.is_complete());
    assert_eq!(app.pending_playlist_open, None);
    assert_eq!(mock.service.row(LIST, 3).unwrap().as_str(), "s4");
    assert!(!mock
      .events
      .try_iter()
      .any(|e| matches!(e, IoEvent::YtMusic(event)
      if matches!(*event, IoEvent::GetPlaylistItems(..)))));
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
  }

  #[tokio::test]
  async fn browsing_and_playback_share_an_in_flight_playlist_read() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    let a = mock.request();
    let mut songs = super::super::Songs::for_playback(&mock.service, LIST).unwrap();
    open_list(&mock).await;
    let (table, playing) = tokio::join!(playlist_page(&a, LIST, 0), songs.next_page());
    table.unwrap();
    let first = playing.unwrap().unwrap();
    assert_eq!(first.len(), 2);
    assert!(first[0].is_some() && first[1].is_none());
    assert!(!songs.needs_request());
    assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 2);
    assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 1);
    assert!(!songs.needs_request());
    assert!(songs.next_page().await.unwrap().is_none());
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
  }

  #[tokio::test(start_paused = true)]
  async fn a_recent_playlist_expires_even_if_it_keeps_reopening() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    tokio::time::advance(Duration::from_secs(30)).await;
    open_list(&mock).await;
    assert_eq!(mock.app.lock().await.track_table.tracks.len(), 5);
    tokio::time::advance(Duration::from_secs(31)).await;
    open_list(&mock).await;
    assert!(mock.app.lock().await.track_table.tracks.is_empty());
  }

  #[tokio::test]
  async fn a_sidebar_prefetch_leaves_the_screen_alone_and_reuses_the_first_page() {
    use crate::core::action::Action;
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    {
      let mut app = mock.app.lock().await;
      let mut list = crate::core::test_helpers::playlist_info(LIST, "Mix", "ytmusic:me", false);
      list.uri = LIST.to_string();
      app.all_playlists_mut().push(list);
      app.apply(Action::PrefetchPlaylist("spotify:playlist:other".into()));
      app.apply(Action::PrefetchPlaylist("ytmusic:playlist:unknown".into()));
      app.apply(Action::PrefetchPlaylist(LIST.into()));
      assert!(!app.is_loading);
      app.is_loading = true;
    }
    let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
      panic!("no prefetch")
    };
    super::super::dispatch::answer_now(&mock.app, *event).await;
    let mut app = mock.app.lock().await;
    assert!(app.is_loading);
    assert!(app.track_table.tracks.is_empty());
    assert!(app.pending_playlist_open.is_none());
    assert_eq!(targets(&mock), ["VLPLlist"]);
    assert!(mock.events.try_recv().is_err());
    app.open_playlist_tracks(LIST.into(), TrackTableContext::MyPlaylists);
    assert_eq!(table_ids(&app), ["a", "-"]);
  }

  #[tokio::test]
  async fn an_old_sidebar_event_never_warms_the_next_channel() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    let mut app = mock.app.lock().await;
    let mut row = crate::core::test_helpers::playlist_info(LIST, "Mix", "ytmusic:me", false);
    row.uri = LIST.to_owned();
    app.all_playlists_mut().push(row);
    app.prefetch_playlist(LIST.into());
    let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
      panic!("expected the previous channel's prefetch");
    };
    mock.service.new_account();
    app.clear_youtube_music_library();
    drop(app);
    super::super::dispatch::answer_now(&mock.app, *event).await;
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_recent_partial_playlist_opens_on_its_rows_and_resumes_at_the_gap() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    let id = map::playlist_id(LIST).unwrap();
    playlist_rows(&mock.request(), &id, 0).await.unwrap();
    open_list(&mock).await;
    assert_eq!(table_ids(&*mock.app.lock().await), ["a", "-"]);
    assert!(mock
      .events
      .try_iter()
      .any(|e| matches!(e, IoEvent::YtMusic(event)
      if matches!(*event, IoEvent::GetPlaylistItems(_, 2)))));
    playlist_page(&mock.request(), LIST, 2).await.unwrap();
    assert_eq!(
      table_ids(&*mock.app.lock().await),
      ["a", "-", "b", "a", "c"]
    );
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
  }

  #[tokio::test]
  async fn a_new_account_or_a_playlist_edit_forces_a_fresh_open() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    for reset in [
      Service::forget_pages,
      Service::forget_list,
      |s: &Service, _: &str| s.new_account(),
    ] {
      open_list(&mock).await;
      playlist_page(&mock.request(), LIST, 0).await.unwrap();
      reset(&mock.service, LIST);
      open_list(&mock).await;
      let app = mock.app.lock().await;
      assert!(app.track_table.tracks.is_empty());
      assert_eq!(app.pending_playlist_open.as_deref(), Some(LIST));
    }
  }

  #[tokio::test]
  async fn a_late_first_page_does_not_finish_a_newer_open_of_the_same_playlist() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    let id = map::playlist_id(LIST).unwrap();
    let generation = {
      let mut app = mock.app.lock().await;
      let old = app.playlist_tracks_prefetch_generation;
      app.open_playlist_tracks(
        "ytmusic:playlist:PLother".to_string(),
        TrackTableContext::MyPlaylists,
      );
      old
    };
    open_list(&mock).await;
    load_playlist_page(&mock.request(), &id, generation, 0, true)
      .await
      .unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.pending_playlist_open.as_deref(), Some(LIST));
    assert!(app.track_table.tracks.is_empty());
  }

  #[tokio::test]
  async fn a_jump_walks_from_the_last_known_page() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    let id = map::playlist_id(LIST).unwrap();
    let request = mock.request();

    let rows = playlist_rows(&request, &id, 3).await.unwrap().unwrap();
    assert_eq!((rows.offset, rows.items.len(), rows.has_more), (3, 1, true));
    assert_eq!(targets(&mock), ["VLPLlist", "two"]);

    let rows = playlist_rows(&request, &id, 4).await.unwrap().unwrap();
    assert_eq!(
      (rows.offset, rows.items.len(), rows.has_more),
      (4, 1, false)
    );
    let rows = playlist_rows(&request, &id, 9).await.unwrap().unwrap();
    assert_eq!((rows.items.len(), rows.has_more), (0, false));
    assert_eq!(targets(&mock)[2..], ["three"]);

    mock.service.forget_list(LIST);
    playlist_rows(&request, &id, 2).await.unwrap().unwrap();
    assert_eq!(targets(&mock)[3..], ["VLPLlist", "two"]);
  }

  #[tokio::test]
  async fn retrying_a_refused_token_fetches_a_new_one_from_the_server() {
    let read = OnceLock::new();
    let mock = Mock::signed_in(move |_, body| match target(body) {
      "VLPLlist" if read.set(()).is_ok() => first_songs(vec![song("a", "s1")], Some("expired")),
      "VLPLlist" => first_songs(vec![song("a", "s1")], Some("valid")),
      "valid" => later_songs(vec![song("b", "s2")], None),
      _ => Err(400),
    })
    .await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    playlist_page(&mock.request(), LIST, 1).await.unwrap();
    assert_eq!(table_ids(&*mock.app.lock().await), ["a", "b"]);
    assert_eq!(targets(&mock), ["VLPLlist", "expired", "VLPLlist", "valid"]);
  }

  #[tokio::test]
  async fn a_continuation_cycle_stops_in_the_table_and_the_playback_loader() {
    let mock = Mock::signed_in(|_, body| match target(body) {
      "three" => later_songs(vec![song("c", "s5")], Some("two")),
      _ => three_pages(body),
    })
    .await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    assert_eq!(
      table_ids(&*mock.app.lock().await),
      ["a", "-", "b", "a", "c"]
    );
    let mut songs = super::super::Songs::for_playback(&mock.service, LIST).unwrap();
    for _ in 0..3 {
      assert!(songs.next_page().await.unwrap().is_some());
    }
    assert!(songs.next_page().await.unwrap().is_none());
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
  }

  #[tokio::test]
  async fn a_failed_second_page_loads_again_when_the_user_scrolls_to_it() {
    let failed = OnceLock::new();
    let mock = Mock::signed_in(move |_, body| match target(body) {
      "two" if failed.set(()).is_ok() => Err(400),
      _ => three_pages(body),
    })
    .await;
    open_list(&mock).await;

    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    {
      let mut app = mock.app.lock().await;
      assert_eq!(table_ids(&app), ["a", "-"]);
      assert!(app.current_playlist_has_more_tracks());
      while mock.events.try_recv().is_ok() {}
      app.get_playlist_tracks_next();
    }
    let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
      panic!("expected a request for the next page");
    };
    assert!(matches!(&*event, IoEvent::GetPlaylistItems(uri, 2) if uri == LIST));
    playlist_page(&mock.request(), LIST, 2).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "-", "b", "a", "c"]);
  }

  #[tokio::test]
  async fn a_failed_first_page_ends_the_open_and_is_told() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    open_list(&mock).await;
    assert!(playlist_page(&mock.request(), LIST, 0).await.is_err());
    assert_eq!(mock.app.lock().await.pending_playlist_open, None);
  }

  #[tokio::test]
  async fn a_delayed_request_cannot_end_the_read_of_another_playlist() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    let other = "ytmusic:playlist:PLother";
    let mut app = mock.app.lock().await;
    app.open_playlist_tracks(other.into(), TrackTableContext::MyPlaylists);
    let current = app.playlist_tracks_prefetch_generation;
    assert!(app.begin_playlist_tracks_prefetch(other, 2, current));
    drop(app);
    playlist_page(&mock.request(), LIST, 2).await.unwrap();
    let app = mock.app.lock().await;
    assert!(app.playlist_tracks_prefetch_in_flight.contains(&2));
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_large_playlist_resumes_beyond_the_cached_prefix_without_gaps() {
    let mock = Mock::signed_in(|_, body| {
      let number: usize = body["continuation"]
        .as_str()
        .map_or(0, |s| s.parse().unwrap());
      let rows = (0..100)
        .map(|row| {
          let id = (number * 100 + row).to_string();
          song(&id, &id)
        })
        .collect();
      let next = (number < 13).then(|| (number + 1).to_string());
      if number == 0 {
        first_songs(rows, next.as_deref())
      } else {
        later_songs(rows, next.as_deref())
      }
    })
    .await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    assert_eq!(mock.requests().len(), 14);

    open_list(&mock).await;
    let offset = mock.app.lock().await.track_table.tracks.len();
    assert_eq!(offset, 1_200);
    playlist_page(&mock.request(), LIST, offset as u32)
      .await
      .unwrap();
    let app = mock.app.lock().await;
    let ids = table_ids(&app);
    assert_eq!(ids.len(), 1_400);
    assert!(ids.iter().enumerate().all(|(i, id)| *id == i.to_string()));
    assert_eq!(mock.requests().len(), 16);
  }

  #[tokio::test]
  async fn a_playlist_that_the_user_left_gets_no_rows() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    let request = mock.request();
    let id = map::playlist_id(LIST).unwrap();
    let generation = mock.app.lock().await.playlist_tracks_prefetch_generation;
    let other = "ytmusic:playlist:PLother".to_string();
    let mut app = mock.app.lock().await;
    app.open_playlist_tracks(other.clone(), TrackTableContext::MyPlaylists);
    drop(app);

    let next = load_playlist_page(&request, &id, generation, 0, true).await;
    assert_eq!(next.unwrap(), None);
    let app = mock.app.lock().await;
    assert!(app.track_table.tracks.is_empty());
    assert_eq!(app.pending_playlist_open, Some(other));
  }

  #[tokio::test]
  async fn an_account_switch_drops_the_rest_of_a_playlist() {
    let (slot, answer) = switching(three_pages);
    let mock = Mock::signed_in(answer).await;
    slot.set(Arc::clone(&mock.service)).ok().unwrap();
    open_list(&mock).await;

    playlist_page(&mock.request(), LIST, 0).await.unwrap();

    assert_eq!(targets(&mock), ["VLPLlist", "two"]);
    let app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "-"]);
    assert!(app.playlist_tracks_prefetch_in_flight.is_empty());
    assert!(!app.status_message_is_error());
  }

  #[tokio::test]
  async fn an_account_switch_ends_a_search() {
    let (slot, answer) = switching(three_pages);
    let mock = Mock::signed_in(answer).await;
    slot.set(Arc::clone(&mock.service)).ok().unwrap();
    open_list(&mock).await;
    let mut app = mock.app.lock().await;
    app.pending_playlist_open = None;
    app.pending_playlist_track_search = Some("song".to_string());
    drop(app);

    search_playlist(&mock.request(), LIST, "song")
      .await
      .unwrap();

    let app = mock.app.lock().await;
    assert_eq!(app.pending_playlist_track_search, None);
    assert!(!app.is_playlist_track_filter_active());
  }

  #[tokio::test]
  async fn an_account_switch_drops_the_rest_of_the_playlists() {
    let (slot, answer) = switching(|body| match target(body) {
      "FEmusic_liked_playlists" => first_cards(cards("PLAYLIST", &["VLPLa"]), Some("two")),
      _ => later_cards(cards("PLAYLIST", &["VLPLb"]), None),
    });
    let mock = Mock::signed_in(answer).await;
    slot.set(Arc::clone(&mock.service)).ok().unwrap();
    playlists(&mock.request()).await.unwrap();
    assert_eq!(playlist_ids(&*mock.app.lock().await), ["PLa"]);
  }

  #[tokio::test]
  async fn a_search_reads_the_pages_that_are_not_loaded_yet() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    let request = mock.request();
    let id = map::playlist_id(LIST).unwrap();
    let generation = mock.app.lock().await.playlist_tracks_prefetch_generation;
    load_playlist_page(&request, &id, generation, 0, true)
      .await
      .unwrap();
    mock.app.lock().await.pending_playlist_track_search = Some("song A".to_string());

    // An answer for an older query changes nothing.
    search_playlist(&request, LIST, "song").await.unwrap();
    assert_eq!(targets(&mock).len(), 1);
    search_playlist(&request, LIST, "song A").await.unwrap();

    let mut app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "a"]);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 3]));
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
    app.clear_playlist_track_filter();
    assert_eq!(app.track_table.tracks.len(), 5);
  }

  #[tokio::test]
  async fn a_search_waits_for_the_page_that_opens_the_playlist() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    mock.app.lock().await.pending_playlist_track_search = Some("song".to_string());
    let request = mock.request();
    let (search, open) = tokio::join!(
      search_playlist(&request, LIST, "song"),
      playlist_page(&request, LIST, 0),
    );
    search.unwrap();
    open.unwrap();
    assert_eq!(targets(&mock), ["VLPLlist", "two", "three"]);
    assert_eq!(mock.app.lock().await.track_table.tracks.len(), 5);
  }

  #[tokio::test]
  async fn a_list_with_no_song_sends_no_request_to_spotify() {
    let mock = Mock::signed_in(|_, _| first_songs(vec![deleted("s1")], None)).await;
    open_list(&mock).await;
    let request = mock.request();
    playlist_page(&request, LIST, 0).await.unwrap();
    mock.app.lock().await.pending_playlist_track_search = Some("nothing".to_string());
    search_playlist(&request, LIST, "nothing").await.unwrap();

    let app = mock.app.lock().await;
    assert!(app.track_table.tracks.is_empty());
    assert!(app.is_playlist_track_filter_active());
    assert!(mock
      .events
      .try_iter()
      .all(|event| matches!(event, IoEvent::YtMusic(_))));
  }

  #[tokio::test]
  async fn only_a_refused_page_token_is_forgotten() {
    for (status, start) in [(429, 4), (400, 2)] {
      let mock = Mock::signed_in(move |_, body| match target(body) {
        "three" => Err(status),
        _ => three_pages(body),
      })
      .await;
      let id = map::playlist_id(LIST).unwrap();
      let request = mock.request();
      playlist_rows(&request, &id, 3).await.unwrap().unwrap();
      assert!(playlist_rows(&request, &id, 4).await.is_err());
      let (known, _) = mock.service.nearest_page(LIST, 4).unwrap();
      assert_eq!(known, start, "HTTP {status}");
    }
  }

  /// The open playlist with a filter, after a change that made its pages stale.
  async fn changed_under_a_filter(mock: &Mock) {
    open_list(mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    let mut app = mock.app.lock().await;
    assert!(app.try_search_playlist_tracks_from_cached_pages(LIST, "song a"));
    app.mark_playlist_track_pages_stale(LIST);
  }

  #[tokio::test]
  async fn a_failed_search_after_a_change_keeps_the_way_back_to_the_playlist() {
    let reads = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, body| match target(body) {
      "VLPLlist" if reads.fetch_add(1, Ordering::SeqCst) == 1 => Err(400),
      _ => three_pages(body),
    })
    .await;
    changed_under_a_filter(&mock).await;
    mock.app.lock().await.pending_playlist_track_search = Some("song b".to_string());

    assert!(search_playlist(&mock.request(), LIST, "song b")
      .await
      .is_err());

    let mut app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "a"]);
    assert_eq!(app.playlist_track_pages.pages.len(), 3);
    assert!(app.playlist_tracks_prefetch_in_flight.is_empty());
    while mock.events.try_recv().is_ok() {}
    app.clear_playlist_track_filter();
    let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
      panic!("expected a new read of the playlist");
    };
    assert!(matches!(&*event, IoEvent::GetPlaylistItems(uri, 0) if uri == LIST));
  }

  #[tokio::test]
  async fn a_search_starts_over_when_the_playlist_changes_during_the_read() {
    let slot = Arc::new(OnceLock::<Arc<tokio::sync::Mutex<App>>>::new());
    let app = Arc::clone(&slot);
    let reads = AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, body| {
      if target(body) != "VLPLlist" {
        return three_pages(body);
      }
      match reads.fetch_add(1, Ordering::SeqCst) {
        0 => three_pages(body),
        1 => {
          let mut app = app.get().unwrap().try_lock().unwrap();
          app.mark_playlist_track_pages_stale(LIST);
          first_songs(vec![song("b", "old")], None)
        }
        _ => first_songs(vec![song("b", "new"), song("b", "newer")], None),
      }
    })
    .await;
    slot.set(Arc::clone(&mock.app)).ok().unwrap();
    changed_under_a_filter(&mock).await;
    mock.app.lock().await.pending_playlist_track_search = Some("song b".to_string());

    search_playlist(&mock.request(), LIST, "song b")
      .await
      .unwrap();

    assert_eq!(table_ids(&*mock.app.lock().await), ["b", "b"]);
    assert_eq!(targets(&mock)[3..], ["VLPLlist", "VLPLlist"]);
  }

  #[tokio::test]
  async fn a_failed_search_ends() {
    let mock = Mock::signed_in(|_, body| match target(body) {
      "three" => Err(400),
      _ => three_pages(body),
    })
    .await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    mock.app.lock().await.pending_playlist_track_search = Some("song".to_string());
    assert!(search_playlist(&mock.request(), LIST, "song")
      .await
      .is_err());
    let app = mock.app.lock().await;
    assert_eq!(app.pending_playlist_track_search, None);
    assert!(!app.is_playlist_track_filter_active());
  }

  #[tokio::test]
  async fn a_sort_reads_a_changed_playlist_again() {
    let mock = Mock::signed_in(|_, body| three_pages(body)).await;
    open_list(&mock).await;
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    let mut app = mock.app.lock().await;
    app.mark_playlist_track_pages_stale(LIST);
    app.playlist_sort = SortState {
      field: SortField::Name,
      order: Order::Descending,
    };
    drop(app);

    sort_playlist(&mock.request(), LIST).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["-", "c", "b", "a", "a"]);
    assert_eq!(targets(&mock).len(), 6);
    assert!(app.playlist_sort_fetch_in_flight.is_empty());
  }

  fn liked_pages(body: &Value) -> Answer {
    match target(body) {
      "VLLM" => first_songs(vec![song("a", "s1"), deleted("s2")], Some("two")),
      "two" => later_songs(vec![song("b", "s3")], Some("three")),
      "three" => later_songs(vec![song("c", "s4")], None),
      _ => Err(400),
    }
  }

  #[tokio::test]
  async fn the_liked_songs_load_to_the_end_and_are_all_liked() {
    let mock = Mock::signed_in(|_, body| liked_pages(body)).await;
    mock.app.lock().await.reset_saved_tracks_view();

    liked_songs(&mock.request(), None).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "-", "b", "c"]);
    assert!(app.library().saved_tracks.is_complete());
    assert_eq!(app.library().saved_tracks.pages[0].total, 4);
    assert!(app.saved_tracks_prefetch_in_flight.is_empty());
    for id in ["a", "b", "c"] {
      assert!(app
        .liked_song_ids_set()
        .contains(&format!("ytmusic:track:{id}")));
    }
  }

  #[tokio::test]
  async fn the_liked_songs_of_a_new_load_replace_the_ones_of_the_old_load() {
    let mock = Mock::signed_in(|_, body| liked_pages(body)).await;
    let request = mock.request();
    let old = mock.app.lock().await.saved_tracks_prefetch_generation;
    mock.app.lock().await.reset_saved_tracks_view();
    assert_eq!(load_liked_songs(&request, old, 0).await.unwrap(), None);
    assert!(mock
      .app
      .lock()
      .await
      .library()
      .saved_tracks
      .pages
      .is_empty());
  }

  #[tokio::test]
  async fn an_unliked_song_that_the_server_still_lists_stays_unliked() {
    let mock = Mock::signed_in(|_, body| liked_pages(body)).await;
    mock.app.lock().await.reset_saved_tracks_view();
    mock.service.remember_change("ytmusic:track:b", false);

    liked_songs(&mock.request(), None).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(table_ids(&app), ["a", "-", "c"]);
    assert!(app.library().saved_tracks.is_complete());
    assert!(!app.liked_song_ids_set().contains("ytmusic:track:b"));
  }

  #[tokio::test]
  async fn a_liked_page_from_before_an_unlike_is_read_again() {
    let slot = Arc::new(OnceLock::<Arc<tokio::sync::Mutex<App>>>::new());
    let app = Arc::clone(&slot);
    let unliked = OnceLock::new();
    let mock = Mock::signed_in(move |_, body| {
      if target(body) == "VLLM" && unliked.set(()).is_ok() {
        let mut app = app.get().unwrap().try_lock().unwrap();
        app.liked_state_epoch += 1;
        return first_songs(vec![song("gone", "s0"), song("a", "s1")], None);
      }
      first_songs(vec![song("a", "s1")], None)
    })
    .await;
    slot.set(Arc::clone(&mock.app)).ok().unwrap();

    liked_songs(&mock.request(), None).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(app.library().saved_tracks.pages[0].items.len(), 1);
    assert_eq!(app.liked_song_ids_set().len(), 1);
  }

  fn queue_answer(liked: &[&str], body: &Value) -> Answer {
    let ids = body["videoIds"].as_array().unwrap();
    let rows: Vec<Value> = ids
      .iter()
      .map(|id| {
        let status = if liked.contains(&id.as_str().unwrap()) {
          "INDIFFERENT"
        } else {
          "LIKE"
        };
        json!({ "content": { "playlistPanelVideoRenderer": {
          "videoId": id,
          "title": { "runs": [{ "text": "Song" }] },
          "menu": { "menuRenderer": { "items": [{ "toggleMenuServiceItemRenderer": {
            "defaultIcon": { "iconType": if status == "LIKE" { "FAVORITE" } else { "UNFAVORITE" } },
            "defaultServiceEndpoint": { "likeEndpoint": { "status": status } }
          } }] } }
        } } })
      })
      .collect();
    Ok(json!({ "queueDatas": rows }))
  }

  #[tokio::test]
  async fn a_like_check_asks_once_and_only_for_the_songs_with_no_rating() {
    let mock = Mock::signed_in(|endpoint, body| match endpoint {
      "music/get_queue" => queue_answer(&["b"], body),
      _ => three_pages(body),
    })
    .await;
    open_list(&mock).await;
    let known = "ytmusic:track:known".to_string();
    let mut app = mock.app.lock().await;
    app.liked_song_ids_set_mut().insert(known.clone());
    drop(app);
    playlist_page(&mock.request(), LIST, 0).await.unwrap();
    let lists = mock.requests().len();
    let uris = ["a", "x", "y"].map(|id| format!("ytmusic:track:{id}"));

    // The playlist told the rating of "a".
    check_likes(&mock.request(), &[&uris[..], &[known.clone()]].concat())
      .await
      .unwrap();
    check_likes(&mock.request(), &uris).await.unwrap();

    let calls = mock.requests().split_off(lists);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["videoIds"], json!(["x", "y"]));
    let app = mock.app.lock().await;
    assert_eq!(
      app.liked_song_ids_set().iter().collect::<Vec<_>>(),
      [&known]
    );
  }

  #[tokio::test]
  async fn a_like_check_shows_the_liked_songs_and_can_be_repeated_after_a_failure() {
    let failed = OnceLock::new();
    let mock = Mock::signed_in(move |_, body| match failed.set(()) {
      Ok(()) => Err(400),
      Err(()) => queue_answer(&["x"], body),
    })
    .await;
    let uris = ["x", "y"].map(|id| format!("ytmusic:track:{id}"));
    check_likes(&mock.request(), &uris).await.unwrap();
    {
      let app = mock.app.lock().await;
      assert!(app.status_message().is_some());
      assert!(!app.status_message_is_error());
    }
    check_likes(&mock.request(), &uris).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(
      app.liked_song_ids_set().iter().collect::<Vec<_>>(),
      [&uris[0]]
    );
  }

  #[tokio::test]
  async fn a_guest_makes_no_call_for_likes_and_for_the_home_history() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let uris = ["ytmusic:track:x".to_string()];
    check_likes(&mock.request(), &uris).await.unwrap();
    history(&mock.request(), false).await.unwrap();
    assert!(mock.requests().is_empty());
    assert!(history(&mock.request(), true).await.is_err());
  }

  #[tokio::test]
  async fn the_saved_albums_page_by_offset() {
    let mock = Mock::signed_in(|_, body| match target(body) {
      "FEmusic_liked_albums" => first_cards(cards("ALBUM", &["MPREb_a", "MPREb_b"]), Some("two")),
      "two" => later_cards(cards("ALBUM", &["MPREb_c"]), Some("three")),
      "three" => later_cards(cards("ALBUM", &["MPREb_d"]), None),
      _ => Err(400),
    })
    .await;
    albums(&mock.request(), None).await.unwrap();
    for offset in [2, 3] {
      let mut app = mock.app.lock().await;
      while mock.events.try_recv().is_ok() {}
      app.get_current_user_saved_albums_next();
      drop(app);
      let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
        panic!("expected a request for the next page");
      };
      assert!(matches!(*event, IoEvent::GetCurrentUserSavedAlbums(Some(at)) if at == offset));
      albums(&mock.request(), Some(offset)).await.unwrap();
    }
    let app = mock.app.lock().await;
    let pages = &app.library().saved_albums.pages;
    let offsets: Vec<_> = pages.iter().map(|page| page.offset).collect();
    assert_eq!(offsets, [0, 2, 3]);
    assert!(!pages[2].has_next());
    assert!(app.saved_album_ids_set().contains("ytmusic:album:MPREb_d"));
  }

  #[tokio::test]
  async fn the_artists_page_by_cursor() {
    let mock = Mock::signed_in(|_, body| match target(body) {
      "FEmusic_library_corpus_artists" => {
        first_cards(cards("ARTIST", &["UCa", "UCb"]), Some("two"))
      }
      "two" => later_cards(cards("ARTIST", &["UCc"]), Some("three")),
      "three" => Err(400),
      _ => Err(404),
    })
    .await;
    artists(&mock.request(), None).await.unwrap();
    let cursor = mock.app.lock().await.next_saved_artists_cursor();
    artists(&mock.request(), cursor.clone()).await.unwrap();
    {
      let app = mock.app.lock().await;
      let names: Vec<_> = app
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect();
      assert_eq!(names, ["Name UCa", "Name UCb", "Name UCc"]);
      assert!(app.followed_artist_ids_set().contains("ytmusic:artist:UCc"));
    }
    // The page after a cursor that is not the last one belongs to an older list.
    artists(&mock.request(), cursor).await.unwrap();
    let mut app = mock.app.lock().await;
    assert_eq!(app.artists.len(), 3);
    app.get_current_user_saved_artists_next();
    let cursor = app.next_saved_artists_cursor();
    drop(app);
    assert!(artists(&mock.request(), cursor).await.is_err());
    // The failed page can be asked for again.
    while mock.events.try_recv().is_ok() {}
    mock.app.lock().await.get_current_user_saved_artists_next();
    assert!(mock.events.try_recv().is_ok());
  }

  #[tokio::test]
  async fn the_history_is_one_list_with_the_newest_play_first() {
    let shelf = |title: &str, rows: Value| {
      json!({ "musicShelfRenderer": {
        "title": { "runs": [{ "text": title }] },
        "contents": rows
      } })
    };
    let mock = Mock::signed_in(move |_, _| {
      let mut page = section_page(shelf("Today", json!([song("a", "s1"), song("b", "s2")])))?;
      let sections = page
        .pointer_mut(
          "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
        )
        .unwrap();
      let older = shelf("Yesterday", json!([song("a", "s3")]));
      sections.as_array_mut().unwrap().push(older);
      Ok(page)
    })
    .await;
    history(&mock.request(), false).await.unwrap();
    let app = mock.app.lock().await;
    let items = &app.recently_played.as_ref().unwrap().items;
    let ids: Vec<_> = items
      .iter()
      .filter_map(|track| track.id.as_deref())
      .collect();
    assert_eq!(
      ids,
      ["ytmusic:track:a", "ytmusic:track:b", "ytmusic:track:a"]
    );
    assert_ne!(app.get_current_route().id, RouteId::RecentlyPlayed);
  }
}
