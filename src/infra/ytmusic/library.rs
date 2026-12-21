//! The library of the signed-in account: playlists, liked songs, albums, artists and history.

use anyhow::Result;
use ytmusic::model::Playlist;
use ytmusic::PlaylistId;

use super::service::Request;
use super::{map, needs_sign_in};
use crate::core::pagination::Paged;
use crate::core::plugin_api::PlaylistInfo;

/// `Paged::next` of a page that is not the last one.
const MORE: &str = "more";

/// `None` when the account changed during the call: the answer belongs to nobody then.
fn of_account<T>(request: &Request, answer: ytmusic::Result<T>) -> Result<Option<T>> {
  if !request.is_current() {
    return Ok(None);
  }
  Ok(Some(answer?))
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
  let Some(page) = of_account(request, request.client().library_playlists().await)? else {
    return Ok(());
  };
  let mut playlists = infos(&page.items);
  let mut next = page.next;
  let refresh = {
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    let count = playlists.len() as u32;
    let first_page = Paged {
      items: playlists.clone(),
      limit: count,
      total: count,
      next: next.as_ref().map(|_| MORE.to_string()),
      ..Default::default()
    };
    app.is_loading = false;
    app.begin_playlists_refresh(first_page, next.is_some())
  };
  while let Some(token) = next {
    let answer = request.client().library_playlists_next(&token).await;
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    if !app.is_current_playlists_refresh(&refresh) {
      return Ok(());
    }
    match answer {
      Ok(page) => {
        playlists.extend(infos(&page.items));
        next = page.next.filter(|next| *next != token);
      }
      Err(e) => {
        app.abort_playlists_refresh(refresh);
        return later_page(Err(e.into())).map(|_| ());
      }
    }
  }
  if let Some(mut app) = request.library().await {
    app.finish_playlists_refresh(refresh, playlists, None, None);
  }
  Ok(())
}

/// One page of the open playlist: `IoEvent::GetPlaylistItems`.
pub async fn playlist_page(_request: &Request, _uri: &str, _offset: u32) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// All rows of a playlist that match `query`.
pub async fn search_playlist(_request: &Request, _uri: &str, _query: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// All rows of a playlist in the sort order of the user.
pub async fn sort_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the liked songs.
pub async fn liked_songs(_request: &Request, _offset: Option<u32>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Which of the tracks are liked.
pub async fn check_likes(_request: &Request, _uris: &[String]) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the saved albums.
pub async fn albums(_request: &Request, _offset: Option<u32>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the subscribed artists, after the artist `after`.
pub async fn artists(_request: &Request, _after: Option<String>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// The listening history. `open` shows its screen.
pub async fn history(_request: &Request, _open: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};
  use std::sync::Arc;
  use std::sync::OnceLock;

  use serde_json::{json, Value};

  use super::super::service::Service;
  use super::super::testing::{Answer, Mock};
  use super::*;
  use crate::core::app::App;

  fn card(kind: &str, id: &str, own: bool) -> Value {
    let list = id.trim_start_matches("VL");
    let edit = json!({ "menuNavigationItemRenderer": { "navigationEndpoint": {
      "playlistEditorEndpoint": { "playlistId": list }
    } } });
    json!({ "musicTwoRowItemRenderer": {
      "title": { "runs": [{ "text": format!("Name {list}") }] },
      "subtitle": { "runs": [{ "text": "Someone" }] },
      "navigationEndpoint": { "browseEndpoint": {
        "browseId": id,
        "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
          "pageType": format!("MUSIC_PAGE_TYPE_{kind}")
        } }
      } },
      "menu": { "menuRenderer": { "items": if own { json!([edit]) } else { json!([]) } } }
    } })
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

  /// The page token of a call, or the id of a first page.
  fn target(body: &Value) -> &str {
    let text = |key| body.get(key).and_then(Value::as_str);
    text("continuation")
      .or(text("browseId"))
      .unwrap_or_default()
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
}
