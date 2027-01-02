use super::common_key_events;
use crate::core::action::{Action, ListTarget};
use crate::core::app::{App, TrackTable, TrackTableContext};
use crate::tui::event::Key;

pub fn handler(key: Key, app: &mut App) {
  // A row parked by an earlier key follows only that key; the paging arms below re-park.
  app.forget_pending_row_selection();
  match key {
    k if common_key_events::toward_sidebar_event(k, &app.user_config) => {
      common_key_events::focus_sidebar(app)
    }
    k if common_key_events::down_event(k, &app.user_config.keys) => {
      let current_index = app.view.track_table_index;
      let tracks_len = app.track_table.tracks.len();

      if tracks_len == 0 {
        return;
      }

      // Check if we're at the last track and there are more tracks to load
      if current_index == tracks_len - 1 {
        match &app.track_table.context {
          Some(TrackTableContext::MyPlaylists) | Some(TrackTableContext::PlaylistSearch) => {
            if app.current_playlist_has_more_tracks() {
              app.select_row_when_next_page_lands(tracks_len);
              app.apply(Action::LoadMore(ListTarget::PlaylistTracks));
              return;
            }
            app.view.track_table_index = 0;
            return;
          }
          Some(TrackTableContext::SavedTracks) => {
            if app.current_saved_tracks_has_more_tracks() {
              app.select_row_when_next_page_lands(tracks_len);
              app.apply(Action::LoadMore(ListTarget::SavedTracks));
              return;
            }
            app.view.track_table_index = 0;
            return;
          }
          _ => {}
        }
      }

      let next_index = common_key_events::on_down_press_handler(
        &app.track_table.tracks,
        Some(app.view.track_table_index),
      );
      app.view.track_table_index = next_index;
    }
    k if common_key_events::up_event(k, &app.user_config.keys) => {
      if app.track_table.tracks.is_empty() {
        return;
      }

      let next_index = common_key_events::on_up_press_handler(
        &app.track_table.tracks,
        Some(app.view.track_table_index),
      );
      app.view.track_table_index = next_index;
    }
    k if common_key_events::high_event(k) => {
      let next_index = common_key_events::on_high_press_handler();
      app.view.track_table_index = next_index;
    }
    k if common_key_events::low_event(k) => {
      let next_index = common_key_events::on_low_press_handler(&app.track_table.tracks);
      app.view.track_table_index = next_index;
    }
    Key::Enter => {
      on_enter(app);
    }
    k if k == app.user_config.keys.next_page => {
      let len = app.track_table.tracks.len();
      if len == 0 {
        return;
      }
      let target = app.view.track_table_index.saturating_add(page_step(app));
      if target >= len {
        // Past the loaded rows: stand on the last one and follow into the next page.
        match &app.track_table.context {
          Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch)
            if app.current_playlist_has_more_tracks() =>
          {
            app.view.track_table_index = len - 1;
            app.select_row_when_next_page_lands(target);
            app.apply(Action::LoadMore(ListTarget::PlaylistTracks));
            return;
          }
          Some(TrackTableContext::SavedTracks) if app.current_saved_tracks_has_more_tracks() => {
            app.view.track_table_index = len - 1;
            app.select_row_when_next_page_lands(target);
            app.apply(Action::LoadMore(ListTarget::SavedTracks));
            return;
          }
          _ => {}
        }
      }
      app.view.track_table_index = target.min(len - 1);
    }
    k if k == app.user_config.keys.previous_page => {
      app.view.track_table_index = app.view.track_table_index.saturating_sub(page_step(app));
    }
    Key::Char('w') => {
      app.apply(Action::OpenAddTrackDialog);
    }
    Key::Char('x') => {
      app.apply(Action::OpenRemoveTrackDialog);
    }
    // `handle_app` routes to `handle_escape` first, so `Esc` handling here unreachable.
    Key::Char('q') if app.is_playlist_track_filter_active() => {
      app.clear_playlist_track_filter();
    }
    Key::Char('q') if app.is_saved_track_filter_active() => {
      app.clear_saved_track_filter();
    }
    Key::Char('s') => handle_save_track_event(app),
    Key::Char('S') => play_random_song(app),
    k if k == app.user_config.keys.jump_to_end => jump_to_end(app),
    k if k == app.user_config.keys.jump_to_start => jump_to_start(app),
    //recommended song radio
    Key::Char('r') => {
      handle_recommended_tracks(app);
    }
    _ if key == app.user_config.keys.add_item_to_queue => on_queue(app),
    // Open sort menu
    Key::Char(',') => {
      super::sort_menu::open_sort_menu(app, crate::core::sort::SortContext::PlaylistTracks);
    }
    _ => {}
  }
}

