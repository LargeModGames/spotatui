//! The user's library from collection v2: liked songs, saved albums and shows,
//! followed artists.

use super::catalog::full_artists;
use super::json;
use super::metadata::get_many;
use super::playlists;
use super::router::{api_error, query_value, retry_read, upstream_error, Paging};
use super::session::SpotifySession;
use chrono::{DateTime, Utc};
use librespot_metadata::{Album, Show, Track};
use librespot_protocol::collection2v2::CollectionItem;
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_secs(30);
const PAGE_SIZE: i32 = 300;
/// A runaway pagination token must not loop forever.
const MAX_PAGES: usize = 200;

/// The collection set that holds a uri, or `None` for a playlist or unknown kind.
fn set_for(uri: &str) -> Option<&'static str> {
  match uri.split(':').nth(1)? {
    "track" | "album" => Some("collection"),
    "artist" => Some("artist"),
    "show" => Some("show"),
    "episode" => Some("listenlater"),
    _ => None,
  }
}

#[derive(Clone)]
struct Entry {
  uri: String,
  added_at: i64,
}

struct CachedSet {
  entries: Arc<Vec<Entry>>,
  fetched: Instant,
}

type Slot = Arc<Mutex<Option<CachedSet>>>;

/// One lock per set, scoped to this login. A large Liked Songs fetch shares
/// its result with Albums without blocking the artist or show requests.
#[derive(Default)]
pub(super) struct Collections(std::sync::Mutex<HashMap<&'static str, Slot>>);

impl Collections {
  fn slot(&self, set: &'static str) -> Slot {
    self
      .0
      .lock()
      .unwrap_or_else(|e| e.into_inner())
      .entry(set)
      .or_default()
      .clone()
  }
}

/// The set's items, newest first.
async fn entries(session: &SpotifySession, set: &'static str) -> anyhow::Result<Arc<Vec<Entry>>> {
  #[cfg(test)]
  if let Some(uris) = super::paging_tests::collection(set) {
    return Ok(Arc::new(
      uris
        .into_iter()
        .map(|uri| Entry { uri, added_at: 0 })
        .collect(),
    ));
  }
  let slot = session.collections.slot(set);
  let mut cache = slot.lock().await;
  if let Some(cached) = cache.as_ref() {
    if cached.fetched.elapsed() < CACHE_TTL {
      return Ok(cached.entries.clone());
    }
  }
  let mut entries = Vec::new();
  let mut token = String::new();
  for _ in 0..MAX_PAGES {
    let spclient = session.session().spclient();
    let page = retry_read(|| spclient.get_collection_page(set, &token, PAGE_SIZE))
      .await
      .map_err(upstream_error)?;
    entries.extend(
      page
        .items
        .iter()
        .filter(|item| !item.is_removed)
        .map(|item| Entry {
          uri: item.uri.clone(),
          added_at: i64::from(item.added_at),
        }),
    );
    if page.next_page_token.is_empty() {
      break;
    }
    token = page.next_page_token;
  }
  entries.sort_by_key(|entry| std::cmp::Reverse(entry.added_at));
  let entries = Arc::new(entries);
  *cache = Some(CachedSet {
    entries: entries.clone(),
    fetched: Instant::now(),
  });
  Ok(entries)
}

async fn apply_to_cache(
  session: &SpotifySession,
  set: &'static str,
  uris: &[String],
  removed: bool,
  now: i64,
) {
  let slot = session.collections.slot(set);
  let mut cache = slot.lock().await;
  let Some(cached) = cache.as_mut() else {
    return;
  };
  let entries = Arc::make_mut(&mut cached.entries);
  entries.retain(|entry| !uris.contains(&entry.uri));
  if !removed {
    entries.splice(
      ..0,
      uris.iter().map(|uri| Entry {
        uri: uri.clone(),
        added_at: now,
      }),
    );
  }
}

fn with_prefix<'a>(entries: &'a [Entry], prefix: &str) -> Vec<&'a Entry> {
  entries
    .iter()
    .filter(|entry| entry.uri.starts_with(prefix))
    .collect()
}

fn added_at(seconds: i64) -> String {
  DateTime::<Utc>::from_timestamp(seconds, 0)
    .unwrap_or_default()
    .to_rfc3339()
}

pub async fn saved_tracks(session: &SpotifySession, paging: Paging) -> anyhow::Result<Value> {
  let collection = entries(session, "collection").await?;
  let tracks = with_prefix(&collection, "spotify:track:");
  let window = paging.window(&tracks);
  let uris: Vec<String> = window.iter().map(|entry| entry.uri.clone()).collect();
  let items = window
    .iter()
    .zip(get_many::<Track>(session, &uris).await?)
    .filter_map(|(entry, track)| {
      Some(json!({ "added_at": added_at(entry.added_at), "track": json::track_full(track.as_deref()?) }))
    })
    .collect();
  Ok(json::page_from_window(
    items,
    paging,
    window.len(),
    tracks.len(),
  ))
}

