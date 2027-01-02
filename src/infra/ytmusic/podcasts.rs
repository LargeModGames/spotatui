//! The podcast library and the public episode lists. A show is saved by its
//! playlist id, but its episode page has a separate browse id.

use anyhow::{Context, Result};
use ytmusic::model::{BrowseTarget, Continuation, Item, Page, Shelf, Track, TrackKind};
use ytmusic::{PlaylistId, YtMusic};

use super::catalog::Open;
use super::library::{read_at, Rows};
use super::service::Request;
use super::{map, PageTokens};
use crate::core::app::{
  ActiveBlock, App, EpisodeTableContext, PluginDataKind, RouteId, SelectedFullShow,
};
use crate::core::pagination::Paged;
use crate::core::plugin_api::ShowInfo;
use crate::infra::network::IoEvent;

/// The service has no membership check for shows. Read the saved list once
/// when a search or a show needs its marks. Opening Podcasts refreshes it.
pub(super) fn check_saved(app: &App, shows: &[ShowInfo]) {
  if app.youtube_music_account().signed_in && app.library().saved_shows.pages.is_empty() {
    let ids: Vec<_> = shows.iter().filter_map(|s| s.id.clone()).collect();
    if !ids.is_empty() {
      app.dispatch_without_spinner(IoEvent::CurrentUserSavedShowsContains(ids));
    }
  }
}

pub(super) async fn saved(request: &Request, refresh: bool) -> Result<()> {
  let _reading = request.service.reading_shows.lock().await;
  let Some(app) = request.library().await else {
    return Ok(());
  };
  if !refresh && !app.library().saved_shows.pages.is_empty() {
    return Ok(());
  }
  drop(app);
  let client = request.client();
  let mut page = client.library_podcasts().await?;
  let mut listed = Vec::new();
  let mut seen = PageTokens::default();
  while request.is_current() {
    listed.extend(page.items.iter().map(map::show));
    let Some(token) = page.next else {
      break;
    };
    // A list that is not complete must not replace the old one.
    seen.visit(&token)?;
    page = client.library_podcasts_next(&token).await?;
  }
  if let Some(mut app) = request.library().await {
    // A follow can finish while the very first membership read is in flight.
    // In that case the show is still only on its page or in search results.
    let shown: Vec<_> = app
      .saved_show_ids_set()
      .iter()
      .filter(|id| request.service.recent_change(id) == Some(true))
      .filter_map(|id| app.known_show(id).cloned())
      .collect();
    let items = request
      .service
      .with_recent_changes(listed, &shown, |s| s.uri.as_deref());
    let count = items.len() as u32;
    app
      .saved_show_ids_set_mut()
      .retain(|id| !id.starts_with("ytmusic:"));
    app.store_saved_shows_page(
      Paged {
        items,
        limit: count,
        total: count,
        ..Default::default()
      },
      true,
    );
    app.plugin_data_generations.bump(PluginDataKind::SavedShows);
  }
  Ok(())
}

fn episodes(shelves: Page<Shelf>) -> Page<Track> {
  let items = shelves
    .items
    .into_iter()
    .flat_map(|shelf| shelf.items)
    .filter_map(|item| match item {
      Item::Track(track) if track.kind == TrackKind::Episode => Some(track),
      _ => None,
    })
    .collect();
  Page {
    items,
    next: shelves.next,
  }
}

pub(super) async fn first_page(
  client: &YtMusic,
  id: &PlaylistId,
) -> ytmusic::Result<(ShowInfo, Page<Track>)> {
  let page = client
    .browse(&BrowseTarget {
      browse_id: format!("MPSP{id}"),
      params: None,
    })
    .await?;
  let tracks = nonempty(client, episodes(page.shelves), None).await?;
  let uri = map::show_uri(id);
  let show = ShowInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: page.title.unwrap_or_else(|| id.to_string()),
    image_url: tracks
      .items
      .first()
      .and_then(|track| map::cover(&track.thumbnails)),
    ..ShowInfo::default()
  };
  Ok((show, tracks))
}

pub(super) async fn next_page(
  client: &YtMusic,
  token: &Continuation,
) -> ytmusic::Result<Page<Track>> {
  let page = episodes(client.browse_next(token).await?);
  nonempty(client, page, Some(token)).await
}

/// A continuation may contain only a recommendation shelf. Advancing past it
/// keeps the next real episode page at a distinct offset.
async fn nonempty(
  client: &YtMusic,
  mut page: Page<Track>,
  previous: Option<&Continuation>,
) -> ytmusic::Result<Page<Track>> {
  let mut seen = PageTokens::default();
  if let Some(token) = previous {
    seen.is_new(token);
  }
  loop {
    page.next = page.next.filter(|next| seen.is_new(next));
    let Some(next) = page.next.as_ref().filter(|_| page.items.is_empty()) else {
      return Ok(page);
    };
    page = episodes(client.browse_next(next).await?);
  }
}

