use super::ids::PlaybackContext;
use super::requests::{is_not_found_error, is_transient_network_error};
use super::{IoEvent, Network};
use crate::core::app::{
  App, PlaybackOwner, SpotifyControl, SpotifyControlRequest, SpotifySeekCommand, SpotifySeekItem,
  SpotifySeekRequest,
};
#[cfg(feature = "streaming")]
use crate::core::app::{NativePlaybackOrigin, NativePlaybackRecoverySnapshot, PluginDataKind};
#[cfg(feature = "streaming")]
use crate::infra::player::{select_native, PlaybackBackend};
use anyhow::anyhow;
use chrono::TimeDelta;
use log::{info, warn};
use reqwest::Method;
#[cfg(feature = "streaming")]
use rspotify::model::device::DevicePayload;
use rspotify::model::{
  context::{CurrentPlaybackContext, CurrentUserQueue},
  enums::RepeatState,
  idtypes::PlayableId,
  PlayableItem,
};
use rspotify::prelude::*;
use serde_json::{json, Value};
#[cfg(feature = "streaming")]
use std::time::Duration;
use std::time::Instant;

#[cfg(feature = "streaming")]
use librespot_connect::{
  LoadContextOptions, LoadRequest, LoadRequestOptions, Options as LoadOptions, PlayingTrack,
};
use std::sync::Arc;

const MAX_API_PLAYBACK_URIS: usize = 100;

#[cfg(feature = "soloist")]
const SOLOIST_SEEK_WRITE_TIMEOUT: Duration = Duration::from_secs(3);

/// Playback polls that must fail 401 back-to-back before the full-screen error
/// route is shown. Below the threshold the poll simply tries again on its next
/// tick, which is what actually recovers the intermittent player-service 401s
/// of issue #395 (users were pressing Esc and finding playback untouched).
const MAX_CONSECUTIVE_PLAYBACK_AUTH_FAILURES: u8 = 4;

#[cfg(feature = "streaming")]
const MAX_NATIVE_IDLE_RECOVERY_ATTEMPTS: u8 = 2;

#[cfg(feature = "streaming")]
const NATIVE_IDLE_RECOVERY_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Context a start inherits from the command that queued it.
pub(crate) enum StartPlaybackCarry {
  #[cfg(feature = "streaming")]
  Replay(crate::core::app::StartPlaybackRequest),
  IdleResume(Arc<SpotifyControlRequest>),
}

pub(crate) trait PlaybackNetwork {
  /// Refresh the cached state and return any read failure, including failures
  /// a background poll handles by showing a retry status.
  async fn get_current_playback(&mut self) -> anyhow::Result<()>;
  async fn start_playback(
    &mut self,
    context_id: Option<PlaybackContext>,
    uris: Option<Vec<PlayableId<'static>>>,
    offset: Option<usize>,
    carried: Option<StartPlaybackCarry>,
  );
  #[cfg(feature = "streaming")]
  async fn restore_native_playback(&mut self, generation: u64, yield_to_external_playback: bool);
  async fn pause_playback(&mut self);
  async fn next_track(&mut self) -> bool;
  async fn previous_track(&mut self);
  async fn force_previous_track(&mut self);
  async fn seek(&mut self, position_ms: u32) -> bool;
  async fn shuffle(&mut self, shuffle_state: bool);
  async fn repeat(&mut self, repeat_state: RepeatState);
  async fn change_volume(&mut self, volume: u8);
  async fn transfert_playback_to_device(&mut self, device_id: String, persist_device_id: bool);
  #[cfg(feature = "streaming")]
  async fn auto_select_streaming_device(
    &mut self,
    device_name: String,
    persist_device_id: bool,
    yield_to_external_playback: bool,
  );
  async fn ensure_playback_continues(&mut self, previous_track_id: String);
  /// Resume a native-Spotify context suspended under the native queue, targeting
  /// the resume track via an offset URI. Falls back to playing just the track
  /// when there is no context, and to a "Queue finished" status when neither is
  /// known.
  async fn resume_spotify_context(
    &mut self,
    context_uri: Option<String>,
    resume_track_uri: Option<String>,
  );
  #[allow(dead_code)]
  async fn add_item_to_queue(&mut self, item: PlayableId<'static>);
  async fn get_queue(&mut self);
  /// Fetch, decode and store the current track's cover art (off the `App` lock).
  #[cfg(feature = "art-decode")]
  async fn fetch_cover_art(&mut self, request: crate::core::art::CoverArtRequest);
}

fn trim_api_playback_uris(
  track_uris: Vec<PlayableId<'static>>,
  offset: Option<usize>,
) -> (Vec<PlayableId<'static>>, Option<usize>) {
  if track_uris.len() <= MAX_API_PLAYBACK_URIS {
    return (track_uris, offset);
  }

  let selected_index = offset.unwrap_or(0).min(track_uris.len().saturating_sub(1));
  let preferred_history = MAX_API_PLAYBACK_URIS / 5;
  let mut start = selected_index.saturating_sub(preferred_history);
  let end = (start + MAX_API_PLAYBACK_URIS).min(track_uris.len());

  if end - start < MAX_API_PLAYBACK_URIS {
    start = end.saturating_sub(MAX_API_PLAYBACK_URIS);
  }

  // Spotify rejects oversized URI payloads, so URI-list playback is capped
  // to a window that still contains the selected track.
  let trimmed_uris = track_uris[start..end]
    .iter()
    .map(PlayableId::clone_static)
    .collect::<Vec<_>>();

  (trimmed_uris, Some(selected_index - start))
}

fn api_playback_offset_json(
  context_uris: Option<&[PlayableId<'static>]>,
  offset: Option<usize>,
) -> Option<Value> {
  if let Some(first_uri) = context_uris.and_then(|uris| uris.first()) {
    return Some(json!({ "uri": first_uri.uri() }));
  }

  offset.map(|index| json!({ "position": index }))
}

fn api_playback_body(
  context_id: Option<&PlaybackContext>,
  uris: Option<&[PlayableId<'static>]>,
  offset: Option<usize>,
) -> Option<Value> {
  match (context_id, uris) {
    (Some(context), track_uris) => {
      let mut body = json!({ "context_uri": context.uri() });
      if let Some(offset) = api_playback_offset_json(track_uris, offset) {
        body["offset"] = offset;
      }
      Some(body)
    }
    (None, Some(track_uris)) => {
      let mut body = json!({
        "uris": track_uris.iter().map(|uri| uri.uri()).collect::<Vec<_>>()
      });
      if let Some(offset) = api_playback_offset_json(None, offset) {
        body["offset"] = offset;
      }
      Some(body)
    }
    (None, None) => None,
  }
}

fn playable_item_id(item: &PlayableItem) -> Option<String> {
  match item {
    PlayableItem::Track(track) => track.id.as_ref().map(|id| id.id().to_string()),
    PlayableItem::Episode(episode) => Some(episode.id.id().to_string()),
    PlayableItem::Unknown(_) => None,
  }
}

fn playable_item_name(item: &PlayableItem) -> Option<&str> {
  match item {
    PlayableItem::Track(track) => Some(&track.name),
    PlayableItem::Episode(episode) => Some(&episode.name),
    PlayableItem::Unknown(_) => None,
  }
}

fn spotify_item_identity(value: &str) -> &str {
  value.rsplit(':').next().unwrap_or(value)
}

#[cfg(feature = "streaming")]
#[derive(Debug, PartialEq, Eq)]
enum NativePlaybackRoute {
  ContextApi { device_id: String },
  NativeLoad,
}

#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug, Default)]
struct NativeActivationContext {
  player_connected: bool,
  current_device_id_present: bool,
  current_device_is_confirmed_native: bool,
  current_device_name_matches_native: bool,
  native_has_fresh_activity: bool,
  saved_device_matches_native: bool,
  saved_external_confirmed_available: bool,
}

#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeDevicePreferenceUpdate {
  Persist,
  KeepExistingPreference,
}

#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum NativeIdleRecoveryPhase {
  #[default]
  Armed,
  Idle {
    attempts: u8,
    last_attempt: Instant,
  },
}

#[cfg(feature = "streaming")]
#[derive(Debug, Default)]
pub(super) struct NativeIdleRecoveryState {
  player_instance: Option<usize>,
  phase: NativeIdleRecoveryPhase,
}

#[cfg(feature = "streaming")]
fn native_player_instance(player: &Arc<crate::infra::player::StreamingPlayer>) -> usize {
  Arc::as_ptr(player) as usize
}

#[cfg(feature = "streaming")]
impl NativeIdleRecoveryState {
  fn observe_player_instance(&mut self, player_instance: Option<usize>) {
    if self.player_instance != player_instance {
      self.player_instance = player_instance;
      self.phase = NativeIdleRecoveryPhase::Armed;
    }
  }

  fn should_attempt_idle_recovery(&mut self, now: Instant) -> bool {
    match self.phase {
      NativeIdleRecoveryPhase::Armed => {
        self.phase = NativeIdleRecoveryPhase::Idle {
          attempts: 1,
          last_attempt: now,
        };
        true
      }
      NativeIdleRecoveryPhase::Idle {
        attempts,
        last_attempt,
      } if attempts < MAX_NATIVE_IDLE_RECOVERY_ATTEMPTS
        && now.duration_since(last_attempt) >= NATIVE_IDLE_RECOVERY_RETRY_INTERVAL =>
      {
        self.phase = NativeIdleRecoveryPhase::Idle {
          attempts: attempts + 1,
          last_attempt: now,
        };
        true
      }
      NativeIdleRecoveryPhase::Idle { .. } => false,
    }
  }

  fn settle_current_episode(&mut self, instance: usize, now: Instant) {
    // Activation can precede the first poll that sees this player.
    self.player_instance = Some(instance);
    self.phase = NativeIdleRecoveryPhase::Idle {
      attempts: MAX_NATIVE_IDLE_RECOVERY_ATTEMPTS,
      last_attempt: now,
    };
  }
}

#[cfg(feature = "streaming")]
fn should_activate_native_for_playback(context: NativeActivationContext) -> bool {
  if !context.player_connected {
    return false;
  }

  let current_device_is_stale_native_name =
    context.current_device_name_matches_native && !context.native_has_fresh_activity;
  let current_device_is_usable_external = context.current_device_id_present
    && !context.current_device_is_confirmed_native
    && !current_device_is_stale_native_name;

  if current_device_is_usable_external {
    return false;
  }

  if context.saved_device_matches_native {
    return true;
  }

  !context.saved_external_confirmed_available
}

#[cfg(feature = "streaming")]
fn should_yield_native_recovery(
  yield_to_external_playback: bool,
  current_is_playing: bool,
  current_device_id: Option<&str>,
  native_device_id: &str,
) -> bool {
  yield_to_external_playback && current_is_playing && current_device_id != Some(native_device_id)
}

#[cfg(feature = "streaming")]
fn clear_native_recovery_intent_for_external_playback(app: &mut App) {
  app.is_streaming_active = false;
  app.native_activation_pending = false;
  app.last_device_activation = None;
  app.clear_native_playback_recovery();
  if app.queue_now_is_spotify() {
    app.queue_now = None;
    app.spotify_queue_guard_reloads = 0;
  }
}

#[cfg(feature = "streaming")]
fn native_device_preference_update(
  saved_device_id: Option<&str>,
  explicit_persist: bool,
  saved_device_matches_native: bool,
) -> NativeDevicePreferenceUpdate {
  if explicit_persist || saved_device_id.is_none() || saved_device_matches_native {
    NativeDevicePreferenceUpdate::Persist
  } else {
    NativeDevicePreferenceUpdate::KeepExistingPreference
  }
}

#[cfg(feature = "streaming")]
fn native_idle_device_preference_update(
  saved_device_id: Option<&str>,
  saved_device_matches_native: bool,
) -> Option<NativeDevicePreferenceUpdate> {
  let update = native_device_preference_update(saved_device_id, false, saved_device_matches_native);
  (update != NativeDevicePreferenceUpdate::KeepExistingPreference).then_some(update)
}

#[cfg(feature = "streaming")]
fn saved_device_matches_native_player(
  saved_device_id: Option<&str>,
  native_device_id: Option<&str>,
  devices: Option<&DevicePayload>,
  native_device_name: &str,
) -> bool {
  saved_device_id.is_some_and(|saved| {
    native_device_id == Some(saved)
      || devices.is_some_and(|payload| {
        payload.devices.iter().any(|device| {
          device.id.as_deref() == Some(saved)
            && device.name.eq_ignore_ascii_case(native_device_name)
        })
      })
  })
}

#[cfg(feature = "streaming")]
fn persist_native_device_id_if_needed(
  app: &mut App,
  native_device_id: &str,
  update: NativeDevicePreferenceUpdate,
) {
  if update == NativeDevicePreferenceUpdate::KeepExistingPreference {
    return;
  }

  if app.saved_spotify_device_id().as_deref() == Some(native_device_id) {
    return;
  }

  app.remember_spotify_device(native_device_id);
}

#[cfg(feature = "streaming")]
#[derive(Debug, PartialEq, Eq)]
enum IdlePollAction {
  /// Another device took playback over: leave the app state alone (#693).
  LeaveHandedOff,
  Register,
  Reclaim,
}

#[cfg(feature = "streaming")]
fn idle_poll_action(
  handed_off: bool,
  recovery: &mut NativeIdleRecoveryState,
  now: Instant,
) -> IdlePollAction {
  if handed_off {
    IdlePollAction::LeaveHandedOff
  } else if recovery.should_attempt_idle_recovery(now) {
    IdlePollAction::Reclaim
  } else {
    IdlePollAction::Register
  }
}

/// A paused external device keeps the resume, like Enter does (#693).
#[cfg(feature = "streaming")]
fn handoff_resume_may_pull_back(cached_device_id: Option<&str>, native_device_id: &str) -> bool {
  cached_device_id.is_none_or(|id| id.is_empty() || id == native_device_id)
}

#[cfg(feature = "streaming")]
enum NativeHandoffResume {
  Continue,
  Yield,
  Sent,
}

#[cfg(feature = "streaming")]
async fn try_native_handoff_resume(
  network: &Network,
  native_device_id: &str,
  idle_resume: Option<&Arc<SpotifyControlRequest>>,
  transfer_and_play: impl FnOnce(&App) -> bool,
) -> NativeHandoffResume {
  let can_pull_back = |app: &App| {
    handoff_resume_may_pull_back(app.cached_playback_device_id(), native_device_id)
      && app.native_handoff_resume_pending()
  };
  let mut app = network.app.lock().await;
  if !can_pull_back(&app) {
    return NativeHandoffResume::Continue;
  }
  if let Some(request) = idle_resume {
    drop(app);
    let Some(checked) = recheck_idle_resume_for_native(network, request).await else {
      return NativeHandoffResume::Yield;
    };
    app = checked;
  }
  if !can_pull_back(&app) || !transfer_and_play(&app) {
    return NativeHandoffResume::Continue;
  }
  info!("resume after handoff: transferring the last playback here");
  // No idle reclaim later; the poll marks the device active once the transfer lands.
  app.mark_native_handoff_resume_sent();
  app.native_device_id = Some(native_device_id.to_string());
  let strings = app.strings();
  app.set_status_message(strings.status.infra.native_resuming, 4);
  app.dispatch(IoEvent::GetCurrentPlayback);
  NativeHandoffResume::Sent
}

#[cfg(feature = "streaming")]
fn reconcile_native_idle_device_if_preferred(
  app: &mut App,
  player: &crate::infra::player::StreamingPlayer,
  recovery: &mut NativeIdleRecoveryState,
) {
  if !player.is_connected() || !app.native_should_drive() {
    return;
  }

  let native_device_id = player.device_id();
  let saved_device_id = app.saved_spotify_device_id();
  let saved_device_matches_native = saved_device_matches_native_player(
    saved_device_id.as_deref(),
    Some(&native_device_id),
    app.devices(),
    player.device_name(),
  );
  let Some(native_preference_update) =
    native_idle_device_preference_update(saved_device_id.as_deref(), saved_device_matches_native)
  else {
    return;
  };

  let now = Instant::now();
  match idle_poll_action(app.native_handed_off(), recovery, now) {
    IdlePollAction::LeaveHandedOff => {
      log::debug!("idle playback poll: native device was handed off; not reclaiming playback");
      return;
    }
    IdlePollAction::Reclaim => {
      #[cfg(target_os = "ios")]
      let resumed = app.user_config.behavior.startup_behavior
        == crate::core::user_config::StartupBehavior::Continue
        && app.native_context_should_drive()
        && app.pending_start_playback.is_none()
        && app
          .streaming_player
          .as_ref()
          .is_some_and(|active| std::ptr::eq(active.as_ref(), player))
        && player.resume_interrupted_track();
      #[cfg(not(target_os = "ios"))]
      let resumed = false;
      if resumed {
        info!("idle playback poll: restoring the interrupted iOS track and position");
      } else {
        info!("idle playback poll: transferring playback to the native device");
        player.transfer_idle();
        player.activate();
      }
      app.last_device_activation = Some(now);
    }
    IdlePollAction::Register => {}
  }

  app.mark_native_streaming_device_available(
    native_device_id.clone(),
    player.device_name().to_string(),
    player.get_volume(),
  );
  persist_native_device_id_if_needed(app, &native_device_id, native_preference_update);
}

#[cfg(feature = "streaming")]
fn spotify_payload_confirms_native_device(payload: &DevicePayload, native_device_id: &str) -> bool {
  payload
    .devices
    .iter()
    .any(|device| device.id.as_deref() == Some(native_device_id))
}

/// Direct Spirc commands queue during registration. Only a remote resume
/// and the device picker need the device to be visible to Connect first.
#[cfg(feature = "streaming")]
async fn wait_for_native_registration(device_id: &str) {
  if let Some(observer) = crate::infra::spotify::session::current_observer() {
    observer
      .wait_for_device(device_id, Duration::from_millis(400))
      .await;
  }
}

fn is_no_active_device_error(e: &anyhow::Error) -> bool {
  let text = e.to_string().to_ascii_lowercase();
  text.contains("no_active_device") || text.contains("no active device")
}

/// A decoded source (or a decoded queue item) owns the sink: every Spotify
/// transport call is refused, since the paused librespot and the Web API
/// device are both the wrong player. A queued Spotify track keeps Native.
async fn decoded_source_owns_playback(network: &Network) -> bool {
  let refused = network.app.lock().await.active_decoded_source();
  if refused {
    log::debug!("Spotify transport refused: a decoded source owns playback");
  }
  refused
}

/// Whether a native backend is positioned to claim a failed player command:
/// an available player (`start_playback` activates it on `NO_ACTIVE_DEVICE`),
/// or a backend/activation still materializing (the `suppressed_*` handlers
/// classify on the original error).
async fn native_can_claim_player_command(network: &Network) -> bool {
  #[cfg(feature = "streaming")]
  {
    let app = network.app.lock().await;
    app
      .streaming_player
      .as_ref()
      .is_some_and(|p| p.is_available())
      || app.native_backend_pending
      || app.native_activation_pending
      // Soloist is the device: a retry on the saved device must never pick another one.
      || app.soloist_engine_installed()
  }
  #[cfg(not(feature = "streaming"))]
  {
    let _ = network;
    false
  }
}

/// The Soloist link, when a Spotify command goes to Soloist over its WebSocket.
#[cfg(feature = "soloist")]
async fn soloist_target(network: &Network) -> Option<Arc<crate::infra::soloist::SoloistLink>> {
  let app = network.app.lock().await;
  app.soloist_link().filter(|_| app.soloist_is_target())
}

/// The saved device to retry a player command on, or `None` to surface the
/// original error. Sending `device_id` with `me/player/*` both targets and
/// activates the device, which a bare command cannot do — without it every
/// command 404s once all devices are idle, the steady state of CLI mode
/// (#464). Never retries while a native backend could claim the command.
fn saved_device_retry(
  error_is_no_active_device: bool,
  saved_device_id: Option<&str>,
  native_can_claim: bool,
) -> Option<String> {
  if !error_is_no_active_device || native_can_claim {
    return None;
  }
  saved_device_id.map(str::to_string)
}

pub(crate) const PLAYBACK_TARGET_CHANGED: &str = "Spotify playback target changed";
pub(crate) const REQUIRE_IDLE_DEVICE: &str = "require_idle_device";
pub(crate) const ALLOW_ACTIVE_DEVICE_ID: &str = "allow_active_device_id";
pub(crate) const RESUMED_DEVICE_FIELD: &str = "_spotatui_playback_device_id";

fn active_device_query(device_id: &str) -> Vec<(&'static str, String)> {
  vec![
    ("device_id", device_id.to_string()),
    ("require_active_device", "true".to_string()),
  ]
}

fn is_playback_target_changed(error: &anyhow::Error) -> bool {
  error
    .downcast_ref::<super::requests::SpotifyApiError>()
    .is_some_and(|error| {
      error.status == reqwest::StatusCode::CONFLICT && error.body == PLAYBACK_TARGET_CHANGED
    })
}

fn report_bound_player_error(app: &mut App, error: anyhow::Error) {
  if is_playback_target_changed(&error) {
    app.poll_playback_soon();
  } else {
    super::report_request_error(app, error);
  }
}

async fn spotify_playback_is_idle(
  network: &Network,
  allowed_active_device: Option<&str>,
) -> anyhow::Result<bool> {
  let mut query = vec![(REQUIRE_IDLE_DEVICE, "true".to_string())];
  if let Some(device) = allowed_active_device {
    query.push((ALLOW_ACTIVE_DEVICE_ID, device.to_string()));
  }
  match network
    .spotify_get_typed::<Option<CurrentPlaybackContext>>("me/player", &query)
    .await
  {
    Ok(context) => Ok(context.is_none_or(|context| !context.device.is_active)),
    Err(error) if is_playback_target_changed(&error) => Ok(false),
    Err(error) if is_not_found_error(&error) && is_no_active_device_error(&error) => Ok(true),
    Err(error) => Err(error),
  }
}

fn accept_idle_playback_probe(
  network: &Network,
  app: &mut App,
  idle: anyhow::Result<bool>,
) -> bool {
  match idle {
    Ok(true) => return true,
    Ok(false) => {}
    Err(error) => network.handle_error_with_app(app, error),
  }
  app.poll_playback_soon();
  false
}

#[cfg(feature = "streaming")]
async fn recheck_idle_resume_for_native<'a>(
  network: &'a Network,
  request: &Arc<SpotifyControlRequest>,
) -> Option<tokio::sync::MutexGuard<'a, App>> {
  let idle = spotify_playback_is_idle(network, None).await;
  let mut app = network.app.lock().await;
  (app.spotify_control_is_current(request) && accept_idle_playback_probe(network, &mut app, idle))
    .then_some(app)
}

