//! Answers of the mock service with invented songs.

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

fn text(text: &str) -> Value {
  json!({ "runs": [{ "text": text }] })
}

/// The link to a page. `kind` is the end of its page type, for example `ALBUM`.
pub fn browse_link(kind: &str, id: &str) -> Value {
  json!({ "browseEndpoint": { "browseId": id, "browseEndpointContextSupportedConfigs": {
    "browseEndpointContextMusicConfig": { "pageType": format!("MUSIC_PAGE_TYPE_{kind}") }
  } } })
}

fn byline(artist: &str) -> Value {
  json!([
    { "text": artist }, { "text": " • " },
    { "text": "Album", "navigationEndpoint": browse_link("ALBUM", ALBUM) }, { "text": " • " },
    { "text": "3:00" },
  ])
}

/// A page with one column of sections.
pub fn one_column(contents: Value, next: Option<&str>) -> Value {
  json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
    "selected": true,
    "content": { "sectionListRenderer": sections(contents, next) }
  } }] } } })
}

/// A page with its header beside its sections.
pub fn two_columns(header: Value, sections: Value) -> Value {
  json!({ "contents": { "twoColumnBrowseResultsRenderer": {
    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [header] } } } }],
    "secondaryContents": { "sectionListRenderer": { "contents": sections } },
  } } })
}

pub fn sections(contents: Value, next: Option<&str>) -> Value {
  let next = next.map(|token| json!([{ "nextContinuationData": { "continuation": token } }]));
  json!({ "contents": contents, "continuations": next })
}

/// A later page of sections.
pub fn next_sections(contents: Value, next: Option<&str>) -> Value {
  json!({ "continuationContents": { "sectionListContinuation": sections(contents, next) } })
}

/// A shelf of cards. `more` is the link to all of them.
pub fn shelf(title: &str, cards: Value, more: Option<Value>) -> Value {
  json!({ "musicCarouselShelfRenderer": {
    "header": { "musicCarouselShelfBasicHeaderRenderer": {
      "title": text(title),
      "moreContentButton": { "buttonRenderer": { "navigationEndpoint": more } }
    } },
    "contents": cards
  } })
}

/// A row of a list. `columns` has the runs of each column.
fn list_row(id: &str, columns: &[Value], like: &str) -> Value {
  let column = |runs: &Value| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } });
  json!({ "musicResponsiveListItemRenderer": {
    "playlistItemData": { "videoId": id },
    "flexColumns": columns.iter().map(column).collect::<Vec<_>>(),
    "menu": { "menuRenderer": { "topLevelButtons": [
      { "likeButtonRenderer": { "likeStatus": like } }
    ] } },
  } })
}

fn row(&(id, title, artist, liked): &Song) -> Value {
  let columns = [json!([{ "text": title }]), byline(artist)];
  list_row(id, &columns, like(liked))
}

/// A row with its id as title. `like` is the rating that a signed-in account sees.
pub fn song_row(id: &str, like: &str) -> Value {
  list_row(id, &[json!([{ "text": id }])], like)
}

/// The answer of `search` with the songs filter.
pub fn search(songs: &[Song]) -> Value {
  search_of_rows(songs.iter().map(row).collect())
}

pub fn search_of_rows(rows: Value) -> Value {
  json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [{ "tabRenderer": {
    "selected": true,
    "content": { "sectionListRenderer": { "contents": [
      { "musicShelfRenderer": { "contents": rows } }
    ] } },
  } }] } } })
}

/// The answer of `music/get_queue`.
pub fn queue(songs: &[Song]) -> Value {
  let row = |&(id, title, artist, liked): &Song| {
    json!({ "playlistPanelVideoRenderer": {
      "videoId": id,
      "title": text(title),
      "longBylineText": { "runs": byline(artist) },
      "lengthText": text("3:00"),
      "likeButton": { "likeButtonRenderer": { "likeStatus": like(liked) } },
    } })
  };
  queue_of_rows(songs.iter().map(row).collect())
}

pub fn queue_of_rows(rows: Vec<Value>) -> Value {
  let rows: Vec<Value> = rows
    .into_iter()
    .map(|row| json!({ "content": row }))
    .collect();
  json!({ "queueDatas": rows })
}

/// A playlist entry whose song is gone.
pub fn deleted_row(entry: &str) -> Value {
  json!({ "musicResponsiveListItemRenderer": {
    "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
      { "text": "Song deleted" }
    ] } } }],
    "playlistItemData": { "playlistSetVideoId": entry }
  } })
}