pub(super) async fn open(request: &Request, uri: &str, supplied: Option<ShowInfo>) -> Result<()> {
  let open = Open::start(request, uri).await;
  let result = async {
    let id = map::show_id(uri).context("not a YouTube Music show")?;
    let (mut show, page) = first_page(request.client(), &id).await?;
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    if !app.library_is_shown()
      || !open.show(
        &mut app,
        RouteId::PodcastEpisodes,
        ActiveBlock::EpisodeTable,
      )
    {
      return Ok(());
    }
    if let Some(card) = supplied.or_else(|| app.known_show(uri).cloned()) {
      show.publisher = card.publisher;
      show.image_url = card.image_url.or(show.image_url);
      if !card.name.is_empty() {
        show.name = card.name;
      }
    }
    check_saved(&app, std::slice::from_ref(&show));
    request.service.catalog.episode_reads.start();
    request.service.forget_pages(uri);
    let rows = Rows::first(&request.service, uri, page);
    store(&mut app, &show, &rows, 0);
    app.selected_show_full = Some(SelectedFullShow { show });
    app.episode_table_context = EpisodeTableContext::Full;
    Ok(())
  };
  open.finish(request, result.await).await
}

fn store(app: &mut App, show: &ShowInfo, rows: &Rows<Track>, offset: u32) {
  let page = rows.paged(None, |_, track| map::episode(track, show));
  app.store_show_episodes_page(page, offset == 0);
}