pub async fn saved_albums(session: &SpotifySession, paging: Paging) -> anyhow::Result<Value> {
  let collection = entries(session, "collection").await?;
  let albums = with_prefix(&collection, "spotify:album:");
  let window = paging.window(&albums);
  let uris: Vec<String> = window.iter().map(|entry| entry.uri.clone()).collect();
  let metadata = get_many::<Album>(session, &uris).await?;
  let track_uris: Vec<String> = metadata
    .iter()
    .flatten()
    .flat_map(|album| album.tracks().map(|track| track.to_uri()))
    .collect();
  let tracks: HashMap<String, Value> = track_uris
    .iter()
    .cloned()
    .zip(get_many::<Track>(session, &track_uris).await?)
    .filter_map(|(uri, track)| Some((uri, json::track_simplified(track.as_deref()?))))
    .collect();
  let items = window
    .iter()
    .zip(metadata)
    .filter_map(|(entry, album)| {
      let album = album?;
      let album_tracks: Vec<Value> = album
        .tracks()
        .filter_map(|track| tracks.get(&track.to_uri()).cloned())
        .collect();
      let total = album_tracks.len();
      let page = json::page(album_tracks, 0, total.max(1), total);
      Some(json!({ "added_at": added_at(entry.added_at), "album": json::album_full(&album, page) }))
    })
    .collect();
  Ok(json::page_from_window(
    items,
    paging,
    window.len(),
    albums.len(),
  ))
}

pub async fn saved_shows(session: &SpotifySession, paging: Paging) -> anyhow::Result<Value> {
  let shows = entries(session, "show").await?;
  let window = paging.window(&shows);
  let uris: Vec<String> = window.iter().map(|entry| entry.uri.clone()).collect();
  let items = window
    .iter()
    .zip(get_many::<Show>(session, &uris).await?)
    .filter_map(|(entry, show)| {
      Some(json!({ "added_at": added_at(entry.added_at), "show": json::show_simplified(show.as_deref()?) }))
    })
    .collect();
  Ok(json::page_from_window(
    items,
    paging,
    window.len(),
    shows.len(),
  ))
}

/// Cursor paging: `after` names the last artist id of the previous page.
pub async fn followed_artists(
  session: &SpotifySession,
  query: &[(&str, String)],
) -> anyhow::Result<Value> {
  let artists = entries(session, "artist").await?;
  let limit = Paging::from_query(query, 20).limit;
  let start = query_value(query, "after")
    .and_then(|after| {
      let uri = format!("spotify:artist:{after}");
      artists.iter().position(|entry| entry.uri == uri)
    })
    .map_or(0, |index| index + 1);
  let window: Vec<String> = artists
    .iter()
    .skip(start)
    .take(limit)
    .map(|entry| entry.uri.clone())
    .collect();
  let items = full_artists(session, &window).await?;
  let more = start + window.len() < artists.len();
  let after = window.last().and_then(|uri| uri.rsplit(':').next());
  Ok(json!({
    "artists": {
      "href": "",
      "items": items,
      "limit": limit,
      "total": artists.len(),
      "next": more.then_some("internal://following"),
      "cursors": { "after": after },
    }
  }))
}

fn uris_from(query: &[(&str, String)], body: Option<&Value>) -> Vec<String> {
  let from_body = body.and_then(|body| body["uris"].as_array()).map(|uris| {
    uris
      .iter()
      .filter_map(|uri| uri.as_str().map(str::to_string))
      .collect::<Vec<_>>()
  });
  from_body.unwrap_or_else(|| {
    query_value(query, "uris")
      .unwrap_or_default()
      .split(',')
      .filter(|uri| !uri.is_empty())
      .map(str::to_string)
      .collect()
  })
}

pub async fn contains(session: &SpotifySession, query: &[(&str, String)]) -> anyhow::Result<Value> {
  let uris = uris_from(query, None);
  let mut found = vec![false; uris.len()];
  let mut by_set: HashMap<&'static str, Vec<usize>> = HashMap::new();
  let mut playlist_indexes = Vec::new();
  for (index, uri) in uris.iter().enumerate() {
    match set_for(uri) {
      Some(set) => by_set.entry(set).or_default().push(index),
      None if uri.starts_with("spotify:playlist:") => playlist_indexes.push(index),
      None => {}
    }
  }
  for (set, indexes) in by_set {
    let set_uris: Vec<&str> = indexes.iter().map(|&index| uris[index].as_str()).collect();
    let answers = session
      .session()
      .spclient()
      .collection_contains(set, &set_uris)
      .await
      .map_err(upstream_error)?;
    for (index, answer) in indexes.into_iter().zip(answers) {
      found[index] = answer;
    }
  }
  if !playlist_indexes.is_empty() {
    let listed = playlists::listed_uris(session).await?;
    for index in playlist_indexes {
      found[index] = listed.contains(&uris[index]);
    }
  }
  Ok(json!(found))
}

