use super::common_key_events;
use crate::core::action::Action;
use crate::core::app::{
  ActiveBlock, App, DialogContext, RouteId, SourceFocus, YouTubeMusicRequest,
};
use crate::core::source::Source;
use crate::tui::event::Key;

pub fn handler(key: Key, app: &mut App) {
  match key {
    Key::Tab => {
      // Devices are Spotify Connect only, so keep focus pinned to the Source
      // list when Local is active (the Devices panel is dimmed).
      app.view.source_device_focus = if app.active_source != Source::Spotify {
        SourceFocus::Source
      } else {
        match app.view.source_device_focus {
          SourceFocus::Source => SourceFocus::Devices,
          SourceFocus::Devices => SourceFocus::Source,
        }
      };
    }
    k if common_key_events::down_event(k, &app.user_config.keys) => {
      match app.view.source_device_focus {
        SourceFocus::Source => {
          app.view.source_list_index = common_key_events::on_down_press_handler(
            Source::picker_sources(),
            Some(app.view.source_list_index),
          );
        }
        SourceFocus::Devices => {
          if let Some(p) = app.devices() {
            if let Some(selected_device_index) = app.view.selected_device_index {
              let next_index =
                common_key_events::on_down_press_handler(&p.devices, Some(selected_device_index));
              app.view.selected_device_index = Some(next_index);
            }
          }
        }
      }
    }
    k if common_key_events::up_event(k, &app.user_config.keys) => {
      match app.view.source_device_focus {
        SourceFocus::Source => {
          app.view.source_list_index = common_key_events::on_up_press_handler(
            Source::picker_sources(),
            Some(app.view.source_list_index),
          );
        }
        SourceFocus::Devices => {
          if let Some(p) = app.devices() {
            if let Some(selected_device_index) = app.view.selected_device_index {
              let next_index =
                common_key_events::on_up_press_handler(&p.devices, Some(selected_device_index));
              app.view.selected_device_index = Some(next_index);
            }
          }
        }
      }
    }
    k if common_key_events::high_event(k) => {
      if app.view.source_device_focus == SourceFocus::Devices {
        if let Some(_p) = app.devices() {
          if app.view.selected_device_index.is_some() {
            app.view.selected_device_index = Some(common_key_events::on_high_press_handler());
          }
        }
      }
    }
    k if common_key_events::low_event(k) => {
      if app.view.source_device_focus == SourceFocus::Devices {
        if let Some(p) = app.devices() {
          if app.view.selected_device_index.is_some() {
            let next_index = common_key_events::on_low_press_handler(&p.devices);
            app.view.selected_device_index = Some(next_index);
          }
        }
      }
    }
    Key::Enter => match app.view.source_device_focus {
      SourceFocus::Source => select_source(app),
      SourceFocus::Devices => transfer_to_selected_device(app),
    },
    _ => {}
  }
}

/// Commit the highlighted source as the new active source and close the picker.
/// This is browse-scope only: it never starts or stops playback.
fn select_source(app: &mut App) {
  let source = Source::picker_sources()[app.view.source_list_index];
  let was_active = app.active_source == source;
  // Picking Apple Music again reloads it: Music's library can change under us.
  // Picking Spotify again without a session retries the login.
  if !was_active
    || source == Source::AppleMusic
    || (source == Source::Spotify && !app.spotify_connected)
  {
    app.apply(Action::SelectSource(source));
    // Reset the sidebar playlist cursor to the top of the new source's list.
    app.view.selected_playlist_index = Some(0);
    if source == Source::Local {
      app.view.local_playlists_index = 0;
    }
  }

  app.set_status_message(
    app
      .strings()
      .status
      .app
      .source_selected(app.strings().sidebar.source_label(source)),
    4,
  );
  app.pop_navigation_stack();
  if cfg!(feature = "youtube-music") && source == Source::YouTubeMusic {
    offer_youtube_music_account(app, was_active);
  }
}

/// Offer the sign-in, or the channels when the user picks the signed-in source again.
fn offer_youtube_music_account(app: &mut App, was_active: bool) {
  let signed_in = app.youtube_music_account().signed_in;
  if signed_in && !was_active {
    return;
  }
  app.clear_dialog_state();
  let dialog = if signed_in {
    let channels = &app.youtube_music_account().channels;
    if channels.is_empty() {
      app.load_source_sidebar(Source::YouTubeMusic);
    } else {
      let selected = channels.iter().find(|channel| channel.selected);
      app.view.youtube_music_account_choice =
        selected.map(|channel| YouTubeMusicRequest::UseChannel {
          id: channel.id.clone(),
        });
    }
    DialogContext::YouTubeMusicAccount
  } else {
    app.view.confirm = true;
    DialogContext::YouTubeMusicSignIn
  };
  let dialog = ActiveBlock::Dialog(dialog);
  app.push_navigation_stack(RouteId::Dialog, dialog);
  // The push does nothing when another dialog lies below the picker.
  app.set_current_route_state(Some(dialog), None);
}

