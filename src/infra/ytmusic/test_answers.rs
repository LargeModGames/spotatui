//! Answers of the mock service with invented songs, for the tests outside this module.

use serde_json::{json, Value};

/// A song: the video id, the title, the artist, and whether it is liked.
pub type Song<'a> = (&'a str, &'a str, &'a str, bool);

const ALBUM: &str = "MPREb_album00001";

fn like(liked: bool) -> &'static str {
  if liked {
    "LIKE"
  } else {
    "INDIFFERENT"
  }
}

fn byline(artist: &str) -> Value {
  let album = json!({ "browseEndpoint": {
    "browseId": ALBUM,
    "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
      "pageType": "MUSIC_PAGE_TYPE_ALBUM"
    } },
  } });
  json!([
    { "text": artist }, { "text": " • " },
    { "text": "Album", "navigationEndpoint": album }, { "text": " • " },
    { "text": "3:00" },
  ])
}

fn row(&(id, title, artist, liked): &Song) -> Value {
  let column = |runs: Value| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } });
  json!({ "musicResponsiveListItemRenderer": {
    "playlistItemData": { "videoId": id },
    "flexColumns": [column(json!([{ "text": title }])), column(byline(artist))],
    "menu": { "menuRenderer": { "topLevelButtons": [
      { "likeButtonRenderer": { "likeStatus": like(liked) } }
    ] } },
  } })
}

/// The answer of `search` with the songs filter.
pub fn search(songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs.iter().map(row).collect();
  json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [{ "tabRenderer": {
    "selected": true,
    "content": { "sectionListRenderer": { "contents": [
      { "musicShelfRenderer": { "contents": rows } }
    ] } },
  } }] } } })
}

/// The answer of `music/get_queue`.
pub fn queue(songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs
    .iter()
    .map(|&(id, title, artist, liked)| {
      json!({ "content": { "playlistPanelVideoRenderer": {
        "videoId": id,
        "title": { "runs": [{ "text": title }] },
        "longBylineText": { "runs": byline(artist) },
        "lengthText": { "runs": [{ "text": "3:00" }] },
        "likeButton": { "likeButtonRenderer": { "likeStatus": like(liked) } },
      } } })
    })
    .collect();
  json!({ "queueDatas": rows })
}

/// The page of a playlist, with the token of the next page.
pub fn playlist(title: &str, songs: &[Song], next: Option<&str>) -> Value {
  playlist_of_rows(title, songs.iter().map(row).collect(), next)
}

pub fn playlist_of_rows(title: &str, rows: Vec<Value>, next: Option<&str>) -> Value {
  json!({ "contents": { "twoColumnBrowseResultsRenderer": {
    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
      { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": title }] } } }
    ] } } } }],
    "secondaryContents": { "sectionListRenderer": { "contents": [
      { "musicPlaylistShelfRenderer": { "contents": with_next(rows, next) } }
    ] } },
  } } })
}

/// A later page of a playlist.
pub fn playlist_next(songs: &[Song], next: Option<&str>) -> Value {
  next_rows(songs.iter().map(row).collect(), next)
}

pub fn next_rows(rows: Vec<Value>, next: Option<&str>) -> Value {
  json!({ "onResponseReceivedActions": [
    { "appendContinuationItemsAction": { "continuationItems": with_next(rows, next) } }
  ] })
}

fn with_next(mut rows: Vec<Value>, next: Option<&str>) -> Vec<Value> {
  rows.extend(next.map(|token| {
    json!({ "continuationItemRenderer": { "continuationEndpoint": {
      "continuationCommand": { "token": token }
    } } })
  }));
  rows
}

/// A card of the library. `kind` is the end of its page type, for example `ALBUM`.
pub fn card(kind: &str, page: &str, title: &str, owned: bool) -> Value {
  let edit = json!({ "menuNavigationItemRenderer": { "navigationEndpoint": {
    "playlistEditorEndpoint": { "playlistId": page.trim_start_matches("VL") }
  } } });
  json!({ "musicTwoRowItemRenderer": {
    "title": { "runs": [{ "text": title }] },
    "navigationEndpoint": { "browseEndpoint": {
      "browseId": page,
      "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
        "pageType": format!("MUSIC_PAGE_TYPE_{kind}")
      } },
    } },
    "menu": { "menuRenderer": { "items": if owned { vec![edit] } else { vec![] } } },
  } })
}

/// The playlists of the library: the id, the title, and whether the account can edit it.
pub fn library_playlists(playlists: &[(&str, &str, bool)]) -> Value {
  let cards: Vec<Value> = playlists
    .iter()
    .map(|(id, title, owned)| card("PLAYLIST", &format!("VL{id}"), title, *owned))
    .collect();
  json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
    "selected": true,
    "content": { "sectionListRenderer": { "contents": [{ "gridRenderer": { "items": cards } }] } },
  } }] } } })
}

/// The page of an album.
pub fn album(title: &str, artist: &str, songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs.iter().map(row).collect();
  json!({ "contents": { "twoColumnBrowseResultsRenderer": {
    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
      { "musicResponsiveHeaderRenderer": {
        "title": { "runs": [{ "text": title }] },
        "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "2020" }] },
        "straplineTextOne": { "runs": [{ "text": artist }] },
      } }
    ] } } } }],
    "secondaryContents": { "sectionListRenderer": { "contents": [
      { "musicShelfRenderer": { "contents": rows } }
    ] } },
  } } })
}

/// The page of an artist with its top songs.
pub fn artist(name: &str, songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs.iter().map(row).collect();
  json!({
    "header": { "musicImmersiveHeaderRenderer": { "title": { "runs": [{ "text": name }] } } },
    "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
      "content": { "sectionListRenderer": { "contents": [
        { "musicShelfRenderer": { "title": { "runs": [{ "text": "Top songs" }] }, "contents": rows } }
      ] } }
    } }] } },
  })
}