pub(super) async fn more(request: &Request, uri: &str, offset: u32) -> Result<()> {
  let id = &map::show_id(uri).context("not a YouTube Music show")?;
  let is_next = |app: &App| {
    let page = app.library().show_episodes.get_results(None);
    app.selected_show_id() == Some(uri)
      && page.is_some_and(|p| p.offset + p.limit == offset && p.has_next())
  };
  if !request.library().await.is_some_and(|app| is_next(&app)) {
    return Ok(());
  }
  let reads = &request.service.catalog.episode_reads;
  let number = reads.start();
  let client = request.client();
  let read = |token: Option<Continuation>| async move {
    let page = match token {
      Some(token) => next_page(client, &token).await?,
      None => first_page(client, id).await?.1,
    };
    Ok((page, None))
  };
  let answer = read_at(request, uri, offset, read).await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  // The show can open again during the read.
  if !reads.is(number) || !is_next(&app) {
    return Ok(());
  }
  let show = app.selected_show_full.as_ref().map(|s| s.show.clone());
  if let (Some(show), Some(rows)) = (show, answer?) {
    store(&mut app, &show, &rows, offset);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::super::{dispatch, test_answers, testing::Mock, Songs};
  use super::*;
  use crate::core::action::{Action, ListTarget, OpenTarget};
  use crate::core::source::Source;
  use serde_json::{json, Value};

  const TALK: &str = "ytmusic:show:PLtalk";

  fn episode(id: &str) -> Value {
    json!({ "musicMultiRowListItemRenderer": {
      "title": { "runs": [{ "text": id }] },
      "onTap": { "watchEndpoint": { "videoId": id } },
      "playbackProgress": { "musicPlaybackProgressRenderer": {
        "durationText": { "runs": [{ "text": "1 hr 2 min" }] }
      } }
    } })
  }

  fn first() -> Value {
    let shelf = test_answers::sections(json!([episode("one")]), Some("two"));
    let mut page = test_answers::one_column(json!([{ "musicShelfRenderer": shelf }]), None);
    page["header"] =
      json!({ "musicHeaderRenderer": { "title": { "runs": [{ "text": "The show" }] } } });
    page
  }

  fn following() -> Value {
    json!({ "continuationContents": { "musicShelfContinuation": {
      "contents": [episode("two")]
    } } })
  }

  fn library(id: &str) -> Value {
    let card = test_answers::card("PODCAST_SHOW_DETAIL_PAGE", id, json!([]));
    test_answers::one_column(json!([{ "gridRenderer": { "items": [card] } }]), None)
  }

  async fn answer_next(mock: &Mock) {
    let IoEvent::YtMusic(event) = mock.events.try_recv().unwrap() else {
      panic!("expected a YouTube Music event");
    };
    dispatch::answer_now(&mock.app, *event).await;
  }

  #[tokio::test]
  #[ignore = "reads a public YouTube Music show and episode without an account"]
  async fn a_live_podcast_provides_playable_episode_links_and_another_page() {
    let client = YtMusic::new().unwrap();
    let id = PlaylistId::new("PLrAXtmErZgOdP_8GztsuKi9nrraNbKKp4").unwrap();
    let (show, page) = first_page(&client, &id).await.unwrap();
    assert!(!show.name.is_empty());
    let episode = page
      .items
      .iter()
      .find(|t| t.available && t.video_id.is_some())
      .unwrap();
    let item = map::episode(episode, &show);
    let uri = item.uri.as_deref().unwrap();
    assert!(uri.starts_with("ytmusic:episode:"));
    assert_eq!(map::row(episode).uri.as_deref(), Some(uri));
    let lookup = super::super::track_info(&client, uri).await.unwrap();
    assert_eq!(lookup.uri.as_deref(), Some(uri));
    let next = next_page(&client, page.next.as_ref().unwrap())
      .await
      .unwrap();
    assert!(!next.items.is_empty());
  }

  #[tokio::test]
  async fn a_guest_opens_a_show_and_plays_both_pages_without_a_spotify_session() {
    let mock = Mock::guest(|_, body| match body["continuation"].as_str() {
      Some("two") => Ok(following()),
      None if body["browseId"] == "MPSPPLtalk" => Ok(first()),
      _ => Err(400),
    })
    .await;
    mock
      .app
      .lock()
      .await
      .apply(Action::Open(OpenTarget::Show(TALK.to_owned())));
    answer_next(&mock).await;
    {
      let mut app = mock.app.lock().await;
      assert_eq!(app.get_current_route().id, RouteId::PodcastEpisodes);
      assert_eq!(app.selected_show_id(), Some(TALK));
      let episodes = &app.library().show_episodes.pages[0];
      assert!(episodes.has_next());
      assert_eq!(episodes.items[0].show_name, "The show");
      assert_eq!(episodes.items[0].duration_ms, 3_720_000);
      assert_eq!(
        episodes.items[0].uri.as_deref(),
        Some("ytmusic:episode:one")
      );
      app.apply(Action::LoadMore(ListTarget::ShowEpisodes));
    }
    answer_next(&mock).await;
    {
      let mut app = mock.app.lock().await;
      let page = app.library().show_episodes.get_results(None).unwrap();
      assert_eq!(page.items[0].uri.as_deref(), Some("ytmusic:episode:two"));
      assert!(!page.has_next());
      app.with_library(Source::Spotify, |app| {
        assert_eq!(app.selected_show_id(), None);
        assert!(app.library().show_episodes.pages.is_empty());
      });
      assert_eq!(app.selected_show_id(), Some(TALK));
    }
    let mut list = Songs::of(mock.service.client(), TALK).unwrap();
    for id in ["one", "two"] {
      let page = list.next_page().await.unwrap().unwrap();
      let track = page[0].as_ref().unwrap();
      assert_eq!(track.uri, Some(format!("ytmusic:episode:{id}")));
      assert!(map::video_id(track.uri.as_deref().unwrap()).is_some());
    }
    assert!(list.next_page().await.unwrap().is_none());
    assert!(mock.events.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_multi_page_episode_cycle_stops_at_the_last_distinct_page() {
    let mock = Mock::guest(|_, body| {
      let (id, next) = match body["continuation"].as_str() {
        None => return Ok(first()),
        Some("two") => ("two", "three"),
        _ => ("three", "two"),
      };
      Ok(json!({ "continuationContents": { "musicShelfContinuation":
        test_answers::sections(json!([episode(id)]), Some(next))
      } }))
    })
    .await;
    open(&mock.request(), TALK, None).await.unwrap();
    more(&mock.request(), TALK, 1).await.unwrap();
    more(&mock.request(), TALK, 2).await.unwrap();
    let app = mock.app.lock().await;
    let page = app.library().show_episodes.get_results(None).unwrap();
    assert_eq!(page.items[0].name, "three");
    assert!(!page.has_next());
  }

  #[tokio::test]
  async fn an_episode_is_playable_but_never_a_song_for_likes_lyrics_or_radio() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    let uri = "ytmusic:episode:video-00001";
    let client = mock.service.client();
    assert!(map::video_id(uri).is_some());
    assert!(super::super::edits::set_like(&mock.request(), uri, true)
      .await
      .is_err());
    assert!(super::super::lyrics(&mock.app, uri).await.is_none());
    assert!(super::super::more(client, uri).await.is_err());
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_save_uses_the_show_playlist_and_survives_a_slow_library_refresh() {
    let mock = Mock::signed_in(|endpoint, body| match endpoint {
      "browse" if body["browseId"] == "MPSPPLtalk" => Ok(first()),
      "browse" => Ok(library("MPSPPLother")),
      "like/like" | "like/removelike" if body["target"]["playlistId"] == "PLtalk" => Ok(json!({})),
      _ => Err(400),
    })
    .await;
    let request = mock.request();
    open(&request, TALK, None).await.unwrap();
    answer_next(&mock).await;
    mock
      .app
      .lock()
      .await
      .apply(Action::SaveShow(TALK.to_owned()));
    answer_next(&mock).await;
    saved(&request, true).await.unwrap();
    {
      let mut app = mock.app.lock().await;
      assert!(app.saved_show_ids_set().contains(TALK));
      assert_eq!(app.library().saved_shows.pages[0].items.len(), 2);
      app.apply(Action::UnsaveShow(TALK.to_owned()));
    }
    answer_next(&mock).await;
    let mut app = mock.app.lock().await;
    assert!(!app.saved_show_ids_set().contains(TALK));
    assert_eq!(app.library().saved_shows.pages[0].items.len(), 1);
    app
      .saved_show_ids_set_mut()
      .insert("spotify-id".to_string());
    app.clear_youtube_music_library();
    assert!(app.saved_show_ids_set().contains("spotify-id"));
    assert_eq!(app.saved_show_ids_set().len(), 1);
    assert_eq!(app.selected_show_id(), None);
    assert!(app.library().show_episodes.pages.is_empty());
  }

  #[tokio::test]
  async fn a_cycle_in_the_library_keeps_the_old_shows() {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, _| {
      let card = |id| test_answers::card("PODCAST_SHOW_DETAIL_PAGE", id, json!([]));
      match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
        0 => Ok(library("MPSPPLtalk")),
        1 => Ok(test_answers::one_column(
          json!([{ "gridRenderer": { "items": [card("MPSPPLother")] } }]),
          Some("again"),
        )),
        _ => Ok(test_answers::next_sections(
          json!([{ "gridRenderer": { "items": [card("MPSPPLother")] } }]),
          Some("again"),
        )),
      }
    })
    .await;
    saved(&mock.request(), true).await.unwrap();
    let _ = saved(&mock.request(), true).await;
    assert!(mock.app.lock().await.saved_show_ids_set().contains(TALK));
  }

  #[tokio::test]
  async fn a_follow_before_the_first_membership_answer_keeps_the_show() {
    let mock = Mock::signed_in(|endpoint, body| match endpoint {
      "browse" if body["browseId"] == "MPSPPLtalk" => Ok(first()),
      "browse" => Ok(library("MPSPPLother")),
      "like/like" => Ok(json!({})),
      _ => Err(400),
    })
    .await;
    let request = mock.request();
    open(&request, TALK, None).await.unwrap();
    super::super::edits::save_show(&request, TALK, true)
      .await
      .unwrap();
    answer_next(&mock).await;
    let app = mock.app.lock().await;
    assert!(app.saved_show_ids_set().contains(TALK));
    assert_eq!(app.library().saved_shows.pages[0].items.len(), 2);
  }

  #[tokio::test]
  async fn a_late_episode_page_cannot_land_after_this_show_or_another_one_opened() {
    for opened in [TALK, "ytmusic:show:PLother"] {
      let mock = Mock::guest(|_, body| {
        if body["continuation"] == "two" {
          Ok(following())
        } else {
          Ok(first())
        }
      })
      .await;
      let request = mock.request();
      open(&request, TALK, None).await.unwrap();
      let mut late = Box::pin(more(&request, TALK, 1));
      let asked = async {
        while mock.requests().len() < 2 {
          tokio::task::yield_now().await;
        }
      };
      tokio::select! {
        biased;
        () = asked => {}
        _ = &mut late => panic!("the page landed too early"),
      }
      open(&request, opened, None).await.unwrap();
      late.await.unwrap();
      let app = mock.app.lock().await;
      assert_eq!(app.selected_show_id(), Some(opened));
      assert_eq!(app.library().show_episodes.pages.len(), 1);
    }
  }

  #[tokio::test]
  async fn a_refused_episode_page_gets_a_new_token_on_the_next_scroll() {
    let refused = std::sync::OnceLock::new();
    let mock = Mock::guest(move |_, body| match body["continuation"].as_str() {
      None => Ok(first()),
      Some(_) if refused.set(()).is_ok() => Err(400),
      Some(_) => Ok(following()),
    })
    .await;
    let request = mock.request();
    open(&request, TALK, None).await.unwrap();
    assert!(more(&request, TALK, 1).await.is_err());
    more(&request, TALK, 1).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.library().show_episodes.pages.len(), 2);
    assert_eq!(mock.requests().len(), 4);
  }
}
