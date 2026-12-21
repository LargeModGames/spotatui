//! "Do they already have this?" — the two halves of the avoid-library filter.
//!
//! The two halves are deliberately asymmetric, because the API is:
//!
//! * **Liked Songs** — `me/library/contains` answers exactly, for up to 40 URIs
//!   per call. A DJ batch is at most [`MAX_BATCH`](super::MAX_BATCH) tracks, so one
//!   call per turn against the canonical truth. Nothing cached, nothing stale.
//! * **Playlists** — no `contains` equivalent exists, so the only way to know is
//!   to crawl every playlist and keep the answer. Hence [`build_index`] and the
//!   [`DjLibrary`] cached on `App`.
//!
//! Both live here rather than in `network/dj.rs` for the same reason
//! [`super::resolve`] does: they take `&Network` and *return* an answer instead of
//! writing into `App`.

use super::{library_key, DjLibrary, MAX_LIBRARY_TRACKS};
use crate::infra::network::Network;
#[cfg(feature = "youtube-music")]
use crate::infra::ytmusic::map;
use serde::Deserialize;
use std::collections::HashSet;

/// Playlists per page. The Spotify maximum, to keep the round trips down.
const PLAYLIST_PAGE: usize = 50;
/// Tracks per page. Also the maximum.
const TRACK_PAGE: usize = 100;

#[derive(Deserialize)]
struct PlaylistPage {
  #[serde(default)]
  items: Vec<PlaylistEntry>,
  #[serde(default)]
  next: Option<String>,
}

#[derive(Deserialize)]
struct PlaylistEntry {
  id: Option<String>,
  #[serde(default)]
  collaborative: bool,
  #[serde(default)]
  owner: Option<Owner>,
}

#[derive(Deserialize)]
struct Owner {
  id: Option<String>,
}

#[derive(Deserialize)]
struct TrackPage {
  #[serde(default)]
  items: Vec<TrackItem>,
  #[serde(default)]
  next: Option<String>,
}

#[derive(Deserialize)]
struct TrackItem {
  /// `playlists/{id}/items` returns `item`; the older `tracks` path returned `track`,
  /// and `normalize_spotify_payload` only rewrites that when `added_at` is present
  /// — which the `fields` filter below strips. Accept both rather than depend on
  /// which one arrives.
  #[serde(default, alias = "item")]
  track: Option<TrackRef>,
}

impl TrackItem {
  /// The row's song, if it is one. Podcast episodes share the row shape, so a
  /// row is skipped when Spotify says its `type` is anything but `track`. Rows
  /// without a type are kept.
  fn music_track(&self) -> Option<&TrackRef> {
    self
      .track
      .as_ref()
      .filter(|track| track.kind.as_deref().is_none_or(|kind| kind == "track"))
  }
}

#[derive(Deserialize)]
struct TrackRef {
  id: Option<String>,
  name: Option<String>,
  #[serde(default, rename = "type")]
  kind: Option<String>,
  #[serde(default)]
  artists: Vec<ArtistRef>,
}

#[derive(Deserialize)]
struct ArtistRef {
  name: Option<String>,
}

/// The avoid-library key for a playlist track, or `None` for a track without a
/// title.
///
/// Keyed on the first artist's full name: joining the list and splitting it
/// again at commas would turn `Tyler, The Creator` into `Tyler`.
fn track_library_key(track: &TrackRef) -> Option<String> {
  let name = track.name.as_deref().filter(|name| !name.is_empty())?;
  let artist = track
    .artists
    .iter()
    .find_map(|artist| artist.name.as_deref())
    .unwrap_or_default();
  Some(library_key(name, artist))
}

/// Whether this playlist counts as one of the listener's own.
///
/// Followed playlists are excluded on purpose. Discover Weekly, Release Radar and
/// the large editorial playlists hold thousands of tracks between them; counting
/// those as "already have it" would reject nearly every good recommendation and
/// read as the filter being broken.
fn is_own_playlist(entry: &PlaylistEntry, owner_id: &str) -> bool {
  entry.collaborative
    || entry
      .owner
      .as_ref()
      .and_then(|owner| owner.id.as_deref())
      .is_some_and(|id| id == owner_id)
}