/// `PUT me/library` (save) and `DELETE me/library` (remove).
pub async fn write(
  session: &SpotifySession,
  query: &[(&str, String)],
  body: Option<&Value>,
  removed: bool,
) -> anyhow::Result<Value> {
  let uris = uris_from(query, body);
  if uris.is_empty() {
    return Err(api_error(StatusCode::BAD_REQUEST, "No uris"));
  }
  let now = Utc::now().timestamp();
  let mut by_set: HashMap<&'static str, Vec<String>> = HashMap::new();
  let mut playlist_uris = Vec::new();
  for uri in uris {
    match set_for(&uri) {
      Some(set) => by_set.entry(set).or_default().push(uri),
      None if uri.starts_with("spotify:playlist:") => playlist_uris.push(uri),
      None => {
        return Err(api_error(
          StatusCode::BAD_REQUEST,
          format!("Unsupported uri {uri}"),
        ))
      }
    }
  }
  for (set, set_uris) in by_set {
    let items = set_uris
      .iter()
      .map(|uri| CollectionItem {
        uri: uri.clone(),
        added_at: if removed { 0 } else { now as i32 },
        is_removed: removed,
        ..Default::default()
      })
      .collect();
    session
      .session()
      .spclient()
      .write_collection(set, items)
      .await
      .map_err(upstream_error)?;
    apply_to_cache(session, set, &set_uris, removed, now).await;
  }
  for uri in playlist_uris {
    if removed {
      playlists::unlist(session, &uri).await?;
    } else {
      playlists::list(session, &uri).await?;
    }
  }
  Ok(Value::Null)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn collection_windows_share_rows_and_writes_preserve_in_flight_reads() {
    let session = SpotifySession::disconnected_for_test();
    let slot = session.collections.slot("collection");
    *slot.lock().await = Some(CachedSet {
      entries: Arc::new(vec![Entry {
        uri: "spotify:track:old".into(),
        added_at: 1,
      }]),
      fetched: Instant::now(),
    });
    let before = entries(&session, "collection").await.unwrap();
    assert!(Arc::ptr_eq(
      &before,
      &entries(&session, "collection").await.unwrap()
    ));
    let added = ["spotify:track:new".into(), "spotify:album:a".into()];
    apply_to_cache(&session, "collection", &added, false, 2).await;
    let current = entries(&session, "collection").await.unwrap();
    assert_eq!(current[0].uri, added[0]);
    assert_eq!(current[1].uri, added[1]);
    assert_eq!(with_prefix(&current, "spotify:track:").len(), 2);
    apply_to_cache(&session, "collection", &added, true, 3).await;
    assert_eq!(entries(&session, "collection").await.unwrap().len(), 1);
    assert_eq!(current.len(), 3);
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].uri, "spotify:track:old");
  }

  #[test]
  fn an_in_flight_fetch_blocks_only_its_set_and_login() {
    let first = Collections::default();
    let other = Collections::default();
    let slot = first.slot("collection");
    let _fetching = slot.try_lock().unwrap();
    assert!(first.slot("collection").try_lock().is_err());
    assert!(first.slot("artist").try_lock().is_ok());
    assert!(other.slot("collection").try_lock().is_ok());
  }

  #[test]
  #[ignore = "offline performance benchmark"]
  fn perf_collection_window() {
    let runtime = tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .build()
      .unwrap();
    let _guard = runtime.enter();
    let session = SpotifySession::disconnected_for_test();
    let rows = (0..20_000)
      .map(|i| Entry {
        uri: format!("spotify:track:{i:022}"),
        added_at: 20_000 - i,
      })
      .collect();
    *session.collections.slot("collection").blocking_lock() = Some(CachedSet {
      entries: Arc::new(rows),
      fetched: Instant::now(),
    });
    let paging = Paging {
      offset: 12_000,
      limit: 50,
    };
    crate::core::test_helpers::measure("collection_window_20k", 1, || {
      let collection = runtime.block_on(entries(&session, "collection")).unwrap();
      let tracks = with_prefix(&collection, "spotify:track:");
      let uris: Vec<_> = paging
        .window(&tracks)
        .iter()
        .map(|row| row.uri.clone())
        .collect();
      assert_eq!(uris.len(), 50);
      uris
    });
  }

  #[test]
  fn each_uri_kind_maps_to_its_collection_set() {
    assert_eq!(set_for("spotify:track:x"), Some("collection"));
    assert_eq!(set_for("spotify:album:x"), Some("collection"));
    assert_eq!(set_for("spotify:artist:x"), Some("artist"));
    assert_eq!(set_for("spotify:show:x"), Some("show"));
    assert_eq!(set_for("spotify:episode:x"), Some("listenlater"));
    assert_eq!(set_for("spotify:playlist:x"), None);
  }

  #[test]
  fn uris_come_from_the_body_before_the_query() {
    let query = [("uris", "spotify:track:a,spotify:track:b".to_string())];
    assert_eq!(uris_from(&query, None).len(), 2);
    let body = json!({ "uris": ["spotify:album:c"] });
    assert_eq!(uris_from(&query, Some(&body)), vec!["spotify:album:c"]);
  }
}
