//! Input handler and launcher for the YouTube video view.

use super::common_key_events;
use crate::core::action::Action;
use crate::core::app::{ActiveBlock, App, RouteId};
use crate::infra::youtube::video_id_from_uri;
use crate::tui::event::Key;

/// Open the YouTube video view, first starting the highlighted YouTube row if it is not playing.
pub fn open(app: &mut App) {
  maybe_start_highlighted_youtube_row(app);
  app.view.video_fullscreen = false;
  app.push_navigation_stack(RouteId::Video, ActiveBlock::Video);
  app.set_current_route_state(Some(ActiveBlock::Video), Some(ActiveBlock::Video));
}

/// Handle keys while `ActiveBlock::Video` has focus.
pub fn handler(key: Key, app: &mut App) {
  match key {
    Key::Char('f') => {
      app.view.video_fullscreen = !app.view.video_fullscreen;
    }
    k if !app.view.video_fullscreen
      && common_key_events::toward_sidebar_event(k, &app.user_config) =>
    {
      common_key_events::focus_sidebar(app);
    }
    _ => {}
  }
}

/// Two-stage Esc on the video view: exit fullscreen first, then pop the route.
pub fn handle_escape(app: &mut App) {
  if app.view.video_fullscreen {
    app.view.video_fullscreen = false;
  } else {
    app.pop_navigation_stack();
  }
}

