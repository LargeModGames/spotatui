//! The deferred librespot bring-up.

use super::{startup_device_decision, StartupDeviceEvent};
use crate::core::app::App;
use crate::core::user_config::StartupBehavior;
#[cfg(all(feature = "macos-media", target_os = "macos"))]
use crate::infra::macos_media;
#[cfg(all(feature = "mpris", target_os = "linux"))]
use crate::infra::mpris;
use crate::infra::network::requests::spotify_get_typed_for;
use crate::infra::network::IoEvent;
use crate::infra::player;
use crate::infra::spotify::session::{self, Unavailable};
use log::info;
use std::sync::{atomic::AtomicU64, Arc};
use std::time::Instant;
use tokio::sync::Mutex;

/// The status line for a session that cannot carry native streaming, if any.
fn native_streaming_refusal(
  reason: Unavailable,
  strings: &crate::core::i18n::Strings,
) -> Option<&'static str> {
  match reason {
    Unavailable::NoLogin => None,
    Unavailable::NotPremium => Some(strings.status.runtime.premium_required),
    Unavailable::Offline => Some(strings.status.runtime.native_offline),
    Unavailable::TimedOut => Some(strings.status.runtime.native_timed_out),
  }
}

fn native_start_failed_message(
  strings: &crate::core::i18n::Strings,
  reconnect_key: crate::core::input::Key,
) -> String {
  if reconnect_key == crate::core::input::Key::Unknown {
    strings
      .status
      .runtime
      .native_start_failed_unbound
      .to_string()
  } else {
    strings
      .status
      .runtime
      .native_start_failed(&reconnect_key.to_string())
  }
}
impl StartupDeviceEvent {
  fn into_io_event(self) -> IoEvent {
    match self {
      StartupDeviceEvent::Transfer {
        device_id,
        persist_device_id,
      } => IoEvent::TransferPlaybackToDevice(device_id, persist_device_id),
      StartupDeviceEvent::AutoSelectStreaming {
        device_name,
        persist_device_id,
      } => IoEvent::AutoSelectStreamingDevice(device_name, persist_device_id, false),
    }
  }
}

/// Everything native streaming needs that used to gate the first frame:
/// account probe, librespot session handshake, player event handler, and the
/// saved-device startup decision. Bundled so
/// `deferred_streaming_startup` can run it all on a background task after the
/// UI is already up.
pub(crate) struct DeferredStreamingContext {
  pub(crate) app: Arc<Mutex<App>>,
  /// The recovery generation whose pending window startup owns.
  pub(crate) startup_generation: u64,
  pub(crate) streaming_config: player::StreamingConfig,
  pub(crate) device_startup_behavior: StartupBehavior,
  /// Spotify startup Play/Pause, run after the device decision so it lands on
  /// the selected device instead of 404ing with NO_ACTIVE_DEVICE while init is
  /// still in flight. `None` when a non-Spotify session restore owns startup.
  pub(crate) spotify_startup_behavior: Option<StartupBehavior>,
  pub(crate) initial_shuffle_enabled: bool,
  pub(crate) recovery_tx: tokio::sync::mpsc::UnboundedSender<player::StreamingRecoveryRequest>,
  pub(crate) shared_position: Arc<AtomicU64>,
  pub(crate) shared_is_playing: Arc<std::sync::atomic::AtomicBool>,
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  pub(crate) mpris_manager: Option<Arc<mpris::MprisManager>>,
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  pub(crate) macos_media_manager: Option<Arc<macos_media::MacMediaManager>>,
  #[cfg(all(feature = "windows-media", target_os = "windows"))]
  pub(crate) windows_media_manager: Option<Arc<smtc_tokio::WindowsMediaManager>>,
}

/// End startup's pending window only while it still owns it. Returns whether
/// startup may still run its behavior and replay; a newer recovery or Soloist
/// takes ownership without bumping the generation in Soloist's case. Like
/// recovery, startup credits its wait since `started` to a parked start.
fn finish_startup_pending(app: &mut App, generation: u64, started: Instant) -> bool {
  if app.native_recovery_generation() != generation {
    return false;
  }
  app.exclude_recovery_time_from_parked_start(started.elapsed());
  if !app.native_engine_still_selected() {
    return false;
  }
  app.native_backend_pending = false;
  true
}

/// Count startup's wait as in-flight recovery time, unless a newer recovery runs.
fn begin_startup_credit(app: &mut App, generation: u64, started: Instant) {
  if app.native_recovery_generation() == generation {
    app.note_native_rebuild_started(started);
  }
}