pub(super) async fn apply_spotify_control(
  network: &mut Network,
  request: &Arc<SpotifyControlRequest>,
) {
  let follows_idle_resume = request.is_idle_resume_pause();
  let Some(device_id) = request.device_id() else {
    if follows_idle_resume {
      #[cfg(feature = "streaming")]
      {
        let mut app = network.app.lock().await;
        // Native playback can take ownership before the queued pause runs.
        if app.spotify_control_is_pending(request) {
          if let Some(player) = &app.streaming_player {
            player.cancel_play_after_transfer();
          }
          if app.pending_start_playback.is_some() || app.is_streaming_active {
            app.pause_native_playback();
          }
          app.poll_playback_soon();
        }
      }
      return;
    }
    if !network.app.lock().await.spotify_control_is_current(request) {
      return;
    }
    let idle = spotify_playback_is_idle(network, None).await;
    let should_resume = {
      let mut app = network.app.lock().await;
      if !app.spotify_control_is_current(request) {
        return;
      }
      // Pause can still cancel the retry while the device check is in flight.
      accept_idle_playback_probe(network, &mut app, idle) && app.begin_idle_spotify_resume(request)
    };
    if should_resume {
      network
        .start_playback(
          None,
          None,
          None,
          Some(StartPlaybackCarry::IdleResume(Arc::clone(request))),
        )
        .await;
    }
    return;
  };
  let mut query = active_device_query(device_id);
  let path = match request.control {
    SpotifyControl::Playing if request.enabled => "me/player/play",
    SpotifyControl::Playing => "me/player/pause",
    SpotifyControl::Shuffle => {
      query.push(("state", request.enabled.to_string()));
      "me/player/shuffle"
    }
  };
  if !network.app.lock().await.spotify_control_is_current(request) {
    return;
  }
  // The internal adapter checks the active device again.
  let result = network
    .spotify_api_request_json(Method::PUT, path, &query, None)
    .await;
  let idle = if path == "me/player/play" && result.as_ref().is_err_and(is_playback_target_changed) {
    // A 409 can also mean another device took over. Check the current player
    // before replaying a resume through the normal, unbound start path.
    let current = network.app.lock().await.spotify_control_is_current(request);
    if current {
      Some(spotify_playback_is_idle(network, None).await)
    } else {
      None
    }
  } else {
    None
  };
  let mut app = network.app.lock().await;
  match (result, idle) {
    (Ok(_), _) => {
      if request.enabled && request.follows_idle_resume() {
        app.confirm_idle_spotify_resume(request);
      }
      app.apply_spotify_control_result(request);
    }
    (Err(_), _) if !app.spotify_control_is_current(request) => {}
    (Err(_), Some(Ok(true))) => {
      app.clear_idle_spotify_playback();
      app.poll_playback_soon();
    }
    (Err(_), Some(Err(error))) => {
      network.handle_error_with_app(&mut app, error);
      app.poll_playback_soon();
    }
    (Err(error), _) if path == "me/player/pause" && is_no_active_device_error(&error) => {
      app.poll_playback_soon();
    }
    (Err(error), _) => report_bound_player_error(&mut app, error),
  }
}

pub(super) async fn apply_spotify_seek(network: &mut Network, request: &Arc<SpotifySeekRequest>) {
  {
    let mut app = network.app.lock().await;
    if !app.spotify_seek_request_is_current(request) {
      app.finish_spotify_seek(request, None);
      return;
    }
    #[cfg(feature = "soloist")]
    if app.soloist_is_target() {
      let Some(completion) = app.queue_soloist_seek(request) else {
        app.finish_spotify_seek(request, None);
        return;
      };
      let request = Arc::clone(request);
      let app = Arc::clone(&network.app);
      tokio::spawn(async move {
        let written_at = tokio::time::timeout(SOLOIST_SEEK_WRITE_TIMEOUT, completion)
          .await
          .ok()
          .and_then(Result::ok);
        let mut app = app.lock().await;
        let written_at = written_at.filter(|_| app.spotify_seek_request_is_current(&request));
        app.finish_spotify_seek(&request, written_at);
      });
      return;
    }
  }
  // An ID-less gesture can target only the active device. Retrying on the
  // saved device could activate a different player.
  let mut query = if let Some(device_id) = request.device_id() {
    let mut query = active_device_query(device_id);
    match request.expected_item() {
      SpotifySeekItem::Track(id) => query.push(("expected_item_uri", id.uri())),
      SpotifySeekItem::Episode(id) => query.push(("expected_item_uri", id.uri())),
      SpotifySeekItem::Unidentified(timestamp) => {
        query.push((
          "expected_item_timestamp",
          timestamp.timestamp_millis().to_string(),
        ));
      }
    }
    query
  } else {
    Vec::new()
  };
  if let Some(playback_id) = request.expected_playback_id() {
    query.push(("expected_playback_id", playback_id.to_owned()));
  }
  let (method, path) = match request.command {
    SpotifySeekCommand::Position(position_ms) => {
      query.push(("position_ms", position_ms.to_string()));
      (Method::PUT, "me/player/seek")
    }
    SpotifySeekCommand::NextTrack => (Method::POST, "me/player/next"),
  };
  let result = network
    .spotify_api_request_json(method, path, &query, None)
    .await;
  let applied_at = result.is_ok().then(Instant::now);
  let mut app = network.app.lock().await;
  if !app.spotify_seek_request_is_current(request) {
    app.finish_spotify_seek(request, None);
    return;
  }
  app.finish_spotify_seek(request, applied_at);
  match result {
    Ok(_) =>
    {
      #[cfg(feature = "streaming")]
      if matches!(request.command, SpotifySeekCommand::NextTrack) {
        app.pending_start_playback = None;
        app.native_load_watchdog = None;
      }
    }
    Err(error) => report_bound_player_error(&mut app, error),
  }
}

/// Run a player command against the Web API, retrying once on the saved
/// device (`App::saved_spotify_device_id`) when Spotify rejects the bare command
/// with `NO_ACTIVE_DEVICE`. A failed retry surfaces the *original* error so
/// downstream classification (native fallback, transient suppression) is
/// unchanged. A retry refused because playback moved must skip the fallbacks.
async fn player_command_with_saved_device_retry(
  network: &Network,
  method: Method,
  path: &str,
  query: &[(&str, String)],
  body: Option<Value>,
) -> anyhow::Result<Value> {
  let result = network
    .spotify_api_request_json(method.clone(), path, query, body.clone())
    .await;
  let Err(e) = result else {
    network.app.lock().await.poll_playback_soon();
    return result;
  };

  let saved_device_id = network.app.lock().await.saved_spotify_device_id();
  let Some(device_id) = saved_device_retry(
    is_no_active_device_error(&e),
    saved_device_id.as_deref(),
    native_can_claim_player_command(network).await,
  ) else {
    return Err(e);
  };

  info!("{path}: no active device; retrying on the saved device {device_id}");
  let mut query = query.to_vec();
  query.push(("device_id", device_id));
  match network
    .spotify_api_request_json(method, path, &query, body)
    .await
  {
    Ok(value) => {
      network.app.lock().await.poll_playback_soon();
      Ok(value)
    }
    Err(retry_err) if is_playback_target_changed(&retry_err) => Err(retry_err),
    Err(retry_err) => {
      warn!("saved-device retry failed: {retry_err}");
      Err(e)
    }
  }
}

/// While a native backend is expected to materialize (recovery in flight, or
/// the deferred startup init still running), a transport command that 404s
/// with NO_ACTIVE_DEVICE is expected noise — surface a status message instead
/// of routing to the full-screen Error. Returns true when the error was
/// handled that way.
#[cfg(feature = "streaming")]
async fn suppressed_no_device_error_while_pending(network: &Network, e: &anyhow::Error) -> bool {
  if !is_no_active_device_error(e) {
    return false;
  }
  let mut app = network.app.lock().await;
  if !app.native_backend_pending {
    return false;
  }
  let strings = app.strings();
  app.set_status_message(strings.status.infra.native_reconnecting, 5);
  true
}

#[cfg(feature = "streaming")]
fn is_restriction_violated_error(e: &anyhow::Error) -> bool {
  let text = e.to_string().to_ascii_lowercase();
  text.contains("403") && text.contains("restriction violated")
}

/// De-escalate a `403 Restriction violated` to a status message while the
/// native session is still settling; a steady-state restriction stays fatal.
#[cfg(feature = "streaming")]
async fn suppressed_restriction_violation_while_pending(
  network: &Network,
  e: &anyhow::Error,
) -> bool {
  if !is_restriction_violated_error(e) {
    return false;
  }
  {
    let app = network.app.lock().await;
    if !(app.native_backend_pending || app.native_activation_pending) {
      return false;
    }
  }
  network
    .show_status_message(
      network
        .strings()
        .await
        .status
        .infra
        .native_settling
        .to_string(),
      5,
    )
    .await;
  true
}

/// Transient native-session errors (`NO_ACTIVE_DEVICE` 404 or `Restriction
/// violated` 403) a command can hit while the native backend is coming up.
#[cfg(feature = "streaming")]
async fn suppressed_transient_native_command_error(network: &Network, e: &anyhow::Error) -> bool {
  suppressed_no_device_error_while_pending(network, e).await
    || suppressed_restriction_violation_while_pending(network, e).await
}

fn api_confirms_native_info_is_current(
  native_name: &str,
  item: &PlayableItem,
  last_track_id: Option<&str>,
) -> bool {
  if playable_item_name(item) == Some(native_name) {
    return true;
  }

  playable_item_id(item)
    .as_deref()
    .is_some_and(|api_id| Some(api_id) == last_track_id)
}

#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug)]
struct StaleApiItemContext {
  native_info_present: bool,
  api_item_present: bool,
  api_confirms_native_info: bool,
  native_track_id_present: bool,
  api_item_matches_native_track: bool,
  native_streaming_was_active: bool,
  native_activation_pending: bool,
  api_device_is_native: bool,
}

#[cfg(feature = "streaming")]
fn stale_api_item_should_preserve_native_context(context: StaleApiItemContext) -> bool {
  context.api_item_present
    && !context.api_confirms_native_info
    && (context.native_info_present
      || (context.native_track_id_present && !context.api_item_matches_native_track))
    && (context.native_streaming_was_active
      || context.native_activation_pending
      || context.api_device_is_native)
}

/// Get the currently active streaming player, if any.
/// Note: This logic is duplicated in `main.rs` as `active_streaming_player()`.
/// Both are identical; the difference is input type (Network vs. App Arc).
/// A future refactor could consolidate to a shared location like `src/core/app.rs`.
#[cfg(feature = "streaming")]
async fn current_streaming_player(
  network: &Network,
) -> Option<Arc<crate::infra::player::StreamingPlayer>> {
  let app = network.app.lock().await;
  app.streaming_player.clone()
}

#[cfg(feature = "streaming")]
async fn is_native_streaming_active_for_playback(network: &Network) -> bool {
  let app = network.app.lock().await;
  let streaming_player = app.streaming_player.clone();
  let player_connected = streaming_player.as_ref().is_some_and(|p| p.is_available());

  if !player_connected {
    return false;
  }

  let native_device_name = streaming_player
    .as_ref()
    .map(|p| p.device_name().to_lowercase());

  // If no context yet (e.g., at startup), use the app state flag which is
  // set when the native streaming device is activated/selected.
  let Some(ref ctx) = app.current_playback_context else {
    return app.is_streaming_active;
  };

  // First, check if the current playback device matches the native streaming device ID
  if let (Some(current_id), Some(native_id)) =
    (ctx.device.id.as_ref(), app.native_device_id.as_ref())
  {
    if current_id == native_id {
      return true;
    }
  }

  // Fallback: strict name match (case-insensitive), but only while we have
  // fresh native activity or a recent explicit activation. After a recovery,
  // Spotify can keep returning the old "spotatui" device while the new native
  // player is connected but stopped/not active.
  if let Some(native_name) = native_device_name.as_ref() {
    let current_device_name = ctx.device.name.to_lowercase();
    if current_device_name == native_name.as_str() && app.has_fresh_native_activity() {
      return true;
    }
  }

  // The user explicitly selected the native device very recently; honor that
  // intent even when the API context hasn't caught up yet (the brief pre-poll
  // window). `is_streaming_active` is re-derived from real Spotify state on the
  // next poll, so this cannot reintroduce the #254 device hijack. (#282)
  if app.is_streaming_active
    && app
      .last_device_activation
      .is_some_and(|instant| instant.elapsed() < Duration::from_secs(5))
  {
    return true;
  }

  // No match - not the active device
  false
}

/// Resolve the transport backend for a *symmetric* playback operation
/// (pause/next/previous/seek/shuffle/repeat/volume).
///
/// Native streaming is chosen only when it is the active device *and* a player
/// handle is present; otherwise the operation falls through to the Spotify Web
/// API. This wraps the existing selection logic without changing it: the two
/// awaited lookups happen in the same order as the original inline
/// `if is_native_streaming_active_for_playback(..).await { if let Some(player) =
/// current_streaming_player(..).await { .. } }` guard, so behaviour is identical.
#[cfg(feature = "streaming")]
async fn symmetric_playback_backend(network: &Network) -> PlaybackBackend {
  let is_native_active = is_native_streaming_active_for_playback(network).await;
  // Only look up the player when native is active, mirroring the original
  // short-circuit (`if is_native { if let Some(player) ... }`) so the Connect
  // path does not take the app lock the inline code never acquired.
  let player = if is_native_active {
    current_streaming_player(network).await
  } else {
    None
  };
  if select_native(is_native_active, player.is_some()) {
    // `select_native` guarantees `player` is `Some` here.
    PlaybackBackend::Native(player.expect("player present when native selected"))
  } else {
    PlaybackBackend::Connect
  }
}

/// Resolve the transport backend for `start_playback`.
///
/// Unlike the symmetric operations, native streaming is selected when it is
/// already active *or* when the activation heuristics say it should be
/// activated for this playback. The `||` short-circuit and "fetch the player
/// only when native applies" ordering are preserved exactly; a true predicate
/// with a missing player still falls through to the Web API.
#[cfg(feature = "streaming")]
async fn start_playback_backend(network: &Network) -> PlaybackBackend {
  let is_native_active = is_native_streaming_active_for_playback(network).await
    || should_activate_native_streaming_for_playback(network).await;
  let player = if is_native_active {
    current_streaming_player(network).await
  } else {
    None
  };
  if select_native(is_native_active, player.is_some()) {
    PlaybackBackend::Native(player.expect("player present when native selected"))
  } else {
    PlaybackBackend::Connect
  }
}

/// Resolve the transport backend for `transfert_playback_to_device`.
///
/// The player's own id is known even before it appears in the device list.
/// Keep the cached name fallback for an older saved id.
#[cfg(feature = "streaming")]
async fn transfer_playback_backend(network: &Network, device_id: &str) -> PlaybackBackend {
  let player = current_streaming_player(network).await;
  let is_native_transfer = if let Some(ref player) = player {
    let native_name = player.device_name().to_lowercase();
    let app = network.app.lock().await;
    device_id == player.device_id()
      || app.native_device_id.as_deref() == Some(device_id)
      || app.devices().is_some_and(|payload| {
        payload
          .devices
          .iter()
          .any(|d| d.id.as_deref() == Some(device_id) && d.name.to_lowercase() == native_name)
      })
  } else {
    false
  };

  if select_native(is_native_transfer, player.is_some()) {
    PlaybackBackend::Native(player.expect("player present when native selected"))
  } else {
    PlaybackBackend::Connect
  }
}

#[cfg(feature = "streaming")]
async fn should_activate_native_streaming_for_playback(network: &Network) -> bool {
  let app = network.app.lock().await;
  let saved_device_id = app.saved_spotify_device_id();
  let saved_device_id = saved_device_id.as_deref();
  let Some(player) = app.streaming_player.as_ref() else {
    return false;
  };

  if !player.is_available() {
    return false;
  }

  let native_name = player.device_name();
  let native_device_id = app.native_device_id.as_deref();
  let current_device = app.current_playback_context.as_ref().map(|ctx| &ctx.device);
  let current_device_id = current_device.and_then(|device| device.id.as_deref());
  let current_device_name_matches_native =
    current_device.is_some_and(|device| device.name.eq_ignore_ascii_case(native_name));
  let native_has_fresh_activity = app.has_fresh_native_activity();

  let saved_device_matches_native = saved_device_matches_native_player(
    saved_device_id,
    native_device_id,
    app.devices(),
    native_name,
  );

  let saved_external_confirmed_available = saved_device_id.is_some_and(|saved| {
    app.devices().is_some_and(|payload| {
      payload.devices.iter().any(|device| {
        device.id.as_deref() == Some(saved) && !device.name.eq_ignore_ascii_case(native_name)
      })
    })
  });

  should_activate_native_for_playback(NativeActivationContext {
    player_connected: true,
    current_device_id_present: current_device_id.is_some(),
    current_device_is_confirmed_native: native_device_id
      .is_some_and(|id| current_device_id == Some(id)),
    current_device_name_matches_native,
    native_has_fresh_activity,
    saved_device_matches_native,
    saved_external_confirmed_available,
  })
}

#[cfg(feature = "streaming")]
async fn requested_native_playback_origin(
  network: &Network,
  context_id: &Option<PlaybackContext>,
  uris: &Option<Vec<PlayableId<'static>>>,
) -> NativePlaybackOrigin {
  if context_id.is_some() {
    return NativePlaybackOrigin::Context;
  }

  if uris.is_some() {
    return NativePlaybackOrigin::RawList;
  }

  let app = network.app.lock().await;
  if let Some(origin) = app.native_playback_origin {
    return origin;
  }

  if app
    .current_playback_context
    .as_ref()
    .and_then(|ctx| ctx.context.as_ref())
    .is_some()
  {
    NativePlaybackOrigin::Context
  } else {
    NativePlaybackOrigin::RawList
  }
}

#[cfg(feature = "streaming")]
async fn resolve_native_playback_route(
  network: &Network,
  context_id: &Option<PlaybackContext>,
) -> NativePlaybackRoute {
  if context_id.is_none() {
    return NativePlaybackRoute::NativeLoad;
  }

  let app = network.app.lock().await;
  match app.native_device_id.clone() {
    Some(device_id) => NativePlaybackRoute::ContextApi { device_id },
    None => NativePlaybackRoute::NativeLoad,
  }
}