/// Crawl the listener's own playlists into a [`DjLibrary`].
///
/// Errors if the playlist listing fails or Spotify rate limits the crawl. A
/// single unreadable playlist is skipped and logged: a partial index still filters, while failing the whole
/// crawl would turn the feature off for one bad playlist. A skip marks the index
/// [`truncated`](DjLibrary::truncated) all the same — the filter is no longer
/// answering from everything the listener has, and a summary that claimed
/// otherwise would read as the filter working when it is quietly under-filtering.
pub async fn build_index(net: &Network, owner_id: &str) -> anyhow::Result<DjLibrary> {
  let mut library = DjLibrary::default();
  let playlist_ids = own_playlist_ids(net, owner_id).await?;
  library.playlists = playlist_ids.len();

  for id in playlist_ids {
    if library.tracks >= MAX_LIBRARY_TRACKS {
      library.truncated = true;
      break;
    }
    match collect_playlist(net, &id, &mut library).await {
      Ok(()) => {}
      // A rate limit fails every later playlist too, and a cached index is never
      // crawled again: fail the crawl so the next ask retries it.
      Err(e) if crate::infra::network::requests::is_rate_limited_error(&e) => return Err(e),
      Err(e) => {
        // Keep going, but stop claiming the index is complete: the tracks on
        // the pages that failed will not be filtered, and only `truncated`
        // says so.
        library.truncated = true;
        log::debug!("DJ: skipping playlist {id} while indexing: {e}");
      }
    }
  }

  Ok(library)
}

/// IDs of every playlist the listener owns or collaborates on.
async fn own_playlist_ids(net: &Network, owner_id: &str) -> anyhow::Result<Vec<String>> {
  let mut ids = Vec::new();
  let mut offset = 0usize;
  loop {
    let page = net
      .spotify_get_typed::<PlaylistPage>(
        "me/playlists",
        &[
          ("limit", PLAYLIST_PAGE.to_string()),
          ("offset", offset.to_string()),
        ],
      )
      .await?;

    let count = page.items.len();
    ids.extend(
      page
        .items
        .iter()
        .filter(|entry| is_own_playlist(entry, owner_id))
        .filter_map(|entry| entry.id.clone()),
    );

    if is_last_page(count, PLAYLIST_PAGE, page.next.is_some()) {
      break;
    }
    offset += PLAYLIST_PAGE;
  }
  Ok(ids)
}

/// Whether to stop paginating.
///
/// Deliberately trusts neither signal alone. A short page is **not** proof of the
/// end: `normalize_spotify_payload` strips the nulls Spotify returns for
/// unreadable playlists and removed tracks, so a middle page can arrive short. And
/// `next` is requested through a `fields` filter on the track endpoint, so it
/// cannot be assumed present either. Stop only when both agree, with `count == 0`
/// as the backstop that makes an unterminated `next` chain finite rather than an
/// infinite loop.
///
/// Cost of being wrong in the safe direction: one extra empty request for a
/// playlist whose length is an exact multiple of the page size.
fn is_last_page(count: usize, page_size: usize, has_next: bool) -> bool {
  count == 0 || (!has_next && count < page_size)
}

/// Fold one playlist's tracks into the index.
async fn collect_playlist(
  net: &Network,
  playlist_id: &str,
  library: &mut DjLibrary,
) -> anyhow::Result<()> {
  let path = format!("playlists/{playlist_id}/items");
  let mut offset = 0usize;
  loop {
    let page = net
      .spotify_get_typed::<TrackPage>(
        &path,
        &[
          // Only what the two gates need. A playlist page is otherwise ~40x this
          // size, and the crawl pays that per 100 tracks.
          (
            "fields",
            "items(item(id,name,type,artists(name))),next".to_string(),
          ),
          ("limit", TRACK_PAGE.to_string()),
          ("offset", offset.to_string()),
        ],
      )
      .await?;

    let count = page.items.len();
    for item in &page.items {
      // Removed tracks arrive as a null `track`; episodes are skipped by type.
      let Some(track) = item.music_track() else {
        continue;
      };
      let Some(key) = track_library_key(track) else {
        continue;
      };
      if !library.add(key, track.id.clone()) {
        return Ok(());
      }
    }

    if is_last_page(count, TRACK_PAGE, page.next.is_some()) {
      break;
    }
    offset += TRACK_PAGE;
  }
  Ok(())
}