/// A song in the queue, with the page of its album.
pub fn queue_row(id: &str, album: Option<&str>) -> Value {
  let mut byline =
    vec![json!({ "text": "Band", "navigationEndpoint": browse_link("ARTIST", "UCband") })];
  if let Some(album) = album {
    byline.push(json!({ "text": " • " }));
    byline.push(json!({ "text": album, "navigationEndpoint": browse_link("ALBUM", album) }));
  }
  json!({ "playlistPanelVideoRenderer": {
    "videoId": id, "title": text(id), "longBylineText": { "runs": byline }
  } })
}

/// The page of a playlist, with the token of the next page.
pub fn playlist(title: &str, songs: &[Song], next: Option<&str>) -> Value {
  playlist_of_rows(title, false, songs.iter().map(row).collect(), next)
}

/// `owned` is whether the account can edit the playlist.
pub fn playlist_of_rows(title: &str, owned: bool, rows: Vec<Value>, next: Option<&str>) -> Value {
  let mut header = json!({ "musicResponsiveHeaderRenderer": { "title": text(title) } });
  if owned {
    header = json!({ "musicEditablePlaylistDetailHeaderRenderer": { "header": header } });
  }
  let shelf = json!({ "musicPlaylistShelfRenderer": { "contents": with_next(rows, next) } });
  two_columns(header, json!([shelf]))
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

/// A card that opens a page, with its id as title. `subtitle` is its second line.
pub fn card(kind: &str, id: &str, subtitle: Value) -> Value {
  json!({ "musicTwoRowItemRenderer": {
    "title": text(id),
    "subtitle": { "runs": subtitle },
    "navigationEndpoint": browse_link(kind, id)
  } })
}

/// A card of a mix, which starts a queue and has no page.
pub fn mix_card(id: &str) -> Value {
  json!({ "musicTwoRowItemRenderer": {
    "title": text(id),
    "subtitle": text("Mix"),
    "navigationEndpoint": { "watchPlaylistEndpoint": { "playlistId": id } }
  } })
}

/// A card of the library. `owned` is whether the account can edit the playlist.
pub fn library_card(kind: &str, page: &str, title: &str, owned: bool) -> Value {
  let mut card = card(kind, page, json!([]));
  let fields = &mut card["musicTwoRowItemRenderer"];
  fields["title"] = text(title);
  if owned {
    let edit = json!({ "playlistEditorEndpoint": { "playlistId": page.trim_start_matches("VL") } });
    fields["menu"] = json!({ "menuRenderer": { "items": [
      { "menuNavigationItemRenderer": { "navigationEndpoint": edit } }
    ] } });
  }
  card
}

/// The playlists of the library: the id, the title, and whether the account can edit it.
pub fn library_playlists(playlists: &[(&str, &str, bool)]) -> Value {
  let cards: Vec<Value> = playlists
    .iter()
    .map(|(id, title, owned)| library_card("PLAYLIST", &format!("VL{id}"), title, *owned))
    .collect();
  one_column(json!([{ "gridRenderer": { "items": cards } }]), None)
}

/// The page of an album.
pub fn album(title: &str, artist: &str, songs: &[Song]) -> Value {
  album_of_rows(title, artist, false, songs.iter().map(row).collect())
}

/// `saved` is whether the album is in the library.
pub fn album_of_rows(title: &str, artist: &str, saved: bool, rows: Value) -> Value {
  let header = json!({ "musicResponsiveHeaderRenderer": {
    "title": text(title),
    "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "2020" }] },
    "straplineTextOne": { "runs": [
      { "text": artist, "navigationEndpoint": browse_link("ARTIST", "UCband") }
    ] },
    "buttons": [{ "toggleButtonRenderer": {
      "isToggled": saved,
      "defaultServiceEndpoint": { "likeEndpoint": { "status": "LIKE" } }
    } }]
  } });
  two_columns(
    header,
    json!([{ "musicShelfRenderer": { "contents": rows } }]),
  )
}

/// The page of an artist with its top songs.
pub fn artist(name: &str, songs: &[Song]) -> Value {
  let rows: Vec<Value> = songs.iter().map(row).collect();
  let shelf = json!({ "musicShelfRenderer": { "title": text("Top songs"), "contents": rows } });
  artist_of_sections(name, false, json!([shelf]))
}

pub fn artist_of_sections(name: &str, subscribed: bool, sections: Value) -> Value {
  let mut page = one_column(sections, None);
  page["header"] = json!({ "musicImmersiveHeaderRenderer": {
    "title": text(name),
    "subscriptionButton": { "subscribeButtonRenderer": {
      "channelId": "UCband", "subscribed": subscribed
    } },
    "startRadioButton": { "buttonRenderer": { "navigationEndpoint": {
      "watchEndpoint": { "videoId": "song-1", "playlistId": "RDEMartist", "params": "wAEB" }
    } } }
  } });
  page
}