fn maybe_start_highlighted_youtube_row(app: &mut App) {
  let playing = app.currently_playing_youtube_uri();
  match app.get_current_route().active_block {
    ActiveBlock::TrackTable => {
      let selected = app.view.track_table_index;
      let Some(uri) = app
        .track_table
        .tracks
        .get(selected)
        .and_then(|t| t.uri.as_deref())
      else {
        return;
      };
      if video_id_from_uri(uri).is_err() || playing.as_deref() == Some(uri) {
        return;
      }
      let (uris, offset) = common_key_events::uri_playback_request(
        app.track_table.tracks.iter().map(|t| t.uri.clone()),
        selected,
      );
      if !uris.is_empty() {
        app.apply(Action::PlayUris {
          uris,
          offset: Some(offset.unwrap_or(0)),
        });
      }
    }
    ActiveBlock::SearchResultBlock => {
      let Some((rows, selected)) = super::search_results::selected_playable_rows(app) else {
        return;
      };
      let Some(uri) = rows.get(selected).and_then(|t| t.uri.as_deref()) else {
        return;
      };
      if video_id_from_uri(uri).is_err() || playing.as_deref() == Some(uri) {
        return;
      }
      let (uris, offset) =
        common_key_events::uri_playback_request(rows.iter().map(|t| t.uri.clone()), selected);
      if !uris.is_empty() {
        app.apply(Action::PlayUris { uris, offset });
      }
    }
    ActiveBlock::Queue => {
      let selected = app.view.queue_selected_index;
      // Row 0 is the now-playing header, matching `queue_menu::play_selected`.
      if selected == 0 {
        return;
      }
      let position = selected - 1;
      let Some(uri) = app.native_queue.get(position).and_then(|t| t.uri.clone()) else {
        return;
      };
      if video_id_from_uri(&uri).is_err() || playing.as_deref() == Some(uri.as_str()) {
        return;
      }
      app.apply(Action::PlayQueueItem { uri, position });
      app.view.queue_selected_index = 1;
    }
    _ => {}
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::{SearchResult, SearchResultBlock, TrackTableContext};
  use crate::core::pagination::Paged;
  use crate::core::plugin_api::TrackInfo;
  use crate::core::user_config::UserConfig;
  use crate::tui::handlers::handle_app;
  use std::sync::mpsc::channel;

  fn yt_track(id: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(format!("youtube:{id}")),
      name: id.to_string(),
      artists: vec!["Channel".to_string()],
      album: String::new(),
      duration_ms: 180_000,
      id: Some(id.to_string()),
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    }
  }

  fn test_app() -> (
    App,
    std::sync::mpsc::Receiver<crate::infra::network::IoEvent>,
    tempfile::TempDir,
  ) {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.set_test_state_path(dir.path().join("state.yml"));
    (app, rx, dir)
  }

  #[test]
  fn y_opens_video_view_f_toggles_fullscreen_and_esc_exits_in_two_stages() {
    let (mut app, _rx, _dir) = test_app();
    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Video);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Video);
    assert!(!app.view.video_fullscreen);

    handle_app(Key::Char('f'), &mut app);
    assert!(app.view.video_fullscreen);

    // First Esc leaves fullscreen while staying on RouteId::Video.
    handle_app(Key::Esc, &mut app);
    assert!(!app.view.video_fullscreen);
    assert_eq!(app.get_current_route().id, RouteId::Video);

    // Second Esc closes the video view.
    handle_app(Key::Esc, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn y_on_search_result_starts_highlighted_youtube_row_preserving_list_and_offset() {
    let (mut app, rx, _dir) = test_app();
    app.set_search_results(SearchResult {
      tracks: Some(Paged {
        items: vec![yt_track("first123456"), yt_track("second12345")],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app.view.search_selected_block = SearchResultBlock::SongSearch;
    app.view.search_selected_tracks_index = Some(1);

    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Video);
    assert_eq!(
      App::take_started_playback_uris(&rx),
      Some((
        vec![
          "youtube:first123456".to_string(),
          "youtube:second12345".to_string()
        ],
        Some(1)
      ))
    );
  }

  #[test]
  fn y_on_a_search_video_row_starts_the_video_list_at_that_row() {
    let (mut app, rx, _dir) = test_app();
    let page = |ids: &[&str]| {
      Some(Paged {
        items: ids.iter().map(|id| yt_track(id)).collect(),
        total: ids.len() as u32,
        ..Default::default()
      })
    };
    app.set_active_source(crate::core::source::Source::YouTube);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: page(&["songA123456"]),
      videos: page(&["clipA123456", "clipB123456"]),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app.view.search_hovered_block = SearchResultBlock::VideoSearch;
    app.view.search_selected_block = SearchResultBlock::VideoSearch;
    app.view.search_selected_videos_index = Some(1);

    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Video);
    assert_eq!(
      App::take_started_playback_uris(&rx),
      Some((
        vec![
          "youtube:clipA123456".to_string(),
          "youtube:clipB123456".to_string()
        ],
        Some(1)
      ))
    );
  }

  #[test]
  fn y_on_track_table_starts_highlighted_youtube_row_unless_already_playing() {
    let (mut app, rx, _dir) = test_app();
    app.set_track_table(
      vec![yt_track("trackA12345"), yt_track("trackB12345")],
      TrackTableContext::YouTubePlaylist,
    );
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.view.track_table_index = 1;

    // When trackB is already playing, pressing Y opens the view without restarting playback.
    app.seed_test_youtube_playback("trackB12345");
    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Video);
    assert!(App::take_started_playback_uris(&rx).is_none());

    // Going back and selecting trackA starts playback at offset 0.
    handle_app(Key::Esc, &mut app);
    app.view.track_table_index = 0;
    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(
      App::take_started_playback_uris(&rx),
      Some((
        vec![
          "youtube:trackA12345".to_string(),
          "youtube:trackB12345".to_string()
        ],
        Some(0)
      ))
    );
  }

  #[test]
  fn y_on_queue_skips_row_zero_and_uses_play_queue_item_for_youtube_rows() {
    let (mut app, rx, _dir) = test_app();
    app.push_test_native_queue_track(yt_track("queuedA1234"));
    app.push_test_native_queue_track(yt_track("queuedB1234"));
    app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue);

    // Row 0 is the now-playing header and must not advance the native queue.
    app.view.queue_selected_index = 0;
    handle_app(Key::Char('Y'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Video);
    assert!(!App::took_advance_native_queue(&rx));
    assert_eq!(app.native_queue.len(), 2);

    // Row 2 jumps to queue item 1 (dropping item 0 and advancing the native queue).
    handle_app(Key::Esc, &mut app);
    app.view.queue_selected_index = 2;
    handle_app(Key::Char('Y'), &mut app);
    assert!(App::took_advance_native_queue(&rx));
    assert_eq!(app.native_queue.len(), 1);
    assert_eq!(
      app.native_queue[0].uri.as_deref(),
      Some("youtube:queuedB1234")
    );
  }
}