/// Existing behaviour: transfer Spotify playback to the highlighted device.
fn transfer_to_selected_device(app: &mut App) {
  let Some(index) = app.view.selected_device_index else {
    app.set_status_message(app.strings().status.app.no_playback_device_selected, 4);
    return;
  };

  let Some(devices) = app.devices() else {
    app.set_status_message(app.strings().status.app.no_playback_devices, 4);
    return;
  };

  let Some(device) = devices.devices.get(index) else {
    app.set_status_message(app.strings().status.app.playback_device_unavailable, 4);
    return;
  };

  let Some(device_id) = &device.id else {
    app.set_status_message(app.strings().status.app.playback_device_no_id, 4);
    return;
  };

  // Both clones end the `app.devices` borrow before the apply.
  let device_id = device_id.clone();
  let device_name = device.name.clone();
  app.set_status_message(app.strings().status.app.switching_device(&device_name), 4);
  app.apply(Action::TransferPlayback {
    device_id,
    persist: true,
  });
  app.pop_navigation_stack();
}

#[cfg(all(test, feature = "youtube-music"))]
mod tests {
  use super::*;
  use crate::core::app::{PendingPlaylistTrackRemoval, YouTubeMusicAccount};
  use crate::core::test_helpers::{
    app_on_youtube_music, youtube_music_channel, youtube_music_events, youtube_music_requests,
  };

  /// The app on Spotify, with its own state file.
  fn on_spotify(app: &mut App) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    app.state_path.replace(dir.path().join("state.yml"));
    app.set_active_source(Source::Spotify);
    dir
  }

  /// Enter on the YouTube Music row of the source picker.
  fn pick(app: &mut App) {
    app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
    app.view.source_device_focus = SourceFocus::Source;
    app.view.source_list_index = Source::picker_sources()
      .iter()
      .position(|source| *source == Source::YouTubeMusic)
      .unwrap();
    handler(Key::Enter, app);
  }

  fn dialog(app: &App) -> Option<DialogContext> {
    match app.get_current_route().active_block {
      ActiveBlock::Dialog(context) => Some(context),
      _ => None,
    }
  }

  #[test]
  fn picking_youtube_music_with_no_sign_in_asks_before_the_browser_opens() {
    let (mut app, rx) = app_on_youtube_music(false);
    let _dir = on_spotify(&mut app);
    pick(&mut app);

    assert_eq!(app.active_source, Source::YouTubeMusic);
    assert_eq!(dialog(&app), Some(DialogContext::YouTubeMusicSignIn));
    assert!(app.view.confirm);
    assert!(youtube_music_requests(&rx).is_empty());
  }

  #[test]
  fn the_sign_in_question_replaces_a_confirm_dialog_below_the_picker() {
    let (mut app, rx) = app_on_youtube_music(false);
    let _dir = on_spotify(&mut app);
    app
      .pending_playlist_track_removal
      .replace(PendingPlaylistTrackRemoval {
        playlist_id: "p1".to_string(),
        playlist_name: "Mix".to_string(),
        track_id: "t1".to_string(),
        track_name: "Song".to_string(),
        position: 0,
      });
    app.push_navigation_stack(
      RouteId::Dialog,
      ActiveBlock::Dialog(DialogContext::RemoveTrackFromPlaylistConfirm),
    );
    pick(&mut app);

    assert_eq!(dialog(&app), Some(DialogContext::YouTubeMusicSignIn));
    assert!(app.view.confirm);
    assert!(app.pending_playlist_track_removal.is_none());
    while rx.try_recv().is_ok() {}
    crate::tui::handlers::handle_app(Key::Esc, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn an_account_with_no_channels_loads_them_and_chooses_no_row() {
    let (mut app, rx) = app_on_youtube_music(true);
    let _dir = on_spotify(&mut app);
    app.set_active_source(Source::YouTubeMusic);
    while rx.try_recv().is_ok() {}
    pick(&mut app);

    assert_eq!(dialog(&app), Some(DialogContext::YouTubeMusicAccount));
    assert!(!youtube_music_events(&rx).is_empty());
    crate::tui::handlers::handle_app(Key::Enter, &mut app);
    assert!(youtube_music_requests(&rx).is_empty());
    assert_eq!(dialog(&app), Some(DialogContext::YouTubeMusicAccount));
  }

  #[test]
  fn picking_the_signed_in_youtube_music_shows_the_account_only_the_second_time() {
    let (mut app, _rx) = app_on_youtube_music(true);
    app.set_youtube_music_account(YouTubeMusicAccount {
      signed_in: true,
      signing_in: false,
      channels: vec![
        youtube_music_channel(None, "Ann", false),
        youtube_music_channel(Some("1001"), "Ann Band", true),
      ],
    });
    let _dir = on_spotify(&mut app);

    pick(&mut app);
    assert_eq!(dialog(&app), None);

    pick(&mut app);
    assert_eq!(dialog(&app), Some(DialogContext::YouTubeMusicAccount));
    assert_eq!(
      app.view.youtube_music_account_choice,
      Some(YouTubeMusicRequest::UseChannel {
        id: Some("1001".to_string())
      })
    );
  }
}