/// Initialize native streaming in the background. The UI renders its
/// first frame immediately; this task probes the account (reusing the auth
/// `/me` when available), performs the librespot handshake, stores the player in
/// `App`, spawns the player event handler, and finally makes the saved-device
/// startup decision — dispatching its outcome through the normal IoEvent pump.
// CLI mode never starts native streaming; only a frontend launch does.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub(crate) fn deferred_streaming_startup(ctx: DeferredStreamingContext) {
  let started = Instant::now();
  tokio::spawn(async move {
    let app = Arc::clone(&ctx.app);
    let startup_generation = ctx.startup_generation;
    let initial_shuffle_enabled = ctx.initial_shuffle_enabled;
    begin_startup_credit(&mut *app.lock().await, startup_generation, started);
    let remaining_behavior = deferred_streaming_startup_inner(ctx).await;
    // Whatever happened above (backend up, unsupported account, failed or
    // timed-out init), startup's pending window is over — unless a newer
    // recovery claimed it while init was running.
    let mut app = app.lock().await;
    if finish_startup_pending(&mut app, startup_generation, started) {
      app.keep_queue_restore(|app| {
        app.run_spotify_startup_behavior(remaining_behavior, initial_shuffle_enabled)
      });
      // A StartPlayback parked during init replays now — against the native
      // backend when it exists, else through the normal Connect path.
      app.replay_pending_start_playback();
    }
  });
}

/// Run the idle check now, as the first playback read can predate the player.
fn refresh_idle_playback(app: &mut App, behavior: Option<StartupBehavior>, device_id: &str) {
  let cached = app.cached_playback_device_id();
  let unknown = cached.is_none();
  if behavior == Some(StartupBehavior::Continue)
    && app.native_startup_is_idle()
    && cached.is_none_or(|id| id == device_id)
  {
    if unknown {
      app.dispatch(IoEvent::GetCurrentPlayback);
    }
    // Either read may still see our old connection until registration settles.
    app.poll_playback_soon();
  }
}

fn resume_on_transfer(app: &App, event: &StartupDeviceEvent, native_id: &str) -> bool {
  let local = match event {
    StartupDeviceEvent::AutoSelectStreaming { .. } => true,
    StartupDeviceEvent::Transfer { device_id, .. } => device_id == native_id,
  };
  local && app.native_startup_is_idle()
}

/// A direct queue load cannot follow a transfer to a different device.
/// Continue and Pause have no startup transfer, so check the saved target.
fn queue_targets_local(
  event: Option<&StartupDeviceEvent>,
  saved: Option<&str>,
  cached: Option<&str>,
  devices: Option<&[rspotify::model::device::Device]>,
  native: &str,
) -> bool {
  let local = |id: &str| id.is_empty() || id == native;
  devices.is_some_and(|rows| {
    rows
      .iter()
      .all(|d| !d.is_active || d.id.as_deref() == Some(native))
  }) && cached.is_none_or(local)
    && match event {
      Some(StartupDeviceEvent::Transfer { device_id, .. }) => device_id == native,
      Some(StartupDeviceEvent::AutoSelectStreaming { .. }) => true,
      None => saved.is_none_or(local),
    }
}