/// [`build_index`] for the YouTube Music sign-in. Its cards do not tell which
/// playlists of other people the listener can edit, so those are left out.
#[cfg(feature = "youtube-music")]
pub async fn build_youtube_music_index(client: &ytmusic::YtMusic) -> anyhow::Result<DjLibrary> {
  let mut own = Vec::new();
  let mut page = client.library_playlists().await?;
  loop {
    let owned = page.items.drain(..).filter(|item| item.owned == Some(true));
    own.extend(owned.map(|playlist| playlist.id));
    let Some(next) = page.next.take() else {
      break;
    };
    page = client.library_playlists_next(&next).await?;
  }

  let mut library = DjLibrary {
    playlists: own.len(),
    ..DjLibrary::default()
  };
  for id in own {
    if library.tracks >= MAX_LIBRARY_TRACKS {
      library.truncated = true;
      break;
    }
    match collect_youtube_music_playlist(client, &id, &mut library).await {
      Ok(()) => {}
      // Every later playlist fails the same way, as in `build_index`.
      Err(e) if e.needs_sign_in() || matches!(e, ytmusic::Error::RateLimited { .. }) => {
        return Err(e.into())
      }
      Err(e) => {
        library.truncated = true;
        log::debug!("DJ: skipping a YouTube Music playlist while indexing: {e}");
      }
    }
  }
  Ok(library)
}

#[cfg(feature = "youtube-music")]
async fn collect_youtube_music_playlist(
  client: &ytmusic::YtMusic,
  id: &ytmusic::PlaylistId,
  library: &mut DjLibrary,
) -> Result<(), ytmusic::Error> {
  let mut page = client.playlist(id).await?.tracks;
  loop {
    for track in map::tracks(&page.items) {
      let artist = track.artists.first().map_or("", String::as_str);
      if !library.add(library_key(&track.name, artist), track.id) {
        return Ok(());
      }
    }
    let Some(next) = page.next.take() else {
      return Ok(());
    };
    page = client.playlist_next(&next).await?;
  }
}