/// Start a context on the native device through the Web API (`me/player/play`
/// with `device_id`), mirroring shuffle state. The direct spirc load is the
/// primary route (#386); this covers a load the player rejected outright and
/// the watchdog-recovery replay of a load that was accepted but silently
/// failed to resolve its context.
#[cfg(feature = "streaming")]
async fn start_native_context_via_api(
  network: &mut Network,
  device_id: String,
  context: PlaybackContext,
  uris: Option<&[PlayableId<'static>]>,
  offset: Option<usize>,
  desired_shuffle_state: bool,
  carried: Option<&crate::core::app::StartPlaybackRequest>,
) {
  // The API round trips can outlive the press's window; a replay must not
  // re-park itself with a renewed deadline or a reset retry budget.
  if let Some(request) = carried {
    let mut app = network.app.lock().await;
    if app.retire_expired_replay(request) {
      return;
    }
  }
  let body = api_playback_body(Some(&context), uris, offset);
  match network
    .spotify_api_request_json(
      Method::PUT,
      "me/player/play",
      &[("device_id", device_id.clone())],
      body,
    )
    .await
  {
    Ok(_) => {
      // Playback started; a rejected shuffle toggle is non-fatal and must not
      // be recorded as applied (native polling won't self-correct it).
      let shuffle_applied = match network
        .spotify_api_request_json(
          Method::PUT,
          "me/player/shuffle",
          &[
            ("state", desired_shuffle_state.to_string()),
            ("device_id", device_id),
          ],
          None,
        )
        .await
      {
        Ok(_) => true,
        Err(e) => {
          warn!("native start succeeded but shuffle toggle was rejected: {e}");
          network
            .show_status_message(
              network
                .strings()
                .await
                .status
                .infra
                .shuffle_not_applied
                .to_string(),
              6,
            )
            .await;
          false
        }
      };

      let mut app = network.app.lock().await;
      app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_secs(6);
      if let Some(ctx) = &mut app.current_playback_context {
        ctx.is_playing = true;
        if shuffle_applied {
          ctx.shuffle_state = desired_shuffle_state;
        }
      }
      if shuffle_applied {
        app.runtime_state.shuffle_enabled = desired_shuffle_state;
        app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
          desired_shuffle_state,
        ));
      }
      // Keep the recovery chain alive: if the API accepted the start but the
      // native device never emits a player event, the watchdog fires again and
      // the bounded attempt counter eventually drops the request with a
      // message instead of leaving it parked forever.
      app.park_start_playback(
        Some(context.uri()),
        uris.map(|list| list.iter().map(|u| u.uri()).collect()),
        offset,
        carried,
      );
      app.native_load_watchdog = Some(Instant::now());
      app.dispatch(IoEvent::GetCurrentPlayback);
    }
    Err(e) => {
      if suppressed_restriction_violation_while_pending(network, &e).await {
        return;
      }
      let mut app = network.app.lock().await;
      // Both routes failed for this request; drop the parked copy so an
      // unrelated later recovery can't replay it.
      app.pending_start_playback = None;
      {
        let strings = app.strings();
        app.handle_error_with_message(
          anyhow!("Failed to start native playback: {}", e),
          strings.status.infra.native_start_failed(&e.to_string()),
        )
      };
    }
  }
}

/// A playlist identifies the selected track by URI. Albums and flat lists use an offset.
#[cfg(feature = "streaming")]
fn native_preload_uri<'a>(
  app: &'a App,
  context: Option<&str>,
  uris: Option<&'a [String]>,
  offset: Option<usize>,
) -> Option<&'a str> {
  let index = offset.unwrap_or(0);
  match context {
    Some(uri) => uris
      .and_then(|list| list.first())
      .map(String::as_str)
      .or_else(|| app.loaded_album_tracks(uri)?.get(index)?.uri.as_deref()),
    None => uris?.get(index).map(String::as_str),
  }
}

#[cfg(feature = "streaming")]
fn native_load_request(
  context_id: Option<PlaybackContext>,
  uris: Option<Vec<PlayableId<'static>>>,
  offset: Option<usize>,
) -> Option<LoadRequest> {
  let mut options = LoadRequestOptions {
    start_playing: true,
    seek_to: 0,
    context_options: None,
    playing_track: None,
  };

  match (context_id, uris) {
    (Some(context), Some(track_uris)) => {
      if let Some(first_uri) = track_uris.first() {
        options.playing_track = Some(PlayingTrack::Uri(first_uri.uri()));
      } else if let Some(i) = offset.and_then(|i| u32::try_from(i).ok()) {
        options.playing_track = Some(PlayingTrack::Index(i));
      }
      Some(LoadRequest::from_context_uri(context.uri(), options))
    }
    (Some(context), None) => {
      if let Some(i) = offset.and_then(|i| u32::try_from(i).ok()) {
        options.playing_track = Some(PlayingTrack::Index(i));
      }
      Some(LoadRequest::from_context_uri(context.uri(), options))
    }
    (None, Some(track_uris)) => {
      if let Some(i) = offset.and_then(|i| u32::try_from(i).ok()) {
        options.playing_track = Some(PlayingTrack::Index(i));
      }
      let uris = track_uris.into_iter().map(|u| u.uri()).collect::<Vec<_>>();
      Some(LoadRequest::from_tracks(uris, options))
    }
    (None, None) => None,
  }
}

#[cfg(feature = "streaming")]
fn native_restore_load_request(snapshot: &NativePlaybackRecoverySnapshot) -> Option<LoadRequest> {
  let mut options = LoadRequestOptions {
    start_playing: snapshot.desired_playing,
    seek_to: snapshot.restore_position_ms(),
    context_options: Some(LoadContextOptions::Options(LoadOptions {
      shuffle: snapshot.shuffle,
      repeat: matches!(snapshot.repeat, RepeatState::Context | RepeatState::Track),
      repeat_track: snapshot.repeat == RepeatState::Track,
    })),
    playing_track: snapshot
      .expected_track_uri()
      .map(|uri| PlayingTrack::Uri(uri.to_string())),
  };

  if options.playing_track.is_none() {
    options.playing_track = snapshot
      .offset
      .and_then(|i| u32::try_from(i).ok())
      .map(PlayingTrack::Index);
  }

  if let Some(context_uri) = snapshot.context_uri.clone() {
    Some(LoadRequest::from_context_uri(context_uri, options))
  } else {
    let uris = snapshot.uris.clone()?;
    (!uris.is_empty()).then(|| LoadRequest::from_tracks(uris, options))
  }
}

/// Whether `get_current_playback`'s poll failure is a dropped connection that
/// should retry quietly instead of escalating to the full-screen error route.
/// Delegates to the central classifier, kept as its own function so the exact
/// decision `get_current_playback` makes can be pinned by a test without
/// building a Spotify client.
fn current_playback_poll_is_transient(err: &anyhow::Error) -> bool {
  is_transient_network_error(err)
}

/// The `me/player` context's uri and its non-empty name.
fn player_context_name(value: &Value) -> Option<(String, String)> {
  let context = value.get("context")?;
  let uri = context.get("uri")?.as_str()?;
  let name = context.get("name")?.as_str()?.trim();
  (!name.is_empty()).then(|| (uri.to_string(), name.to_string()))
}

impl PlaybackNetwork for Network {
  async fn get_current_playback(&mut self) -> anyhow::Result<()> {
    // When using native streaming, the Spotify API returns stale server-side state
    // that doesn't reflect recent local changes (volume, shuffle, repeat, play/pause).
    // We need to preserve these local states and restore them after getting the API response.
    #[cfg(feature = "streaming")]
    let streaming_player = current_streaming_player(self).await;
    #[cfg(feature = "streaming")]
    self.native_idle_recovery.observe_player_instance(
      streaming_player
        .as_ref()
        .filter(|player| player.is_available())
        .map(native_player_instance),
    );
    #[cfg(feature = "streaming")]
    // Check if native streaming is active by examining the pre-fetched player
    // (avoids redundant lock call from is_native_streaming_active)
    let local_state: Option<(Option<u8>, bool, rspotify::model::RepeatState)> =
      if streaming_player.as_ref().is_some_and(|p| p.is_available()) {
        let app = self.app.lock().await;
        if let Some(ref ctx) = app.current_playback_context {
          let volume = streaming_player.as_ref().map(|p| p.get_volume());
          Some((volume, ctx.shuffle_state, ctx.repeat_state))
        } else {
          None
        }
      } else {
        None
      };

    // Read the context's name before the typed parse: rspotify's Context has no name.
    let requested_at = Instant::now();
    let response = self
      .spotify_api_request_json(
        Method::GET,
        "me/player",
        &[("additional_types", "episode,track".to_string())],
        None,
      )
      .await;
    let received_at = Instant::now();
    let context_name = response.as_ref().ok().and_then(player_context_name);
    let playback_id = response
      .as_ref()
      .ok()
      .and_then(|value| value.get("_spotatui_playback_id"))
      .and_then(Value::as_str)
      .filter(|id| !id.is_empty())
      .map(str::to_owned);
    let context = response.and_then(|mut value| {
      super::requests::normalize_spotify_payload(&mut value);
      Ok(
        serde_json::from_value::<Option<CurrentPlaybackContext>>(value)?
          .filter(|context| context.device.is_active),
      )
    });

    let mut app = self.app.lock().await;

    // Cover-art download (network + synchronous image decode) must NOT happen
    // in this handler: art is fetched by the shared track-change detector
    // (see `core/driver/`), which dispatches `IoEvent::FetchCoverArt` off the
    // `App` lock for every source.
    match context {
      #[allow(unused_mut)]
      Ok(Some(mut c)) => {
        app.instant_since_last_current_playback_poll = received_at;
        self.consecutive_playback_auth_failures = 0;

        // Detect whether the native spotatui streaming device is the active Spotify device.
        #[cfg(feature = "streaming")]
        let is_native_device = streaming_player.as_ref().is_some_and(|p| {
          if let (Some(current_id), Some(native_id)) =
            (c.device.id.as_ref(), app.native_device_id.as_ref())
          {
            return current_id == native_id;
          }

          let native_name = p.device_name().to_lowercase();
          c.device.name.to_lowercase() == native_name && app.has_fresh_native_activity()
        });

        #[cfg(feature = "streaming")]
        if is_native_device && app.native_device_id.is_none() {
          if let Some(id) = c.device.id.clone() {
            app.native_device_id = Some(id);
          }
        }

        #[cfg(feature = "streaming")]
        let native_streaming_was_active = app.is_streaming_active;
        #[cfg(feature = "streaming")]
        let native_activation_was_pending = app.native_activation_pending;
        let native_track_id_before_api = app.last_track_id.clone();
        #[cfg(feature = "streaming")]
        let native_track_id_present = native_track_id_before_api.is_some();
        #[cfg(feature = "streaming")]
        let api_item_matches_native_track = c
          .item
          .as_ref()
          .and_then(playable_item_id)
          .as_deref()
          .is_some_and(|api_id| Some(api_id) == native_track_id_before_api.as_deref());
        let api_item_confirms_native_info = app
          .native_track_info
          .as_ref()
          .zip(c.item.as_ref())
          .is_some_and(|(native_info, item)| {
            api_confirms_native_info_is_current(
              &native_info.name,
              item,
              native_track_id_before_api.as_deref(),
            )
          });
        #[cfg(feature = "streaming")]
        let stale_api_item_for_native =
          stale_api_item_should_preserve_native_context(StaleApiItemContext {
            native_info_present: app.native_track_info.is_some(),
            api_item_present: c.item.is_some(),
            api_confirms_native_info: api_item_confirms_native_info,
            native_track_id_present,
            api_item_matches_native_track,
            native_streaming_was_active,
            native_activation_pending: native_activation_was_pending,
            api_device_is_native: is_native_device,
          });
        #[cfg(not(feature = "streaming"))]
        let stale_api_item_for_native =
          app.native_track_info.is_some() && c.item.is_some() && !api_item_confirms_native_info;

        // Process track info before storing context (avoids cloning)
        if !stale_api_item_for_native {
          if let Some(ref item) = c.item {
            match item {
              PlayableItem::Track(track) => {
                if let Some(ref track_id) = track.id {
                  let track_id_str = track_id.id().to_string();

                  // Check if this is a new track
                  if app.last_track_id.as_ref() != Some(&track_id_str) {
                    // Lyrics (and cover art) are now driven by the shared
                    // track-change detector in the UI tick, which works for every
                    // source — see `core/driver/`. No per-source dispatch here.

                    app.dispatch(IoEvent::CurrentUserSavedTracksContains(vec![
                      track_id_str.clone()
                    ]));
                  }

                  app.last_track_id = Some(track_id_str);
                };
              }
              PlayableItem::Episode(_episode) => { /*should map this to following the podcast show*/
              }
              _ => {}
            }
          };
        }

        // Preserve local streaming states (API returns stale server-side state)
        #[cfg(feature = "streaming")]
        if is_native_device {
          if let Some((volume, shuffle, repeat)) = local_state {
            if let Some(vol) = volume {
              c.device.volume_percent = Some(vol.into());
            }
            c.shuffle_state = shuffle;
            c.repeat_state = repeat;
          }
          // A Playing or Paused event may have arrived while this poll was in flight.
          if let Some(is_playing) = app.native_is_playing {
            c.is_playing = is_playing;
          }
        }

        // Check if Spotify finally caught up to the user's volume change.
        // If the API now returns what the user asked for, we can clear pending_volume
        // and let the API take over again. If not, this response is stale — ignore it.
        if let Some(pending) = app.pending_volume {
          let api_vol = c.device.volume_percent.unwrap_or(0) as u8;
          if api_vol == pending {
            app.pending_volume = None;
            app.last_dispatched_volume = None;
          } else {
            // API hasn't caught up yet — keep showing the user's intended value
            if let Some(ctx) = app.current_playback_context.as_ref() {
              c.device.volume_percent = ctx.device.volume_percent;
            }
          }
        }

        // On first load with native streaming AND native device is active,
        // override API shuffle with saved preference.
        #[cfg(feature = "streaming")]
        if local_state.is_none() && is_native_device {
          c.shuffle_state = app.runtime_state.shuffle_enabled;
          // Proactively set native shuffle on first load to keep backend in sync
          if let Some(ref player) = streaming_player {
            let _ = player.set_shuffle(app.runtime_state.shuffle_enabled);
          }
        }

        // A parked backend plays nothing, whatever Spotify still reports for
        // its device.
        #[cfg(feature = "streaming")]
        if app.native_backend_parked()
          && c.device.id.is_some()
          && c.device.id == app.native_device_id
        {
          c.is_playing = false;
        }
        if !stale_api_item_for_native {
          // Cover art (Spotify album/episode image) is fetched by the shared
          // track-change detector in `core/driver/`, from the snapshot's image URL.
          app.apply_playback_poll(c, requested_at, received_at, playback_id);
          app.set_spotify_context_name(context_name);
        }

        // Update is_streaming_active based on whether the current device matches native streaming
        #[cfg(feature = "streaming")]
        {
          if stale_api_item_for_native {
            app.is_streaming_active = true;
            app.native_activation_pending = false;
          } else {
            app.is_streaming_active = is_native_device;
          }

          if is_native_device {
            app.native_activation_pending = false;
            app.clear_native_handoff();
          }
        }

        // Keep native metadata authoritative while the native player is active.
        // Spotify's playback endpoint can lag behind librespot by several seconds
        // and report a different item; TrackChanged/Stopped events own this field.
        #[cfg(feature = "streaming")]
        if app.native_track_info.is_some()
          && !stale_api_item_for_native
          && (!is_native_device || api_item_confirms_native_info)
        {
          app.native_track_info = None;
        }
      }
      Ok(None) => {
        app.clear_idle_spotify_playback();
        #[cfg(feature = "streaming")]
        if let Some(player) = streaming_player.as_ref() {
          reconcile_native_idle_device_if_preferred(
            &mut app,
            player,
            &mut self.native_idle_recovery,
          );
        }
        app.instant_since_last_current_playback_poll = received_at;
        // Idle is still a poll the API answered: the session is fine.
        self.consecutive_playback_auth_failures = 0;
      }
      Err(err) => {
        app.is_fetching_current_playback = false;

        if err.to_string().contains("429")
          || err.to_string().contains("Too Many Requests")
          || err.to_string().contains("Too many requests")
        {
          let strings = app.strings();
          app.set_status_message(strings.status.infra.spotify_rate_retry, 6);
          app.instant_since_last_current_playback_poll = Instant::now();
          return Err(err);
        }

        if current_playback_poll_is_transient(&err) {
          let strings = app.strings();
          app.set_status_message(strings.status.infra.spotify_poll_retry, 5);
          app.instant_since_last_current_playback_poll = Instant::now();
          return Err(err);
        }

        if err.to_string().contains("504")
          || err.to_string().contains("503")
          || err.to_string().contains("502")
          || err.to_string().contains("Gateway Timeout")
          || err.to_string().contains("Service Unavailable")
          || err.to_string().contains("Bad Gateway")
        {
          let strings = app.strings();
          app.set_status_message(strings.status.infra.spotify_server_retry, 10);
          app.instant_since_last_current_playback_poll = Instant::now();
          return Err(err);
        }

        // A 401 here is usually not a broken session: Spotify's player service
        // intermittently rejects a valid token (issue #395, typically right at a
        // track transition) and the very next poll succeeds with the same token.
        // Escalating the first one to the full-screen error route interrupted
        // playback the user could see was fine. Tolerate a short run, then
        // surface it — a genuinely dead session fails every poll.
        if err.to_string().contains("401")
          || err.to_string().to_lowercase().contains("unauthorized")
        {
          self.consecutive_playback_auth_failures =
            self.consecutive_playback_auth_failures.saturating_add(1);

          log::warn!(
            "playback poll rejected with 401 ({}/{}): {}",
            self.consecutive_playback_auth_failures,
            MAX_CONSECUTIVE_PLAYBACK_AUTH_FAILURES,
            err
          );

          if self.consecutive_playback_auth_failures < MAX_CONSECUTIVE_PLAYBACK_AUTH_FAILURES {
            // Stay quiet on the first one (the self-healing case); only say
            // something once it starts looking persistent.
            if self.consecutive_playback_auth_failures > 1 {
              let strings = app.strings();
              app.set_status_message(strings.status.infra.spotify_poll_rejected.to_string(), 5);
            }
            app.instant_since_last_current_playback_poll = Instant::now();
            return Err(err);
          }

          // Sustained failure: surface it, and start counting again so a still
          // broken session re-reports periodically instead of every poll.
          self.consecutive_playback_auth_failures = 0;
        }

        // The player route returns null when idle. A 404 can also come from
        // its observer or metadata reads, so require an explicit device error.
        if is_not_found_error(&err) && is_no_active_device_error(&err) {
          app.clear_idle_spotify_playback();
          // The API answered, so the token is good.
          self.consecutive_playback_auth_failures = 0;
          #[cfg(feature = "streaming")]
          if let Some(player) = streaming_player.as_ref() {
            reconcile_native_idle_device_if_preferred(
              &mut app,
              player,
              &mut self.native_idle_recovery,
            );
          }
          app.instant_since_last_current_playback_poll = Instant::now();
          app.is_fetching_current_playback = false;
          return Ok(());
        }

        super::report_request_error(&mut app, &err);
        return Err(err);
      }
    }

    app.seek_ms.take();
    app.is_fetching_current_playback = false;
    Ok(())
  }

  /// Fetch and decode the current track's cover art, then store it. Runs entirely
  /// off the `App` lock (the download/decode is the slow part and must never hold
  /// the render loop's mutex, #142); the guard is only re-acquired at the end to
  /// store the finished image and update the status. Cover art is non-essential,
  /// so a failure only logs and flips the status to `Failed` (never surfaces a
  /// blocking error).
  #[cfg(feature = "art-decode")]
  async fn fetch_cover_art(&mut self, request: crate::core::art::CoverArtRequest) {
    use crate::core::art::{fetch_and_decode, CoverArtRequest, CoverArtStatus};

    let key = request.key().to_string();

    // Skip the download/decode when we already hold art for this exact key
    // (e.g. consecutive tracks that share an album cover): just mark it loaded.
    {
      let mut app = self.app.lock().await;
      if app.desired_cover_art_key.as_deref() != Some(key.as_str()) {
        return;
      }
      if app.cover_art.key() == Some(key.as_str()) {
        app.cover_art.status = CoverArtStatus::Loaded;
        return;
      }
    }

    let result = match request {
      CoverArtRequest::Url(url) => fetch_and_decode(&url).await,
      #[cfg(feature = "local-files")]
      CoverArtRequest::LocalFile { path, .. } => {
        // Tag read + image decode are blocking; keep them off the async runtime.
        match tokio::task::spawn_blocking(move || {
          crate::infra::local::extract_embedded_cover(&path)
        })
        .await
        {
          Ok(inner) => inner,
          Err(join_err) => Err(anyhow!(join_err)),
        }
      }
    };

    // Dominant-color extraction for the adaptive theme: one pass over a 64x64
    // thumbnail, but still done here, off the App lock, like the decode above.
    let palette = result
      .as_ref()
      .ok()
      .and_then(crate::core::cover_theme::extract_palette);

    let mut app = self.app.lock().await;
    if app.desired_cover_art_key.as_deref() != Some(key.as_str()) {
      return;
    }
    match result {
      Ok(img) => {
        app.store_cover_art(key, img, palette);
        app.cover_art.status = CoverArtStatus::Loaded;
      }
      Err(err) => {
        log::warn!("cover art load failed: {err}");
        // Drop any stale art so the pane shows the "unavailable" placeholder
        // rather than the previous track's image.
        app.clear_cover_art();
        app.cover_art.status = CoverArtStatus::Failed;
      }
    }
  }

