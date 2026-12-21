use super::requests::is_rate_limited_error;
use super::{ids, IoEvent, Network};
use crate::core::app::{
  ActiveBlock, BrowseCategory, BrowsePage, DiscoverShelf, LockLibrary, RouteId, UserInfo,
};
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use anyhow::anyhow;

use crate::infra::network::mapping::map_cursor_page;
use rspotify::model::{
  device::DevicePayload, page::CursorBasedPage, playing::PlayHistory, user::PrivateUser,
};
#[cfg(feature = "streaming")]
use rspotify::model::{enums::DeviceType, Device};
use rspotify::prelude::*;
use serde::Deserialize;

/// The profile as `App` keeps it.
fn user_info(user: PrivateUser) -> UserInfo {
  // `PrivateUser::country` is deprecated upstream but still the only
  // market signal available; mirror the existing read in `get_user_country`.
  #[allow(deprecated)]
  let country = user.country.map(|c| <&'static str>::from(c).to_string());
  UserInfo {
    id: user.id.id().to_string(),
    display_name: user.display_name,
    // Store the ISO 3166-1 alpha-2 code as a plain string so no rspotify
    // type leaks into App state; `App::get_user_country` re-derives it.
    country,
  }
}

impl Network {
  /// Loads the profile when `App` has none yet, and reports no failure.
  ///
  /// A frontend loads it at startup, the CLI never does. Without it a 403
  /// playlist cannot be classified as another user's, so the librespot
  /// fallback would never run. A failed load only leaves that classification
  /// `Unknown`, the same as before, so it must not fail the caller.
  ///
  /// The CLI's synchronous path, like `resolve_liked_state_now`: not an
  /// `IoEvent`, so it skips the pump's lanes and auth gate (the CLI requires a
  /// session before it gets here) and keeps only the shared funnel. A
  /// frontend loads the profile through `IoEvent::GetUser` instead.
  pub(super) async fn ensure_user_loaded(&self) {
    if self
      .app
      .lock_library(Source::Spotify)
      .await
      .user()
      .is_some()
    {
      return;
    }
    match self.spotify_get_typed::<PrivateUser>("me", &[]).await {
      Ok(user) => *self.app.lock_library(Source::Spotify).await.user_mut() = Some(user_info(user)),
      Err(error) => log::debug!("profile unavailable for playlist access checks: {error}"),
    }
  }
}

/// The router's `views/made-for-x` answer.
#[derive(Deserialize)]
struct MadeForYou {
  sections: Vec<DiscoverShelf>,
}

/// The router's `browse/categories` answer.
#[derive(Deserialize)]
struct BrowseCategories {
  categories: Vec<BrowseCategory>,
}

#[cfg(feature = "streaming")]
fn include_native_streaming_device(
  app: &crate::core::app::App,
  parked_device_name: &str,
  payload: &mut DevicePayload,
) {
  let parked = app.native_backend_parked();
  let (device_name, device_id, is_active, volume_percent) = match app.streaming_player.as_ref() {
    Some(player) if player.is_available() => (
      player.device_name(),
      app
        .native_device_id
        .clone()
        .unwrap_or_else(|| player.device_id()),
      app.is_streaming_active,
      player.get_volume(),
    ),
    // A parked backend keeps its row: Enter on it is the rebuild.
    None if parked => {
      let Some(device_id) = app.native_device_id.clone() else {
        return;
      };
      (
        parked_device_name,
        device_id,
        false,
        app.runtime_state.volume_percent,
      )
    }
    _ => return,
  };

  // Match by id first: another device can carry the same name. Only a live
  // backend falls back to the name, for a row that has no id yet.
  let position = payload
    .devices
    .iter()
    .position(|device| device.id.as_deref() == Some(device_id.as_str()))
    .or_else(|| {
      if parked {
        return None;
      }
      payload
        .devices
        .iter()
        .position(|device| device.name.eq_ignore_ascii_case(device_name))
    });
  if let Some(device) = position.map(|index| &mut payload.devices[index]) {
    if parked {
      device.is_active = false;
    } else if device.id.is_none() {
      device.id = Some(device_id);
    }
    return;
  }

  payload.devices.push(Device {
    id: Some(device_id),
    is_active,
    is_private_session: false,
    is_restricted: false,
    name: device_name.to_string(),
    _type: DeviceType::Computer,
    volume_percent: Some(volume_percent.into()),
  });
}

pub trait UserNetwork {
  async fn get_user(&mut self);
  /// `navigate: false` refreshes the device list without opening the device
  /// picker (used by plugin data reads).
  async fn get_devices(&mut self, navigate: bool);
  async fn get_made_for_you(&mut self);
  async fn get_browse_categories(&mut self);
  async fn get_browse_page(&mut self, uri: String, generation: u64);
  /// `navigate: false` refreshes the data without opening the screen (used by
  /// plugin data reads).
  #[allow(dead_code)]
  async fn get_recently_played(&mut self, navigate: bool);
}

impl UserNetwork for Network {
  async fn get_user(&mut self) {
    match self.spotify_get_typed::<PrivateUser>("me", &[]).await {
      Ok(user) => {
        *self.app.lock_library(Source::Spotify).await.user_mut() = Some(user_info(user));
      }
      Err(e) => {
        let err = anyhow!(e);
        if is_rate_limited_error(&err) {
          let mut app = self.app.lock_library(Source::Spotify).await;
          let strings = app.strings();
          app.set_status_message(strings.status.infra.spotify_profile_retry, 6);
          return;
        }
        self.handle_error(err).await;
      }
    }
  }

  async fn get_devices(&mut self, navigate: bool) {
    match self
      .spotify_get_typed::<DevicePayload>("me/player/devices", &[])
      .await
    {
      Ok(result) => {
        let mut app = self.app.lock_library(Source::Spotify).await;
        if navigate {
          app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
        }

        #[cfg(feature = "streaming")]
        let mut result = result;
        #[cfg(feature = "streaming")]
        {
          let recovering = app.request_native_streaming_recovery_if_disconnected(true);
          if !recovering {
            let device_name = app.user_config.behavior.streaming_device_name.clone();
            include_native_streaming_device(&app, &device_name, &mut result);
          }
        }

        app.view.selected_device_index = if result.devices.is_empty() {
          None
        } else {
          app
            .view
            .selected_device_index
            .filter(|index| *index < result.devices.len())
            .or(Some(0))
        };
        app.set_devices(result);
        app
          .plugin_data_generations
          .bump(crate::core::app::PluginDataKind::Devices);
      }
      Err(e) => {
        self.handle_error(anyhow!(e)).await;
      }
    }
  }

  async fn get_made_for_you(&mut self) {
    let result = self
      .spotify_get_typed::<MadeForYou>("views/made-for-x", &[])
      .await;
    self
      .finish_made_for_you(result.map(|page| page.sections))
      .await;
  }

  async fn get_browse_categories(&mut self) {
    let result = self
      .spotify_get_typed::<BrowseCategories>("browse/categories", &[])
      .await;
    let mut app = self.app.lock_library(Source::Spotify).await;
    match result {
      Ok(answer) => app.end_browse_categories_fetch(Some(answer.categories)),
      Err(error) => {
        app.end_browse_categories_fetch(None);
        self.handle_error_with_app(&mut app, error);
      }
    }
  }

  async fn get_browse_page(&mut self, uri: String, generation: u64) {
    // Rapid navigation can replace a page while it waits on the worker.
    // Skip the request entirely, and still check again when it lands.
    if !self
      .app
      .lock_library(Source::Spotify)
      .await
      .browse_page_is_current(generation)
    {
      return;
    }
    let id = uri.strip_prefix("spotify:page:").unwrap_or(&uri);
    let result = self
      .spotify_get_typed::<BrowsePage>(&format!("browse/pages/{id}"), &[])
      .await;
    let mut app = self.app.lock_library(Source::Spotify).await;
    match result {
      Ok(page) => {
        app.end_browse_page_fetch(generation, Some(page));
      }
      Err(error) => {
        if app.end_browse_page_fetch(generation, None) {
          self.handle_error_with_app(&mut app, error);
        }
      }
    }
  }

  async fn get_recently_played(&mut self, navigate: bool) {
    let limit = self.large_search_limit;
    let read = self
      .app
      .lock_library(Source::Spotify)
      .await
      .begin_recently_played_read();
    match self
      .spotify_get_typed::<CursorBasedPage<PlayHistory>>(
        "me/player/recently-played",
        &[("limit", limit.to_string())],
      )
      .await
    {
      Ok(recently_played) => {
        let domain_page = map_cursor_page(&recently_played, |ph| TrackInfo::from(&ph.track));
        let mut app = self.app.lock_library(Source::Spotify).await;
        // A newer read already wrote the history; an opened page still opens.
        if !app.land_recently_played_read(read) {
          if navigate {
            app.push_navigation_stack(RouteId::RecentlyPlayed, ActiveBlock::RecentlyPlayed);
          }
          return;
        }
        // Check if these tracks are liked.
        let track_check =
          ids::track_check_ids(recently_played.items.iter().map(|ph| ph.track.id.as_ref()));
        if !track_check.is_empty() {
          app.dispatch(IoEvent::CurrentUserSavedTracksContains(track_check));
        }
        app.recently_played = Some(domain_page);
        app.set_last_played_context(
          recently_played
            .items
            .first()
            .and_then(|played| played.context.as_ref())
            .map(|context| context.uri.clone()),
        );
        app.set_last_played_album(
          recently_played
            .items
            .first()
            .and_then(|played| played.track.album.id.as_ref())
            .map(|id| id.uri()),
        );
        app.sort_recently_played_items();
        app.bump_display(crate::core::app::DisplayDomain::RecentlyPlayed);
        app
          .plugin_data_generations
          .bump(crate::core::app::PluginDataKind::RecentlyPlayed);
        if navigate {
          app.push_navigation_stack(RouteId::RecentlyPlayed, ActiveBlock::RecentlyPlayed);
        }
      }
      Err(e) => {
        let mut app = self.app.lock_library(Source::Spotify).await;
        if !app.recently_played_read_is_stale(read) {
          self.handle_error_with_app(&mut app, anyhow!(e));
        }
      }
    }
  }
}

#[cfg(all(test, feature = "streaming"))]
mod tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  #[test]
  fn a_parked_backend_keeps_its_row_in_the_device_list() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.seed_native_parked();
    app.native_device_id = Some("native-device".to_string());
    let mut payload = DevicePayload { devices: vec![] };

    include_native_streaming_device(&app, "spotatui", &mut payload);

    assert_eq!(payload.devices.len(), 1);
    let row = &payload.devices[0];
    assert_eq!(row.id.as_deref(), Some("native-device"));
    assert_eq!(row.name, "spotatui");
    assert!(!row.is_active);
  }

  #[test]
  fn a_parked_row_matches_by_id_not_by_name() {
    let device = |id: &str| Device {
      id: Some(id.to_string()),
      is_active: true,
      is_private_session: false,
      is_restricted: false,
      name: "spotatui".to_string(),
      _type: DeviceType::Computer,
      volume_percent: Some(50),
    };
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.seed_native_parked();
    app.native_device_id = Some("native-device".to_string());

    // Another computer with the same device name.
    let mut payload = DevicePayload {
      devices: vec![device("other-computer")],
    };
    include_native_streaming_device(&app, "spotatui", &mut payload);
    assert_eq!(payload.devices.len(), 2);
    assert_eq!(payload.devices[1].id.as_deref(), Some("native-device"));

    // Spotify still lists the parked device as active.
    let mut payload = DevicePayload {
      devices: vec![device("native-device")],
    };
    include_native_streaming_device(&app, "spotatui", &mut payload);
    assert_eq!(payload.devices.len(), 1);
    assert!(!payload.devices[0].is_active);
  }
}

impl Network {
  /// Complete the fetch through the same pump/CLI error policy as other requests.
  pub(super) async fn finish_made_for_you(&mut self, result: anyhow::Result<Vec<DiscoverShelf>>) {
    match result {
      Ok(shelves) => self
        .app
        .lock_library(Source::Spotify)
        .await
        .end_discover_fetch(Some(shelves)),
      Err(error) => {
        self
          .app
          .lock_library(Source::Spotify)
          .await
          .end_discover_fetch(None);
        self.handle_error(error).await;
      }
    }
  }
}
