//! Spotify's browse pages through Pathfinder's persisted queries: Made For You,
//! the "Browse all" tiles and the page of one tile.

use super::router::localized_api_error;
use super::session::SpotifySession;
use crate::core::i18n::{LocalizedMessage, Strings};
use librespot_core::error::ErrorKind;
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Persisted query hashes, newest first; a retired one answers HTTP 412.
const BROWSE_PAGE_HASHES: &[&str] = &[
  "6725ed9af4252225fb94a93debf333e019889f1e2ee732642a3285d0f342ed2d",
  "f5c4e6d668f5716464a231c1cc8b22c1cbf6ad68b09929fd7de813a30581298b",
];
const BROWSE_ALL_HASHES: &[&str] =
  &["dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001"];
const MADE_FOR_YOU_PAGE: &str = "spotify:page:0JQ5DAt0tbjZptfcdMSKl3";
/// The AI DJ: listed on the page, but librespot cannot play it.
const DJ_PLAYLIST: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";

/// A persisted Pathfinder query and the hash that answered last.
struct Query {
  operation: &'static str,
  hashes: &'static [&'static str],
  working: AtomicUsize,
  /// The field of `data` that holds the page.
  field: &'static str,
}

static BROWSE_PAGE: Query = Query {
  operation: "browsePage",
  hashes: BROWSE_PAGE_HASHES,
  working: AtomicUsize::new(0),
  field: "browse",
};

static BROWSE_ALL: Query = Query {
  operation: "browseAll",
  hashes: BROWSE_ALL_HASHES,
  working: AtomicUsize::new(0),
  field: "browseStart",
};

/// `GET views/made-for-x`: `{sections: [{title, playlists: [{uri, name, description, image_url}]}]}`.
pub async fn made_for_you(session: &SpotifySession) -> anyhow::Result<Value> {
  let variables = page_variables(MADE_FOR_YOU_PAGE);
  let page = page(session, &BROWSE_PAGE, variables, |s, refused| {
    if refused {
      s.status.infra.made_for_you_missing
    } else {
      s.status.infra.made_for_you_unavailable
    }
    .to_string()
  })
  .await?;
  Ok(json!({ "sections": sections(&page) }))
}

/// `GET browse/categories`: `{categories: [{uri, title, color, image_url}]}`.
pub async fn browse_categories(session: &SpotifySession) -> anyhow::Result<Value> {
  let variables = json!({
    "pagePagination": { "offset": 0, "limit": 10 },
    "sectionPagination": { "offset": 0, "limit": 99 },
    "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
  });
  let start = page(session, &BROWSE_ALL, variables, no_browse_page).await?;
  Ok(json!({ "categories": categories(&start) }))
}

/// `GET browse/pages/{id}`: `{uri, title, color, shelves: [{title, items: [{uri, name, subtitle, image_url}]}]}`.
pub async fn browse_page(session: &SpotifySession, id: &str) -> anyhow::Result<Value> {
  let uri = format!("spotify:page:{id}");
  let page = page(session, &BROWSE_PAGE, page_variables(&uri), no_browse_page).await?;
  Ok(browse_page_json(&uri, &page))
}

fn page_variables(uri: &str) -> Value {
  json!({
    "uri": uri,
    "pagePagination": { "offset": 0, "limit": 20 },
    "sectionPagination": { "offset": 0, "limit": 20 },
    "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
    "includeEpisodeContentRatingsV2": false,
  })
}

fn no_browse_page(strings: &Strings, refused: bool) -> String {
  if refused {
    strings.status.infra.browse_missing
  } else {
    strings.status.infra.browse_unavailable
  }
  .to_string()
}

/// The page a query answers with.
async fn page(
  session: &SpotifySession,
  query: &Query,
  variables: Value,
  no_page: impl Fn(&Strings, bool) -> String,
) -> anyhow::Result<Value> {
  let client = session.session().spclient();
  page_from(query, no_page, |hash| {
    client.pathfinder_query(query.operation, hash, variables.clone())
  })
  .await
}