  async fn start_playback(
    &mut self,
    context_id: Option<PlaybackContext>,
    uris: Option<Vec<PlayableId<'static>>>,
    offset: Option<usize>,
    carried: Option<StartPlaybackCarry>,
  ) {
    let idle_resume = match &carried {
      Some(StartPlaybackCarry::IdleResume(request)) => Some(Arc::clone(request)),
      _ => None,
    };
    // A rate-limit window can hold a replay past its press's window; check
    // the age before any playback effect.
    #[cfg(feature = "streaming")]
    let carried = match carried {
      Some(StartPlaybackCarry::Replay(request)) => {
        let mut app = self.app.lock().await;
        if app.retire_expired_replay(&request) {
          return;
        }
        Some(request)
      }
      Some(StartPlaybackCarry::IdleResume(_)) | None => None,
    };
    // An explicit Spotify start that reached this handler passed every source
    // router and the pump's prelude: Spotify takes the sink, so the decoded
    // claim ends here. A bare resume never releases it.
    #[cfg(feature = "audio-decode")]
    if context_id.is_some() || uris.is_some() {
      self.app.lock().await.release_decoded_sink_claim();
    }
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    let soloist = soloist_target(self).await;
    // A restored Soloist is paused and inactive: activate it, then play.
    #[cfg(feature = "soloist")]
    if let (Some(link), None, None, None) = (&soloist, &context_id, &uris, offset) {
      use crate::infra::soloist::protocol::Command;
      if !link.snapshot().is_active {
        link.send(Command::Activate);
      }
      link.send(Command::Play);
      return;
    }
    // A handed-off device holds no track: a bare resume pulls the last playback
    // over first, Spirc ignores a transfer once activated (#693).
    #[cfg(feature = "streaming")]
    if context_id.is_none() && uris.is_none() {
      if let Some(player) = current_streaming_player(self).await {
        match try_native_handoff_resume(self, &player.device_id(), idle_resume.as_ref(), |app| {
          app
            .streaming_player
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &player))
            && player.transfer_and_play()
        })
        .await
        {
          NativeHandoffResume::Continue => {}
          NativeHandoffResume::Yield => return,
          NativeHandoffResume::Sent => {
            self
              .native_idle_recovery
              .settle_current_episode(native_player_instance(&player), Instant::now());
            return;
          }
        }
      }
    }
    let (uris, offset) = if context_id.is_none() {
      match uris {
        Some(track_uris) => {
          let (trimmed_uris, trimmed_offset) = trim_api_playback_uris(track_uris, offset);
          (Some(trimmed_uris), trimmed_offset)
        }
        None => (None, offset),
      }
    } else {
      (uris, offset)
    };

    let desired_shuffle_state = {
      let app = self.app.lock().await;
      app
        .current_playback_context
        .as_ref()
        .map(|ctx| ctx.shuffle_state)
        .unwrap_or(app.runtime_state.shuffle_enabled)
    };

    // Any explicit new playback target invalidates the app-owned shuffle
    // session; the interception below re-creates one when it applies. A bare
    // resume (no context, no uris) keeps the session.
    #[cfg(feature = "streaming")]
    if context_id.is_some() || uris.is_some() {
      self.app.lock().await.clear_native_shuffle_session();
    }

    // Wait for a rebuilt backend when needed, parking the press under the same
    // lock as the check: cancellation cleanup must not land between them.
    #[cfg(feature = "streaming")]
    {
      let mut app = self.app.lock().await;
      let need_parking = app.park_start_if_recovery_needed(
        context_id.is_some() || uris.is_some(),
        context_id.as_ref().map(|c| c.uri()),
        uris
          .as_ref()
          .map(|list| list.iter().map(|u| u.uri()).collect()),
        offset,
        carried.as_ref(),
      );
      if need_parking {
        return;
      }
    }

    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = start_playback_backend(self).await {
      let requested_origin = requested_native_playback_origin(self, &context_id, &uris).await;
      let activation_time = Instant::now();
      let native_device_id = player.device_id();
      let native_preference_update = {
        let app = if let Some(request) = &idle_resume {
          let Some(app) = recheck_idle_resume_for_native(self, request).await else {
            return;
          };
          if !app
            .streaming_player
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &player))
          {
            return;
          }
          app
        } else {
          self.app.lock().await
        };
        let saved_device_matches_native = saved_device_matches_native_player(
          app.saved_spotify_device_id().as_deref(),
          Some(&native_device_id),
          app.devices(),
          player.device_name(),
        );
        let activation_pending = app.native_activation_pending;
        let recent_activation = app
          .last_device_activation
          .is_some_and(|instant| instant.elapsed() < Duration::from_secs(5));
        let should_transfer = if activation_pending {
          !recent_activation
        } else {
          !app.is_streaming_active && !recent_activation
        };

        if should_transfer {
          if let Err(e) = player.transfer(None) {
            warn!("native transfer failed: {e}");
          }
        }
        native_device_preference_update(
          app.saved_spotify_device_id().as_deref(),
          false,
          saved_device_matches_native,
        )
      };

      player.activate();
      self
        .native_idle_recovery
        .settle_current_episode(native_player_instance(&player), activation_time);
      {
        let mut app = self.app.lock().await;
        // Playing here ends the handoff; a later Space must not transfer again.
        app.clear_native_handoff();
        app.is_streaming_active = true;
        app.last_device_activation = Some(activation_time);
        app.native_activation_pending = false;
        app.native_playback_origin = Some(requested_origin);
        app.native_device_id = Some(native_device_id.clone());
        persist_native_device_id_if_needed(&mut app, &native_device_id, native_preference_update);
        if context_id.is_none() && uris.is_none() {
          app.set_native_playback_intent(true);
        } else {
          let repeat = app
            .current_playback_context
            .as_ref()
            .map_or(RepeatState::Off, |ctx| ctx.repeat_state);
          app.record_native_playback_request(
            context_id.as_ref().map(|context| context.uri()),
            uris
              .as_ref()
              .map(|items| items.iter().map(|item| item.uri()).collect()),
            offset,
            true,
            desired_shuffle_state,
            repeat,
          );
        }
      }
      // Client-side shuffle: when shuffle is on and the target is a playlist,
      // album, or Liked Songs, the app owns the play order (a pre-shuffled
      // flat list loaded via `from_tracks`) instead of delegating shuffle to
      // Spirc/Spotify — see `native_shuffle`.
      if desired_shuffle_state
        && self
          .try_start_native_shuffled_playback(&player, &context_id, &uris, offset, carried.as_ref())
          .await
      {
        return;
      }

      let native_route = resolve_native_playback_route(self, &context_id).await;

      // For resume playback (no context, no uris)
      if context_id.is_none() && uris.is_none() {
        let can_resume_direct_native = {
          let app = self.app.lock().await;
          app.native_track_info.is_some() || app.last_track_id.is_some()
        };

        if can_resume_direct_native {
          info!("starting native resume playback via direct player route");
          player.play();
          let mut app = self.app.lock().await;
          if let Some(ctx) = &mut app.current_playback_context {
            ctx.is_playing = true;
          }
        } else {
          info!(
            "starting native resume playback via Spotify API on device {}",
            native_device_id
          );
          wait_for_native_registration(&native_device_id).await;
          match self
            .spotify_api_request_json(
              Method::PUT,
              "me/player/play",
              &[("device_id", native_device_id.clone())],
              None,
            )
            .await
          {
            Ok(_) => {
              let mut app = self.app.lock().await;
              app.native_device_id = Some(native_device_id);
              if let Some(ctx) = &mut app.current_playback_context {
                ctx.is_playing = true;
              }
              app.dispatch(IoEvent::GetCurrentPlayback);
            }
            Err(e) => {
              let mut app = self.app.lock().await;
              let strings = app.strings();
              app.set_status_message(
                strings
                  .status
                  .infra
                  .native_nothing_to_resume(player.device_name()),
                4,
              );
              info!("native resume via Spotify API failed: {}", e);
            }
          }
        }
        return;
      }

      // Keep the string form for the load watchdog: if the session turns out
      // to be a zombie (load accepted, no player event follows), recovery
      // replays this exact request.
      let parked_context = context_id.as_ref().map(|c| c.uri());
      let parked_uris = uris
        .as_ref()
        .map(|list| list.iter().map(|u| u.uri()).collect::<Vec<_>>());

      // Native context starts take the direct spirc load first
      // (`from_context_uri`): context resolution happens inside librespot's
      // connect task, so a slow or degraded Spotify session cannot stall the
      // serial IoEvent pump the way a `me/player/play` round trip can (one
      // stalled call blocks every queued playback command for the full
      // timeout-and-retry cycle, #386). The watchdog covers silent failures;
      // the Web API context route remains as fallback for a load the player
      // rejects outright.
      let api_fallback = match (&native_route, &context_id) {
        (NativePlaybackRoute::ContextApi { device_id }, Some(context)) => {
          Some((device_id.clone(), context.clone()))
        }
        _ => None,
      };

      // A watchdog-recovery replay means a direct load of this same request
      // was already accepted once and failed silently (the context never
      // resolved); take the Web API context route this time instead of
      // looping through the same silent failure until the request is dropped.
      let retry_via_api = match carried.as_ref() {
        Some(request) => {
          request.recovery_attempts > 0
            && request.same_target(parked_context.as_deref(), parked_uris.as_deref(), offset)
        }
        None => {
          let app = self.app.lock().await;
          app.pending_start_playback.as_ref().is_some_and(|pending| {
            pending.recovery_attempts > 0
              && pending.context_uri == parked_context
              && pending.uris == parked_uris
              && pending.offset == offset
          })
        }
      };
      if retry_via_api {
        if let Some((device_id, context)) = api_fallback.clone() {
          info!(
            "recovery replay: starting native playback via Spotify context route on device {device_id}"
          );
          start_native_context_via_api(
            self,
            device_id,
            context,
            uris.as_deref(),
            offset,
            desired_shuffle_state,
            carried.as_ref(),
          )
          .await;
          return;
        }
      }

      let Some(request) = native_load_request(context_id, uris.clone(), offset) else {
        return;
      };

      // Spirc may still be activating the device or resolving the playlist.
      // Its zero-position load adopts the player's in-flight preload.
      {
        let app = self.app.lock().await;
        if let Some(uri) = native_preload_uri(
          &app,
          parked_context.as_deref(),
          parked_uris.as_deref(),
          offset,
        ) {
          player.preload_uri(uri);
        }
      }
      info!("starting native playback via direct load route");
      match player.load(request) {
        Ok(()) => {
          let _ = player.set_shuffle(desired_shuffle_state);
          // Optimistic UI update; the watchdog corrects it if no player event
          // ever confirms the load (zombie session).
          let mut app = self.app.lock().await;
          app.park_start_playback(parked_context, parked_uris, offset, carried.as_ref());
          app.native_load_watchdog = Some(Instant::now());
          if let Some(ctx) = &mut app.current_playback_context {
            ctx.is_playing = true;
            ctx.shuffle_state = desired_shuffle_state;
          }
          app.runtime_state.shuffle_enabled = desired_shuffle_state;
          app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
            desired_shuffle_state,
          ));
        }
        Err(load_err) => {
          let Some((device_id, context)) = api_fallback else {
            let mut app = self.app.lock().await;
            {
              let strings = app.strings();
              app.handle_error_with_message(
                anyhow!("Failed to start native playback: {}", load_err),
                strings
                  .status
                  .infra
                  .native_start_failed(&load_err.to_string()),
              )
            };
            return;
          };
          info!(
            "direct native load failed ({load_err}); falling back to Spotify context route on device {device_id}"
          );
          start_native_context_via_api(
            self,
            device_id,
            context,
            uris.as_deref(),
            offset,
            desired_shuffle_state,
            carried.as_ref(),
          )
          .await;
        }
      }
      return;
    }

    let body = api_playback_body(context_id.as_ref(), uris.as_deref(), offset);
    let mut query = Vec::new();
    if idle_resume.is_some() {
      // The device may have changed since the idle probe. The adapter checks
      // its destination and the idle requirement against the same snapshot.
      query.push((REQUIRE_IDLE_DEVICE, "true".to_string()));
    }
    // WS `play` takes no offset, so Soloist starts go over connect-state, aimed at its id.
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist {
      query.push(("device_id", link.device_id().to_string()));
    }
    let result =
      player_command_with_saved_device_retry(self, Method::PUT, "me/player/play", &query, body)
        .await;

    match result {
      Ok(result) => {
        let resumed_device = idle_resume
          .as_ref()
          .and_then(|_| result[RESUMED_DEVICE_FIELD].as_str())
          .filter(|id| !id.is_empty());
        if let Some(request) = &idle_resume {
          if let Some(device_id) = resumed_device {
            request.record_resumed_device(device_id);
          }
          self.app.lock().await.confirm_idle_spotify_resume(request);
        }
        let shuffle_applied = if idle_resume.is_some() && resumed_device.is_none() {
          false
        } else {
          let mut query = resumed_device.map(active_device_query).unwrap_or_default();
          query.push(("state", desired_shuffle_state.to_string()));
          match self
            .spotify_api_request_json(Method::PUT, "me/player/shuffle", &query, None)
            .await
          {
            Ok(_) => true,
            Err(e) => {
              log::warn!("start succeeded but shuffle toggle was rejected: {e}");
              self
                .show_status_message(
                  self
                    .strings()
                    .await
                    .status
                    .infra
                    .shuffle_not_applied
                    .to_string(),
                  6,
                )
                .await;
              false
            }
          }
        };

        let mut app = self.app.lock().await;
        if let Some(ctx) = app.current_playback_context.as_mut().filter(|ctx| {
          idle_resume.is_none()
            || resumed_device.is_some_and(|device| ctx.device.id.as_deref() == Some(device))
        }) {
          ctx.is_playing = true;
          if shuffle_applied {
            ctx.shuffle_state = desired_shuffle_state;
          }
        }
        if shuffle_applied {
          app.runtime_state.shuffle_enabled = desired_shuffle_state;
          app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
            desired_shuffle_state,
          ));
        }
      }
      Err(e) => {
        if idle_resume.is_some() && is_playback_target_changed(&e) {
          self.app.lock().await.poll_playback_soon();
          return;
        }
        #[cfg(feature = "streaming")]
        if is_no_active_device_error(&e) {
          if let Some(player) = current_streaming_player(self).await {
            if player.is_available() {
              let requested_origin =
                requested_native_playback_origin(self, &context_id, &uris).await;
              let activation_time = Instant::now();
              let native_device_id = player.device_id();
              player.activate();
              self
                .native_idle_recovery
                .settle_current_episode(native_player_instance(&player), activation_time);
              {
                let mut app = self.app.lock().await;
                let saved_device_matches_native = saved_device_matches_native_player(
                  app.saved_spotify_device_id().as_deref(),
                  Some(&native_device_id),
                  app.devices(),
                  player.device_name(),
                );
                let native_preference_update = native_device_preference_update(
                  app.saved_spotify_device_id().as_deref(),
                  false,
                  saved_device_matches_native,
                );
                app.is_streaming_active = true;
                app.native_activation_pending = false;
                app.native_playback_origin = Some(requested_origin);
                app.native_device_id = Some(native_device_id.clone());
                app.last_device_activation = Some(activation_time);
                app.instant_since_last_current_playback_poll =
                  activation_time - Duration::from_secs(6);
                persist_native_device_id_if_needed(
                  &mut app,
                  &native_device_id,
                  native_preference_update,
                );
              }

              let parked_context = context_id.as_ref().map(|c| c.uri());
              let parked_uris = uris
                .as_ref()
                .map(|list| list.iter().map(|u| u.uri()).collect::<Vec<_>>());
              if let Some(request) = native_load_request(context_id, uris, offset) {
                info!("default Spotify playback had no active device; falling back to native load");
                if let Err(load_err) = player.load(request) {
                  let mut app = self.app.lock().await;
                  {
                    let strings = app.strings();
                    app.handle_error_with_message(
                      anyhow!("Failed to start native playback: {}", load_err),
                      strings
                        .status
                        .infra
                        .native_start_failed(&load_err.to_string()),
                    )
                  };
                } else {
                  let _ = player.set_shuffle(desired_shuffle_state);
                  let mut app = self.app.lock().await;
                  let repeat = app
                    .current_playback_context
                    .as_ref()
                    .map_or(RepeatState::Off, |ctx| ctx.repeat_state);
                  app.record_native_playback_request(
                    parked_context.clone(),
                    parked_uris.clone(),
                    offset,
                    true,
                    desired_shuffle_state,
                    repeat,
                  );
                  // Same zombie-session net as the direct load route.
                  app.park_start_playback(parked_context, parked_uris, offset, carried.as_ref());
                  app.native_load_watchdog = Some(Instant::now());
                  if let Some(ctx) = &mut app.current_playback_context {
                    ctx.is_playing = true;
                    ctx.shuffle_state = desired_shuffle_state;
                  }
                  app.runtime_state.shuffle_enabled = desired_shuffle_state;
                  app.schedule_state_save(
                    crate::core::state::PersistedRuntimeState::shuffle_enabled(
                      desired_shuffle_state,
                    ),
                  );
                }
                return;
              }

              info!(
                "default Spotify resume had no active device; retrying on native device {}",
                native_device_id
              );
              wait_for_native_registration(&native_device_id).await;
              match self
                .spotify_api_request_json(
                  Method::PUT,
                  "me/player/play",
                  &[("device_id", native_device_id.clone())],
                  None,
                )
                .await
              {
                Ok(_) => {
                  let mut app = self.app.lock().await;
                  if let Some(ctx) = &mut app.current_playback_context {
                    ctx.is_playing = true;
                  }
                  app.dispatch(IoEvent::GetCurrentPlayback);
                }
                Err(resume_err) => {
                  let mut app = self.app.lock().await;
                  let strings = app.strings();
                  app.set_status_message(
                    strings
                      .status
                      .infra
                      .native_nothing_to_resume(player.device_name()),
                    4,
                  );
                  info!("native resume fallback failed: {}", resume_err);
                }
              }
              return;
            }
          }

          // No usable backend right now, but one may materialize shortly
          // (recovery in flight, or deferred startup init still running):
          // park the request for replay instead of routing to the
          // full-screen error, which is what made every press during the
          // recovery window cost a paced round trip ending on Error.
          let mut app = self.app.lock().await;
          if app.native_backend_pending {
            app.park_start_playback(
              context_id.as_ref().map(|c| c.uri()),
              uris
                .as_ref()
                .map(|list| list.iter().map(|u| u.uri()).collect()),
              offset,
              carried.as_ref(),
            );
            let strings = app.strings();
            app.set_status_message(strings.status.infra.native_reconnect_resume, 6);
            return;
          }
          drop(app);
        }

        // De-escalate a native-settling restriction violation; don't park it
        // (no replay-owner guarantee). External plays succeed rather than 403.
        #[cfg(feature = "streaming")]
        if suppressed_restriction_violation_while_pending(self, &e).await {
          return;
        }

        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, e);
      }
    }
  }

  #[cfg(feature = "streaming")]
  async fn restore_native_playback(&mut self, generation: u64, yield_to_external_playback: bool) {
    let mut app = self.app.lock().await;
    if !app.native_context_should_drive() {
      warn!("native restore {generation} skipped: another player owns the sink");
      return;
    }
    if app.pending_start_playback.is_some() {
      warn!("native restore {generation} skipped: a parked StartPlayback owns the replay");
      return;
    }
    // A stale RestoreNativePlayback (e.g. queued before a handoff cleared
    // the snapshot) must not escalate into a reselecting recovery (#437).
    if app.native_playback_restore_generation() != Some(generation) {
      warn!(
        "native restore {generation} skipped: snapshot generation is now {:?}",
        app.native_playback_restore_generation()
      );
      return;
    }
    if app.retire_expired_parked_spotify_resume(generation) {
      return;
    }
    if yield_to_external_playback
      && app
        .converted_spotify_resume_pressed_at(generation)
        .is_some()
      && !app.spotify_playing_elsewhere()
    {
      // The rebuilt Connect device may be ready before the next playback poll.
      // A reselect can have activated it before the pending Play gets here.
      let native_device_id = app.native_device_id.clone();
      drop(app);
      let idle = spotify_playback_is_idle(self, native_device_id.as_deref()).await;
      app = self.app.lock().await;
      if !app.native_context_should_drive()
        || app.pending_start_playback.is_some()
        || app
          .converted_spotify_resume_pressed_at(generation)
          .is_none()
        || app.retire_expired_parked_spotify_resume(generation)
      {
        return;
      }
      if !accept_idle_playback_probe(self, &mut app, idle) {
        app.abandon_parked_spotify_resume(generation);
        return;
      }
    }
    // Rechecked on arrival: a poll may have landed since this was queued.
    if yield_to_external_playback && app.spotify_playing_elsewhere() {
      warn!(
        "native restore {generation} skipped: another device started playing \
         since the reacquire was queued"
      );
      app.abandon_parked_spotify_resume(generation);
      let strings = app.strings();
      app.set_status_message(strings.status.infra.spotify_playing_elsewhere, 8);
      return;
    }
    let Some(player) = app
      .streaming_player
      .as_ref()
      .filter(|player| player.is_connected())
      .cloned()
    else {
      warn!("native restore {generation} skipped: no connected player; forcing recovery");
      app.force_native_streaming_recovery(true);
      if !app.native_backend_pending {
        app.clear_parked_spotify_resume(generation);
      }
      return;
    };
    let Some(snapshot) = app.begin_native_playback_restore(generation) else {
      warn!("native restore {generation} skipped: the snapshot moved on mid-restore");
      return;
    };
    app.native_load_watchdog = Some(Instant::now());
    let strings = app.strings();
    app.set_status_message(strings.status.infra.native_connection_restored, 6);

    let Some(request) = native_restore_load_request(&snapshot) else {
      warn!(
        "native restore {generation} skipped: the snapshot carries no loadable context or uris"
      );
      app.native_restore_pending = None;
      app.native_load_watchdog = None;
      app.clear_parked_spotify_resume(generation);
      let strings = app.strings();
      app.set_status_message(strings.status.infra.native_no_state, 8);
      return;
    };

    info!(
      "restoring native playback generation {} track {:?} position {} playing {}",
      generation,
      snapshot.expected_track_uri(),
      snapshot.restore_position_ms(),
      snapshot.desired_playing
    );
    // Hold the App lock through command submission so recovery cannot
    // replace or shut down this player between the check and the load.
    player.activate();
    if let Err(e) = player.load(request) {
      warn!(
        "failed to issue native playback restore generation {}: {}",
        generation, e
      );
      app.native_restore_pending = None;
      app.native_load_watchdog = None;
      let strings = app.strings();
      app.set_status_message(strings.status.infra.native_restore_retry, 8);
      app.force_native_streaming_recovery(true);
      if !app.native_backend_pending {
        app.clear_parked_spotify_resume(generation);
      }
      return;
    }

    // A rejected load leaves the resume cancellable while the player rebuilds.
    app.clear_parked_spotify_resume(generation);
    app.is_streaming_active = true;
    app.native_is_playing = Some(snapshot.desired_playing);
    app.song_progress_ms = snapshot.restore_position_ms() as u128;
    if let Some(ctx) = &mut app.current_playback_context {
      ctx.is_playing = snapshot.desired_playing;
      ctx.shuffle_state = snapshot.shuffle;
      ctx.repeat_state = snapshot.repeat;
    }
  }

  async fn pause_playback(&mut self) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      self.app.lock().await.pending_start_playback = None;
      link.pause();
      return;
    }
    #[cfg(feature = "streaming")]
    {
      let mut app = self.app.lock().await;
      app.pending_start_playback = None;
      app.native_load_watchdog = None;
      app.set_native_playback_intent(false);
    }
    // A pause on the Connect route must not leave a deferred play armed (#693).
    #[cfg(feature = "streaming")]
    if let Some(player) = current_streaming_player(self).await {
      player.cancel_play_after_transfer();
    }
    // Check if using native streaming
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      player.pause();
      // Update UI state immediately
      let mut app = self.app.lock().await;
      app.set_native_playback_intent(false);
      app.native_is_playing = Some(false);
      if let Some(ctx) = &mut app.current_playback_context {
        ctx.is_playing = false;
      }
      return;
    }

    match player_command_with_saved_device_retry(self, Method::PUT, "me/player/pause", &[], None)
      .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        if let Some(ctx) = &mut app.current_playback_context {
          ctx.is_playing = false;
        }
      }
      Err(e) => {
        #[cfg(feature = "streaming")]
        if suppressed_transient_native_command_error(self, &e).await {
          return;
        }
        // With no active device nothing plays anywhere, so the pause already holds.
        if is_no_active_device_error(&e) {
          info!("pause: no active device, nothing to pause");
          return;
        }
        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, anyhow!(e));
      }
    }
  }

  async fn next_track(&mut self) -> bool {
    if decoded_source_owns_playback(self).await {
      return false;
    }
    #[cfg(feature = "streaming")]
    {
      let mut app = self.app.lock().await;
      app.pending_start_playback = None;
      app.native_load_watchdog = None;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      link.send(crate::infra::soloist::protocol::Command::SkipNext);
      return true;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      player.next();
      return true;
    }

    if let Err(e) =
      player_command_with_saved_device_retry(self, Method::POST, "me/player/next", &[], None).await
    {
      #[cfg(feature = "streaming")]
      if suppressed_transient_native_command_error(self, &e).await {
        return false;
      }
      let mut app = self.app.lock().await;
      super::report_request_error(&mut app, anyhow!(e));
      return false;
    }
    true
  }

  async fn previous_track(&mut self) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "streaming")]
    {
      let mut app = self.app.lock().await;
      app.pending_start_playback = None;
      app.native_load_watchdog = None;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      link.send(crate::infra::soloist::protocol::Command::SkipPrev);
      return;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      player.prev();
      return;
    }

    if let Err(e) =
      player_command_with_saved_device_retry(self, Method::POST, "me/player/previous", &[], None)
        .await
    {
      #[cfg(feature = "streaming")]
      if suppressed_transient_native_command_error(self, &e).await {
        return;
      }
      let mut app = self.app.lock().await;
      super::report_request_error(&mut app, anyhow!(e));
    }
  }

  async fn force_previous_track(&mut self) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      use crate::infra::soloist::protocol::Command;
      link.send(Command::SkipPrev);
      // The second skip_prev moves back once the position reset to 0, off the pump.
      let app = Arc::clone(&self.app);
      tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let app = app.lock().await;
        if app.soloist_is_target() && app.is_current_soloist(&link) {
          link.send(Command::SkipPrev);
        }
      });
      return;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      player.prev();
      // The second prev (which actually skips back once the position has reset
      // to 0) runs on a detached task so the intentional 500ms gap doesn't
      // block every other IoEvent on the serial pump. It re-checks that the
      // same librespot still owns the sink after the gap.
      let app = Arc::clone(&self.app);
      tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let still_owns = {
          let app = app.lock().await;
          app.playback_owner() == PlaybackOwner::NativeSpotify
            && app
              .streaming_player
              .as_ref()
              .is_some_and(|current| Arc::ptr_eq(current, &player))
        };
        if still_owns {
          player.prev();
        }
      });
      return;
    }

    // First previous_track restarts the current track (if past Spotify's ~3s
    // threshold). After a short delay the second call actually skips to the
    // previous track, since the position is now back at 0.
    if let Err(e) =
      player_command_with_saved_device_retry(self, Method::POST, "me/player/previous", &[], None)
        .await
    {
      #[cfg(feature = "streaming")]
      if suppressed_transient_native_command_error(self, &e).await {
        return;
      }
      let mut app = self.app.lock().await;
      super::report_request_error(&mut app, anyhow!(e));
      return;
    }

    // Re-dispatch the second call after the delay instead of sleeping on the
    // pump: a plain PreviousTrack with the position back at 0 skips to the
    // previous track, which is exactly the second half of the double-press
    // semantics.
    // The re-send is dropped when the sink changed hands during the gap.
    let app = Arc::clone(&self.app);
    tokio::spawn(async move {
      tokio::time::sleep(std::time::Duration::from_millis(500)).await;
      let app = app.lock().await;
      if app.playback_owner() != PlaybackOwner::Spotify {
        return;
      }
      if let Some(io_tx) = app.io_tx_clone() {
        let _ = io_tx.send(IoEvent::PreviousTrack);
      }
    });
  }

  async fn seek(&mut self, position_ms: u32) -> bool {
    if decoded_source_owns_playback(self).await {
      return false;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      link.send(crate::infra::soloist::protocol::Command::Seek(
        position_ms.into(),
      ));
      return true;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      let accepted = player.seek(position_ms);
      if accepted {
        self.app.lock().await.record_native_seek(position_ms);
      }
      return accepted;
    }

    if let Err(e) = player_command_with_saved_device_retry(
      self,
      Method::PUT,
      "me/player/seek",
      &[("position_ms", position_ms.to_string())],
      None,
    )
    .await
    {
      #[cfg(feature = "streaming")]
      if suppressed_transient_native_command_error(self, &e).await {
        return false;
      }
      let mut app = self.app.lock().await;
      super::report_request_error(&mut app, anyhow!(e));
      return false;
    }
    true
  }

  async fn shuffle(&mut self, shuffle_state: bool) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      link.send(crate::infra::soloist::protocol::Command::SetShuffle(
        shuffle_state,
      ));
      let mut app = self.app.lock().await;
      app.runtime_state.shuffle_enabled = shuffle_state;
      app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
        shuffle_state,
      ));
      return;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      let _ = player.set_shuffle(shuffle_state);
      let mut app = self.app.lock().await;
      app.set_native_recovery_shuffle(shuffle_state);
      if let Some(ctx) = &mut app.current_playback_context {
        ctx.shuffle_state = shuffle_state;
      }
      app.runtime_state.shuffle_enabled = shuffle_state;
      app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
        shuffle_state,
      ));
      return;
    }

    match player_command_with_saved_device_retry(
      self,
      Method::PUT,
      "me/player/shuffle",
      &[("state", shuffle_state.to_string())],
      None,
    )
    .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        if let Some(ctx) = &mut app.current_playback_context {
          ctx.shuffle_state = shuffle_state;
        }
        app.runtime_state.shuffle_enabled = shuffle_state;
        app.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
          shuffle_state,
        ));
      }
      Err(e) => {
        #[cfg(feature = "streaming")]
        if suppressed_transient_native_command_error(self, &e).await {
          return;
        }
        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, anyhow!(e));
      }
    }
  }

  async fn repeat(&mut self, repeat_state: RepeatState) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      for command in crate::infra::soloist::protocol::repeat_commands(repeat_state) {
        link.send(command);
      }
      return;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      let _ = player.set_repeat_mode(repeat_state);
      let mut app = self.app.lock().await;
      app.set_native_recovery_repeat(repeat_state);
      if let Some(ctx) = &mut app.current_playback_context {
        ctx.repeat_state = repeat_state;
      }
      return;
    }

    let repeat_state_param: &'static str = repeat_state.into();
    match player_command_with_saved_device_retry(
      self,
      Method::PUT,
      "me/player/repeat",
      &[("state", repeat_state_param.to_string())],
      None,
    )
    .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        if let Some(ctx) = &mut app.current_playback_context {
          ctx.repeat_state = repeat_state;
        }
      }
      Err(e) => {
        #[cfg(feature = "streaming")]
        if suppressed_transient_native_command_error(self, &e).await {
          return;
        }
        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, anyhow!(e));
      }
    }
  }

  /// Sends the volume change to Spotify, either through the native streaming
  /// player or the Web API depending on which device is active.
  ///
  /// On success we clear the in-flight flag but keep `pending_volume` around.
  /// It only gets cleared when `get_current_playback` comes back with a matching
  /// volume — that's our signal that Spotify actually caught up.
  ///
  /// On error we bail and clear everything so the UI falls back to whatever
  /// the API last reported.
  async fn change_volume(&mut self, volume: u8) {
    if decoded_source_owns_playback(self).await {
      return;
    }
    #[cfg(feature = "soloist")]
    if let Some(link) = soloist_target(self).await {
      link.set_volume(volume.min(100));
      let mut app = self.app.lock().await;
      app.is_volume_change_in_flight = false;
      app.last_dispatched_volume = Some(volume);
      return;
    }
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = symmetric_playback_backend(self).await {
      player.set_volume(volume);
      let mut app = self.app.lock().await;
      if let Some(ctx) = &mut app.current_playback_context {
        ctx.device.volume_percent = Some(volume.into());
      }
      app.runtime_state.volume_percent = volume.min(100);
      app.schedule_state_save(crate::core::state::PersistedRuntimeState::volume_percent(
        volume.min(100),
      ));
      app.is_volume_change_in_flight = false;
      app.last_dispatched_volume = Some(volume);
      // Keep pending_volume set — cleared when API confirms the value matches
      return;
    }

    match player_command_with_saved_device_retry(
      self,
      Method::PUT,
      "me/player/volume",
      &[("volume_percent", volume.to_string())],
      None,
    )
    .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        if let Some(ctx) = &mut app.current_playback_context {
          ctx.device.volume_percent = Some(volume.into());
        }
        app.runtime_state.volume_percent = volume.min(100);
        app.schedule_state_save(crate::core::state::PersistedRuntimeState::volume_percent(
          volume.min(100),
        ));
        app.is_volume_change_in_flight = false;
        app.last_dispatched_volume = Some(volume);
        // Keep pending_volume set — cleared when get_current_playback confirms
      }
      Err(e) => {
        self.app.lock().await.cancel_volume_change();
        #[cfg(feature = "streaming")]
        if suppressed_transient_native_command_error(self, &e).await {
          return;
        }
        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, anyhow!(e));
      }
    }
  }

  async fn transfert_playback_to_device(&mut self, device_id: String, persist_device_id: bool) {
    // Both targets are wrong while a decoded source holds the sink: librespot
    // is paused or parked underneath, and the Web API transfer starts a second player.
    if decoded_source_owns_playback(self).await {
      self
        .show_status_message(
          self
            .strings()
            .await
            .status
            .infra
            .other_source_playing
            .to_string(),
          4,
        )
        .await;
      return;
    }
    // Enter on the parked spotatui row is the explicit rebuild.
    #[cfg(feature = "streaming")]
    {
      let mut app = self.app.lock().await;
      if app.native_device_id.as_deref() == Some(device_id.as_str())
        && app.reacquire_parked_device()
      {
        if persist_device_id {
          persist_native_device_id_if_needed(
            &mut app,
            &device_id,
            NativeDevicePreferenceUpdate::Persist,
          );
        }
        return;
      }
    }
    #[cfg(feature = "streaming")]
    let backend = transfer_playback_backend(self, &device_id).await;
    // A device change moves playback off the session's `from_tracks` load;
    // the app-owned shuffle order no longer describes what plays.
    #[cfg(feature = "streaming")]
    self.app.lock().await.clear_native_shuffle_session();
    #[cfg(feature = "streaming")]
    if let PlaybackBackend::Native(player) = backend {
      let activation_time = Instant::now();
      let native_device_id = player.device_id();
      let _ = player.transfer(None);
      player.activate();
      self
        .native_idle_recovery
        .settle_current_episode(native_player_instance(&player), activation_time);
      let mut app = self.app.lock().await;
      let saved_device_matches_native = saved_device_matches_native_player(
        app.saved_spotify_device_id().as_deref(),
        Some(&native_device_id),
        app.devices(),
        player.device_name(),
      );
      let native_preference_update = native_device_preference_update(
        app.saved_spotify_device_id().as_deref(),
        persist_device_id,
        saved_device_matches_native,
      );
      app.is_streaming_active = true;
      app.native_activation_pending = true;
      app.clear_native_handoff();
      app.native_playback_origin = None;
      app.native_device_id = Some(native_device_id.clone());
      // Drop the stale previous-device context so playback routing follows the
      // native intent (is_streaming_active) until the next poll repopulates it
      // — mirrors the non-native transfer branch below. Without this, the first
      // play can leak to the official Spotify client / 404 (#282).
      app.current_playback_context = None;
      app.last_device_activation = Some(activation_time);
      app.instant_since_last_current_playback_poll = activation_time - Duration::from_secs(6);
      persist_native_device_id_if_needed(&mut app, &native_device_id, native_preference_update);
      return;
    }

    if let Err(e) = self
      .spotify_api_request_json(
        Method::PUT,
        "me/player",
        &[],
        Some(json!({
          "device_ids": [device_id.clone()],
          "play": true
        })),
      )
      .await
    {
      let mut app = self.app.lock().await;
      super::report_request_error(&mut app, anyhow!(e));
    } else {
      let mut app = self.app.lock().await;
      if persist_device_id {
        app.remember_spotify_device(&device_id);
      }
      app.current_playback_context = None;
      app.poll_playback_soon();

      #[cfg(feature = "streaming")]
      {
        // If transferring away from native, update flag
        app.is_streaming_active = false;
        app.native_playback_origin = None;
        app.clear_native_playback_recovery();
      }
    }
  }

  #[cfg(feature = "streaming")]
  async fn auto_select_streaming_device(
    &mut self,
    device_name: String,
    persist_device_id: bool,
    yield_to_external_playback: bool,
  ) {
    if let Some(player) = current_streaming_player(self).await {
      let activation_time = Instant::now();
      let native_device_id = player.device_id();
      let (should_transfer, external_playback_active, native_preference_update) = {
        let app = self.app.lock().await;
        let saved_device_matches_native = saved_device_matches_native_player(
          app.saved_spotify_device_id().as_deref(),
          Some(&native_device_id),
          app.devices(),
          player.device_name(),
        );
        let recent_activation = app
          .last_device_activation
          .is_some_and(|instant| instant.elapsed() < Duration::from_secs(5));
        // Recovery re-registration only (startup passes false): if the
        // refreshed context shows another device actively playing, register
        // idle instead of transferring playback off it.
        let external_playback_active = app.current_playback_context.as_ref().is_some_and(|ctx| {
          should_yield_native_recovery(
            yield_to_external_playback,
            ctx.is_playing,
            ctx.device.id.as_deref(),
            &native_device_id,
          )
        });
        (
          !app.native_activation_pending
            && !app.is_streaming_active
            && !recent_activation
            && !external_playback_active,
          external_playback_active,
          native_device_preference_update(
            app.saved_spotify_device_id().as_deref(),
            persist_device_id,
            saved_device_matches_native,
          ),
        )
      };

      {
        let mut app = self.app.lock().await;
        if external_playback_active {
          clear_native_recovery_intent_for_external_playback(&mut app);
          let strings = app.strings();
          app.set_status_message(strings.status.infra.spotify_playing_elsewhere, 8);
        } else {
          app.is_streaming_active = true;
          app.native_activation_pending = true;
          app.last_device_activation = Some(activation_time);
          app.instant_since_last_current_playback_poll = activation_time - Duration::from_secs(6);
        }
      }

      if !external_playback_active {
        if should_transfer {
          let _ = player.transfer(None);
        }
        player.activate();
      }
      self
        .native_idle_recovery
        .settle_current_episode(native_player_instance(&player), activation_time);

      let (generation, devices_revision) = {
        let mut app = self.app.lock().await;
        app.is_streaming_active = !external_playback_active;
        app.native_activation_pending = false;
        app.native_device_id = Some(native_device_id.clone());
        if external_playback_active {
          app.last_device_activation = None;
        } else {
          app.last_device_activation = Some(activation_time);
          app.instant_since_last_current_playback_poll = activation_time - Duration::from_secs(6);
        }
        persist_native_device_id_if_needed(&mut app, &native_device_id, native_preference_update);
        (
          app.native_recovery_generation(),
          app.plugin_data_generations.get(PluginDataKind::Devices),
        )
      };

      // Refresh the picker off the pump. An explicit refresh or a replacement
      // backend while registration was pending takes precedence.
      let app = Arc::clone(&self.app);
      let player = Arc::downgrade(&player);
      tokio::spawn(async move {
        wait_for_native_registration(&native_device_id).await;
        let Ok(payload) =
          super::requests::spotify_get_typed_for::<DevicePayload>("me/player/devices", &[]).await
        else {
          return;
        };
        if !spotify_payload_confirms_native_device(&payload, &native_device_id)
          && !payload
            .devices
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(&device_name))
        {
          return;
        }
        let Some(player) = player.upgrade() else {
          return;
        };
        let mut app = app.lock().await;
        if !app.native_player_is_current(&player, generation)
          || app.plugin_data_generations.get(PluginDataKind::Devices) != devices_revision
        {
          return;
        }
        app.set_devices(payload);
        app.plugin_data_generations.bump(PluginDataKind::Devices);
      });
    }
  }

  async fn ensure_playback_continues(&mut self, previous_track_id: String) {
    if !self.app.lock().await.native_context_should_drive() {
      info!("continuation for {previous_track_id}: skipped, another player owns the sink");
      return;
    }
    #[cfg(feature = "streaming")]
    let native_active = is_native_streaming_active_for_playback(self).await;
    #[cfg(feature = "streaming")]
    info!("continuation for {previous_track_id}: handling, native_active={native_active}");
    #[cfg(feature = "streaming")]
    if native_active {
      let (transition_advanced, raw_next, raw_list_exhausted) = {
        let app = self.app.lock().await;
        (
          app.native_transition_has_advanced(&previous_track_id),
          app.native_raw_list_next_request(&previous_track_id),
          app.native_raw_list_playback_exhausted(&previous_track_id),
        )
      };
      if transition_advanced {
        info!("continuation for {previous_track_id}: playback already advanced");
        return;
      }
      if let Some(next) = raw_next {
        info!("continuation for {previous_track_id}: starting next raw-list track");
        let uris = next
          .uris
          .map(|items| crate::infra::network::ids::playable_ids(&items));
        self.start_playback(None, uris, next.offset, None).await;
        return;
      }
      if raw_list_exhausted {
        // A raw URI list with repeat off has no track after the one that just
        // ended, so stopping is the correct outcome. Record stopped intent so
        // the progress watchdog does not read the silence as a stall and
        // rebuild the backend, and so a later recovery cannot replay the
        // final track.
        info!("continuation for {previous_track_id}: raw uri list exhausted; staying stopped");
        self.app.lock().await.set_native_playback_intent(false);
        return;
      }
    }

    // Check if we are paused/stopped
    let context = self
      .spotify_get_typed::<Option<rspotify::model::CurrentPlaybackContext>>("me/player", &[])
      .await;

    if let Ok(Some(ctx)) = context {
      if !ctx.is_playing {
        let current_id = ctx.item.as_ref().and_then(|item| match item {
          PlayableItem::Track(t) => t.id.as_ref().map(|id| id.id().to_string()),
          PlayableItem::Episode(e) => Some(e.id.id().to_string()),
          _ => None,
        });
        let still_on_finished_track = current_id.as_deref().is_some_and(|current| {
          spotify_item_identity(current) == spotify_item_identity(&previous_track_id)
        }) && ctx
          .progress
          .map(|d: TimeDelta| d.num_milliseconds())
          .unwrap_or(0)
          == 0;

        if still_on_finished_track {
          log::info!(
            "continuation for {previous_track_id}: still on finished track, skipping ahead"
          );
          #[cfg(feature = "streaming")]
          if native_active {
            let native_device_id = self.app.lock().await.native_device_id.clone();
            let Some(native_device_id) = native_device_id else {
              let mut app = self.app.lock().await;
              app.force_native_streaming_recovery(true);
              return;
            };
            if let Err(e) = self
              .spotify_api_request_json(
                Method::POST,
                "me/player/next",
                &[("device_id", native_device_id)],
                None,
              )
              .await
            {
              warn!("failed to advance stalled native playback via Web API: {e}");
              self.app.lock().await.force_native_streaming_recovery(true);
            }
            return;
          }

          self.next_track().await;
        } else if current_id.is_some() {
          // Spirc may already have selected the next item but left it paused.
          // Resume that item instead of issuing another skip and losing a track.
          log::info!(
            "continuation for {previous_track_id}: resuming the already-selected next item"
          );
          self.start_playback(None, None, None, None).await;
        } else {
          warn!(
            "continuation for {previous_track_id}: paused with no current item; nothing to resume"
          );
        }
      } else {
        info!("continuation for {previous_track_id}: the API already reports playback running");
      }
    } else {
      warn!(
        "continuation for {previous_track_id}: no playback context from the API; nothing to resume"
      );
    }
  }

  async fn resume_spotify_context(
    &mut self,
    context_uri: Option<String>,
    resume_track_uri: Option<String>,
  ) {
    use crate::infra::network::ids;
    let context = context_uri.as_deref().and_then(ids::play_context_id);
    let track = resume_track_uri.as_deref().and_then(ids::playable_id);

    // Reuse the existing `start_playback` machinery (device activation/transfer
    // included). Passing the resume track as a single-item `uris` alongside the
    // context yields an offset-by-uri start (see `api_playback_offset_json` /
    // `native_load_request`), i.e. the context resumes at that track. A plain
    // `spirc.play()` can't do this after a direct `player.load`, which is why
    // the context is re-loaded here.
    match (context, track) {
      (Some(context), Some(track)) => {
        self
          .start_playback(
            Some(PlaybackContext::Context(context)),
            Some(vec![track]),
            None,
            None,
          )
          .await;
      }
      (Some(context), None) => {
        self
          .start_playback(Some(PlaybackContext::Context(context)), None, None, None)
          .await;
      }
      (None, Some(track)) => {
        self
          .start_playback(None, Some(vec![track]), None, None)
          .await;
      }
      (None, None) => {
        let mut app = self.app.lock().await;
        let strings = app.strings();
        app.set_status_message(strings.status.infra.queue_finished, 3);
      }
    }
  }

  async fn add_item_to_queue(&mut self, item: PlayableId<'static>) {
    match self
      .spotify_api_request_json(
        Method::POST,
        "me/player/queue",
        &[("uri", item.uri())],
        None,
      )
      .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        let strings = app.strings();
        app.set_status_message(strings.status.infra.queue_added.to_string(), 3);
        // The now playing panel lists the queue: show the new item now.
        app.request_up_next();
      }
      Err(e) => {
        #[cfg(feature = "streaming")]
        if suppressed_transient_native_command_error(self, &e).await {
          return;
        }
        let mut app = self.app.lock().await;
        super::report_request_error(&mut app, anyhow!(e));
      }
    }
  }

  async fn get_queue(&mut self) {
    match self
      .spotify_get_typed::<CurrentUserQueue>("me/player/queue", &[])
      .await
    {
      Ok(q) => {
        use crate::core::app::QueueState;
        use crate::infra::network::mapping;
        let domain_queue = QueueState {
          currently_playing: q
            .currently_playing
            .as_ref()
            .and_then(mapping::playable_info),
          queue: q.queue.iter().filter_map(mapping::playable_info).collect(),
        };
        let mut app = self.app.lock().await;
        app.queue = Some(domain_queue);
        app
          .plugin_data_generations
          .bump(crate::core::app::PluginDataKind::Queue);
      }
      Err(e) => {
        let mut app = self.app.lock().await;
        app.queue = None;
        // Bump on failure too: completion (not success) is what plugin data
        // requests wait on.
        app
          .plugin_data_generations
          .bump(crate::core::app::PluginDataKind::Queue);
        let strings = app.strings();
        app.set_status_message(strings.status.infra.queue_load_failed.to_string(), 3);
        log::warn!("get_queue failed: {}", e);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use rspotify::model::{
    artist::SimplifiedArtist, idtypes::TrackId, track::FullTrack, SimplifiedAlbum,
  };
  #[cfg(feature = "streaming")]
  use rspotify::model::{device::Device, DeviceType};
  use rspotify::prelude::Id;
  use std::collections::HashMap;

  fn playable_track(id: &str) -> PlayableId<'static> {
    PlayableId::Track(TrackId::from_id(id).unwrap().into_static())
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_native_preload_targets_only_the_explicit_start_track() {
    let app = App::default();
    let tracks = ["spotify:track:a".to_owned(), "spotify:track:b".to_owned()];
    let list = Some(tracks.as_slice());
    let playlist = Some("spotify:playlist:p");
    assert_eq!(
      native_preload_uri(&app, playlist, list, Some(1)),
      Some("spotify:track:a")
    );
    assert_eq!(
      native_preload_uri(&app, None, list, None),
      Some("spotify:track:a")
    );
    assert_eq!(
      native_preload_uri(&app, None, list, Some(1)),
      Some("spotify:track:b")
    );
    assert_eq!(native_preload_uri(&app, None, list, Some(2)), None);
    assert_eq!(native_preload_uri(&app, playlist, None, Some(1)), None);
    assert_eq!(native_preload_uri(&app, None, Some(&[]), None), None);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_native_preload_resolves_an_album_offset_only_from_the_matching_album() {
    use crate::core::app::{AlbumTableContext, SelectedFullAlbum};
    use crate::core::plugin_api::AlbumInfo;
    let album = Some("spotify:album:a");
    let mut app = App::default();
    app.album_table_context = AlbumTableContext::Full;
    app.selected_album_full = Some(SelectedFullAlbum {
      album: AlbumInfo {
        uri: album.map(str::to_owned),
        tracks: vec![
          queued_track("spotify:track:a"),
          queued_track("spotify:track:b"),
        ],
        total_tracks: Some(2),
        ..Default::default()
      },
      selected_index: 0,
    });
    assert_eq!(
      native_preload_uri(&app, album, None, Some(1)),
      Some("spotify:track:b")
    );
    assert_eq!(
      native_preload_uri(&app, Some("spotify:album:other"), None, Some(1)),
      None
    );
    assert_eq!(native_preload_uri(&app, album, None, Some(2)), None);
    app.selected_album_full.as_mut().unwrap().album.total_tracks = Some(3);
    assert_eq!(native_preload_uri(&app, album, None, Some(1)), None);
  }

  #[tokio::test]
  async fn a_playback_poll_is_timestamped_before_waiting_for_the_app_lock() {
    use crate::core::test_helpers::playing_with_art;
    use std::{
      cell::RefCell,
      future::{poll_fn, Future},
      rc::Rc,
      task::Poll,
      time::Duration,
    };

    const TRACK: &str = "0000000000000000000001";
    let app = Arc::new(tokio::sync::Mutex::new(App::default()));
    let held_lock = Rc::new(RefCell::new(None));
    let lock_in_fake = Rc::clone(&held_lock);
    let app_in_fake = Arc::clone(&app);
    let _fake = super::super::requests::fake::use_scripted_spotify(move |method, path, _, _| {
      assert_eq!(*method, Method::GET);
      assert_eq!(path, "me/player");
      *lock_in_fake.borrow_mut() = Some(Arc::clone(&app_in_fake).try_lock_owned().unwrap());
      Ok(serde_json::to_value(playing_with_art(TRACK, "")).unwrap())
    });
    let mut network = Network::new(None, &app);
    let mut poll = std::pin::pin!(network.get_current_playback());
    poll_fn(|cx| {
      assert!(poll.as_mut().poll(cx).is_pending());
      Poll::Ready(())
    })
    .await;
    let guard = held_lock
      .borrow_mut()
      .take()
      .expect("the response has arrived");
    let response_has_arrived_at = Instant::now();
    tokio::time::sleep(Duration::from_millis(1)).await;
    drop(guard);
    poll.await.unwrap();

    let app = app.lock().await;
    assert_eq!(app.last_track_id.as_deref(), Some(TRACK));
    assert!(app.instant_since_last_current_playback_poll <= response_has_arrived_at);
  }

  #[cfg(feature = "soloist")]
  fn soloist_seek_ready_to_dispatch() -> (
    App,
    Arc<SpotifySeekRequest>,
    tokio::sync::mpsc::UnboundedReceiver<crate::infra::soloist::link::QueuedCommand>,
  ) {
    use crate::core::{test_helpers::playing_with_art, user_config::UserConfig};
    use crate::infra::soloist::{protocol::Event, SoloistLink};
    use std::{sync::mpsc::channel, time::SystemTime};

    const DEVICE: &str = "soloist-device";
    const TRACK: &str = "0000000000000000000001";
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (link, commands) = SoloistLink::test_pair(DEVICE);
    app.install_soloist_link(link.clone());
    link.apply(&Event::Device { is_active: true });
    link.apply(&Event::Track {
      uri: Some(format!("spotify:track:{TRACK}")),
      is_episode: false,
    });
    let mut context = playing_with_art(TRACK, "");
    context.device.id = Some(DEVICE.into());
    app.set_polled_playback(context, Instant::now());
    app.seek_to(30_000);
    let IoEvent::SpotifySeek(request) = rx.try_recv().unwrap() else {
      panic!("expected a Soloist seek");
    };
    (app, request, commands)
  }

  #[cfg(feature = "soloist")]
  #[tokio::test]
  async fn a_soloist_seek_discarded_before_writing_never_starts_settling() {
    let (app, request, mut commands) = soloist_seek_ready_to_dispatch();
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let mut network = Network::new(None, &app);
    apply_spotify_seek(&mut network, &request).await;

    assert!(app.lock().await.command_poll_at().is_none());
    // A target switch makes the writer discard the queued command.
    drop(commands.try_recv().unwrap());
    tokio::time::timeout(Duration::from_secs(2), async {
      while app.lock().await.spotify_seek_request_is_current(&request) {
        tokio::task::yield_now().await;
      }
    })
    .await
    .expect("the discarded command releases the seek hold");
  }

  #[cfg(feature = "soloist")]
  #[tokio::test(start_paused = true)]
  async fn a_soloist_seek_without_a_write_receipt_times_out_after_three_seconds() {
    use crate::infra::soloist::protocol::Command;

    let (app, request, mut commands) = soloist_seek_ready_to_dispatch();
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let mut network = Network::new(None, &app);
    apply_spotify_seek(&mut network, &request).await;
    let queued = commands
      .try_recv()
      .expect("the seek awaits a write receipt");
    assert_eq!(queued.command, Command::Seek(30_000));

    tokio::time::sleep(Duration::from_millis(2_990)).await;
    assert!(app.lock().await.spotify_seek_request_is_current(&request));

    let released = tokio::time::timeout(Duration::from_millis(20), async {
      while app.lock().await.spotify_seek_request_is_current(&request) {
        tokio::time::sleep(Duration::from_millis(1)).await;
      }
    })
    .await;
    // Keep the receipt unanswered until the deadline has passed.
    drop(queued);
    assert!(
      released.is_ok(),
      "the seek still holds playback after the three-second write deadline"
    );
    assert!(app.lock().await.command_poll_at().is_some());
  }

  #[cfg(feature = "soloist")]
  #[tokio::test]
  async fn a_soloist_seek_to_track_end_only_skips_the_live_target() {
    use crate::core::test_helpers::playing_with_art;
    use crate::infra::soloist::protocol::{Command, Event};
    use crate::infra::soloist::SoloistLink;

    const DEVICE: &str = "soloist-device";
    const TRACK: &str = "0000000000000000000001";
    let expected_uri = format!("spotify:track:{TRACK}");
    let other_uri = "spotify:track:0000000000000000000002";
    for (changed, live_uri) in [
      (true, None),
      (true, Some(other_uri)),
      (true, Some(expected_uri.as_str())),
      (false, Some(expected_uri.as_str())),
    ] {
      let (tx, rx) = std::sync::mpsc::channel();
      let mut app = App::new(
        tx,
        crate::core::user_config::UserConfig::new(),
        Some(std::time::SystemTime::now()),
      );
      let (link, mut commands) = SoloistLink::test_pair(DEVICE);
      let track = |uri: Option<&str>| Event::Track {
        uri: uri.map(str::to_string),
        is_episode: false,
      };
      link.apply(&Event::Device { is_active: true });
      link.apply(&track(Some(&expected_uri)));
      app.install_soloist_link(link.clone());
      let mut context = playing_with_art(TRACK, "https://example.invalid/art");
      context.device.id = Some(DEVICE.to_string());
      app.set_polled_playback(context, Instant::now());
      app.seek_to(u32::MAX);
      let IoEvent::SpotifySeek(request) = rx.try_recv().expect("expected a seek") else {
        panic!("expected a bound Spotify request");
      };
      assert!(matches!(request.command, SpotifySeekCommand::NextTrack));
      assert!(app.spotify_seek_request_is_current(&request));

      // The link can report A -> B -> A before the pump or the next Connect poll.
      if changed {
        link.apply(&track(Some(other_uri)));
        link.apply(&track(live_uri));
      }
      let app = Arc::new(tokio::sync::Mutex::new(app));
      let mut network = Network::new(None, &app);
      apply_spotify_seek(&mut network, &request).await;

      let queued = commands.try_recv().ok();
      assert_eq!(
        queued.as_ref().map(|queued| &queued.command),
        (!changed).then_some(&Command::SkipNext)
      );
      let app = app.lock().await;
      assert_eq!(app.spotify_seek_request_is_current(&request), !changed);
      assert_eq!(app.command_poll_at().is_some(), changed);
    }
  }

  #[test]
  fn player_context_name_reads_the_named_context() {
    let named = json!({ "context": { "uri": "spotify:playlist:x", "name": " Mix " } });
    assert_eq!(
      player_context_name(&named),
      Some(("spotify:playlist:x".to_string(), "Mix".to_string()))
    );
    for value in [
      json!({ "context": { "uri": "spotify:playlist:x", "name": null } }),
      json!({ "context": { "uri": "spotify:playlist:x", "name": "  " } }),
      json!({ "context": null }),
    ] {
      assert_eq!(player_context_name(&value), None, "{value}");
    }
  }

  #[test]
  fn no_active_device_error_matches_spotify_404_payload() {
    let e = anyhow!(
      "{}",
      r#"Spotify API 404 Not Found failed: {
  "error" : {
    "status" : 404,
    "message" : "Player command failed: No active device found",
    "reason" : "NO_ACTIVE_DEVICE"
  }
}"#
    );
    assert!(is_no_active_device_error(&e));
    assert!(!is_no_active_device_error(&anyhow!(
      "Spotify API 404 Not Found failed: Device not found"
    )));
  }

  /// Every classifier in this file matches on the *text* of a failure, and
  /// every test around them hand-builds that text with `anyhow!`. So a change
  /// to `SpotifyApiError`'s `Display` would stop spotatui recognising "no
  /// active device" at runtime while all of those tests still passed. This one
  /// renders a real error value through the real `Display` — endpoint and all
  /// — and re-asks the classifiers.
  #[test]
  fn the_real_error_text_still_reads_as_no_active_device() {
    let error: anyhow::Error = crate::infra::network::requests::SpotifyApiError {
      localized_body: None,
      status: reqwest::StatusCode::NOT_FOUND,
      body: r#"{"error":{"status":404,"message":"Player command failed: No active device found","reason":"NO_ACTIVE_DEVICE"}}"#
        .to_string(),
      detail: None,
      endpoint: Some("PUT /v1/me/player/play?device_id=1a2b3c".to_string()),
    }
    .into();
    let text = error.to_string();

    assert!(is_no_active_device_error(&error), "{text}");
    assert!(is_not_found_error(&error), "{text}");
    assert!(
      !crate::infra::network::requests::is_rate_limited_error(&error),
      "{text}"
    );
    assert!(
      !crate::infra::network::requests::is_transient_network_error(&error),
      "{text}"
    );
  }

  /// The playback poll's inline branches key off the bare status text.
  #[test]
  fn the_real_error_text_still_carries_the_status_the_playback_poll_matches() {
    for (status, needle) in [
      (401u16, "401"),
      (429, "Too Many Requests"),
      (503, "Service Unavailable"),
      (504, "504"),
    ] {
      let error: anyhow::Error = crate::infra::network::requests::SpotifyApiError {
        localized_body: None,
        status: reqwest::StatusCode::from_u16(status).unwrap(),
        body: "upstream said no".to_string(),
        detail: None,
        endpoint: Some("GET /v1/me/player?additional_types=episode,track".to_string()),
      }
      .into();

      assert!(error.to_string().contains(needle), "{error}");
    }
  }

  /// Regression test for `current_playback_poll_is_transient`: it used to
  /// hand-check `"error sending request for url"`, a needle `without_url()`
  /// deletes, which fell through to the full-screen error route on a dropped
  /// connection instead of retrying quietly. Binds a real listener and closes
  /// it immediately so nothing answers, then rebuilds the exact wrapping
  /// `get_current_playback` applies around the transport failure - a
  /// hand-built string using only the old long needle would not have caught
  /// this regression.
  #[tokio::test]
  async fn a_dropped_connection_still_reads_as_transient_after_the_url_is_stripped() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let reqwest_err = reqwest::Client::new()
      .get(format!("http://{addr}/"))
      .send()
      .await
      .expect_err("nothing listens on the closed port");
    let err = anyhow!("Spotify API request failed: {}", reqwest_err.without_url());

    assert!(current_playback_poll_is_transient(&err), "{err}");
  }

  #[test]
  fn saved_device_retry_needs_the_error_and_a_device_and_no_native_claim() {
    assert_eq!(
      saved_device_retry(true, Some("dev1"), false),
      Some("dev1".to_string())
    );
    assert_eq!(saved_device_retry(true, Some("dev1"), true), None);
    assert_eq!(saved_device_retry(true, None, false), None);
    assert_eq!(saved_device_retry(false, Some("dev1"), false), None);
  }

  #[tokio::test]
  async fn an_idle_playback_response_clears_the_previous_remote_track() {
    use crate::core::app::App;
    use crate::core::test_helpers::playing_with_art;
    use crate::infra::media_metadata::current_playback_snapshot;
    use crate::infra::network::requests::fake::use_in_memory_spotify;
    use tokio::sync::Mutex;

    let mut app = App::default();
    app.current_playback_context = Some(playing_with_art("a", "https://example.invalid/art"));
    assert!(current_playback_snapshot(&app).is_some());
    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(Some(crate::core::auth::SpotifyLogin::new()), &app);
    let _spotify = use_in_memory_spotify(vec![("me/player", None, Value::Null)]);

    network.get_current_playback().await;

    let app = app.lock().await;
    assert!(app.api_error().is_empty());
    assert!(current_playback_snapshot(&app).is_none());
    assert!(!app.spotify_external_device_active());
  }

  #[tokio::test]
  async fn an_unrelated_playback_404_keeps_the_original_error_and_context() {
    use crate::core::app::App;
    use crate::core::test_helpers::playing_with_art;
    use crate::infra::media_metadata::current_playback_snapshot;
    use crate::infra::network::requests::{fake::use_scripted_spotify, SpotifyApiError};
    use tokio::sync::Mutex;

    let mut app = App::default();
    app.current_playback_context = Some(playing_with_art("a", "https://example.invalid/art"));
    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(Some(crate::core::auth::SpotifyLogin::new()), &app);
    let _spotify = use_scripted_spotify(|method, path, _, _| {
      assert_eq!(*method, Method::GET);
      assert_eq!(path, "me/player");
      Err(
        SpotifyApiError {
          status: reqwest::StatusCode::NOT_FOUND,
          body: "Playback metadata not found".into(),
          localized_body: None,
          detail: None,
          endpoint: None,
        }
        .into(),
      )
    });

    let error = network.get_current_playback().await.unwrap_err();

    assert!(is_not_found_error(&error), "{error}");
    let app = app.lock().await;
    assert!(current_playback_snapshot(&app).is_some());
    assert!(app.api_error().contains("Playback metadata not found"));
  }

  #[tokio::test]
  async fn pause_with_no_active_device_is_not_an_error() {
    use crate::core::app::{App, RouteId};
    use crate::infra::network::metadata::tests::{fake_spotify_login, read_http_request};
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Mutex;

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
      let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;
        assert!(request.starts_with("PUT /v1/me/player/pause"), "{request}");
        let body = r#"{"error":{"status":404,"message":"Player command failed: No active device found","reason":"NO_ACTIVE_DEVICE"}}"#;
        let response = format!(
          "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
          body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
      });

      let (tx, _rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        crate::core::user_config::UserConfig::new(),
        Some(std::time::SystemTime::now()),
      )));
      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);

      network.pause_playback().await;
      server.await.unwrap();

      let app = app.lock().await;
      assert_eq!(app.api_error(), "");
      assert_ne!(app.get_current_route().id, RouteId::Error);
    })
    .await
    .expect("pause test timed out");
  }

  #[cfg(feature = "streaming")]
  async fn no_active_device_server<const N: usize>(
    commands: [&'static str; N],
  ) -> (String, tokio::task::JoinHandle<()>) {
    use crate::infra::network::metadata::tests::read_http_request;
    use tokio::io::AsyncWriteExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
      let body = r#"{"error":{"status":404,"reason":"NO_ACTIVE_DEVICE"}}"#;
      let response = format!(
        "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
      );
      for command in commands {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;
        assert!(
          request.starts_with(&format!("PUT /v1/me/player/{command} ")),
          "{request}"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
      }
    });
    (base_url, server)
  }

  /// Answers `200` for each `me/player/*` command, so the Web API context
  /// route reaches its success arm.
  #[cfg(feature = "streaming")]
  async fn ok_server<const N: usize>(
    commands: [&'static str; N],
  ) -> (String, tokio::task::JoinHandle<()>) {
    use crate::infra::network::metadata::tests::read_http_request;
    use tokio::io::AsyncWriteExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
      let body = "{}";
      let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
      );
      for command in commands {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;
        assert!(
          request.starts_with(&format!("PUT /v1/me/player/{command}?")),
          "{request}"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
      }
    });
    (base_url, server)
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_bare_resume_keeps_the_playlist_parked_by_no_active_device() {
    use crate::core::user_config::UserConfig;
    use crate::infra::network::metadata::tests::fake_spotify_login;
    use tokio::sync::Mutex;

    const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
    tokio::time::timeout(Duration::from_secs(30), async {
      let (base_url, server) = no_active_device_server(["play", "play"]).await;

      let (tx, rx) = std::sync::mpsc::channel();
      let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
      app.native_backend_pending = true;
      app.last_track_id = Some("spotify:track:0000000000000000000001".to_string());
      assert!(app
        .prepare_native_playback_recovery(42_000, false)
        .is_some());
      let app = Arc::new(Mutex::new(app));
      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);
      network
        .start_playback(
          crate::infra::network::ids::playback_context(PLAYLIST),
          None,
          Some(3),
          None,
        )
        .await;
      network.start_playback(None, None, None, None).await;
      server.await.unwrap();

      let mut app = app.lock().await;
      assert!(app.api_error().is_empty());
      assert!(app
        .native_playback_recovery
        .as_ref()
        .is_some_and(|s| !s.desired_playing));
      app.replay_pending_start_playback();
      assert!(matches!(
        rx.try_recv(),
        Ok(IoEvent::ReplayStartPlayback(ref request))
          if request.context_uri.as_deref() == Some(PLAYLIST) && request.offset == Some(3)
      ));
    })
    .await
    .expect("playback test timed out");
  }

  /// The API round trip can outlive the press's window; the re-park after it
  /// must keep the request the replay carried, not mint a fresh deadline or
  /// reset the retry budget.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_api_fallback_repark_keeps_the_replay_deadline_and_retries() {
    use crate::core::user_config::UserConfig;
    use crate::infra::network::ids;
    use crate::infra::network::metadata::tests::fake_spotify_login;
    use tokio::sync::Mutex;

    const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
    tokio::time::timeout(Duration::from_secs(30), async {
      let (base_url, server) = ok_server(["play", "shuffle"]).await;

      let (tx, _rx) = std::sync::mpsc::channel();
      let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
      let mut request =
        crate::core::app::StartPlaybackRequest::pressed(Some(PLAYLIST.to_string()), None, Some(3));
      request.pressed_at = Instant::now() - Duration::from_secs(2);
      request.recovery_attempts = 2;
      app.park_start_playback(Some(PLAYLIST.to_string()), None, Some(3), Some(&request));
      let app = Arc::new(Mutex::new(app));
      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);

      start_native_context_via_api(
        &mut network,
        "device-1".to_string(),
        ids::playback_context(PLAYLIST).unwrap(),
        None,
        Some(3),
        false,
        Some(&request),
      )
      .await;
      server.await.unwrap();

      let app = app.lock().await;
      let pending = app.pending_start_playback.as_ref().unwrap();
      assert_eq!(
        pending.pressed_at, request.pressed_at,
        "the press time survives the round trip"
      );
      assert_eq!(
        pending.recovery_attempts, 2,
        "the retry budget survives the round trip"
      );
      assert!(app.native_load_watchdog.is_some());
      assert!(app.api_error().is_empty());
    })
    .await
    .expect("playback test timed out");
  }

  /// An expired replay arriving at the fallback is retired before any HTTP
  /// goes out: no re-park, no request on the wire.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_expired_replay_at_the_api_fallback_is_retired_before_the_request() {
    use crate::core::user_config::UserConfig;
    use crate::infra::network::ids;
    use crate::infra::network::metadata::tests::fake_spotify_login;
    use tokio::sync::Mutex;

    const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
    tokio::time::timeout(Duration::from_secs(30), async {
      let (tx, _rx) = std::sync::mpsc::channel();
      let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
      let mut request =
        crate::core::app::StartPlaybackRequest::pressed(Some(PLAYLIST.to_string()), None, Some(3));
      request.pressed_at =
        Instant::now() - crate::core::app::max_parked_start_age() - Duration::from_secs(5);
      request.recovery_attempts = 2;
      app.park_start_playback(Some(PLAYLIST.to_string()), None, Some(3), Some(&request));
      let app = Arc::new(Mutex::new(app));
      // A closed port: if the retirement ever skips, the HTTP call fails
      // loudly into api_error instead of the assertions below passing.
      let (spotify, _fake) = fake_spotify_login("http://127.0.0.1:1/v1/".to_string());
      let mut network = Network::new(Some(spotify), &app);

      start_native_context_via_api(
        &mut network,
        "device-1".to_string(),
        ids::playback_context(PLAYLIST).unwrap(),
        None,
        Some(3),
        false,
        Some(&request),
      )
      .await;

      let app = app.lock().await;
      assert!(app.pending_start_playback.is_none());
      assert!(app.native_load_watchdog.is_none(), "no re-park happened");
      assert!(app.api_error().is_empty(), "retirement precedes any HTTP");
      assert_eq!(
        app.status_message(),
        Some(crate::core::i18n::EN.status.app.native_request_expired)
      );
    })
    .await
    .expect("playback test timed out");
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_pause_during_rebuild_disarms_a_parked_resume() {
    use crate::infra::network::metadata::tests::fake_spotify_login;
    use tokio::sync::Mutex;

    tokio::time::timeout(Duration::from_secs(30), async {
      let (base_url, server) = no_active_device_server(["play", "pause"]).await;
      let mut app = App::default();
      app.native_backend_pending = true;
      app.last_track_id = Some("spotify:track:0000000000000000000001".to_string());
      app.prepare_native_playback_recovery(42_000, false).unwrap();
      let app = Arc::new(Mutex::new(app));
      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);

      network.start_playback(None, None, None, None).await;
      assert!(
        app
          .lock()
          .await
          .native_playback_recovery
          .as_ref()
          .unwrap()
          .desired_playing
      );
      network.pause_playback().await;
      server.await.unwrap();

      let app = app.lock().await;
      assert!(app.pending_start_playback.is_none());
      assert!(
        !app
          .native_playback_recovery
          .as_ref()
          .unwrap()
          .desired_playing
      );
    })
    .await
    .expect("playback test timed out");
  }

  #[tokio::test]
  async fn only_a_successful_command_polls_sooner() {
    use crate::core::app::App;
    use crate::infra::network::metadata::tests::{fake_spotify_login, read_http_request};
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Mutex;

    // Generous: every HTTP test shares the API pacing limiter.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
      let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
      let server = tokio::spawn(async move {
        let forbidden = r#"{"error":{"status":403,"message":"Restricted device"}}"#;
        for response in [
          format!(
            "HTTP/1.1 403 Forbidden\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{forbidden}",
            forbidden.len()
          ),
          "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_string(),
        ] {
          let (mut stream, _) = listener.accept().await.unwrap();
          let request = read_http_request(&mut stream).await;
          assert!(request.starts_with("POST /v1/me/player/next"), "{request}");
          stream.write_all(response.as_bytes()).await.unwrap();
        }
      });

      let (tx, _rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        crate::core::user_config::UserConfig::new(),
        Some(std::time::SystemTime::now()),
      )));
      let (spotify, _fake) = fake_spotify_login(base_url);
      let network = Network::new(Some(spotify), &app);
      let failed =
        player_command_with_saved_device_retry(&network, Method::POST, "me/player/next", &[], None)
          .await;
      assert!(failed.is_err());
      assert!(app.lock().await.command_poll_at().is_none());

      let sent_at = Instant::now();
      player_command_with_saved_device_retry(&network, Method::POST, "me/player/next", &[], None)
        .await
        .unwrap();
      server.await.unwrap();
      // About a second after the command went through.
      assert!(app
        .lock()
        .await
        .command_poll_at()
        .is_some_and(|at| at >= sent_at + std::time::Duration::from_secs(1)));
    })
    .await
    .unwrap();
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_empty_poll_after_a_handoff_forgets_the_phone_so_space_can_pull_back() {
    use crate::core::app::App;
    use crate::infra::network::metadata::tests::{fake_spotify_login, read_http_request};
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Mutex;

    // Generous: every HTTP test shares the API pacing limiter.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
      let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
      let server = tokio::spawn(async move {
        let phone = r#"{"device":{"id":"phone","is_active":true,"is_private_session":false,"is_restricted":false,"name":"iPhone","type":"Smartphone","volume_percent":50},"repeat_state":"off","shuffle_state":false,"context":null,"timestamp":1700000000000,"progress_ms":0,"is_playing":false,"item":null,"currently_playing_type":"track","actions":{"disallows":{}}}"#;
        for response in [
          format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{phone}",
            phone.len()
          ),
          "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_string(),
        ] {
          let (mut stream, _) = listener.accept().await.unwrap();
          let request = read_http_request(&mut stream).await;
          assert!(request.starts_with("GET /v1/me/player"), "{request}");
          stream.write_all(response.as_bytes()).await.unwrap();
        }
      });

      let (tx, _rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        crate::core::user_config::UserConfig::new(),
        Some(std::time::SystemTime::now()),
      )));
      app.lock().await.mark_native_handed_off();
      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);

      // The paused phone still holds the playback: Space must leave it there.
      network.get_current_playback().await.unwrap();
      {
        let app = app.lock().await;
        assert!(!handoff_resume_may_pull_back(
          app.cached_playback_device_id(),
          "native"
        ));
      }

      // The phone left: Spotify reports no playback, so Space may pull back.
      network.get_current_playback().await.unwrap();
      server.await.unwrap();
      let app = app.lock().await;
      assert!(handoff_resume_may_pull_back(
        app.cached_playback_device_id(),
        "native"
      ));
    })
    .await
    .expect("handoff poll test timed out");
  }

  #[allow(deprecated)]
  fn full_track(id: &str, name: &str) -> PlayableItem {
    PlayableItem::Track(FullTrack {
      album: SimplifiedAlbum {
        name: "Album".to_string(),
        ..Default::default()
      },
      artists: vec![SimplifiedArtist {
        name: "Artist".to_string(),
        ..Default::default()
      }],
      available_markets: Vec::new(),
      disc_number: 1,
      duration: TimeDelta::milliseconds(180_000),
      explicit: false,
      external_ids: HashMap::new(),
      external_urls: HashMap::new(),
      href: None,
      id: Some(TrackId::from_id(id).unwrap().into_static()),
      is_local: false,
      is_playable: Some(true),
      linked_from: None,
      restrictions: None,
      name: name.to_string(),
      popularity: 50,
      preview_url: None,
      track_number: 1,
      r#type: rspotify::model::Type::Track,
    })
  }

  #[cfg(feature = "streaming")]
  #[allow(deprecated)]
  fn playback_device(id: &str, name: &str) -> Device {
    Device {
      id: Some(id.to_string()),
      is_active: false,
      is_private_session: false,
      is_restricted: false,
      name: name.to_string(),
      _type: DeviceType::Computer,
      volume_percent: Some(50),
    }
  }

  #[cfg(feature = "streaming")]
  fn queued_track(uri: &str) -> crate::core::plugin_api::TrackInfo {
    crate::core::test_helpers::queued_track(uri, "Queued")
  }

  #[test]
  fn trim_api_playback_uris_leaves_small_requests_unchanged() {
    let uris = vec![
      playable_track("0000000000000000000001"),
      playable_track("0000000000000000000002"),
    ];

    let (trimmed, offset) = trim_api_playback_uris(uris.clone(), Some(1));

    assert_eq!(trimmed, uris);
    assert_eq!(offset, Some(1));
  }

  #[test]
  fn trim_api_playback_uris_keeps_selected_track_inside_window() {
    let uris = (0..150)
      .map(|index| playable_track(&format!("{index:022}")))
      .collect::<Vec<_>>();

    let (trimmed, offset) = trim_api_playback_uris(uris.clone(), Some(60));

    assert_eq!(trimmed.len(), MAX_API_PLAYBACK_URIS);
    assert_eq!(offset, Some(20));
    assert_eq!(trimmed[offset.unwrap()].uri(), uris[60].uri());
  }

  #[test]
  fn trim_api_playback_uris_slides_window_near_end() {
    let uris = (0..150)
      .map(|index| playable_track(&format!("{index:022}")))
      .collect::<Vec<_>>();

    let (trimmed, offset) = trim_api_playback_uris(uris.clone(), Some(149));

    assert_eq!(trimmed.len(), MAX_API_PLAYBACK_URIS);
    assert_eq!(offset, Some(99));
    assert_eq!(trimmed[offset.unwrap()].uri(), uris[149].uri());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_restore_request_preserves_paused_position_and_options() {
    let snapshot = NativePlaybackRecoverySnapshot {
      generation: 7,
      disconnected_device_id: None,
      context_uri: Some("spotify:playlist:context".to_string()),
      uris: None,
      offset: Some(3),
      current_track_uri: Some("spotify:track:current".to_string()),
      loading_track_uri: None,
      track_duration_ms: Some(60_000),
      position_ms: 42_000,
      desired_playing: false,
      shuffle: true,
      repeat: RepeatState::Track,
      recovery_attempts: 1,
    };

    let request = native_restore_load_request(&snapshot).unwrap();

    assert!(!request.start_playing);
    assert_eq!(request.seek_to, 42_000);
    assert!(matches!(
      request.playing_track.as_ref(),
      Some(PlayingTrack::Uri(uri)) if uri == "spotify:track:current"
    ));
    assert!(matches!(
      request.context_options.as_ref(),
      Some(LoadContextOptions::Options(options))
        if options.shuffle && options.repeat && options.repeat_track
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_restore_request_clamps_position_to_track_duration() {
    let snapshot = NativePlaybackRecoverySnapshot {
      generation: 8,
      disconnected_device_id: None,
      context_uri: None,
      uris: Some(vec!["spotify:track:finished".to_string()]),
      offset: Some(0),
      current_track_uri: Some("spotify:track:finished".to_string()),
      loading_track_uri: None,
      track_duration_ms: Some(389_094),
      position_ms: 395_562,
      desired_playing: true,
      shuffle: false,
      repeat: RepeatState::Off,
      recovery_attempts: 1,
    };

    let request = native_restore_load_request(&snapshot).unwrap();

    assert_eq!(request.seek_to, 389_093);
  }

  #[test]
  fn api_playback_offset_uses_track_uri_for_context_playback() {
    let uris = vec![
      playable_track("0000000000000000000001"),
      playable_track("0000000000000000000002"),
    ];

    let offset = api_playback_offset_json(Some(&uris), Some(1));

    assert_eq!(
      offset,
      Some(json!({ "uri": "spotify:track:0000000000000000000001" }))
    );
  }

  #[test]
  fn api_playback_offset_uses_position_for_uri_list_playback() {
    let offset = api_playback_offset_json(None, Some(1));

    assert_eq!(offset, Some(json!({ "position": 1 })));
  }

  #[test]
  fn api_playback_offset_falls_back_to_position_when_context_has_no_uri() {
    let offset = api_playback_offset_json(None, Some(3));

    assert_eq!(offset, Some(json!({ "position": 3 })));
  }

  #[test]
  fn api_confirms_native_info_when_names_match() {
    let item = full_track("0000000000000000000001", "Current Song");

    assert!(api_confirms_native_info_is_current(
      "Current Song",
      &item,
      Some("different-id")
    ));
  }

  #[test]
  fn api_confirms_native_info_when_current_id_matches_even_if_name_differs() {
    let item = full_track("0000000000000000000001", "Stranger Thing");

    assert!(api_confirms_native_info_is_current(
      "Greater Together",
      &item,
      Some("0000000000000000000001")
    ));
  }

  #[test]
  fn api_does_not_confirm_stale_api_item_for_different_native_track() {
    let item = full_track("0000000000000000000001", "Old API Song");

    assert!(!api_confirms_native_info_is_current(
      "New Native Song",
      &item,
      Some("0000000000000000000002")
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn no_active_device_error_matches_spotify_no_device_signals() {
    assert!(is_no_active_device_error(&anyhow!(
      "{}",
      r#"Spotify API 404 Not Found failed: {"error":{"reason":"NO_ACTIVE_DEVICE"}}"#
    )));
    assert!(is_no_active_device_error(&anyhow!(
      "Spotify API 404 Not Found failed: No active device found"
    )));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn no_active_device_error_does_not_match_generic_not_found() {
    assert!(!is_no_active_device_error(&anyhow!(
      "Spotify API 404 Not Found failed: playlist not found"
    )));
    assert!(!is_no_active_device_error(&anyhow!(
      "Spotify API 404 failed for https://example.test/404"
    )));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn restriction_violated_error_matches_player_command_signal() {
    assert!(is_restriction_violated_error(&anyhow!(
      "{}",
      r#"Spotify API 403 Forbidden failed: {"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#
    )));
  }

  /// Same acceptance check for the 403 classifier: a real value, the real
  /// `Display`.
  #[cfg(feature = "streaming")]
  #[test]
  fn the_real_error_text_still_reads_as_a_restriction_violation() {
    let error: anyhow::Error = crate::infra::network::requests::SpotifyApiError {
      localized_body: None,
      status: reqwest::StatusCode::FORBIDDEN,
      body: r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#
        .to_string(),
      detail: None,
      endpoint: Some("POST /v1/me/player/next?device_id=1a2b3c".to_string()),
    }
    .into();

    assert!(is_restriction_violated_error(&error), "{error}");
    assert!(!is_no_active_device_error(&error), "{error}");
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn restriction_violated_error_does_not_match_other_forbidden() {
    assert!(!is_restriction_violated_error(&anyhow!(
      "Spotify API 403 Forbidden failed: Premium required"
    )));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn restriction_violated_error_requires_403_status() {
    // The phrase alone must not classify a non-403 error as a player-command
    // restriction violation.
    assert!(!is_restriction_violated_error(&anyhow!(
      "Some unrelated failure: restriction violated on resource"
    )));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_device_preference_update_persists_when_no_saved_device() {
    assert_eq!(
      native_device_preference_update(None, false, false),
      NativeDevicePreferenceUpdate::Persist
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_device_preference_update_persists_when_explicitly_requested() {
    assert_eq!(
      native_device_preference_update(Some("phone-device"), true, false),
      NativeDevicePreferenceUpdate::Persist
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_device_preference_update_keeps_existing_saved_device_for_fallback() {
    assert_eq!(
      native_device_preference_update(Some("phone-device"), false, false),
      NativeDevicePreferenceUpdate::KeepExistingPreference
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_device_preference_update_refreshes_saved_native_device() {
    assert_eq!(
      native_device_preference_update(Some("old-native-device"), false, true),
      NativeDevicePreferenceUpdate::Persist
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_poll_exposes_native_device_when_it_is_preferred() {
    assert_eq!(
      native_idle_device_preference_update(None, false),
      Some(NativeDevicePreferenceUpdate::Persist)
    );
    assert_eq!(
      native_idle_device_preference_update(Some("old-native-device"), true),
      Some(NativeDevicePreferenceUpdate::Persist)
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_poll_preserves_saved_external_device() {
    assert_eq!(
      native_idle_device_preference_update(Some("phone-device"), false),
      None
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_poll_leaves_a_handed_off_device_alone() {
    let mut recovery = NativeIdleRecoveryState::default();
    let started_at = Instant::now();

    // Each rebuild is a new instance and re-arms the attempts.
    for instance in 1..=4 {
      recovery.observe_player_instance(Some(instance));
      let at = started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL * instance as u32;
      assert_eq!(
        idle_poll_action(true, &mut recovery, at),
        IdlePollAction::LeaveHandedOff
      );
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_poll_reclaims_again_once_the_handoff_is_cleared() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();

    assert_eq!(
      idle_poll_action(true, &mut recovery, started_at),
      IdlePollAction::LeaveHandedOff
    );
    assert_eq!(
      idle_poll_action(false, &mut recovery, started_at),
      IdlePollAction::Reclaim
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_poll_only_registers_once_the_reclaim_attempts_are_spent() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();

    assert_eq!(
      idle_poll_action(false, &mut recovery, started_at),
      IdlePollAction::Reclaim
    );
    assert_eq!(
      idle_poll_action(false, &mut recovery, started_at + Duration::from_millis(1)),
      IdlePollAction::Register
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_resume_after_handoff_leaves_a_paused_phone_its_playback() {
    assert!(!handoff_resume_may_pull_back(Some("phone"), "native"));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_resume_after_handoff_pulls_back_when_no_other_device_holds_playback() {
    assert!(handoff_resume_may_pull_back(None, "native"));
    assert!(handoff_resume_may_pull_back(Some(""), "native"));
    assert!(handoff_resume_may_pull_back(Some("native"), "native"));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_idle_resume_rechecks_before_native_handoff() {
    use crate::core::{action::Action, test_helpers::playing_with_art, user_config::UserConfig};
    use std::{cell::Cell, rc::Rc, sync::mpsc::channel, time::SystemTime};

    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.mark_native_handed_off();
    let mut phone = playing_with_art("0000000000000000000001", "");
    phone.is_playing = false;
    app.set_polled_playback(phone, Instant::now());
    app.apply(Action::Play);
    app.clear_idle_spotify_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(_))));
    let IoEvent::SpotifyControl(resume) = rx.try_recv().unwrap() else {
      panic!("expected an idle resume");
    };
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let network = Network::new(None, &app);
    let probes = Rc::new(Cell::new(0));
    let seen = Rc::clone(&probes);
    let _fake =
      super::super::requests::fake::use_scripted_spotify(move |method, path, query, _| {
        assert_eq!((*method == Method::GET, path), (true, "me/player"));
        assert!(query.contains(&(REQUIRE_IDLE_DEVICE, "true".into())));
        seen.set(seen.get() + 1);
        if seen.get() == 1 {
          Ok(Value::Null)
        } else {
          Err(
            super::super::requests::SpotifyApiError {
              status: reqwest::StatusCode::CONFLICT,
              body: PLAYBACK_TARGET_CHANGED.into(),
              localized_body: None,
              detail: None,
              endpoint: None,
            }
            .into(),
          )
        }
      });
    assert!(spotify_playback_is_idle(&network, None).await.unwrap());
    assert!(app.lock().await.begin_idle_spotify_resume(&resume));

    let transfer_sent = Cell::new(false);
    let outcome = try_native_handoff_resume(&network, "native", Some(&resume), |_| {
      transfer_sent.set(true);
      true
    })
    .await;

    assert!(
      !transfer_sent.get(),
      "native transfer displaced the new active device"
    );
    assert!(matches!(outcome, NativeHandoffResume::Yield));
    assert_eq!(probes.get(), 2);
    assert!(app.lock().await.command_poll_at().is_some());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn idle_recovery_is_limited_to_two_spaced_attempts() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();

    assert!(recovery.should_attempt_idle_recovery(started_at));
    assert!(!recovery.should_attempt_idle_recovery(
      started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL - Duration::from_millis(1)
    ));
    assert!(recovery.should_attempt_idle_recovery(started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL));
    assert!(!recovery.should_attempt_idle_recovery(
      started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn stale_api_playback_does_not_rearm_idle_recovery() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();

    assert!(recovery.should_attempt_idle_recovery(started_at));
    assert!(recovery.should_attempt_idle_recovery(started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL));
    recovery.observe_player_instance(Some(1));
    assert!(
      !recovery.should_attempt_idle_recovery(started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL * 2)
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn replacement_player_rearms_idle_recovery() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();
    recovery.settle_current_episode(1, started_at);

    recovery.observe_player_instance(Some(2));

    assert!(recovery.should_attempt_idle_recovery(started_at + Duration::from_millis(1)));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn the_first_poll_after_native_activation_does_not_transfer_a_second_time() {
    let mut recovery = NativeIdleRecoveryState::default();
    let now = Instant::now();
    recovery.settle_current_episode(1, now);
    recovery.observe_player_instance(Some(1));
    assert_eq!(
      idle_poll_action(false, &mut recovery, now),
      IdlePollAction::Register
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn explicit_activation_settles_current_idle_episode() {
    let mut recovery = NativeIdleRecoveryState::default();
    recovery.observe_player_instance(Some(1));
    let started_at = Instant::now();

    recovery.settle_current_episode(1, started_at);

    assert!(
      !recovery.should_attempt_idle_recovery(started_at + NATIVE_IDLE_RECOVERY_RETRY_INTERVAL)
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn spotify_payload_confirms_native_device_by_id() {
    let payload = DevicePayload {
      devices: vec![playback_device("native-device", "spotatui")],
    };

    assert!(spotify_payload_confirms_native_device(
      &payload,
      "native-device"
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn spotify_payload_does_not_confirm_stale_native_name_with_different_id() {
    let payload = DevicePayload {
      devices: vec![playback_device("stale-device", "spotatui")],
    };

    assert!(!spotify_payload_confirms_native_device(
      &payload,
      "native-device"
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_uses_native_when_no_current_device_or_saved_device() {
    assert!(should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_uses_native_when_saved_device_is_unavailable() {
    assert!(should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        saved_external_confirmed_available: false,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_keeps_confirmed_external_device() {
    assert!(!should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        current_device_id_present: true,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_keeps_confirmed_saved_external_device() {
    assert!(!should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        saved_external_confirmed_available: true,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_uses_native_for_saved_native_device() {
    assert!(should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        saved_device_matches_native: true,
        saved_external_confirmed_available: true,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_uses_native_for_stale_native_name_match() {
    assert!(should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: true,
        current_device_id_present: true,
        current_device_name_matches_native: true,
        native_has_fresh_activity: false,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn native_activation_ignores_disconnected_player() {
    assert!(!should_activate_native_for_playback(
      NativeActivationContext {
        player_connected: false,
        saved_device_matches_native: true,
        ..Default::default()
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn recovery_yields_to_an_active_external_device() {
    assert!(should_yield_native_recovery(
      true,
      true,
      Some("phone-device"),
      "native-device"
    ));
    assert!(!should_yield_native_recovery(
      true,
      true,
      Some("native-device"),
      "native-device"
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn startup_and_paused_external_playback_do_not_trigger_recovery_yield() {
    assert!(!should_yield_native_recovery(
      false,
      true,
      Some("phone-device"),
      "native-device"
    ));
    assert!(!should_yield_native_recovery(
      true,
      false,
      Some("phone-device"),
      "native-device"
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_waiting_start_parks_and_queues_a_rebuild_when_pending_was_cleared() {
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    app.park_cancelled_native_recovery();
    assert!(app.native_backend_parked());
    // Cleanup ran before the check, so no rebuild is in flight.
    app.native_backend_pending = false;

    assert!(app.park_start_if_recovery_needed(
      true,
      Some("spotify:playlist:parked".to_string()),
      None,
      None,
      None,
    ));
    assert!(app.pending_start_playback.is_some());
    assert!(
      recovery_rx
        .try_recv()
        .expect("a rebuild is queued")
        .reacquire
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn yielding_clears_stale_native_intent_but_keeps_explicit_playback() {
    use crate::infra::queue::QueueNowPlaying;

    let mut app = App::default();
    app.record_native_playback_request(
      None,
      Some(vec!["spotify:track:recover".to_string()]),
      Some(0),
      true,
      false,
      RepeatState::Off,
    );
    app.park_start_playback(
      Some("spotify:playlist:explicit".to_string()),
      None,
      None,
      None,
    );
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queued_track("spotify:track:queued"),
    });
    app.spotify_queue_guard_reloads = 2;
    app.is_streaming_active = true;
    app.native_activation_pending = true;
    app.last_device_activation = Some(Instant::now());

    clear_native_recovery_intent_for_external_playback(&mut app);

    assert!(!app.is_streaming_active);
    assert!(!app.native_activation_pending);
    assert!(app.last_device_activation.is_none());
    assert!(app.native_playback_recovery.is_none());
    assert!(app.queue_now.is_none());
    assert_eq!(app.spotify_queue_guard_reloads, 0);
    assert!(app.pending_start_playback.is_some());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn stale_api_item_keeps_native_metadata_when_native_was_active() {
    assert!(stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: true,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: true,
        api_item_matches_native_track: false,
        native_streaming_was_active: true,
        native_activation_pending: false,
        api_device_is_native: false,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn stale_api_item_keeps_native_metadata_during_activation() {
    assert!(stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: true,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: true,
        api_item_matches_native_track: false,
        native_streaming_was_active: false,
        native_activation_pending: true,
        api_device_is_native: false,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn stale_api_item_keeps_native_context_before_native_metadata_arrives() {
    assert!(stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: false,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: true,
        api_item_matches_native_track: false,
        native_streaming_was_active: true,
        native_activation_pending: false,
        api_device_is_native: false,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn stale_native_metadata_clears_after_playback_leaves_native_device() {
    assert!(!stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: true,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: true,
        api_item_matches_native_track: false,
        native_streaming_was_active: false,
        native_activation_pending: false,
        api_device_is_native: false,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn confirmed_api_item_no_longer_keeps_native_metadata() {
    assert!(!stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: true,
        api_item_present: true,
        api_confirms_native_info: true,
        native_track_id_present: true,
        api_item_matches_native_track: true,
        native_streaming_was_active: true,
        native_activation_pending: false,
        api_device_is_native: true,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn matching_api_item_without_native_metadata_can_update_context() {
    assert!(!stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: false,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: true,
        api_item_matches_native_track: true,
        native_streaming_was_active: true,
        native_activation_pending: false,
        api_device_is_native: false,
      },
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn api_item_without_native_track_id_can_update_context() {
    assert!(!stale_api_item_should_preserve_native_context(
      StaleApiItemContext {
        native_info_present: false,
        api_item_present: true,
        api_confirms_native_info: false,
        native_track_id_present: false,
        api_item_matches_native_track: false,
        native_streaming_was_active: true,
        native_activation_pending: false,
        api_device_is_native: false,
      },
    ));
  }

  /// With neither a context uri nor a resume track, resuming has nothing to do:
  /// it reports the queue as finished rather than issuing a playback request.
  #[tokio::test]
  async fn resume_spotify_context_with_nothing_known_finishes_the_queue() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, _rx) = channel();
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(App::new(
      io_tx,
      UserConfig::new(),
      Some(SystemTime::now()),
    )));
    // No Spotify client is needed: the both-None arm never reaches `spotify()`.
    let mut network = Network::new(None, &app);

    network.resume_spotify_context(None, None).await;

    let guard = app.lock().await;
    assert_eq!(guard.status_message(), Some("Queue finished"));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_spotify_queue_slot_blocks_a_cached_context_restore() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use crate::infra::queue::QueueNowPlaying;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, rx) = channel();
    let mut app_state = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    app_state.queue_now = Some(QueueNowPlaying::Spotify {
      track: queued_track("spotify:track:0000000000000000000001"),
    });
    let generation = app_state.record_native_playback_request(
      Some("spotify:playlist:ctx".to_string()),
      None,
      None,
      true,
      false,
      rspotify::model::enums::RepeatState::Off,
    );
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(app_state));
    let mut network = Network::new(None, &app);

    network.restore_native_playback(generation, false).await;

    assert!(rx.try_recv().is_err());
    assert!(app.lock().await.status_message().is_none());
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_reacquire_restore_is_skipped_when_another_device_started_playing_meanwhile() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, rx) = channel();
    let mut app_state = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    let generation = app_state.record_native_playback_request(
      Some("spotify:playlist:ctx".to_string()),
      None,
      None,
      true,
      false,
      rspotify::model::enums::RepeatState::Off,
    );
    app_state.current_playback_context =
      Some(crate::core::test_helpers::playing_with_art("a", "u"));
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(app_state));
    let mut network = Network::new(None, &app);

    network.restore_native_playback(generation, true).await;

    assert!(
      rx.try_recv().is_err(),
      "no recovery was forced over the phone"
    );
    let app = app.lock().await;
    assert_eq!(
      app.status_message(),
      Some(crate::core::i18n::EN.status.infra.spotify_playing_elsewhere)
    );
    assert_eq!(
      app.native_playback_restore_generation(),
      Some(generation),
      "the snapshot is retained for a later explicit start"
    );
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_queued_restore_that_yields_to_a_speaker_retires_the_converted_play() {
    use crate::core::{action::Action, test_helpers::playing_with_art, user_config::UserConfig};
    use std::{sync::mpsc::channel, time::SystemTime};

    let (tx, rx) = channel();
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.seed_native_parked();
    app.streaming_recovery_tx = Some(recovery_tx);
    app.record_native_playback_request(
      Some("spotify:playlist:ctx".into()),
      None,
      None,
      false,
      false,
      RepeatState::Off,
    );
    let mut phone = playing_with_art("0000000000000000000001", "");
    phone.is_playing = false;
    app.set_polled_playback(phone, Instant::now());
    app.apply(Action::Play);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(_))));
    app.clear_idle_spotify_playback();
    assert!(recovery_rx.try_recv().unwrap().reacquire);
    let generation = app.native_playback_restore_generation().unwrap();
    assert_eq!(app.native_playback_intent(), Some(true));

    app.set_polled_playback(
      playing_with_art("0000000000000000000002", ""),
      Instant::now(),
    );
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let mut network = Network::new(None, &app);
    network.restore_native_playback(generation, true).await;

    let mut app = app.lock().await;
    assert!(app.native_playback_restore_generation().is_some());
    app.clear_idle_spotify_playback();
    assert_eq!(app.spotify_control_state(SpotifyControl::Playing), None);
    assert_eq!(app.native_playback_intent(), Some(false));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_converted_play_survives_its_own_active_device_report() {
    use crate::core::{
      auth::SpotifyLogin, test_helpers::playing_with_art, user_config::UserConfig,
    };
    use crate::infra::network::requests::{fake::use_scripted_spotify, SpotifyApiError};
    use std::{sync::mpsc::channel, time::SystemTime};

    for active_device in ["native", "phone"] {
      let (tx, _rx) = channel();
      let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
      let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      app.streaming_recovery_tx = Some(recovery_tx);
      let generation = app.record_native_playback_request(
        Some("spotify:playlist:ctx".into()),
        None,
        None,
        true,
        false,
        RepeatState::Off,
      );
      app.record_parked_spotify_resume(Instant::now());

      // The reselect after a rejected load makes the rebuilt local device
      // active before the converted Play gets to its Connect probe.
      app.native_device_id = Some("native".into());
      let mut local_report = playing_with_art("0000000000000000000001", "");
      local_report.device.id = app.native_device_id.clone();
      local_report.is_playing = false;
      app.set_polled_playback(local_report, Instant::now());
      assert!(!app.spotify_playing_elsewhere());
      let app = Arc::new(tokio::sync::Mutex::new(app));
      let _fake = use_scripted_spotify(move |method, path, query, _| {
        assert_eq!((*method == Method::GET, path), (true, "me/player"));
        assert!(query.contains(&(REQUIRE_IDLE_DEVICE, "true".into())));
        if query.contains(&(ALLOW_ACTIVE_DEVICE_ID, active_device.into())) {
          return Ok(Value::Null);
        }
        Err(
          SpotifyApiError {
            status: reqwest::StatusCode::CONFLICT,
            body: PLAYBACK_TARGET_CHANGED.into(),
            localized_body: None,
            detail: None,
            endpoint: None,
          }
          .into(),
        )
      });
      let mut network = Network::new(Some(SpotifyLogin::new()), &app);
      network.restore_native_playback(generation, true).await;

      if active_device == "native" {
        assert!(recovery_rx.try_recv().unwrap().reselect_device);
        assert_eq!(app.lock().await.native_playback_intent(), Some(true));
      } else {
        assert!(recovery_rx.try_recv().is_err());
        assert_eq!(app.lock().await.native_playback_intent(), Some(false));
      }
    }
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_retried_play_that_was_never_converted_restores_without_an_idle_probe() {
    use crate::core::{auth::SpotifyLogin, user_config::UserConfig};
    use crate::infra::network::requests::fake::use_scripted_spotify;
    use std::{sync::mpsc::channel, time::SystemTime};

    let (tx, _rx) = channel();
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.streaming_recovery_tx = Some(recovery_tx);
    let generation = app.record_native_playback_request(
      Some("spotify:playlist:ctx".into()),
      None,
      None,
      true,
      false,
      RepeatState::Off,
    );
    app.park_start_playback(None, None, None, None);
    assert!(!app.consume_bare_start_for_restore(generation));

    // A reselect after the first delivery found no connected player yields to
    // another device, but this Play never came from an idle one.
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let _fake = use_scripted_spotify(|method, path, _, _| {
      panic!("unexpected {method} {path}: only a converted Play is probed")
    });
    let mut network = Network::new(Some(SpotifyLogin::new()), &app);
    network.restore_native_playback(generation, true).await;

    assert!(recovery_rx.try_recv().unwrap().reselect_device);
    assert_eq!(app.lock().await.native_playback_intent(), Some(true));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_expired_converted_play_is_retired_before_native_load() {
    use crate::core::{app::max_parked_start_age, user_config::UserConfig};
    use std::{sync::mpsc::channel, time::SystemTime};

    let (tx, _rx) = channel();
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.streaming_recovery_tx = Some(recovery_tx);
    let generation = app.record_native_playback_request(
      Some("spotify:playlist:ctx".into()),
      None,
      None,
      true,
      false,
      RepeatState::Off,
    );
    app.record_parked_spotify_resume(
      Instant::now() - max_parked_start_age() - Duration::from_secs(1),
    );
    let app = Arc::new(tokio::sync::Mutex::new(app));
    let mut network = Network::new(None, &app);

    network.restore_native_playback(generation, false).await;

    let app = app.lock().await;
    assert_eq!(
      app.native_playback_intent(),
      Some(false),
      "keep the snapshot, disarm Play"
    );
    assert!(
      recovery_rx.try_recv().is_err(),
      "an expired Play must not trigger another rebuild"
    );
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_reacquire_restore_with_no_other_device_playing_is_not_skipped() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, _rx) = channel();
    let mut app_state = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    let generation = app_state.record_native_playback_request(
      Some("spotify:playlist:ctx".to_string()),
      None,
      None,
      true,
      false,
      rspotify::model::enums::RepeatState::Off,
    );
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(app_state));
    let mut network = Network::new(None, &app);

    network.restore_native_playback(generation, true).await;

    let app = app.lock().await;
    assert_eq!(
      app.status_message(),
      Some("Native streaming disconnected; attempting recovery."),
      "the restore reached the no-player check instead of yielding"
    );
    assert_eq!(app.native_playback_restore_generation(), Some(generation));
  }

  #[tokio::test]
  async fn a_decoded_owner_refuses_the_end_of_track_continuation() {
    use crate::core::app::App;
    use crate::core::source::Source;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, rx) = channel();
    let mut seeded = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    seeded.claim_decoded_sink(Source::YouTube);
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(seeded));
    // No Spotify client: reaching the `me/player` GET panics in `spotify()`.
    let mut network = Network::new(None, &app);

    network
      .ensure_playback_continues("0000000000000000000001".to_string())
      .await;

    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_explicit_start_waits_for_a_parked_backend_instead_of_the_web_api() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
    let (io_tx, rx) = channel();
    let mut seeded = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    seeded.streaming_recovery_tx = Some(recovery_tx);
    seeded.seed_native_parked();
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(seeded));
    // No Spotify client: reaching the Connect arm's `me/player` PUT panics in `spotify()`.
    let mut network = Network::new(None, &app);

    network
      .start_playback(
        crate::infra::network::ids::playback_context(PLAYLIST),
        None,
        None,
        None,
      )
      .await;

    let guard = app.lock().await;
    assert_eq!(
      guard
        .pending_start_playback
        .as_ref()
        .and_then(|pending| pending.context_uri.as_deref()),
      Some(PLAYLIST)
    );
    assert!(recovery_rx
      .try_recv()
      .is_ok_and(|request| request.reacquire));
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_transfer_to_the_parked_native_device_requests_the_rebuild() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, _rx) = channel();
    let mut seeded = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    seeded.streaming_recovery_tx = Some(recovery_tx);
    seeded.seed_native_parked();
    seeded.native_device_id = Some("native-device".to_string());
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(seeded));
    // No Spotify client: reaching the `me/player` PUT panics in `spotify()`.
    let mut network = Network::new(None, &app);

    network
      .transfert_playback_to_device("native-device".to_string(), false)
      .await;

    assert!(recovery_rx.try_recv().is_ok());
    assert_eq!(
      app.lock().await.status_message(),
      Some("Reconnecting native streaming…")
    );
  }

  #[tokio::test]
  async fn transfer_to_an_external_device_is_refused_while_a_decoded_source_owns_playback() {
    use crate::core::app::App;
    use crate::core::source::Source;
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (io_tx, _rx) = channel();
    let mut seeded = App::new(io_tx, UserConfig::new(), Some(SystemTime::now()));
    seeded.claim_decoded_sink(Source::YouTube);
    let app = std::sync::Arc::new(tokio::sync::Mutex::new(seeded));
    // No Spotify client: reaching the `me/player` PUT panics in `spotify()`.
    let mut network = Network::new(None, &app);

    network
      .transfert_playback_to_device("external-device".to_string(), true)
      .await;

    assert_eq!(
      app.lock().await.status_message(),
      Some("Another source owns playback")
    );
    assert!(app.lock().await.saved_spotify_device_id().is_none());
  }

  #[test]
  fn api_playback_body_supports_user_collection_context_with_track_offset() {
    use rspotify::model::idtypes::TrackId;

    let context = PlaybackContext::Collection("spotify:user:alice:collection".to_string());
    let track = PlayableId::Track(TrackId::from_id("0000000000000000000001").unwrap());
    let body = api_playback_body(Some(&context), Some(&[track]), Some(0)).unwrap();
    assert_eq!(body["context_uri"], "spotify:user:alice:collection");
    assert_eq!(
      body["offset"]["uri"],
      "spotify:track:0000000000000000000001"
    );
  }
}