fn handle_save_track_event(app: &mut App) {
  if let Some(track) = app.track_table.tracks.get(app.view.track_table_index) {
    if let Some(playable_id) = track.uri.clone() {
      app.apply(Action::ToggleSaveTrack(playable_id));
    }
  };
}

fn handle_recommended_tracks(app: &mut App) {
  if let Some(track) = app
    .track_table
    .tracks
    .get(app.view.track_table_index)
    .cloned()
  {
    app.apply(Action::RecommendFromTrack(track));
  };
}

/// Play a random track from the table's context. Offsets are computed here so
/// `apply` stays deterministic.
fn play_random_song(app: &mut App) {
  if let Some(context) = &app.track_table.context {
    match context {
      TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch => {
        let context_id = current_playlist_context_id(app);
        let track_json = current_playlist_total_tracks(app);

        // The no-id degenerate case (unreachable through normal navigation,
        // since the table only opens with an id set) is skipped rather than
        // dispatched as a bare resume with a random offset. An empty playlist
        // reports a total of 0, and `random_range(0..0)` panics, so that is
        // skipped too.
        if let (Some(uri), Some(val)) = (context_id, track_json) {
          if val == 0 {
            return;
          }
          app.apply(Action::PlayContext {
            uri,
            offset: Some(rand::random_range(0..val as usize)),
          });
        }
      }
      TrackTableContext::RecommendedTracks => {}
      TrackTableContext::SavedTracks => {
        let playable = app
          .track_table
          .tracks
          .iter()
          .filter_map(|track| track.uri.as_ref());
        let count = playable.clone().count();
        if count != 0 {
          let rand_idx = rand::random_range(0..count);
          let selected = playable
            .clone()
            .nth(rand_idx)
            .expect("counted playable URI");
          if let Some(context) = saved_tracks_collection_context(app, selected) {
            app.apply(Action::PlayTrackInContext {
              context,
              track: selected.clone(),
            });
          } else {
            app.apply(Action::PlayUris {
              uris: playable.cloned().collect(),
              offset: Some(rand_idx),
            });
          }
        }
      }
      TrackTableContext::AlbumSearch => {}
      TrackTableContext::LocalPlaylist | TrackTableContext::SubsonicPlaylist => {
        // Single-file playback: play one random track from the folder/playlist.
        // Wire shape changed with the Action conversion: this used to send the
        // track in the context slot (`StartPlayback(Some(uri), None, None)`).
        // A one-item URI list is equivalent: the local, Subsonic and YouTube
        // routers start a one-track queue at offset 0 for both shapes, and the
        // queue router clears its slot on both.
        let playable_ids: Vec<String> = app
          .track_table
          .tracks
          .iter()
          .filter_map(|track| track.uri.clone())
          .collect();
        if !playable_ids.is_empty() {
          let rand_idx = rand::random_range(0..playable_ids.len());
          app.apply(Action::PlayUris {
            uris: vec![playable_ids[rand_idx].clone()],
            offset: None,
          });
        }
      }
      TrackTableContext::AppleMusicPlaylist
      | TrackTableContext::YouTubePlaylist
      | TrackTableContext::QobuzPlaylist => {
        // Queue the whole playlist and start at a random offset, so
        // Next/Previous and auto-advance keep working within the playlist.
        // For Music the offset also names which row of a song listed twice.
        let playable_ids: Vec<String> = app
          .track_table
          .tracks
          .iter()
          // Music: never draw a track it cannot play (it would only be refused).
          .filter(|track| {
            app.track_table.context != Some(TrackTableContext::AppleMusicPlaylist)
              || track.is_playable
          })
          .filter_map(|track| track.uri.clone())
          .collect();
        if !playable_ids.is_empty() {
          let rand_idx = rand::random_range(0..playable_ids.len());
          app.apply(Action::PlayUris {
            uris: playable_ids,
            offset: Some(rand_idx),
          });
        }
      }
    }
  };
}

fn jump_to_end(app: &mut App) {
  if !app.track_table.tracks.is_empty() {
    app.view.track_table_index = app.track_table.tracks.len() - 1;
  }
}