/// The page `ask` answers with, asked with each hash from the one that answered last.
async fn page_from<A>(
  query: &Query,
  no_page: impl Fn(&Strings, bool) -> String,
  ask: impl Fn(&'static str) -> A,
) -> anyhow::Result<Value>
where
  A: Future<Output = Result<Value, librespot_core::Error>>,
{
  let start = query.working.load(Ordering::Relaxed);
  let mut refused = false;
  for step in 0..query.hashes.len() {
    let index = (start + step) % query.hashes.len();
    match ask(query.hashes[index]).await {
      // A failed page still answers HTTP 200, with a `GenericError` typename.
      Ok(mut answer) if answer["data"][query.field]["__typename"] == "BrowseSectionContainer" => {
        query.working.store(index, Ordering::Relaxed);
        return Ok(answer["data"][query.field].take());
      }
      Ok(answer) => {
        refused = true;
        log::warn!(
          "{} gave no page: {} {}",
          query.operation,
          answer["data"][query.field]["__typename"],
          answer["errors"]
        );
      }
      Err(e) if e.kind == ErrorKind::FailedPrecondition => {
        log::warn!(
          "{} hash {} is retired",
          query.operation,
          &query.hashes[index][..8]
        );
      }
      Err(e) => return Err(super::router::upstream_error(e)),
    }
  }
  Err(localized_api_error(
    StatusCode::SERVICE_UNAVAILABLE,
    LocalizedMessage::new(|s| no_page(s, refused)),
  ))
}

/// The titled sections of a page with the items `keep` takes; a section left empty is dropped.
fn shelves<'a>(
  page: &'a Value,
  keep: impl Fn(&'a Value) -> Option<Value> + 'a,
) -> impl Iterator<Item = (&'a str, Vec<Value>)> {
  page["sections"]["items"]
    .as_array()
    .into_iter()
    .flatten()
    .filter_map(move |section| {
      let title = &section["data"]["title"];
      let title = title["transformedLabel"]
        .as_str()
        .or_else(|| title["text"].as_str())?;
      let items: Vec<Value> = section["sectionItems"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(&keep)
        .collect();
      (!items.is_empty()).then_some((title, items))
    })
}

fn sections(page: &Value) -> Vec<Value> {
  shelves(page, |item| playlist(&item["content"]["data"]))
    .map(|(title, playlists)| json!({ "title": title, "playlists": playlists }))
    .collect()
}

fn categories(start: &Value) -> Vec<Value> {
  start["sections"]["items"]
    .as_array()
    .into_iter()
    .flatten()
    .flat_map(|section| {
      section["sectionItems"]["items"]
        .as_array()
        .into_iter()
        .flatten()
    })
    .filter_map(|item| {
      let (uri, title, card) = page_tile(item)?;
      Some(json!({
        "uri": uri,
        "title": title,
        "color": card["backgroundColor"]["hex"],
        "image_url": card["artwork"]["sources"][0]["url"],
      }))
    })
    .collect()
}

fn browse_page_json(uri: &str, page: &Value) -> Value {
  let header = &page["header"];
  let shelves: Vec<Value> = shelves(page, card)
    .map(|(title, items)| json!({ "title": title, "items": items }))
    .collect();
  json!({
    "uri": uri,
    "title": header["title"]["transformedLabel"].as_str().unwrap_or_default(),
    "color": header["color"]["hex"],
    "shelves": shelves,
  })
}

/// A tile that opens a page: its uri, its title and its card.
fn page_tile(item: &Value) -> Option<(&str, &str, &Value)> {
  let data = &item["content"]["data"];
  if data["__typename"] != "BrowseSectionContainer" {
    return None;
  }
  let uri = item["uri"].as_str()?;
  if !uri.starts_with("spotify:page:") {
    return None;
  }
  let card = &data["data"]["cardRepresentation"];
  Some((uri, card["title"]["transformedLabel"].as_str()?, card))
}

/// A playlist, an album or a page below this one as `{uri, name, subtitle, image_url}`.
fn card(item: &Value) -> Option<Value> {
  let data = &item["content"]["data"];
  match data["__typename"].as_str()? {
    "Playlist" => playlist(data).map(|playlist| {
      json!({
        "uri": playlist["uri"],
        "name": playlist["name"],
        "subtitle": playlist["description"],
        "image_url": playlist["image_url"],
      })
    }),
    "Album" => {
      let uri = data["uri"].as_str()?;
      if !uri.starts_with("spotify:album:") {
        return None;
      }
      let artists: Vec<&str> = data["artists"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|artist| artist["profile"]["name"].as_str())
        .collect();
      Some(json!({
        "uri": uri,
        "name": data["name"].as_str().unwrap_or_default(),
        "subtitle": (!artists.is_empty()).then(|| artists.join(", ")),
        "image_url": data["coverArt"]["sources"][0]["url"],
      }))
    }
    "BrowseSectionContainer" => {
      let (uri, name, card) = page_tile(item)?;
      Some(json!({
        "uri": uri,
        "name": name,
        "subtitle": null,
        "image_url": card["artwork"]["sources"][0]["url"],
      }))
    }
    _ => None,
  }
}

fn playlist(data: &Value) -> Option<Value> {
  if data["__typename"] != "Playlist" {
    return None;
  }
  let uri = data["uri"].as_str()?;
  if !uri.starts_with("spotify:playlist:") || uri == DJ_PLAYLIST {
    return None;
  }
  let description = data["description"]
    .as_str()
    .map(plain_text)
    .filter(|text| !text.is_empty());
  Some(json!({
    "uri": uri,
    "name": data["name"].as_str().unwrap_or_default(),
    "description": description,
    "image_url": data["images"]["items"][0]["sources"][0]["url"],
  }))
}

/// Descriptions link artists as `<a href=…>Name</a>` and escape a few characters.
fn plain_text(html: &str) -> String {
  let mut text = String::with_capacity(html.len());
  let mut in_tag = false;
  for c in html.chars() {
    match c {
      '<' => in_tag = true,
      '>' if in_tag => in_tag = false,
      _ if !in_tag => text.push(c),
      _ => {}
    }
  }
  let mut decoded = String::with_capacity(text.len());
  let mut rest = text.as_str();
  while let Some(at) = rest.find('&') {
    decoded.push_str(&rest[..at]);
    rest = &rest[at..];
    let entity = rest[1..]
      .find(';')
      .filter(|end| *end <= 8)
      .and_then(|end| Some((entity(&rest[1..=end])?, end + 2)));
    match entity {
      Some((c, len)) => {
        decoded.push(c);
        rest = &rest[len..];
      }
      None => {
        decoded.push('&');
        rest = &rest[1..];
      }
    }
  }
  decoded.push_str(rest);
  decoded.trim().to_string()
}

fn entity(name: &str) -> Option<char> {
  match name {
    "amp" => Some('&'),
    "quot" => Some('"'),
    "apos" => Some('\''),
    "lt" => Some('<'),
    "gt" => Some('>'),
    "nbsp" => Some(' '),
    _ => {
      let number = name.strip_prefix('#')?;
      let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => number.parse().ok()?,
      };
      char::from_u32(code)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::i18n::EN;
  use crate::infra::network::requests::SpotifyApiError;
  use librespot_core::Error;
  use std::cell::RefCell;

  fn query(working: usize) -> Query {
    Query {
      operation: "browsePage",
      hashes: &["aaaaaaaa", "bbbbbbbb", "cccccccc"],
      working: AtomicUsize::new(working),
      field: "browse",
    }
  }

  fn found() -> Result<Value, Error> {
    Ok(json!({ "data": { "browse": {
      "__typename": "BrowseSectionContainer",
      "uri": "spotify:page:a",
    }}}))
  }

  fn refused() -> Result<Value, Error> {
    Ok(json!({ "data": { "browse": { "__typename": "GenericError" } } }))
  }

  fn retired() -> Result<Value, Error> {
    Err(Error::failed_precondition("HTTP 412"))
  }

  /// Runs the loop with `answer` in place of Pathfinder; returns its result and the hashes it asked.
  async fn ask(
    query: &Query,
    answer: impl Fn(&str) -> Result<Value, Error>,
  ) -> (anyhow::Result<Value>, Vec<&'static str>) {
    let asked = RefCell::new(Vec::new());
    let result = page_from(query, no_browse_page, |hash| {
      asked.borrow_mut().push(hash);
      std::future::ready(answer(hash))
    })
    .await;
    (result, asked.into_inner())
  }

  fn message(result: anyhow::Result<Value>) -> String {
    let error = result.unwrap_err().downcast::<SpotifyApiError>().unwrap();
    assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
    error.body
  }

  #[tokio::test]
  async fn the_hashes_are_asked_from_the_one_that_answered_last_and_the_new_one_is_kept() {
    let query = query(1);

    let (page, asked) = ask(&query, |hash| match hash {
      "bbbbbbbb" => refused(),
      "cccccccc" => retired(),
      _ => found(),
    })
    .await;

    assert_eq!(asked, ["bbbbbbbb", "cccccccc", "aaaaaaaa"]);
    assert_eq!(page.unwrap()["uri"], "spotify:page:a");
    assert_eq!(query.working.load(Ordering::Relaxed), 0);

    let (_, asked) = ask(&query, |_| found()).await;
    assert_eq!(asked, ["aaaaaaaa"]);
  }

  #[tokio::test]
  async fn no_page_reads_missing_after_a_refusal_and_unavailable_when_every_hash_is_retired() {
    let query = query(1);

    let (all_retired, asked) = ask(&query, |_| retired()).await;
    assert_eq!(asked, ["bbbbbbbb", "cccccccc", "aaaaaaaa"]);
    assert_eq!(message(all_retired), EN.status.infra.browse_unavailable);

    let (one_refused, _) = ask(&query, |hash| match hash {
      "cccccccc" => refused(),
      _ => retired(),
    })
    .await;
    assert_eq!(message(one_refused), EN.status.infra.browse_missing);
    assert_eq!(query.working.load(Ordering::Relaxed), 1);
  }

  #[tokio::test]
  async fn an_error_that_is_not_a_retired_hash_ends_the_loop() {
    let query = query(0);

    let (result, asked) = ask(&query, |_| Err(Error::not_found("HTTP 404"))).await;

    assert_eq!(asked, ["aaaaaaaa"]);
    let error = result.unwrap_err().downcast::<SpotifyApiError>().unwrap();
    assert_eq!(error.status, StatusCode::NOT_FOUND);
  }

  fn item(typename: &str, uri: &str, name: &str, description: &str) -> Value {
    json!({ "content": { "data": {
      "__typename": typename,
      "uri": uri,
      "name": name,
      "description": description,
      "images": { "items": [{ "sources": [{ "url": "https://i.scdn.co/image/a" }] }] },
    }}})
  }

  #[test]
  fn shelves_keep_their_playlists_and_drop_what_cannot_play() {
    let page = json!({ "sections": { "items": [
      { "data": { "title": { "transformedLabel": "Uniquely yours" } }, "sectionItems": { "items": [
        item("Playlist", DJ_PLAYLIST, "DJ", ""),
        item("Playlist", "spotify:playlist:daylist", "daylist", "Your day in a playlist."),
        item("NotFound", "", "", ""),
      ]}},
      { "data": { "title": { "transformedLabel": "Made For Us" } }, "sectionItems": { "items": [
        { "content": { "data": { "__typename": "BrowseClientFeature" } } },
      ]}},
      { "data": { "title": { "text": "Your Daily Mixes" } }, "sectionItems": { "items": [
        item("Playlist", "spotify:playlist:mix1", "Daily Mix 1", ""),
      ]}},
    ]}});

    assert_eq!(
      Value::Array(sections(&page)),
      json!([
        { "title": "Uniquely yours", "playlists": [{
          "uri": "spotify:playlist:daylist",
          "name": "daylist",
          "description": "Your day in a playlist.",
          "image_url": "https://i.scdn.co/image/a",
        }]},
        { "title": "Your Daily Mixes", "playlists": [{
          "uri": "spotify:playlist:mix1",
          "name": "Daily Mix 1",
          "description": null,
          "image_url": "https://i.scdn.co/image/a",
        }]},
      ])
    );
  }

  fn tile(typename: &str, uri: &str, title: &str) -> Value {
    json!({
      "uri": uri,
      "content": { "data": { "__typename": typename, "data": { "cardRepresentation": {
        "title": { "transformedLabel": title },
        "backgroundColor": { "hex": "#dc148c" },
        "artwork": { "sources": [{ "url": "https://i.scdn.co/image/tile" }] },
      }}}},
    })
  }

  #[test]
  fn categories_keep_the_page_tiles_of_every_section_and_drop_other_cards() {
    let start = json!({ "sections": { "items": [
      { "data": { "title": { "transformedLabel": "Browse all" } }, "sectionItems": { "items": [
        tile("BrowseSectionContainer", "spotify:page:music", "Music"),
        { "uri": "spotify:xlink:live", "content": { "data": {
          "__typename": "BrowseClientFeature",
          "title": { "transformedLabel": "Live Events" },
        }}},
        tile("BrowseSectionContainer", "spotify:xlink:charts", "Charts"),
      ]}},
      { "data": { "title": { "transformedLabel": "More" } }, "sectionItems": { "items": [
        tile("BrowseSectionContainer", "spotify:page:rock", "Rock"),
      ]}},
    ]}});

    let tiles = Value::Array(categories(&start));
    assert_eq!(
      tiles,
      json!([
        {
          "uri": "spotify:page:music",
          "title": "Music",
          "color": "#dc148c",
          "image_url": "https://i.scdn.co/image/tile",
        },
        {
          "uri": "spotify:page:rock",
          "title": "Rock",
          "color": "#dc148c",
          "image_url": "https://i.scdn.co/image/tile",
        },
      ])
    );
    let typed: Vec<crate::core::app::BrowseCategory> = serde_json::from_value(tiles).unwrap();
    assert_eq!(typed[1].title, "Rock");
  }

  #[test]
  fn a_page_keeps_playlists_albums_and_sub_pages_and_drops_empty_shelves() {
    let album = json!({ "content": { "data": {
      "__typename": "Album",
      "uri": "spotify:album:nitrous",
      "name": "NITROUS",
      "artists": { "items": [
        { "profile": { "name": "Don Toliver" } },
        { "profile": { "name": "Travis Scott" } },
      ]},
      "coverArt": { "sources": [{ "url": "https://i.scdn.co/image/cover" }] },
    }}});
    let page = json!({
      "header": { "title": { "transformedLabel": "New Releases" }, "color": { "hex": "#006450" } },
      "sections": { "items": [
        { "data": { "title": { "transformedLabel": "The best new releases" } }, "sectionItems": { "items": [
          item("Playlist", DJ_PLAYLIST, "DJ", ""),
          item("Playlist", "spotify:playlist:nmf", "New Music Friday", "<a href=x>Slayyyter</a> &amp; more"),
          album,
          item("Episode", "spotify:episode:e", "An episode", ""),
        ]}},
        { "data": { "title": { "transformedLabel": "Podcasts" } }, "sectionItems": { "items": [
          item("Episode", "spotify:episode:e", "An episode", ""),
        ]}},
        { "data": { "title": { "text": "Genres" } }, "sectionItems": { "items": [
          tile("BrowseSectionContainer", "spotify:page:rock", "Rock"),
        ]}},
      ]},
    });

    let answer = browse_page_json("spotify:page:new", &page);
    assert_eq!(
      answer,
      json!({
        "uri": "spotify:page:new",
        "title": "New Releases",
        "color": "#006450",
        "shelves": [
          { "title": "The best new releases", "items": [
            {
              "uri": "spotify:playlist:nmf",
              "name": "New Music Friday",
              "subtitle": "Slayyyter & more",
              "image_url": "https://i.scdn.co/image/a",
            },
            {
              "uri": "spotify:album:nitrous",
              "name": "NITROUS",
              "subtitle": "Don Toliver, Travis Scott",
              "image_url": "https://i.scdn.co/image/cover",
            },
          ]},
          { "title": "Genres", "items": [{
            "uri": "spotify:page:rock",
            "name": "Rock",
            "subtitle": null,
            "image_url": "https://i.scdn.co/image/tile",
          }]},
        ],
      })
    );
    let typed: crate::core::app::BrowsePage = serde_json::from_value(answer).unwrap();
    assert_eq!(typed.shelves[1].items[0].subtitle, None);
  }

  #[test]
  fn descriptions_lose_their_links_and_escapes() {
    assert_eq!(
      plain_text("<a href=spotify:playlist:x>Kygo</a>, <a href=\"y\">Avicii</a> &amp; more"),
      "Kygo, Avicii & more"
    );
    assert_eq!(
      plain_text("Lo-fi &#x2F; chill&#33; R&B &amp;amp; &unknown;"),
      "Lo-fi / chill! R&B &amp; &unknown;"
    );
  }
}