/// Return the startup behavior that still needs to run after device selection.
async fn deferred_streaming_startup_inner(
  ctx: DeferredStreamingContext,
) -> Option<StartupBehavior> {
  let behavior = ctx.spotify_startup_behavior;
  // Sign in both sessions together. Only the matching Premium account can
  // release the Connect registration. A refusal cancels the player build.
  let started = Instant::now();
  let (approve, verified) = tokio::sync::oneshot::channel();
  let check_account = async {
    session::current().await.map(|session| {
      let _ = approve.send(session.username());
    })
  };
  let prepare = player::StreamingPlayer::start_for_account(ctx.streaming_config, verified);
  info!("initializing native streaming player");
  let built = match tokio::try_join!(check_account, async { Ok(prepare.await) }) {
    Ok(((), built)) => built,
    Err(reason) => {
      info!("native streaming not started: {}", reason.message());
      let mut app = ctx.app.lock().await;
      if let Some(message) = native_streaming_refusal(reason, app.strings()) {
        app.set_status_message(message, 12);
      }
      return behavior;
    }
  };

  let streaming_player = match built {
    Ok(p) => {
      info!(
        "native streaming player initialized as '{}' in {} ms",
        p.device_name(),
        started.elapsed().as_millis()
      );
      // Note: We don't activate() here - that's handled by AutoSelectStreamingDevice
      // which respects the user's saved device preference (e.g., spotifyd)
      Arc::new(p)
    }
    Err(e) => {
      info!(
        "failed to initialize streaming: {} - falling back to web api",
        e
      );
      let mut app = ctx.app.lock().await;
      let message = native_start_failed_message(
        app.strings(),
        app.user_config.keys.reconnect_native_streaming,
      );
      app.set_status_message(message, 12);
      return behavior;
    }
  };

  info!("native playback enabled - spotatui is available as a spotify connect device");

  // Store streaming player reference in App for direct control (bypasses event channel).
  // A recovery publishes its player under a newer generation, so startup yields to it.
  {
    let mut app_mut = ctx.app.lock().await;
    if app_mut.io_tx_clone().is_none() || !app_mut.native_rebuild_is_current(ctx.startup_generation)
    {
      drop(app_mut);
      streaming_player.shutdown();
      return behavior;
    }
    app_mut.set_native_account(streaming_player.session().username());
    app_mut.streaming_player = Some(Arc::clone(&streaming_player));
  }

  // Spawn player event listener (updates app state from native player events)
  player::spawn_player_event_handler(player::PlayerEventContext {
    player: Arc::clone(&streaming_player),
    app: Arc::clone(&ctx.app),
    shared_position: ctx.shared_position,
    shared_is_playing: ctx.shared_is_playing,
    recovery_tx: ctx.recovery_tx,
    #[cfg(all(feature = "mpris", target_os = "linux"))]
    mpris_manager: ctx.mpris_manager,
    #[cfg(all(feature = "macos-media", target_os = "macos"))]
    macos_media_manager: ctx.macos_media_manager,
    #[cfg(all(feature = "windows-media", target_os = "windows"))]
    windows_media_manager: ctx.windows_media_manager,
  });

  // Auto-select the saved playback device when available (fallback to native
  // streaming). This used to run inline in the network task before the pump
  // started; the decision's outcome now dispatches through the pump.
  let device_name = streaming_player.device_name().to_string();
  let device_id = streaming_player.device_id();
  let (saved_device_id, restoring) = {
    let app = ctx.app.lock().await;
    (app.saved_spotify_device_id(), app.queue_restore_pending())
  };
  // Queue restore must rule out an active remote device even for a local target.
  let needs_devices = restoring
    || (ctx.device_startup_behavior == StartupBehavior::Play
      && saved_device_id.as_deref().is_some_and(|id| id != device_id));
  let devices = if needs_devices || session::current_observer().is_some() {
    spotify_get_typed_for::<rspotify::model::device::DevicePayload>("me/player/devices", &[])
      .await
      .ok()
  } else {
    None
  };
  let mut app_mut = ctx.app.lock().await;
  if !app_mut.native_player_is_current(&streaming_player, ctx.startup_generation)
    || app_mut.saved_spotify_device_id() != saved_device_id
  {
    return behavior;
  }
  let startup_decision = startup_device_decision(
    ctx.device_startup_behavior,
    saved_device_id,
    devices.as_ref().map(|payload| payload.devices.as_slice()),
    &device_name,
    &device_id,
    app_mut.strings(),
  );

  let local = !app_mut.native_queue().is_empty()
    && queue_targets_local(
      startup_decision.event.as_ref(),
      app_mut.saved_spotify_device_id().as_deref(),
      app_mut.cached_playback_device_id(),
      devices.as_ref().map(|payload| payload.devices.as_slice()),
      &device_id,
    );
  let devices_known = devices.is_some();
  if let Some(devices) = devices {
    app_mut.set_devices(devices);
  }
  // The queued song was direct-loaded. A Connect transfer would instead
  // load the suspended playlist and race the direct load.
  if let Some(policy) = behavior.filter(|_| local) {
    if app_mut.resume_saved_queue(policy, |uri, playing, position| {
      if playing {
        streaming_player.activate();
      }
      streaming_player.load_uri_at(uri, playing, position)
    }) {
      if app_mut.queue_now_is_spotify() {
        // Volume and the clock need the device now, not after the first poll.
        app_mut.mark_native_streaming_device_available(
          device_id,
          device_name,
          streaming_player.get_volume(),
        );
        if app_mut.queue_slot_desired_playing {
          crate::infra::queue::dispatch::preload_next_queued_spotify(&app_mut);
        }
      }
      return None;
    }
  }
  // A failed lookup does not prove a conflict: keep the saved position for the next launch.
  if devices_known {
    app_mut.cancel_queue_restore();
  }
  if let Some(message) = startup_decision.status_message {
    app_mut.set_status_message(message, 5);
  }
  if let Some(event) = startup_decision.event {
    // A separate resume request races the transfer and can fail before the track loads.
    let resume_here =
      behavior == Some(StartupBehavior::Play) && resume_on_transfer(&app_mut, &event, &device_id);
    if resume_here {
      streaming_player.play_after_transfer();
    }
    app_mut.keep_queue_restore(|app| app.dispatch(event.into_io_event()));
    if resume_here {
      app_mut.dispatch(IoEvent::Shuffle(ctx.initial_shuffle_enabled));
      return None;
    }
  } else {
    refresh_idle_playback(&mut app_mut, behavior, &device_id);
  }
  behavior
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_saved_queue_does_not_replace_an_external_connect_session() {
    let remote = StartupDeviceEvent::Transfer {
      device_id: "phone".into(),
      persist_device_id: true,
    };
    let local = StartupDeviceEvent::AutoSelectStreaming {
      device_name: "spotatui".into(),
      persist_device_id: true,
    };
    let targets_local =
      |event, saved, cached| queue_targets_local(event, saved, cached, Some(&[]), "native");
    assert!(!targets_local(Some(&remote), None, None));
    assert!(!targets_local(None, Some("phone"), None));
    assert!(!targets_local(Some(&local), None, Some("phone")));
    assert!(targets_local(Some(&local), None, None));
    assert!(targets_local(None, Some("native"), None));
    assert!(!queue_targets_local(None, None, None, None, "native"));
  }

  #[test]
  fn only_a_local_startup_transfer_can_resume_the_previous_track() {
    let mut app = App::default();
    let auto = StartupDeviceEvent::AutoSelectStreaming {
      device_name: "spotatui".into(),
      persist_device_id: true,
    };
    let saved = StartupDeviceEvent::Transfer {
      device_id: "native".into(),
      persist_device_id: true,
    };
    assert!(resume_on_transfer(&app, &auto, "native"));
    assert!(resume_on_transfer(&app, &saved, "native"));
    assert!(!resume_on_transfer(&app, &saved, "other"));
    app.mark_native_handed_off();
    assert!(!resume_on_transfer(&app, &auto, "native"));
    app.clear_native_handoff();
    app.park_start_playback(Some("spotify:playlist:p".into()), None, None, None);
    assert!(!resume_on_transfer(&app, &saved, "native"));
  }

  #[test]
  fn a_ready_player_rechecks_idle_playback_without_issuing_a_transfer() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new(
      tx,
      crate::core::user_config::UserConfig::new(),
      Some(std::time::SystemTime::now()),
    );
    let passive = Some(StartupBehavior::Continue);
    refresh_idle_playback(&mut app, None, "native");
    refresh_idle_playback(&mut app, Some(StartupBehavior::Play), "native");
    refresh_idle_playback(&mut app, Some(StartupBehavior::Pause), "native");
    app.mark_native_handed_off();
    refresh_idle_playback(&mut app, passive, "native");
    app.clear_native_handoff();
    assert!(rx.try_recv().is_err());
    assert!(app.command_poll_at().is_none());

    refresh_idle_playback(&mut app, passive, "native");
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
    let retry = app.command_poll_at().expect("recheck after registration");
    app.park_start_playback(Some("spotify:playlist:p".into()), None, None, None);
    refresh_idle_playback(&mut app, passive, "native");
    assert!(rx.try_recv().is_err());
    assert_eq!(app.command_poll_at(), Some(retry));
  }

  #[test]
  fn only_a_missing_login_starts_without_a_status_line() {
    assert_eq!(
      native_streaming_refusal(Unavailable::NoLogin, &crate::core::i18n::EN),
      None
    );
    assert!(
      native_streaming_refusal(Unavailable::NotPremium, &crate::core::i18n::EN)
        .is_some_and(|message| message.contains("Premium"))
    );
    assert!(native_streaming_refusal(Unavailable::Offline, &crate::core::i18n::EN).is_some());
    assert!(
      native_streaming_refusal(Unavailable::TimedOut, &crate::core::i18n::EN)
        .is_some_and(|message| message.contains("timed out"))
    );
  }

  #[test]
  fn a_disabled_reconnect_binding_is_named_in_the_start_failed_message() {
    use crate::core::input::Key;

    let bound = native_start_failed_message(&crate::core::i18n::EN, Key::F8);
    assert!(bound.contains("Press F8"), "{bound}");
    let unbound = native_start_failed_message(&crate::core::i18n::EN, Key::Unknown);
    assert!(unbound.contains("Bind a reconnect key"), "{unbound}");
    assert!(!unbound.contains("Unknown"), "{unbound}");
  }

  /// A startup begun past the soft window but inside the hard limit. None when
  /// a raised `SPOTATUI_STREAMING_INIT_TIMEOUT_SECS` leaves no such time.
  fn long_startup_began() -> Option<Instant> {
    use crate::core::app::{max_parked_start_age, parked_start_window};
    let (soft, hard) = (parked_start_window(), max_parked_start_age());
    (soft < hard).then(|| Instant::now() - soft - (hard - soft) / 2)
  }

  fn startup_pending_app() -> (App, u64) {
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.native_backend_pending = true;
    let generation = app.begin_native_recovery();
    (app, generation)
  }

  #[test]
  fn startup_pending_window_clears_while_it_still_owns_the_flag() {
    let (mut app, generation) = startup_pending_app();
    assert!(super::finish_startup_pending(
      &mut app,
      generation,
      Instant::now()
    ));
    assert!(!app.native_backend_pending);
  }

  #[test]
  fn a_start_parked_during_a_long_startup_still_replays() {
    let (mut app, generation) = startup_pending_app();
    let Some(started) = long_startup_began() else {
      return;
    };
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at = started;
    assert!(app.pending_start_is_expired());

    assert!(super::finish_startup_pending(&mut app, generation, started));
    assert!(!app.pending_start_is_expired());
  }

  #[test]
  fn a_bare_resume_during_a_long_startup_keeps_the_parked_target() {
    let (mut app, generation) = startup_pending_app();
    let Some(started) = long_startup_began() else {
      return;
    };
    super::begin_startup_credit(&mut app, generation, started);
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at = started;

    app.park_start_playback(None, None, None, None);

    let pending = app.pending_start_playback.as_ref().unwrap();
    assert_eq!(pending.context_uri.as_deref(), Some("spotify:playlist:p"));
    assert!(!app.pending_start_is_expired());
  }

  #[test]
  fn a_recovery_that_takes_over_from_startup_keeps_the_startup_wait() {
    let (mut app, generation) = startup_pending_app();
    let Some(started) = long_startup_began() else {
      return;
    };
    super::begin_startup_credit(&mut app, generation, started);
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at = started;

    app.begin_native_recovery();
    app.note_native_rebuild_started(Instant::now());
    assert!(!super::finish_startup_pending(
      &mut app, generation, started
    ));
    app.exclude_recovery_time_from_parked_start(std::time::Duration::ZERO);

    assert!(!app.pending_start_is_expired());
  }

  #[test]
  fn startup_pending_window_yields_to_a_newer_recovery() {
    let (mut app, generation) = startup_pending_app();
    // A transport drop during init takes over the pending window.
    let newer = app.begin_native_recovery();
    app.native_backend_pending = true;
    assert_ne!(newer, generation);

    assert!(!super::finish_startup_pending(
      &mut app,
      generation,
      Instant::now()
    ));
    assert!(
      app.native_backend_pending,
      "the newer recovery still owns the flag"
    );

    // Its own cleanup still ends the window.
    assert!(super::finish_startup_pending(
      &mut app,
      newer,
      Instant::now()
    ));
    assert!(!app.native_backend_pending);
  }

  #[cfg(all(
    feature = "soloist",
    not(all(target_os = "macos", target_arch = "x86_64"))
  ))]
  #[test]
  fn a_soloist_switch_keeps_its_pending_flag_and_skips_startup_replay() {
    use crate::core::user_config::{PlaybackEngine, UserConfig};
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.native_backend_pending = true;
    let generation = app.begin_native_recovery();

    // Soloist takes over the pending flag without bumping the recovery generation.
    app.user_config.behavior.enable_streaming = true;
    app.user_config.behavior.playback_engine = PlaybackEngine::Soloist;
    assert!(app.apply_playback_engine().is_some());
    assert!(app.native_backend_pending);
    assert_eq!(app.native_recovery_generation(), generation);

    assert!(!super::finish_startup_pending(
      &mut app,
      generation,
      Instant::now()
    ));
    assert!(
      app.native_backend_pending,
      "Soloist owns the pending flag now"
    );
  }
}