fn on_enter(app: &mut App) {
  let TrackTable { context, tracks } = &app.track_table;
  let selected_index = &app.view.track_table_index;
  if let Some(context) = &context {
    match context {
      TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch => {
        if let Some(track) = tracks.get(*selected_index) {
          // Get the track ID to play
          let track_playable_id = track.uri.clone();
          let context_id = current_playlist_context_id(app);

          // If we have a track ID, play it directly within the context
          // This ensures the selected track plays first, even with shuffle on
          if let Some(playable_id) = track_playable_id {
            if let Some(context_uri) = context_id {
              app.apply(Action::PlayTrackInContext {
                context: context_uri,
                track: playable_id,
              });
            } else {
              // Degenerate no-id case: the same context-less event this
              // path has always sent.
              app.apply(Action::PlayUris {
                uris: vec![playable_id],
                offset: Some(0), // Play the first (and only) track in the URIs list
              });
            }
          } else if let Some(context_uri) = context_id {
            // Fallback to context playback with offset
            app.apply(Action::PlayContext {
              uri: context_uri,
              offset: app.selected_playlist_track_position(),
            });
          }
          // The no-id, no-uri degenerate case (unreachable through normal
          // navigation) is skipped rather than dispatched as a bare resume
          // with an offset.
        };
      }
      TrackTableContext::RecommendedTracks => {
        // The whole list is sent so playback can continue past the selection.
        let (uris, offset) = common_key_events::uri_playback_request(
          tracks.iter().map(|track| track.uri.clone()),
          *selected_index,
        );
        if !uris.is_empty() {
          app.apply(Action::PlayUris {
            uris,
            offset: Some(offset.unwrap_or(0)),
          });
        }
      }
      TrackTableContext::SavedTracks => {
        let Some(selected) = tracks.get(*selected_index).and_then(|row| row.uri.as_ref()) else {
          return;
        };
        if let Some(context) = saved_tracks_collection_context(app, selected) {
          app.apply(Action::PlayTrackInContext {
            context,
            track: selected.clone(),
          });
        } else if let Some((uris, offset)) = saved_tracks_playback_request(app) {
          app.apply(Action::PlayUris {
            uris,
            offset: Some(offset),
          });
        }
      }
      TrackTableContext::AlbumSearch => {}
      TrackTableContext::AppleMusicPlaylist
      | TrackTableContext::LocalPlaylist
      | TrackTableContext::SubsonicPlaylist
      | TrackTableContext::YouTubePlaylist
      | TrackTableContext::QobuzPlaylist => {
        // Queue the whole folder/playlist (in displayed order) and start at the
        // selected track, so Next/Previous/auto-advance have a queue to move
        // through. Routed to the local, subsonic or youtube player by URI
        // scheme (infra::local / infra::subsonic / infra::youtube dispatch).
        let (uris, offset) = common_key_events::uri_playback_request(
          tracks.iter().map(|track| track.uri.clone()),
          *selected_index,
        );
        if !uris.is_empty() {
          app.apply(Action::PlayUris {
            uris,
            offset: Some(offset.unwrap_or(0)),
          });
        }
      }
    }
  };
}

fn on_queue(app: &mut App) {
  // Every context except AlbumSearch holds full `TrackInfo` rows, so the queue
  // action collapses to one path: clone the selected row and hand it to the
  // native cross-source queue, which routes by URI scheme (Spotify tracks on an
  // external device still fall back to the Web-API queue). AlbumSearch rows lack
  // full track info, so it stays a no-op.
  match app.track_table.context {
    Some(TrackTableContext::AlbumSearch) | None => return,
    Some(_) => {}
  }
  if let Some(track) = app
    .track_table
    .tracks
    .get(app.view.track_table_index)
    .cloned()
  {
    app.apply(Action::QueueTrack(track));
  }
}

fn jump_to_start(app: &mut App) {
  app.view.track_table_index = 0;
}

/// Rows one `next_page`/`previous_page` press moves: half the terminal, like vim's Ctrl-D.
fn page_step(app: &App) -> usize {
  usize::from(app.view.size.height / 2).max(1)
}

/// The active playlist's `spotify:playlist:` context URI, for `StartPlayback`.
fn current_playlist_context_id(app: &App) -> Option<String> {
  app
    .current_playlist_track_table_id()
    .map(|id| crate::core::app::account_uri("playlist", &id))
}

fn current_playlist_total_tracks(app: &App) -> Option<u32> {
  app.current_playlist_track_total()
}

fn saved_tracks_collection_context(app: &App, selected: &str) -> Option<String> {
  if app.is_saved_track_filter_active() {
    return None;
  }
  if selected.starts_with("ytmusic:track:") {
    return Some(crate::core::app::YOUTUBE_MUSIC_LIKED.to_string());
  }
  if !selected.starts_with("spotify:") {
    return None;
  }
  app
    .user()
    .as_ref()
    .map(|user| user.id.as_str())
    .filter(|id| !id.is_empty())
    .map(|id| format!("spotify:user:{id}:collection"))
}

