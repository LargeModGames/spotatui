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
  let mut rows: Vec<Value> = songs.iter().map(row).collect();
  rows.extend(next.map(|token| {
    json!({ "continuationItemRenderer": { "continuationEndpoint": {
      "continuationCommand": { "token": token }
    } } })
  }));
  json!({ "contents": { "twoColumnBrowseResultsRenderer": {
    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
      { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": title }] } } }
    ] } } } }],
    "secondaryContents": { "sectionListRenderer": { "contents": [
      { "musicPlaylistShelfRenderer": { "contents": rows } }
    ] } },
  } } })
}

/// The next page of a playlist.
pub fn playlist_next(songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs.iter().map(row).collect();
  json!({ "onResponseReceivedActions": [
    { "appendContinuationItemsAction": { "continuationItems": rows } }
  ] })
}

/// The playlists of the library: the id, the title, and whether the account can edit it.
pub fn library_playlists(playlists: &[(&str, &str, bool)]) -> Value {
  let cards: Vec<Value> = playlists
    .iter()
    .map(|(id, title, owned)| {
      let menu = match owned {
        true => json!([{ "menuNavigationItemRenderer": { "navigationEndpoint": {
          "playlistEditorEndpoint": { "playlistId": id }
        } } }]),
        false => json!([]),
      };
      json!({ "musicTwoRowItemRenderer": {
        "title": { "runs": [{ "text": title }] },
        "navigationEndpoint": { "browseEndpoint": {
          "browseId": format!("VL{id}"),
          "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
            "pageType": "MUSIC_PAGE_TYPE_PLAYLIST"
          } },
        } },
        "menu": { "menuRenderer": { "items": menu } },
      } })
    })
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