/// Which of these track IDs are in the listener's Liked Songs.
///
/// Fails **open**: a check that errors returns no IDs, so the tracks are kept.
/// Dropping a good recommendation because a lookup failed is the worse outcome:
/// the user asked for music, not for an empty queue.
pub async fn liked_among(net: &Network, ids: &[String]) -> HashSet<String> {
  let uris: Vec<String> = ids.iter().map(|id| format!("spotify:track:{id}")).collect();
  match net.library_contains_uris(&uris).await {
    Ok(flags) => ids
      .iter()
      .zip(flags)
      .filter(|(_, is_liked)| *is_liked)
      .map(|(id, _)| id.clone())
      .collect(),
    Err(e) => {
      log::debug!("DJ: Liked Songs check failed, keeping the batch: {e}");
      HashSet::new()
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn entry(id: &str, owner: Option<&str>, collaborative: bool) -> PlaylistEntry {
    PlaylistEntry {
      id: Some(id.to_string()),
      collaborative,
      owner: owner.map(|id| Owner {
        id: Some(id.to_string()),
      }),
    }
  }

  #[test]
  fn own_and_collaborative_playlists_count_but_followed_ones_do_not() {
    assert!(is_own_playlist(&entry("a", Some("me"), false), "me"));
    // Collaborative: someone else owns it, but the listener files tracks into it.
    assert!(is_own_playlist(&entry("b", Some("friend"), true), "me"));
    // The case that matters: Discover Weekly would otherwise reject nearly
    // everything worth recommending.
    assert!(!is_own_playlist(&entry("c", Some("spotify"), false), "me"));
    assert!(!is_own_playlist(&entry("d", None, false), "me"));
  }

  #[test]
  fn a_playlist_page_parses_the_minimal_shape() {
    let page: PlaylistPage = serde_json::from_str(
      r#"{"items":[{"id":"p1","collaborative":false,"owner":{"id":"me"}}],"next":null}"#,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.next.is_none());
  }

  #[test]
  fn a_track_page_parses_both_the_track_and_item_shapes() {
    let page: TrackPage = serde_json::from_str(
      r#"{"items":[
        {"track":{"id":"t1","name":"Nude","artists":[{"name":"Radiohead"}]}},
        {"item":{"id":"t2","name":"Nightcall","artists":[{"name":"Kavinsky"}]}},
        {"track":null}
      ],"next":null}"#,
    )
    .unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(page.items[0].track.is_some());
    assert!(page.items[1].track.is_some(), "the `item` alias must parse");
    assert!(page.items[2].track.is_none(), "a null track is skipped");
    assert!(
      page.items[..2]
        .iter()
        .all(|row| row.music_track().is_some()),
      "a row without a type is still a song"
    );
  }

  #[test]
  fn a_playlist_episode_is_not_counted_as_a_music_track() {
    let page: TrackPage = serde_json::from_str(
      r#"{
        "items": [
          {"item": {
            "type": "track", "id": "song", "name": "Song",
            "artists": [{"name": "Band"}]
          }},
          {"item": {"type": "episode", "id": "episode", "name": "Interview"}}
        ],
        "next": null
      }"#,
    )
    .unwrap();
    let ids: Vec<_> = page
      .items
      .iter()
      .filter_map(|row| row.music_track()?.id.as_deref())
      .collect();

    assert_eq!(ids, ["song"]);
    // The episode is still a row, so it still counts toward the next page.
    assert_eq!(page.items.len(), 2);
  }

  #[test]
  fn playlist_tracks_are_keyed_on_the_first_artists_full_name() {
    let page: TrackPage = serde_json::from_str(
      r#"{"items":[
        {"track":{"id":"t1","name":"Same Title","artists":[{"name":"Tyler, The Creator"}]}},
        {"track":{"id":"t2","name":"Weird Fishes / Arpeggi",
          "artists":[{"name":"Radiohead"},{"name":"Thom Yorke"}]}},
        {"track":{"id":"t3","name":"","artists":[{"name":"Radiohead"}]}}
      ],"next":null}"#,
    )
    .unwrap();
    let keys: HashSet<String> = page
      .items
      .iter()
      .filter_map(|item| item.track.as_ref())
      .filter_map(track_library_key)
      .collect();

    assert_eq!(keys.len(), 2, "a track without a title is not keyed");
    // A suggestion for a same-titled song by `Tyler` is not skipped before the
    // search.
    assert!(!keys.contains(&library_key("Same Title", "Tyler")));
    assert!(keys.contains(&library_key("Same Title", "Tyler, The Creator")));
    // A multi-artist credit still matches a suggestion naming its first artist.
    assert!(keys.contains(&library_key("weird fishes arpeggi", "Radiohead")));
    assert!(!keys.contains(&library_key("Weird Fishes / Arpeggi", "Thom Yorke")));
  }

  #[test]
  fn pagination_stops_only_when_both_signals_agree() {
    // A full page always continues, even with `next` absent: the track endpoint
    // asks for `next` through a `fields` filter, so its absence proves nothing.
    assert!(!is_last_page(100, 100, false));
    assert!(!is_last_page(100, 100, true));
    // Short but `next` present: a middle page that lost rows to null-stripping.
    // Stopping here would silently index only part of a playlist.
    assert!(!is_last_page(48, 50, true));
    // Short and no `next`: genuinely the end.
    assert!(is_last_page(48, 50, false));
    // Empty always stops, even with `next` set — the backstop against a `next`
    // chain that never terminates.
    assert!(is_last_page(0, 50, true));
  }

  #[test]
  fn the_index_summary_admits_when_it_stopped_short() {
    let full = DjLibrary {
      tracks: 12,
      playlists: 3,
      ..DjLibrary::default()
    };
    assert!(full
      .summary_with(&crate::core::i18n::EN)
      .contains("12 track(s) across 3 playlist(s)"));
    assert!(!full
      .summary_with(&crate::core::i18n::EN)
      .contains("stopped at"));

    let capped = DjLibrary {
      tracks: MAX_LIBRARY_TRACKS,
      truncated: true,
      ..full
    };
    let summary = capped.summary_with(&crate::core::i18n::EN);
    assert!(
      summary.contains("not filtered"),
      "a partial index has to say so, or the filter looks broken"
    );
    assert!(
      summary.contains(&format!("stopped at {MAX_LIBRARY_TRACKS}")),
      "{summary}"
    );
  }

  #[test]
  fn an_unreadable_playlist_does_not_look_like_the_track_cap_was_reached() {
    let partial = DjLibrary {
      tracks: 12,
      playlists: 2,
      truncated: true,
      ..DjLibrary::default()
    };
    let summary = partial.summary_with(&crate::core::i18n::EN);

    assert!(summary.contains("could not be read"), "{summary}");
    assert!(summary.contains("may not be filtered"), "{summary}");
    assert!(
      !summary.contains(&MAX_LIBRARY_TRACKS.to_string()),
      "{summary}"
    );
  }
}