fn saved_tracks_playback_request(app: &App) -> Option<(Vec<String>, usize)> {
  let (uris, offset) = common_key_events::uri_playback_request(
    app.track_table.tracks.iter().map(|track| track.uri.clone()),
    app.view.track_table_index,
  );
  offset.map(|offset| (uris, offset))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::{ActiveBlock, PendingTrackSelection, RouteId};
  use crate::core::geometry::Viewport;
  use crate::core::pagination::Paged;
  use crate::core::plugin_api::{PlayableInfo, TrackInfo};
  use crate::core::test_helpers::{app_with_sidebar, full_track};
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use crate::tui::handlers::handle_app;
  use chrono::Utc;
  use rspotify::model::{page::Page, track::SavedTrack};
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn saved_track(id: &str, name: &str) -> SavedTrack {
    SavedTrack {
      added_at: Utc::now(),
      track: full_track(id, name),
    }
  }

  /// A Spotify playback context on some non-native device. In a slim (no
  /// streaming) build, any Spotify context reads as an external device.
  #[allow(deprecated)]
  fn external_spotify_context() -> rspotify::model::context::CurrentPlaybackContext {
    use rspotify::model::{
      context::{Actions, CurrentPlaybackContext},
      CurrentlyPlayingType, Device, DeviceType, RepeatState,
    };
    CurrentPlaybackContext {
      device: Device {
        id: Some("external-device".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Phone".to_string(),
        _type: DeviceType::Smartphone,
        volume_percent: Some(50),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: false,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing: true,
      item: None,
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    }
  }

  fn playlist_item(position: u32, id: &str, name: &str) -> (u32, PlayableInfo) {
    (
      position,
      PlayableInfo::Track(TrackInfo::from(&full_track(id, name))),
    )
  }

  fn saved_tracks_page(offset: u32, ids: &[&str], has_next: bool) -> Paged<TrackInfo> {
    saved_tracks_page_with_total(offset, ids, has_next, 4)
  }

  fn saved_tracks_page_with_total(
    offset: u32,
    ids: &[&str],
    has_next: bool,
    total: u32,
  ) -> Paged<TrackInfo> {
    let rspotify_page = Page {
      href: "https://example.com/me/tracks".to_string(),
      items: ids
        .iter()
        .enumerate()
        .map(|(index, id)| saved_track(id, &format!("Track {offset}-{index}")))
        .collect(),
      limit: ids.len() as u32,
      next: has_next.then(|| "https://example.com/me/tracks?next".to_string()),
      offset,
      previous: None,
      total,
    };
    crate::infra::network::mapping::map_page(&rspotify_page, |st| TrackInfo::from(&st.track))
  }

  fn app_with_saved_tracks() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    (app, rx)
  }

  #[test]
  fn saved_tracks_playback_request_uses_page_zero_selection() {
    let (mut app, _rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &[
        "0000000000000000000001",
        "0000000000000000000002",
        "0000000000000000000003",
      ],
      false,
    );
    app.view.track_table_index = 1;
    app.track_table.tracks = page.items.clone().into();
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.library_mut().saved_tracks.index = 0;

    let (uris, offset) = saved_tracks_playback_request(&app).unwrap();

    assert_eq!(offset, 1);
    assert_eq!(uris.len(), 3);
    assert_eq!(uris[offset], "spotify:track:0000000000000000000002");
  }

  #[test]
  fn saved_tracks_playback_request_uses_continuous_row_selection() {
    let (mut app, _rx) = app_with_saved_tracks();
    let first_page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    let second_page = saved_tracks_page(
      2,
      &["0000000000000000000003", "0000000000000000000004"],
      false,
    );
    app
      .library_mut()
      .saved_tracks
      .upsert_page_by_offset(first_page.clone());
    app
      .library_mut()
      .saved_tracks
      .upsert_page_by_offset(second_page.clone());
    app.library_mut().saved_tracks.index = 1;
    app.view.track_table_index = 3;
    app.track_table.tracks = first_page
      .items
      .iter()
      .chain(second_page.items.iter())
      .cloned()
      .collect::<Vec<_>>()
      .into();

    let (uris, offset) = saved_tracks_playback_request(&app).unwrap();

    assert_eq!(offset, 3);
    assert_eq!(uris.len(), 4);
    assert_eq!(uris[offset], "spotify:track:0000000000000000000004");
  }

  #[test]
  fn saved_tracks_queue_pushes_selected_row_to_native_queue() {
    let (mut app, rx) = app_with_saved_tracks();
    let first_page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    let second_page = saved_tracks_page(
      2,
      &["0000000000000000000003", "0000000000000000000004"],
      false,
    );
    app
      .library_mut()
      .saved_tracks
      .upsert_page_by_offset(first_page.clone());
    app
      .library_mut()
      .saved_tracks
      .upsert_page_by_offset(second_page.clone());
    app.library_mut().saved_tracks.index = 1;
    app.view.track_table_index = 3;
    app.track_table.tracks = first_page
      .items
      .iter()
      .chain(second_page.items.iter())
      .cloned()
      .collect::<Vec<_>>()
      .into();

    on_queue(&mut app);

    // With no external Spotify device active, the track lands in the native
    // queue and no Web-API AddItemToQueue is dispatched.
    assert_eq!(app.native_queue().len(), 1);
    assert_eq!(
      app.native_queue()[0].uri.as_deref(),
      Some("spotify:track:0000000000000000000004")
    );
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn saved_tracks_queue_on_external_device_dispatches_web_api_add() {
    let (mut app, rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app
      .library_mut()
      .saved_tracks
      .upsert_page_by_offset(page.clone());
    app.library_mut().saved_tracks.index = 0;
    app.view.track_table_index = 1;
    app.track_table.tracks = page.items.clone().into();
    // Simulate controlling an external Spotify Connect device: any Spotify
    // context with no native streaming device counts as external in the slim
    // build, so `z` keeps today's Web-API queue behavior.
    app.current_playback_context = Some(external_spotify_context());

    on_queue(&mut app);

    match rx.recv().unwrap() {
      IoEvent::AddItemToQueue(uri) => {
        assert_eq!(uri, "spotify:track:0000000000000000000002");
      }
      other => panic!("unexpected event: {:?}", event_name(&other)),
    }
    assert!(app.native_queue().is_empty());
  }

  #[test]
  fn random_play_in_a_music_playlist_never_draws_a_track_music_cannot_play() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let track = |id: &str, playable: bool| -> TrackInfo {
      serde_json::from_value(serde_json::json!({
        "uri": format!("applemusic:{}", id.repeat(16)),
        "name": id,
        "artists": [],
        "album": "",
        "duration_ms": 1000,
        "is_playable": playable,
      }))
      .unwrap()
    };
    // Seeded through App methods: the handler write counter scans this file.
    app.set_track_table(
      vec![track("X", false), track("A", true), track("Y", false)],
      TrackTableContext::AppleMusicPlaylist,
    );
    // A drawn unplayable track would be refused with an error and start
    // nothing; the playable one starts every time.
    for _ in 0..20 {
      handler(Key::Char('S'), &mut app);
      assert!(rx.try_recv().is_ok(), "each press starts a track");
      assert!(!app.status_message_is_error(), "no track was refused");
    }
  }

  #[test]
  fn random_play_on_an_empty_playlist_does_nothing() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    // Seeded through App methods, not field writes: the handler write counter
    // scans this whole file. The open dispatches the first page fetch.
    app.open_playlist_tracks(
      "37i9dQZF1DX4WYpdgoIcn6".to_string(),
      TrackTableContext::MyPlaylists,
    );
    assert!(rx.try_recv().is_ok(), "the open fetched its first page");
    app.playlist_track_pages.upsert_page_by_offset(Paged {
      items: vec![],
      limit: 50,
      next: None,
      offset: 0,
      previous: None,
      total: 0,
    });

    // `random_range(0..0)` panics; the guard must skip the start instead.
    handler(Key::Char('S'), &mut app);

    assert!(rx.try_recv().is_err(), "an empty playlist starts nothing");
  }

  #[test]
  fn filtered_playlist_down_wraps_without_fetching_next_page() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some("37i9dQZF1DX4WYpdgoIcn6".to_string());
    app.playlist_tracks = Some(Paged {
      items: vec![],
      limit: 2,
      next: Some("https://example.com/playlists/test/items?next".to_string()),
      offset: 0,
      previous: None,
      total: 4,
    });
    app.active_playlist_track_filter = Some("track".to_string());
    app.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ]
    .into();
    app.view.track_table_index = 1;

    handler(Key::Down, &mut app);

    assert_eq!(app.view.track_table_index, 0);
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn q_and_esc_clear_playlist_filter_and_restore_cached_rows() {
    for key in [Key::Char('q'), Key::Esc] {
      let (tx, _rx) = channel();
      let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
      let first_page = Paged {
        items: vec![
          playlist_item(0, "0000000000000000000001", "Track 1"),
          playlist_item(1, "0000000000000000000002", "Track 2"),
        ],
        limit: 2,
        next: None,
        offset: 0,
        previous: None,
        total: 2,
      };

      app.track_table.context = Some(TrackTableContext::MyPlaylists);
      app.playlist_track_table_id = Some(playlist_id);
      app.playlist_track_pages.upsert_page_by_offset(first_page);
      app.active_playlist_track_filter = Some("track 2".to_string());
      app.track_table.tracks = vec![TrackInfo::from(&full_track(
        "0000000000000000000002",
        "Track 2",
      ))]
      .into();
      app.playlist_track_positions = Some(vec![1]);

      // `Key::Esc` never reaches this block handler: `handle_app` gives it to
      // `handle_escape`, which owns the filter-clearing for Esc.
      if key == Key::Esc {
        app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
        handle_app(key, &mut app);
      } else {
        handler(key, &mut app);
      }

      assert!(app.active_playlist_track_filter.is_none());
      assert_eq!(app.track_table.tracks.len(), 2);
      assert_eq!(app.playlist_track_positions, Some(vec![0, 1]));
    }
  }

  #[test]
  fn q_and_esc_clear_the_saved_track_filter_and_restore_cached_rows() {
    for key in [Key::Char('q'), Key::Esc] {
      let (mut app, _rx) = app_with_saved_tracks();
      let page = saved_tracks_page(
        0,
        &["0000000000000000000001", "0000000000000000000002"],
        false,
      );

      app.library_mut().saved_tracks.upsert_page_by_offset(page);
      app.set_saved_tracks_to_table_continuous();
      app.apply_saved_track_search_results(
        "track 2".to_string(),
        vec![TrackInfo::from(&full_track(
          "0000000000000000000002",
          "Track 2",
        ))],
      );

      if key == Key::Esc {
        app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
        handle_app(key, &mut app);
      } else {
        handler(key, &mut app);
      }

      assert!(!app.is_saved_track_filter_active());
      assert_eq!(app.track_table.tracks.len(), 2);
      assert_eq!(app.view.track_table_index, 0);
      assert_eq!(
        app.track_table.context,
        Some(TrackTableContext::SavedTracks)
      );
    }
  }

  #[test]
  fn enter_dispatches_saved_tracks_playback_for_selected_song() {
    let (mut app, rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app.view.track_table_index = 1;
    app.track_table.tracks = page.items.clone().into();
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.library_mut().saved_tracks.index = 0;

    handler(Key::Enter, &mut app);

    match rx.recv().unwrap() {
      IoEvent::StartPlayback(None, Some(uris), Some(offset)) => {
        assert_eq!(offset, 1);
        assert_eq!(uris[offset], "spotify:track:0000000000000000000002");
      }
      other => panic!("unexpected event: {:?}", event_name(&other)),
    }
  }

  #[test]
  fn random_saved_play_ignores_rows_without_uris_and_uses_the_collection() {
    let (mut app, rx) = app_with_saved_tracks();
    crate::core::test_helpers::set_test_user(&mut app, "alice");
    let mut tracks = crate::core::test_helpers::perf_tracks(3);
    tracks[0].uri = None;
    tracks[2].uri = None;
    let selected = tracks[1].uri.clone().unwrap();
    app.set_track_table(tracks, TrackTableContext::SavedTracks);
    on_enter(&mut app);
    assert!(rx.try_recv().is_err());
    play_random_song(&mut app);
    let (context, uris, offset) = crate::core::test_helpers::recv_start_playback(&rx);
    assert_eq!(context.as_deref(), Some("spotify:user:alice:collection"));
    assert_eq!(uris, Some(vec![selected]));
    assert_eq!(offset, Some(0));
  }

  #[test]
  fn enter_dispatches_saved_tracks_collection_context_when_user_known() {
    let (mut app, rx) = app_with_saved_tracks();
    crate::core::test_helpers::set_test_user(&mut app, "alice");
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app.set_track_table(page.items.to_vec(), TrackTableContext::SavedTracks);
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    handler(Key::Down, &mut app);

    handler(Key::Enter, &mut app);

    let (context, uris, offset) = crate::core::test_helpers::recv_start_playback(&rx);
    assert_eq!(context.as_deref(), Some("spotify:user:alice:collection"));
    assert_eq!(
      uris,
      Some(vec!["spotify:track:0000000000000000000002".to_string()])
    );
    assert_eq!(offset, Some(0));
  }

  #[test]
  fn youtube_music_liked_songs_play_as_their_playlist_unless_filtered() {
    use crate::core::test_helpers::{app_on_youtube_music, recv_start_playback};
    let (mut app, rx) = app_on_youtube_music(true);
    let track = crate::core::test_helpers::youtube_music_track("song", "Song");
    let song = track.uri.clone().unwrap();
    app.set_track_table(vec![track.clone()], TrackTableContext::SavedTracks);
    for key in [Key::Enter, Key::Char('S')] {
      handler(key, &mut app);
      let (context, uris, _) = recv_start_playback(&rx);
      assert_eq!(context.as_deref(), Some("ytmusic:playlist:LM"));
      assert_eq!(uris, Some(vec![song.clone()]));
    }

    app.apply_saved_track_search_results("song".to_string(), vec![track]);
    for key in [Key::Enter, Key::Char('S')] {
      handler(key, &mut app);
      let (context, uris, _) = recv_start_playback(&rx);
      assert_eq!((context, uris), (None, Some(vec![song.clone()])));
    }
  }

  #[test]
  fn enter_on_filtered_saved_tracks_keeps_filtered_uris_even_when_user_known() {
    let (mut app, rx) = app_with_saved_tracks();
    crate::core::test_helpers::set_test_user(&mut app, "alice");
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.set_saved_tracks_to_table_continuous();
    app.apply_saved_track_search_results(
      "track 2".to_string(),
      vec![TrackInfo::from(&full_track(
        "0000000000000000000002",
        "Track 2",
      ))],
    );

    handler(Key::Enter, &mut app);

    let (context, uris, offset) = crate::core::test_helpers::recv_start_playback(&rx);
    assert_eq!(context, None);
    assert_eq!(
      uris,
      Some(vec!["spotify:track:0000000000000000000002".to_string()])
    );
    assert_eq!(offset, Some(0));
  }

  #[test]
  fn empty_track_table_down_event_does_not_panic() {
    let (mut app, _rx) = app_with_saved_tracks();
    app.replace_track_table_tracks(Vec::new());
    app.view.track_table_index = 0;

    handler(Key::Down, &mut app);

    assert_eq!(app.view.track_table_index, 0);
  }

  #[test]
  fn down_on_last_saved_track_loads_next_continuous_row() {
    let (mut app, rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    app.view.track_table_index = 1;
    app.track_table.tracks = page.items.clone().into();
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.library_mut().saved_tracks.index = 0;

    handler(Key::Down, &mut app);

    assert_eq!(
      app.pending_track_table_selection(),
      Some(PendingTrackSelection::Index(2))
    );
    match rx.recv().unwrap() {
      IoEvent::GetCurrentSavedTracks(Some(offset)) => assert_eq!(offset, 2),
      other => panic!("unexpected event: {:?}", event_name(&other)),
    }
  }

  #[test]
  fn next_page_past_the_loaded_rows_parks_the_target_and_loads_more() {
    let (mut app, rx) = app_with_saved_tracks();
    // A 20-row terminal pages by 10.
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    // Seeded through App methods and a key press, not field writes: the
    // handler write counter scans this whole file, tests included.
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.set_saved_tracks_to_table_continuous();
    handler(Key::Down, &mut app);
    assert_eq!(app.view.track_table_index, 1);
    assert!(rx.try_recv().is_err(), "a mid-list Down fetches nothing");

    handler(Key::Ctrl('d'), &mut app);

    assert_eq!(app.view.track_table_index, 1);
    assert_eq!(
      app.pending_track_table_selection(),
      Some(PendingTrackSelection::Index(11))
    );
    match rx.recv().unwrap() {
      IoEvent::GetCurrentSavedTracks(Some(offset)) => assert_eq!(offset, 2),
      other => panic!("unexpected event: {:?}", event_name(&other)),
    }

    // A short page still leaves the target out of reach: the cursor waits on the new last row.
    let short = saved_tracks_page_with_total(
      2,
      &["0000000000000000000003", "0000000000000000000004"],
      true,
      14,
    );
    app.library_mut().saved_tracks.upsert_page_by_offset(short);
    app.set_saved_tracks_to_table_continuous();

    assert_eq!(app.view.track_table_index, 3);
    assert_eq!(
      app.pending_track_table_selection(),
      Some(PendingTrackSelection::Index(11))
    );

    let ids: Vec<String> = (5..15).map(|i| format!("{i:022}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let last = saved_tracks_page_with_total(4, &ids, false, 14);
    app.library_mut().saved_tracks.upsert_page_by_offset(last);
    app.set_saved_tracks_to_table_continuous();

    assert_eq!(app.view.track_table_index, 11);
    assert_eq!(app.pending_track_table_selection(), None);
  }

  #[test]
  fn next_page_past_the_loaded_playlist_rows_parks_the_target_and_loads_more() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.open_playlist_tracks(playlist_id, TrackTableContext::MyPlaylists);
    app.playlist_track_pages.upsert_page_by_offset(Paged {
      items: vec![
        playlist_item(0, "0000000000000000000001", "Track 1"),
        playlist_item(1, "0000000000000000000002", "Track 2"),
      ],
      limit: 2,
      next: Some("https://example.com/playlists/test/items?next".to_string()),
      offset: 0,
      previous: None,
      total: 4,
    });
    app.set_playlist_tracks_to_table_continuous();
    while rx.try_recv().is_ok() {}
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };

    handler(Key::Ctrl('d'), &mut app);

    assert_eq!(app.view.track_table_index, 1);
    assert_eq!(
      app.pending_track_table_selection(),
      Some(PendingTrackSelection::Index(10))
    );
    assert!(rx.try_recv().is_ok(), "the next playlist page is fetched");
  }

  #[test]
  fn a_key_press_after_next_page_cancels_the_parked_row() {
    let (mut app, _rx) = app_with_saved_tracks();
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.set_saved_tracks_to_table_continuous();

    handler(Key::Ctrl('d'), &mut app);
    handler(Key::Ctrl('u'), &mut app);

    assert_eq!(app.view.track_table_index, 0);
    assert_eq!(app.pending_track_table_selection(), None);

    let next = saved_tracks_page(
      2,
      &["0000000000000000000003", "0000000000000000000004"],
      false,
    );
    app.library_mut().saved_tracks.upsert_page_by_offset(next);
    app.set_saved_tracks_to_table_continuous();

    assert_eq!(app.view.track_table_index, 0);
  }

  #[test]
  fn next_page_moves_the_playlist_cursor_down_half_a_screen_once_every_page_is_loaded() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.open_playlist_tracks(playlist_id, TrackTableContext::MyPlaylists);
    app.playlist_track_pages.upsert_page_by_offset(Paged {
      items: (0..30)
        .map(|i| playlist_item(i, &format!("{i:022}"), &format!("Track {i}")))
        .collect(),
      limit: 30,
      next: None,
      offset: 0,
      previous: None,
      total: 30,
    });
    app.set_playlist_tracks_to_table_continuous();
    while rx.try_recv().is_ok() {}
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };

    for expected in [10, 20, 29, 29] {
      handler(Key::Ctrl('d'), &mut app);
      assert_eq!(app.view.track_table_index, expected);
    }
    assert!(
      rx.try_recv().is_err(),
      "every page is loaded, nothing to fetch"
    );
  }

  #[test]
  fn previous_page_moves_the_cursor_up_half_a_screen_instead_of_to_the_top() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.set_track_table(
      (0..30)
        .map(|i| TrackInfo::from(&full_track(&format!("{i:022}"), &format!("Track {i}"))))
        .collect(),
      TrackTableContext::LocalPlaylist,
    );
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };
    app.view.track_table_index = 25;

    for expected in [15, 5, 0] {
      handler(Key::Ctrl('u'), &mut app);
      assert_eq!(app.view.track_table_index, expected);
    }
    // A table with no pagination pages down too.
    handler(Key::Ctrl('d'), &mut app);
    assert_eq!(app.view.track_table_index, 10);
  }

  #[test]
  fn down_on_absolute_last_saved_track_wraps_to_start() {
    let (mut app, rx) = app_with_saved_tracks();
    let page = saved_tracks_page_with_total(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
      2,
    );
    app.view.track_table_index = 1;
    app.track_table.tracks = page.items.clone().into();
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.library_mut().saved_tracks.index = 0;

    handler(Key::Down, &mut app);

    assert_eq!(app.view.track_table_index, 0);
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn up_on_first_saved_tracks_row_wraps_to_last_loaded_track() {
    let (mut app, _rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    app.view.track_table_index = 0;
    app.track_table.tracks = page.items.clone().into();
    app.library_mut().saved_tracks.upsert_page_by_offset(page);
    app.library_mut().saved_tracks.index = 0;

    handler(Key::Up, &mut app);

    assert_eq!(app.view.track_table_index, 1);
  }

  #[test]
  fn up_on_first_playlist_row_wraps_to_last_loaded_track() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ]
    .into();
    app.view.track_table_index = 0;
    app.playlist_offset = 0;

    handler(Key::Up, &mut app);

    assert_eq!(app.view.track_table_index, 1);
  }

  #[test]
  fn saved_tracks_playback_request_ignores_duplicate_page_offsets() {
    let (mut app, _rx) = app_with_saved_tracks();
    let page = saved_tracks_page(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app.library_mut().saved_tracks.add_pages(page.clone());
    app.library_mut().saved_tracks.add_pages(page);
    app.library_mut().saved_tracks.index = 0;
    app.view.track_table_index = 1;
    app.track_table.tracks = app.library().saved_tracks.pages[0].items.clone().into();

    let (uris, offset) = saved_tracks_playback_request(&app).unwrap();

    assert_eq!(offset, 1);
    assert_eq!(uris.len(), 2);
    assert_eq!(uris[offset], "spotify:track:0000000000000000000002");
  }

  fn event_name(event: &IoEvent) -> &'static str {
    match event {
      IoEvent::StartPlayback(_, _, _) => "StartPlayback",
      _ => "other",
    }
  }

  // This applies to any content window
  #[test]
  fn with_the_sidebar_on_the_right_the_right_key_leaves_the_track_table() {
    let mut app = app_with_sidebar("right");
    app.set_current_route_state(Some(ActiveBlock::TrackTable), Some(ActiveBlock::TrackTable));

    handler(Key::Left, &mut app);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::TrackTable
    );

    handler(Key::Right, &mut app);
    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::Empty);
    assert_eq!(current_route.hovered_block, ActiveBlock::Library);
  }
}
