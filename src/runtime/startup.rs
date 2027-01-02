//! Launching an interactive frontend: OS media integrations, the deferred
//! native-streaming startup, persisted-session restore, and the exit path,
//! shared by the terminal UI (`launch_ui`) and the browser frontend.

use super::bootstrap::Boot;
use super::pump::{start_tokio, RadioRestore};
#[cfg(feature = "streaming")]
use super::streaming::launch::{deferred_streaming_startup, DeferredStreamingContext};
use crate::core::app::App;
#[cfg(all(
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
use crate::core::app::PlaybackOwner;
use crate::core::driver::{Driver, MprisHandle};
use crate::core::user_config::{StartupBehavior, UserConfig};
#[cfg(feature = "discord-rpc")]
use crate::infra::discord_rpc;
#[cfg(all(feature = "macos-media", target_os = "macos"))]
use crate::infra::macos_media;
#[cfg(all(feature = "mpris", target_os = "linux"))]
use crate::infra::mpris;
use crate::infra::network::{IoEvent, Network};
#[cfg(feature = "streaming")]
use crate::infra::player;
#[cfg(feature = "tui")]
use crate::tui::runner;
#[cfg(feature = "tui")]
use anyhow::Result;
use log::info;
use std::sync::Arc;
// Used by `restore_playback_session`'s per-source position seeks.
#[cfg(any(feature = "subsonic", feature = "youtube"))]
use std::time::Duration;
use tokio::sync::Mutex;

#[cfg(feature = "discord-rpc")]
type DiscordRpcHandle = Option<discord_rpc::DiscordRpcManager>;
#[cfg(not(feature = "discord-rpc"))]
type DiscordRpcHandle = Option<()>;

#[cfg(feature = "discord-rpc")]
const DEFAULT_DISCORD_CLIENT_ID: &str = "1464235043462447166";

#[cfg(all(feature = "macos-media", target_os = "macos"))]
#[derive(Default, PartialEq)]
struct MacosMetadata {
  title: String,
  artists: Vec<String>,
  album: String,
  duration_ms: u32,
  art_url: Option<String>,
}

#[cfg(all(feature = "windows-media", target_os = "windows"))]
#[derive(Default, PartialEq)]
struct WindowsMetadata {
  title: String,
  artists: Vec<String>,
  album: String,
  duration: u64,
  art_url: Option<String>,
}

#[cfg(feature = "discord-rpc")]
fn resolve_discord_app_id(user_config: &UserConfig) -> Option<String> {
  std::env::var("SPOTATUI_DISCORD_APP_ID")
    .ok()
    .filter(|value| !value.trim().is_empty())
    .or_else(|| user_config.behavior.discord_rpc_client_id.clone())
    .or_else(|| Some(DEFAULT_DISCORD_CLIENT_ID.to_string()))
}

/// What macOS was last told. While playing, it moves the position on by itself.
#[cfg(all(feature = "macos-media", target_os = "macos"))]
struct MacosPlayState {
  is_playing: bool,
  position_ms: u64,
  at: std::time::Instant,
}

/// Publish a pause, a resume or a seek at once, and the running position once a second.
#[cfg(all(feature = "macos-media", target_os = "macos"))]
fn publish_macos_play_state(
  manager: &macos_media::MacMediaManager,
  last: &mut Option<MacosPlayState>,
  is_playing: bool,
  position_ms: u64,
  now: std::time::Instant,
) {
  let is_current = last.as_ref().is_some_and(|last| {
    if !is_playing {
      return !last.is_playing && last.position_ms == position_ms;
    }
    // The app's own clock moves in ticks, so a small difference is no seek.
    let ran_ms = now.saturating_duration_since(last.at).as_millis() as u64;
    last.is_playing && ran_ms < 1_000 && (last.position_ms + ran_ms).abs_diff(position_ms) < 500
  });
  if is_current {
    return;
  }
  manager.set_playback_status(is_playing);
  manager.set_position(position_ms);
  *last = Some(MacosPlayState {
    is_playing,
    position_ms,
    at: now,
  });
}

#[cfg(all(feature = "macos-media", target_os = "macos"))]
fn update_macos_metadata(
  manager: &macos_media::MacMediaManager,
  last_metadata: &mut Option<MacosMetadata>,
  last_play_state: &mut Option<MacosPlayState>,
  app: &App,
  now: std::time::Instant,
) {
  // Music publishes its own entry while it owns playback.
  if app.apple_music_owns_playback() {
    *last_metadata = None;
    return;
  }
  // Local-file playback owns its own state and never populates the Spotify
  // playback context, so Now Playing must read metadata, play state, and
  // position straight from the live local player when local is active. Skipped
  // while the native queue owns the sink: `local_playback` is then a *suspended*
  // context, so fall through to the snapshot path, which describes the queued
  // track actually playing. Mirrors the same filter on the MPRIS twin in
  // `update_mpris_state` in `core/driver/presence.rs`.
  #[cfg(feature = "local-files")]
  if let Some(local) = app
    .local_playback
    .as_ref()
    .filter(|_| !app.queue_owns_playback())
  {
    use crate::infra::media_metadata::{select_media_metadata, LocalMediaMetadata};

    let is_playing = !local.player.is_paused();
    let position_ms = local.player.position().as_millis() as u64;

    // `select_media_metadata` is the single, unit-tested decision for which
    // source the OS integration follows; local always wins while it is active.
    let metadata = select_media_metadata(
      Some(LocalMediaMetadata {
        title: local.name.clone(),
        artists: vec![local.artists.clone()],
        album: local.album.clone(),
        duration_ms: local.duration_ms as u32,
      }),
      None,
    )
    .expect("local metadata is present");

    let new_metadata = MacosMetadata {
      title: metadata.title.clone(),
      artists: metadata.artists.clone(),
      album: metadata.album.clone(),
      duration_ms: metadata.duration_ms,
      art_url: metadata.image_url.clone(),
    };

    if last_metadata.as_ref() != Some(&new_metadata) {
      manager.set_metadata(
        &metadata.title,
        &metadata.artists,
        &metadata.album,
        metadata.duration_ms,
        metadata.image_url,
      );
      *last_metadata = Some(new_metadata);
      *last_play_state = None;
    }

    publish_macos_play_state(manager, last_play_state, is_playing, position_ms, now);
    return;
  }

  if let Some(snapshot) = crate::infra::media_metadata::current_playback_snapshot(app) {
    let new_metadata = MacosMetadata {
      title: snapshot.metadata.title.clone(),
      artists: snapshot.metadata.artists.clone(),
      album: snapshot.metadata.album.clone(),
      duration_ms: snapshot.metadata.duration_ms,
      art_url: snapshot.metadata.image_url.clone(),
    };

    // Only update if metadata changed to avoid repeated artwork fetches.
    if last_metadata.as_ref() != Some(&new_metadata) {
      manager.set_metadata(
        &snapshot.metadata.title,
        &snapshot.metadata.artists,
        &snapshot.metadata.album,
        snapshot.metadata.duration_ms,
        snapshot.metadata.image_url,
      );
      *last_metadata = Some(new_metadata);
      // New metadata replaces the whole entry: no position, and a running clock.
      *last_play_state = None;
    }

    // librespot's player events publish its play state and position. Soloist,
    // another Spotify device and the decoded sources send no such events.
    if app.is_streaming_active && !app.active_decoded_source() {
      *last_play_state = None;
      return;
    }
    publish_macos_play_state(
      manager,
      last_play_state,
      snapshot.is_playing,
      snapshot.progress_ms as u64,
      now,
    );
  } else if last_metadata.is_some() {
    manager.set_stopped();
    *last_metadata = None;
  }
}

/// Returns the snapshot's play state and position, `None` with no snapshot.
#[cfg(all(feature = "windows-media", target_os = "windows"))]
fn update_windows_metadata(
  manager: &smtc_tokio::WindowsMediaManager,
  last_metadata: &mut Option<WindowsMetadata>,
  app: &App,
) -> Option<(bool, u64)> {
  if let Some(snapshot) = crate::infra::media_metadata::current_playback_snapshot(app) {
    let new_metadata = WindowsMetadata {
      title: snapshot.metadata.title.clone(),
      artists: snapshot.metadata.artists.clone(),
      album: snapshot.metadata.album.clone(),
      duration: snapshot.metadata.duration_ms as u64,
      art_url: snapshot.metadata.image_url.clone(),
    };

    if last_metadata.as_ref() != Some(&new_metadata) {
      manager.set_metadata(
        &snapshot.metadata.title,
        &snapshot.metadata.artists,
        &snapshot.metadata.album,
        snapshot.metadata.duration_ms as u64,
        snapshot.metadata.image_url,
      );
      *last_metadata = Some(new_metadata);
    }
    Some((snapshot.is_playing, snapshot.progress_ms as u64))
  } else {
    if last_metadata.is_some() {
      *last_metadata = None;
    }
    None
  }
}

/// What `prepare_frontend` hands the frontend that runs next.
pub(super) struct FrontendHandles {
  pub(super) app: Arc<Mutex<App>>,
  pub(super) user_config: UserConfig,
  pub(super) mpris: MprisHandle,
  pub(super) discord: DiscordRpcHandle,
  pub(super) history_collector: crate::infra::history::HistoryCollectorHandle,
}

/// OS media integrations, deferred streaming, session restore and the pump task, shared by every frontend.
pub(super) async fn prepare_frontend(boot: Boot) -> FrontendHandles {
  let app = boot.app;
  let sync_io_rx = boot.sync_io_rx;
  let user_config = boot.user_config;
  let spotify = boot.spotify;
  let restore_playback = boot.restore_playback;
  let restore_queue = boot.restore_queue;
  let initial_shuffle_enabled = boot.initial_shuffle_enabled;
  let initial_startup_behavior = boot.initial_startup_behavior;
  let startup_notice = boot.startup_notice;
  #[cfg(feature = "streaming")]
  let runtime_state = boot.runtime_state;

  // Never displaces a message something else just set (they are more urgent
  // than this notice). A Spotify browse scope with no session comes second:
  // say so once, before the first key press reaches the auth gate.
  {
    let mut app_mut = app.lock().await;
    if app_mut.status_message().is_none() {
      if let Some(message) = startup_notice {
        app_mut.set_status_message(message, 15);
      } else if spotify.is_none() && app_mut.active_source == crate::core::source::Source::Spotify {
        let message = app_mut.strings().status.app.spotify_not_connected;
        app_mut.set_status_message(message, 8);
      }
    }
  }

  let history_collector = crate::infra::history::spawn_history_collector(Arc::clone(&app));

  app.lock().await.dispatch(IoEvent::RunPlaylistSync {
    retry_unmatched: false,
  });

  // Opt-in MCP control socket. Nothing listens unless the user asked for it;
  // a bind failure is reported and shrugged off rather than blocking startup,
  // since the player is perfectly usable without it.
  #[cfg(feature = "mcp-server")]
  {
    let (enabled, io_tx) = {
      let app_ref = app.lock().await;
      (
        app_ref.user_config.behavior.mcp_enabled,
        app_ref.io_tx_clone(),
      )
    };
    crate::infra::mcp::remove_stale_handshake();
    if enabled {
      match io_tx {
        Some(io_tx) => match crate::infra::mcp::spawn_listener(Arc::clone(&app), io_tx).await {
          Ok(port) => {
            let mut app_mut = app.lock().await;
            if app_mut.status_message().is_none() {
              let message = app_mut.strings().status.runtime.mcp_listening(port);
              app_mut.set_status_message(message, 6);
            }
          }
          Err(e) => {
            log::warn!("MCP: could not start the control socket: {e}");
            let mut app_mut = app.lock().await;
            let message = app_mut
              .strings()
              .status
              .runtime
              .mcp_start_failed(&e.to_string());
            app_mut.set_error_status_message(message, 8);
          }
        },
        None => log::warn!("MCP: no IoEvent sender available; control socket not started"),
      }
    }
  }
  // Native streaming needs a Spotify session; when it will be attempted, the
  // account probe and librespot handshake run in a background task after the
  // UI is up (see `deferred_streaming_startup`) instead of gating the first
  // frame for seconds (worst case tens of seconds).
  #[cfg(feature = "streaming")]
  let engine = super::streaming::effective_engine(
    user_config.behavior.playback_engine,
    cfg!(feature = "soloist"),
    cfg!(all(target_os = "macos", target_arch = "x86_64")),
  );
  #[cfg(feature = "streaming")]
  if engine != user_config.behavior.playback_engine && user_config.behavior.enable_streaming {
    let mut app = app.lock().await;
    let message = app.strings().status.infra.soloist_engine_unavailable;
    app.set_status_message(message, 8);
  }
  #[cfg(feature = "streaming")]
  let streaming_on = user_config.behavior.enable_streaming && spotify.is_some();
  // In soloist mode no Spirc device starts: Soloist is the device.
  #[cfg(feature = "streaming")]
  let streaming_attempted =
    streaming_on && engine == crate::core::user_config::PlaybackEngine::Librespot;
  #[cfg(feature = "soloist")]
  let soloist_attempted =
    streaming_on && engine == crate::core::user_config::PlaybackEngine::Soloist;

  // Create shared atomic for real-time position updates from native player
  // This avoids lock contention - the player event handler can update position
  // without needing to acquire the app mutex
  #[cfg(any(feature = "streaming", all(feature = "mpris", target_os = "linux")))]
  let shared_position = Arc::new(std::sync::atomic::AtomicU64::new(0));
  #[cfg(feature = "streaming")]
  let shared_position_for_events = Arc::clone(&shared_position);

  // Create shared atomic for playing state (lock-free for MPRIS toggle)
  #[cfg(any(feature = "streaming", all(feature = "mpris", target_os = "linux")))]
  let shared_is_playing = Arc::new(std::sync::atomic::AtomicBool::new(false));
  #[cfg(feature = "streaming")]
  let shared_is_playing_for_events = Arc::clone(&shared_is_playing);
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  let shared_is_playing_for_mpris = Arc::clone(&shared_is_playing);
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  let shared_position_for_mpris = Arc::clone(&shared_position);
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  let shared_is_playing_for_macos = Arc::clone(&shared_is_playing);
  #[cfg(feature = "streaming")]
  let (streaming_recovery_tx, streaming_recovery_rx) =
    tokio::sync::mpsc::unbounded_channel::<player::StreamingRecoveryRequest>();
  // The supervisor that drains this channel starts below for either engine,
  // so install the sender on the same condition; otherwise a recovery request
  // would latch `native_backend_pending` on a channel nobody reads.
  #[cfg(feature = "streaming")]
  if streaming_attempted {
    let mut app_mut = app.lock().await;
    app_mut.streaming_recovery_tx = Some(streaming_recovery_tx.clone());
  }
  // Soloist mode keeps the sender aside, for a switch to librespot in Settings.
  #[cfg(feature = "soloist")]
  if soloist_attempted {
    app
      .lock()
      .await
      .stand_by_librespot(streaming_recovery_tx.clone());
  }

  // Initialize MPRIS D-Bus integration for desktop media control
  // This registers spotatui as a controllable media player on the session bus
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  let mpris_manager: Option<Arc<mpris::MprisManager>> = match mpris::MprisManager::new() {
    Ok(mgr) => {
      info!("mpris d-bus interface registered - media keys and playerctl enabled");
      Some(Arc::new(mgr))
    }
    Err(e) => {
      info!(
        "failed to initialize mpris: {} - media key control disabled",
        e
      );
      None
    }
  };

  // Store MPRIS manager reference in App for emitting Seeked signals from native seeks
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  {
    let mut app_mut = app.lock().await;
    app_mut.mpris_manager = mpris_manager.clone();
  }

  // Initialize macOS Now Playing integration for media key control
  // This registers with MPRemoteCommandCenter for media key events
  // Registered without a Spotify session, like MPRIS and SMTC, so decoded
  // sources get media keys too; the handlers no-op while nothing plays.
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  let macos_media_manager: Option<Arc<macos_media::MacMediaManager>> =
    match macos_media::MacMediaManager::new() {
      Ok(mgr) => {
        info!("macos now playing interface registered - media keys enabled");
        Some(Arc::new(mgr))
      }
      Err(e) => {
        info!(
          "failed to initialize macos media control: {} - media keys disabled",
          e
        );
        None
      }
    };

  // An Apple Music claim withdraws spotatui's Now Playing entry through it.
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  app
    .lock()
    .await
    .install_macos_media_manager(macos_media_manager.clone());

  // Registered without a Spotify session, like MPRIS, so decoded sources get media keys too.
  #[cfg(all(feature = "windows-media", target_os = "windows"))]
  let windows_media_manager: Option<Arc<smtc_tokio::WindowsMediaManager>> =
    match smtc_tokio::WindowsMediaManager::new() {
      Ok(mgr) => {
        info!("windows smtc com registered - media keys enabled");
        Some(Arc::new(mgr))
      }
      Err(e) => {
        info!(
          "failed to initialize windows smtc com: {} - media keys disabled",
          e
        );
        None
      }
    };

  #[cfg(feature = "discord-rpc")]
  let discord_rpc_manager: DiscordRpcHandle = if user_config.behavior.enable_discord_rpc {
    match resolve_discord_app_id(&user_config)
      .and_then(|app_id| discord_rpc::DiscordRpcManager::new(app_id).ok())
    {
      Some(mgr) => {
        info!("discord rich presence enabled");
        Some(mgr)
      }
      None => {
        info!("discord rich presence failed to initialize");
        None
      }
    }
  } else {
    info!("discord rich presence disabled");
    None
  };
  #[cfg(not(feature = "discord-rpc"))]
  let discord_rpc_manager: DiscordRpcHandle = None;

  // Spawn MPRIS event handler to process external control requests (media keys, playerctl)
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  if let Some(ref mpris) = mpris_manager {
    if let Some(event_rx) = mpris.take_event_rx() {
      let mpris_for_seek = Arc::clone(mpris);
      let app_for_mpris = Arc::clone(&app);
      tokio::spawn(async move {
        handle_mpris_events(
          event_rx,
          shared_is_playing_for_mpris,
          shared_position_for_mpris,
          mpris_for_seek,
          app_for_mpris,
        )
        .await;
      });
    }
  }

  // Spawn macOS media event handler to process external control requests (media keys, Control Center)
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  if let Some(ref macos_media) = macos_media_manager {
    if let Some(event_rx) = macos_media.take_event_rx() {
      let app_for_macos = Arc::clone(&app);
      tokio::spawn(async move {
        handle_macos_media_events(event_rx, app_for_macos, shared_is_playing_for_macos).await;
      });
    }
  }

  // Keep Now Playing metadata (including artwork URL from Web API playback state)
  // synchronized with Control Center. A short poll ensures that the widgets'
  // icons are responsive to playing state changes.
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  if let Some(ref macos_media) = macos_media_manager {
    let macos_media_for_metadata = Arc::clone(macos_media);
    let app_for_macos_metadata = Arc::clone(&app);
    tokio::spawn(async move {
      let mut last_metadata: Option<MacosMetadata> = None;
      let mut last_play_state: Option<MacosPlayState> = None;
      let mut interval = tokio::time::interval(tokio::time::Duration::from_millis(100));

      loop {
        interval.tick().await;
        let app = app_for_macos_metadata.lock().await;
        update_macos_metadata(
          &macos_media_for_metadata,
          &mut last_metadata,
          &mut last_play_state,
          &app,
          std::time::Instant::now(),
        );
      }
    });
  }

  #[cfg(all(feature = "windows-media", target_os = "windows"))]
  if let Some(ref windows_media) = windows_media_manager {
    if let Some(event_rx) = windows_media.take_event_rx() {
      let app_for_windows = Arc::clone(&app);
      tokio::spawn(async move {
        handle_windows_media_events(event_rx, app_for_windows).await;
      });
    }
  }

  #[cfg(all(feature = "windows-media", target_os = "windows"))]
  if let Some(ref windows_media) = windows_media_manager {
    let windows_media_for_metadata = Arc::clone(windows_media);
    let app_for_windows_metadata = Arc::clone(&app);
    tokio::spawn(async move {
      let mut last_metadata: Option<WindowsMetadata> = None;
      let mut last_playing: Option<bool> = None; // Track play state
      let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(1));

      loop {
        interval.tick().await;
        if let Ok(app) = app_for_windows_metadata.try_lock() {
          let snapshot_state =
            update_windows_metadata(&windows_media_for_metadata, &mut last_metadata, &app);
          // Native playback pushes its own state from the player events; an
          // external device or a decoded source (over paused librespot) is
          // polled here from the snapshot.
          if app.native_track_info.is_none() || app.active_decoded_source() {
            let (is_playing, position_ms) =
              snapshot_state.unwrap_or((false, app.song_progress_ms as u64));
            if last_playing != Some(is_playing) {
              windows_media_for_metadata.set_playback_status(is_playing);
              last_playing = Some(is_playing);
            }
            windows_media_for_metadata.set_position(position_ms);
          } else {
            last_playing = Some(app.native_is_playing.unwrap_or(false));
          }
        }
      }
    });
  }

  // Clone MPRIS manager for player event handler
  #[cfg(all(feature = "streaming", feature = "mpris", target_os = "linux"))]
  let mpris_for_events = mpris_manager.clone();

  // Clone macOS media manager for player event handler
  #[cfg(all(feature = "macos-media", target_os = "macos"))]
  let macos_media_for_events = macos_media_manager.clone();

  // Clone MPRIS manager for UI loop (to update status on device changes)
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  let mpris_for_ui = mpris_manager.clone();

  #[cfg(all(feature = "windows-media", target_os = "windows"))]
  let windows_media_for_events = windows_media_manager.clone();

  #[cfg(feature = "streaming")]
  let streaming_config = {
    let behavior = &user_config.behavior;
    let audio_cache_limit = if behavior.streaming_audio_cache {
      crate::core::user_config::parse_audio_cache_limit(&behavior.streaming_audio_cache_limit)
        .unwrap_or_else(|e| {
          // Config load clears invalid limits; settings editors reject them.
          // Guard against a future unvalidated writer and fall back to unlimited.
          log::warn!("Invalid streaming_audio_cache_limit: {e}; using no cache size limit");
          None
        })
    } else {
      None
    };
    player::StreamingConfig {
      device_name: behavior.streaming_device_name.clone(),
      bitrate: crate::core::user_config::streaming_bitrate_or_default(behavior.streaming_bitrate),
      audio_cache: behavior.streaming_audio_cache,
      audio_cache_limit,
      autoplay: behavior.streaming_autoplay,
      cache_path: crate::infra::spotify::credentials::get_default_cache_path(),
      initial_volume: runtime_state.volume_percent,
    }
  };
  // The recovery supervisor builds every librespot player after the first one,
  // and under Soloist the first one too, on a switch in Settings.
  #[cfg(feature = "streaming")]
  if streaming_on {
    player::spawn_streaming_recovery_handler(player::StreamingRecoveryContext {
      app: Arc::clone(&app),
      shared_position: Arc::clone(&shared_position_for_events),
      shared_is_playing: Arc::clone(&shared_is_playing_for_events),
      recovery_rx: streaming_recovery_rx,
      recovery_tx: streaming_recovery_tx.clone(),
      streaming_config: streaming_config.clone(),
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      mpris_manager: mpris_for_events.clone(),
      #[cfg(all(feature = "macos-media", target_os = "macos"))]
      macos_media_manager: macos_media_for_events.clone(),
      #[cfg(all(feature = "windows-media", target_os = "windows"))]
      windows_media_manager: windows_media_for_events.clone(),
    });
  }
  // Kick off the deferred native-streaming startup: account probe, librespot
  // handshake, player event handler, and saved-device startup decision all
  // run on a background task while the UI renders (see
  // `deferred_streaming_startup`).
  #[cfg(feature = "streaming")]
  if streaming_attempted {
    // When resuming a non-Spotify session, never transfer Spotify playback
    // to a device on startup — that would fight the restored source for the
    // audio output. Treat the device decision as passive (Continue); the
    // device list is still fetched for the UI.
    let device_startup_behavior = if restore_playback.is_some() {
      StartupBehavior::Continue
    } else {
      initial_startup_behavior
    };
    // While init is running, a playback request that finds no active device
    // parks itself for replay instead of erroring (the task clears this and
    // replays whatever parked when it finishes, whatever the outcome). Claim
    // a recovery identity so a newer recovery taking over mid-init keeps the
    // pending flag when startup cleanup runs.
    let startup_generation = {
      let mut app = app.lock().await;
      app.native_backend_pending = true;
      app.begin_native_recovery()
    };
    deferred_streaming_startup(DeferredStreamingContext {
      app: Arc::clone(&app),
      startup_generation,
      streaming_config,
      device_startup_behavior,
      // A restored non-Spotify session owns the startup play/pause decision;
      // otherwise the deferred task fires it once the device is selected.
      spotify_startup_behavior: if restore_playback.is_some() {
        None
      } else {
        Some(initial_startup_behavior)
      },
      initial_shuffle_enabled,
      recovery_tx: streaming_recovery_tx,
      shared_position: shared_position_for_events,
      shared_is_playing: shared_is_playing_for_events,
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      mpris_manager: mpris_for_events,
      #[cfg(all(feature = "macos-media", target_os = "macos"))]
      macos_media_manager: macos_media_for_events,
      #[cfg(all(feature = "windows-media", target_os = "windows"))]
      windows_media_manager: windows_media_for_events,
    });
  }

  #[cfg(feature = "soloist")]
  if soloist_attempted {
    let start = app.lock().await.begin_soloist_start(
      if restore_playback.is_some() {
        None
      } else {
        Some(initial_startup_behavior)
      },
      initial_shuffle_enabled,
    );
    crate::infra::soloist::startup::deferred_soloist_startup(Arc::clone(&app), start);
  }

  let cloned_app = Arc::clone(&app);
  info!("spawning spotify network event handler");
  tokio::spawn(async move {
    let mut network = Network::new(spotify, &app);

    // The saved-device startup decision moved into
    // `deferred_streaming_startup` (it needs the native player's device
    // name, which now materializes in the background).

    // Resume a persisted non-Spotify session if there is one; it honors the
    // startup behavior for its own play/pause decision. Otherwise fall back to
    // the Spotify startup play behavior. Continue is passive and must not
    // transfer devices, change shuffle, or otherwise activate Spotatui.
    // Restore the persisted native queue into app state before the runner
    // starts, independent of whether a source playback is resumed.
    if !restore_queue.is_empty() {
      network.app.lock().await.native_queue = restore_queue;
    }
    let radio_restore = RadioRestore::new();
    #[cfg(feature = "internet-radio")]
    let mut radio_restore = radio_restore;
    if let Some(session) = restore_playback {
      match session {
        #[cfg(feature = "internet-radio")]
        crate::core::persisted_playback::PersistedPlayback::Radio { station, paused } => {
          if station.uri.is_some() {
            let paused = restore_paused(initial_startup_behavior, paused);
            let requests = network.app.lock().await.playback_requests();
            radio_restore.spawn(crate::infra::radio::dispatch::prepare_radio(
              station,
              paused,
              Some(requests),
            ));
          }
        }
        session => {
          // Keep slow sources off the event pump during startup. The local
          // restore reserves its generation here and publishes on the pump.
          let restore =
            prepare_playback_restore(Arc::clone(&network.app), session, initial_startup_behavior)
              .await;
          tokio::spawn(restore);
        }
      }
    } else if network.spotify.is_some() {
      // Spotify startup play/pause only applies with a Spotify session; a
      // free-source launch has nothing to activate here. When native
      // streaming init is deferred, `deferred_streaming_startup` fires this
      // after the device decision instead — running it here would race the
      // init and 404 with NO_ACTIVE_DEVICE onto the Error screen.
      #[cfg(feature = "streaming")]
      let startup_behavior_runs_here = !streaming_attempted;
      #[cfg(not(feature = "streaming"))]
      let startup_behavior_runs_here = true;
      // Soloist fires it at its first login.
      #[cfg(feature = "soloist")]
      let startup_behavior_runs_here = startup_behavior_runs_here && !soloist_attempted;
      if startup_behavior_runs_here {
        match initial_startup_behavior {
          StartupBehavior::Continue => {}
          StartupBehavior::Play => {
            network
              .handle_network_event(IoEvent::Shuffle(initial_shuffle_enabled))
              .await;
            network
              .handle_network_event(IoEvent::StartPlayback(None, None, None))
              .await;
          }
          StartupBehavior::Pause => {
            network.handle_network_event(IoEvent::PausePlayback).await;
          }
        }
      }
    }

    start_tokio(sync_io_rx, &mut network, radio_restore).await;
  });
  FrontendHandles {
    app: cloned_app,
    user_config,
    #[cfg(all(feature = "mpris", target_os = "linux"))]
    mpris: mpris_for_ui,
    #[cfg(not(all(feature = "mpris", target_os = "linux")))]
    mpris: None,
    discord: discord_rpc_manager,
    history_collector,
  }
}

/// Launch the terminal UI on the shared frontend runtime.
#[cfg(feature = "tui")]
pub(super) async fn launch_ui(boot: Boot) -> Result<()> {
  info!("launching interactive terminal ui");
  let FrontendHandles {
    app,
    user_config,
    mpris,
    discord,
    history_collector,
  } = prepare_frontend(boot).await;
  // The UI must run in the "main" thread
  info!("starting terminal ui event loop");
  info!("ui thread initialized");
  // The driver owns everything the app must do on a timer (see
  // `core::driver`); the terminal loop's job shrinks to drawing frames,
  // reading events, and calling `driver.tick` at the configured tick rate.
  let mut driver = Driver::new(mpris, discord);
  let ui_result = match runner::start_ui(user_config, &app, &mut driver).await {
    Ok(session) => {
      shutdown_frontend(&app, &mut driver, history_collector, |driver| {
        session.restore(driver)
      })
      .await;
      Ok(())
    }
    Err(e) => Err(e),
  };
  drop(driver);
  // Unpublish the control file on the way out, whether the UI exited cleanly
  // or not: leaving it behind sends the next `spotatui mcp` at a port nothing
  // is listening on, which reads as a broken MCP server rather than an absent
  // one.
  #[cfg(feature = "mcp-server")]
  crate::infra::mcp::clear_handshake();
  if ui_result.is_err() {
    app.lock().await.flush_state_save(true);
    #[cfg(feature = "youtube-video")]
    stop_video_decoder(&app).await;
  }
  ui_result?;

  Ok(())
}

/// Stops the video decoder and waits briefly for it to end ffmpeg and remove its file.
#[cfg(feature = "youtube-video")]
async fn stop_video_decoder(app: &Arc<Mutex<App>>) {
  let video_decoder = app.lock().await.take_video_decoder();
  if let Some(mut decoder) = video_decoder {
    decoder.stop_and_join(std::time::Duration::from_millis(500));
  }
}

/// Parks the native backend at exit, so other clients see the Connect device
/// go inactive; returns the channel that reports the session teardown.
#[cfg(feature = "streaming")]
async fn park_native_playback_before_exit(
  app: &Arc<Mutex<App>>,
) -> Option<librespot_playback::player::PlayerEventChannel> {
  let mut app = app.lock().await;
  let player = app.streaming_player.as_ref()?;
  // Reconnecting or failed: no spirc is left to report the teardown.
  let events = player.is_connected().then(|| player.get_event_channel());
  app.pause_native_playback();
  app.park_native_backend();
  events
}

/// The exit path after a clean quit; `restore_frontend` runs where the terminal restore always ran.
pub(super) async fn shutdown_frontend(
  app: &Arc<Mutex<App>>,
  driver: &mut Driver,
  history_collector: crate::infra::history::HistoryCollectorHandle,
  restore_frontend: impl FnOnce(&mut Driver),
) {
  // Capture the exact final position of a non-Spotify session on a graceful
  // quit (the throttled in-loop save is up to a few seconds stale). Done
  // synchronously before teardown so the player is still alive to read from.
  {
    let session = app.lock().await.current_persisted_session();
    if let Some(session) = session {
      if let Ok(path) = crate::core::persisted_playback::default_session_path() {
        if let Err(e) = crate::core::persisted_playback::save(&path, &session) {
          log::warn!("[session] failed to persist playback session on exit: {e}");
        }
      }
    }
  }

  {
    let mut app = app.lock().await;
    driver.on_quit(&mut app);
  }

  // A volume/resize/shuffle change may still be inside its debounce window;
  // persist it before the process exits.
  {
    let mut app = app.lock().await;
    app.flush_state_save(true);
  }

  #[cfg(feature = "streaming")]
  let native_teardown = park_native_playback_before_exit(app).await;
  #[cfg(feature = "youtube-video")]
  stop_video_decoder(app).await;
  #[cfg(feature = "soloist")]
  crate::infra::soloist::supervisor::stop(std::time::Duration::from_millis(1500)).await;

  // Stop the collector and all network work it owns before the final sync and
  // clear. In particular, a pause-triggered now-playing push must not race the
  // exit clear and recreate a stale public widget.
  history_collector.shutdown().await;

  // Restore the frontend before the exit network calls: there is no reason to
  // hold the alternate screen and raw mode while waiting on HTTP.
  restore_frontend(driver);

  // Sync history to cloud on exit
  let sync_token_opt = {
    let app_guard = app.lock().await;
    app_guard.user_config.behavior.sync_token.clone()
  };

  if let Some(token) = sync_token_opt {
    info!("Synchronizing listening history to cloud before exit...");
    // Keep the clear strictly last after the collector has stopped: now-playing
    // updates are upserts, so a late push would otherwise recreate a stale
    // "paused" card on the public widget.
    //
    // Each call is bounded separately rather than sharing one budget, so a slow
    // history upload cannot starve the clear. Without these the shared client
    // allows a 10s connect plus a 30s request, stalling quit for up to a minute
    // on a half-open connection.
    let history_sync = crate::infra::history::sync_history_to_cloud(&token);
    match tokio::time::timeout(std::time::Duration::from_secs(2), history_sync).await {
      Ok(Err(e)) => log::warn!("failed to run exit history cloud sync: {}", e),
      Err(_) => log::warn!("exit history cloud sync timed out; records will sync next run"),
      Ok(Ok(())) => {}
    }

    let clear_now_playing = crate::infra::history::clear_now_playing_from_cloud(&token);
    match tokio::time::timeout(std::time::Duration::from_secs(1), clear_now_playing).await {
      Ok(Err(e)) => log::warn!("failed to clear now-playing on exit: {}", e),
      Err(_) => log::warn!("clearing now-playing on exit timed out"),
      Ok(Ok(())) => {}
    }
  }

  driver.clear_presence();

  // Last, so the terminal restore and the exit HTTP calls overlap the
  // teardown the park started.
  #[cfg(feature = "streaming")]
  if let Some(mut events) = native_teardown {
    use crate::infra::player::{PlayerEvent, SessionDisconnectReason};
    let teardown = async {
      while let Some(event) = events.recv().await {
        if matches!(
          event,
          PlayerEvent::SessionDisconnected {
            reason: SessionDisconnectReason::LocalCommand,
            ..
          }
        ) {
          break;
        }
      }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), teardown).await;
  }
}

pub(super) async fn prepare_playback_restore(
  app: Arc<Mutex<App>>,
  session: crate::core::persisted_playback::PersistedPlayback,
  startup_behavior: StartupBehavior,
) -> impl std::future::Future<Output = ()> {
  #[cfg(feature = "local-files")]
  let generation = app.lock().await.begin_decoded_start();
  async move {
    restore_playback_session(
      &app,
      session,
      startup_behavior,
      #[cfg(feature = "local-files")]
      generation,
    )
    .await;
  }
}

/// Resume a persisted non-Spotify playback session at launch.
///
/// Drives the source's start path and applies the saved position and the
/// play/pause decision. That decision follows `startup_behavior`:
/// `Play` forces playing, `Pause` forces paused, and `Continue` restores the
/// exact state the session had when it was saved.
///
/// A failed start (removed video, dead network, macOS local playback, missing
/// yt-dlp) publishes no session, so the resume step simply finds nothing and
/// no-ops — startup is never blocked or crashed by a stale session. Any variant
/// whose source feature is disabled in this build is a no-op.
#[allow(unused_variables)]
async fn restore_playback_session(
  app: &Arc<Mutex<App>>,
  session: crate::core::persisted_playback::PersistedPlayback,
  startup_behavior: StartupBehavior,
  #[cfg(feature = "local-files")] generation: u64,
) {
  #[cfg(any(
    feature = "local-files",
    feature = "subsonic",
    feature = "qobuz",
    feature = "youtube"
  ))]
  use crate::core::persisted_playback::PersistedPlayback;

  #[cfg(feature = "audio-decode")]
  let resolve_paused = |saved_paused| restore_paused(startup_behavior, saved_paused);

  match session {
    #[cfg(feature = "local-files")]
    PersistedPlayback::Local {
      queue,
      index,
      position_ms,
      paused,
      repeat,
      shuffle_on,
      shuffle,
    } => {
      if queue.is_empty() {
        return;
      }
      // Local reads tags from disk, so the URI queue alone drives the start.
      let restore = crate::infra::local::dispatch::LocalRestore {
        generation,
        resume: crate::infra::queue::ResumePoint {
          position_ms,
          paused: resolve_paused(paused),
        },
        repeat,
        shuffle_on,
        shuffle,
      };
      crate::infra::local::dispatch::start_local_queue(app, queue, index, Some(restore)).await;
    }
    #[cfg(feature = "subsonic")]
    PersistedPlayback::Subsonic {
      tracks,
      index,
      position_ms,
      paused,
      repeat,
      shuffle_on,
      shuffle,
    } => {
      let uris: Vec<String> = tracks.iter().filter_map(|t| t.uri.clone()).collect();
      if uris.is_empty() {
        return;
      }
      // Seed the browse table so the start path's snapshot resolves metadata.
      app.lock().await.track_table.tracks = tracks;
      crate::infra::subsonic::dispatch::route_subsonic_event(
        app,
        &IoEvent::StartPlayback(None, Some(uris), Some(index)),
      )
      .await;
      let mut guard = app.lock().await;
      if guard.subsonic_playback.is_some() {
        guard.decoded_repeat = repeat;
        guard.decoded_shuffle = shuffle_on;
      }
      if let Some(s) = guard.subsonic_playback.as_mut() {
        if position_ms > 0 {
          let _ = s.player.seek(Duration::from_millis(position_ms));
        }
        if resolve_paused(paused) {
          s.player.pause();
        }
        s.shuffle_backup = shuffle;
      }
    }
    #[cfg(feature = "qobuz")]
    PersistedPlayback::Qobuz {
      tracks,
      index,
      position_ms,
      paused,
      repeat,
      shuffle_on,
      shuffle,
    } => {
      let uris: Vec<String> = tracks.iter().filter_map(|t| t.uri.clone()).collect();
      if uris.is_empty() {
        return;
      }
      // Seed the browse table so the start path's snapshot resolves metadata.
      app.lock().await.track_table.tracks = tracks;
      // The download runs off the pump; the seek and pause apply when it plays.
      let resume = crate::infra::qobuz::ResumePoint {
        position_ms,
        paused: resolve_paused(paused),
      };
      crate::infra::qobuz::dispatch::start_qobuz_queue(app, &uris, index, Some(resume)).await;
      let mut guard = app.lock().await;
      if guard.qobuz_playback.is_some() {
        guard.decoded_repeat = repeat;
        guard.decoded_shuffle = shuffle_on;
      }
      if let Some(s) = guard.qobuz_playback.as_mut() {
        s.shuffle_backup = shuffle;
      }
    }
    #[cfg(feature = "youtube")]
    PersistedPlayback::YouTube {
      tracks,
      index,
      position_ms,
      paused,
      repeat,
      shuffle_on,
      shuffle,
    } => {
      let uris: Vec<String> = tracks.iter().filter_map(|t| t.uri.clone()).collect();
      if uris.is_empty() {
        return;
      }
      app.lock().await.track_table.tracks = tracks;
      crate::infra::youtube::dispatch::route_youtube_event(
        app,
        &IoEvent::StartPlayback(None, Some(uris), Some(index)),
      )
      .await;
      let mut guard = app.lock().await;
      if guard.youtube_playback.is_some() {
        guard.decoded_repeat = repeat;
        guard.decoded_shuffle = shuffle_on;
      }
      if let Some(s) = guard.youtube_playback.as_mut() {
        if position_ms > 0 {
          let _ = s.player.seek(Duration::from_millis(position_ms));
        }
        if resolve_paused(paused) {
          s.player.pause();
        }
        s.shuffle_backup = shuffle;
      }
    }
    // Any variant whose source feature is disabled in this build.
    #[allow(unreachable_patterns)]
    _ => {}
  }
}

#[cfg(feature = "audio-decode")]
fn restore_paused(behavior: StartupBehavior, saved_paused: bool) -> bool {
  match behavior {
    StartupBehavior::Play => false,
    StartupBehavior::Pause => true,
    StartupBehavior::Continue => saved_paused,
  }
}

/// Handle MPRIS events from external clients (media keys, playerctl, etc.)
/// Routes to native streaming player when available, or dispatches IoEvents as fallback
#[cfg(all(feature = "mpris", target_os = "linux"))]
async fn handle_mpris_events(
  mut event_rx: tokio::sync::mpsc::UnboundedReceiver<mpris::MprisEvent>,
  shared_is_playing: Arc<std::sync::atomic::AtomicBool>,
  shared_position: Arc<std::sync::atomic::AtomicU64>,
  mpris_manager: Arc<mpris::MprisManager>,
  app: Arc<Mutex<App>>,
) {
  use mpris::MprisEvent;
  #[cfg(feature = "streaming")]
  use std::sync::atomic::Ordering;

  while let Some(event) = event_rx.recv().await {
    if !app.lock().await.user_config.behavior.enable_media_keys {
      continue;
    }

    // A decoded source (local file, Subsonic, radio, or YouTube) owns the
    // session: route transport through the same IoEvents the keyboard uses
    // (intercepted by the per-source route_*_event dispatchers before the
    // Spotify network) so media keys follow the audible source instead of
    // librespot. This must run *before* the streaming-player branches below,
    // since librespot is initialized even while a decoded source is playing.
    #[cfg(feature = "audio-decode")]
    if route_decoded_mpris_event(&event, &app, &mpris_manager).await {
      continue;
    }

    let play_key = match &event {
      MprisEvent::PlayPause => Some(None),
      MprisEvent::Play => Some(Some(true)),
      MprisEvent::Pause => Some(Some(false)),
      _ => None,
    };
    if let Some(play) = play_key {
      if app.lock().await.relay_party_play_key(play) {
        continue;
      }
    }

    // Dynamically fetch the current active player so MPRIS can target the correct player
    // and not the stale player. The old player can be stale on, e.g., native streaming recovery.
    // While another Spotify device plays, the idle local player would swallow the command
    // (#797): leave it out, so every arm takes its App fallback like the TUI does.
    #[cfg(feature = "streaming")]
    let current_player = {
      let app_lock = app.lock().await;
      let native_playing = shared_is_playing.load(Ordering::Relaxed);
      app_lock
        .streaming_player
        .clone()
        .filter(|_| local_player_takes_media_keys(app_lock.playback_owner(), native_playing))
    };

    match event {
      MprisEvent::PlayPause => {
        // The local player takes the same paths as the TUI's play/pause, so the
        // App state, the playbar and the MPRIS status follow at once (#985).
        // Read the App's own play state: librespot's last event can be stale.
        #[cfg(feature = "streaming")]
        {
          let mut app_lock = app.lock().await;
          if local_player_takes_play_key(&app_lock, &shared_is_playing) {
            press_local_play_key(
              &mut app_lock,
              None,
              shared_is_playing.load(Ordering::Relaxed),
            );
            continue;
          }
        }
        // Fallback: the same toggle as the TUI's play/pause. It follows the playback
        // owner; `native_is_playing` still describes the idle local player while
        // another device plays, so reading it here would resume instead of pause.
        app.lock().await.toggle_playback();
      }
      MprisEvent::Play => {
        #[cfg(feature = "streaming")]
        {
          let mut app_lock = app.lock().await;
          if local_player_takes_play_key(&app_lock, &shared_is_playing) {
            app_lock.resume_native_playback();
            continue;
          }
        }
        let mut app_lock = app.lock().await;
        app_lock.dispatch_spotify_fallback(IoEvent::StartPlayback(None, None, None));
      }
      MprisEvent::Pause => {
        #[cfg(feature = "streaming")]
        {
          let mut app_lock = app.lock().await;
          if local_player_takes_play_key(&app_lock, &shared_is_playing) {
            app_lock.pause_native_playback();
            continue;
          }
        }
        let mut app_lock = app.lock().await;
        app_lock.dispatch_spotify_fallback(IoEvent::PausePlayback);
      }
      MprisEvent::Next => {
        app.lock().await.next_track();
      }
      MprisEvent::Previous => {
        app.lock().await.previous_track();
      }
      MprisEvent::Stop => {
        #[cfg(feature = "streaming")]
        {
          let mut app_lock = app.lock().await;
          if local_player_takes_play_key(&app_lock, &shared_is_playing) {
            app_lock.pause_native_playback();
            continue;
          }
        }
        let mut app_lock = app.lock().await;
        app_lock.dispatch_spotify_fallback(IoEvent::PausePlayback);
      }
      MprisEvent::Seek(offset_micros) => {
        // MPRIS sends relative offset in microseconds (can be negative for rewind)
        #[cfg(feature = "streaming")]
        if let Some(ref player) = current_player {
          let current_ms = shared_position.load(Ordering::Relaxed) as i64;
          let offset_ms = offset_micros / 1000;
          let new_position_ms = (current_ms + offset_ms).max(0) as u32;
          player.seek(new_position_ms);
          shared_position.store(new_position_ms as u64, Ordering::Relaxed);
          if let Ok(mut app_lock) = app.try_lock() {
            app_lock.song_progress_ms = new_position_ms as u128;
            app_lock.record_native_seek(new_position_ms);
          }
          mpris_manager.emit_seeked(new_position_ms as u64);
          continue;
        }
        // Fallback: read current position from app, dispatch Seek IoEvent
        let mut app_lock = app.lock().await;
        let current_ms = app_lock.song_progress_ms as i64;
        let offset_ms = offset_micros / 1000;
        let new_position_ms = (current_ms + offset_ms).max(0) as u32;
        app_lock.song_progress_ms = new_position_ms as u128;
        app_lock.dispatch_spotify_fallback(IoEvent::Seek(new_position_ms));
        drop(app_lock);
        mpris_manager.emit_seeked(new_position_ms as u64);
      }
      MprisEvent::SetPosition(position_micros) => {
        // MPRIS SetPosition sends absolute position in microseconds
        let new_position_ms = (position_micros / 1000).max(0) as u32;
        #[cfg(feature = "streaming")]
        if let Some(ref player) = current_player {
          player.seek(new_position_ms);
          shared_position.store(new_position_ms as u64, Ordering::Relaxed);
          if let Ok(mut app_lock) = app.try_lock() {
            app_lock.song_progress_ms = new_position_ms as u128;
            app_lock.record_native_seek(new_position_ms);
          }
          mpris_manager.emit_seeked(new_position_ms as u64);
          continue;
        }
        // Fallback: dispatch Seek IoEvent
        let mut app_lock = app.lock().await;
        app_lock.song_progress_ms = new_position_ms as u128;
        app_lock.dispatch_spotify_fallback(IoEvent::Seek(new_position_ms));
        drop(app_lock);
        mpris_manager.emit_seeked(new_position_ms as u64);
      }
      MprisEvent::SetShuffle(shuffle) => {
        #[cfg(feature = "streaming")]
        if let Some(ref player) = current_player {
          if let Err(e) = player.set_shuffle(shuffle) {
            log::warn!("MPRIS: Failed to set shuffle: {}", e);
          } else {
            mpris_manager.set_shuffle(shuffle);
            let mut app_lock = app.lock().await;
            app_lock.set_native_recovery_shuffle(shuffle);
            if let Some(ref mut ctx) = app_lock.current_playback_context {
              ctx.shuffle_state = shuffle;
            }
            app_lock.runtime_state.shuffle_enabled = shuffle;
            app_lock.schedule_state_save(
              crate::core::state::PersistedRuntimeState::shuffle_enabled(shuffle),
            );
          }
          continue;
        }
        // Fallback: dispatch Shuffle IoEvent
        mpris_manager.set_shuffle(shuffle);
        let mut app_lock = app.lock().await;
        if let Some(ref mut ctx) = app_lock.current_playback_context {
          ctx.shuffle_state = shuffle;
        }
        app_lock.runtime_state.shuffle_enabled = shuffle;
        app_lock.schedule_state_save(crate::core::state::PersistedRuntimeState::shuffle_enabled(
          shuffle,
        ));
        app_lock.dispatch_spotify_fallback(IoEvent::Shuffle(shuffle));
      }
      MprisEvent::SetLoopStatus(loop_status) => {
        use mpris::LoopStatusEvent;
        use rspotify::model::enums::RepeatState;

        let repeat_state = match loop_status {
          LoopStatusEvent::None => RepeatState::Off,
          LoopStatusEvent::Track => RepeatState::Track,
          LoopStatusEvent::Playlist => RepeatState::Context,
        };
        #[cfg(feature = "streaming")]
        if let Some(ref player) = current_player {
          if let Err(e) = player.set_repeat_mode(repeat_state) {
            log::warn!("MPRIS: Failed to set repeat mode: {}", e);
          } else {
            mpris_manager.set_loop_status(loop_status);
            let mut app_lock = app.lock().await;
            app_lock.set_native_recovery_repeat(repeat_state);
            if let Some(ref mut ctx) = app_lock.current_playback_context {
              ctx.repeat_state = repeat_state;
            }
          }
          continue;
        }
        // Fallback: dispatch Repeat IoEvent
        mpris_manager.set_loop_status(loop_status);
        let mut app_lock = app.lock().await;
        if let Some(ref mut ctx) = app_lock.current_playback_context {
          ctx.repeat_state = repeat_state;
        }
        app_lock.dispatch_spotify_fallback(IoEvent::Repeat(repeat_state));
      }
      MprisEvent::SetVolume(volume_percent) => {
        let mut app_lock = app.lock().await;
        app_lock.set_volume_percent(volume_percent);
      }
    }
  }
}

/// Route an MPRIS transport event through the standard dispatch path when any
/// decoded source (local file, Subsonic, internet radio, or YouTube) owns the
/// session.
///
/// Returns `true` if the event was consumed (and the caller must skip the
/// Spotify/librespot branches). Play/pause/next/previous/stop/seek map onto the
/// same `IoEvent`s the keyboard uses; the per-source `route_*_event` dispatchers
/// intercept them before the Spotify network, so the control lands on whichever
/// source is actually audible instead of the paused librespot session.
/// Non-transport events (shuffle/loop) return `false` so existing behaviour is
/// preserved.
#[cfg(all(feature = "mpris", target_os = "linux", feature = "audio-decode",))]
async fn route_decoded_mpris_event(
  event: &mpris::MprisEvent,
  app: &Arc<Mutex<App>>,
  mpris_manager: &Arc<mpris::MprisManager>,
) -> bool {
  use mpris::MprisEvent;

  let mut app_lock = app.lock().await;

  // The native queue slot owns playback: shuffle/repeat mean nothing over an
  // explicit queue, whatever it suspended, so reject them here rather than in the
  // match below. A queued *Spotify* track has no decoded player and would
  // otherwise take the early return underneath and let the Spotify handler mutate
  // the suspended context — the one state where MPRIS and the keyboard
  // (`App::shuffle` / `App::repeat`, which no-op) would disagree. The corrective
  // push matches what the snapshot reports for a queue slot, so the runner's
  // dedup cache converges instead of stranding the property.
  if app_lock.queue_owns_playback() {
    match event {
      MprisEvent::SetShuffle(_) => {
        drop(app_lock);
        mpris_manager.set_shuffle(false);
        return true;
      }
      MprisEvent::SetLoopStatus(_) => {
        drop(app_lock);
        mpris_manager.set_loop_status(mpris::LoopStatusEvent::None);
        return true;
      }
      _ => {}
    }
  }

  // Read the live source-player state up front, then drop the borrow so the
  // immutable read does not conflict with the `&mut self` dispatch calls below.
  // A decoded claim with no player (a start in flight, a lost output device)
  // consumes the event: nothing can serve it, and librespot must not. Volume
  // still falls through to `set_volume_percent`, which is owner-aware.
  let Some(player) = app_lock.active_decoded_player() else {
    return !matches!(event, MprisEvent::SetVolume(_)) && app_lock.active_decoded_source();
  };
  let is_paused = app_lock.decoded_player_paused(player);
  let position_ms = player.position().as_millis() as i64;

  match event {
    MprisEvent::PlayPause => {
      if is_paused {
        app_lock.dispatch(IoEvent::StartPlayback(None, None, None));
      } else {
        app_lock.dispatch(IoEvent::PausePlayback);
      }
      true
    }
    MprisEvent::Play => {
      app_lock.dispatch(IoEvent::StartPlayback(None, None, None));
      true
    }
    MprisEvent::Pause | MprisEvent::Stop => {
      app_lock.dispatch(IoEvent::PausePlayback);
      true
    }
    MprisEvent::Next => {
      app_lock.dispatch(IoEvent::NextTrack);
      true
    }
    MprisEvent::Previous => {
      app_lock.dispatch(IoEvent::PreviousTrack);
      true
    }
    MprisEvent::Seek(offset_micros) => {
      let offset_ms = offset_micros / 1000;
      let new_position_ms = (position_ms + offset_ms).max(0) as u32;
      app_lock.dispatch(IoEvent::Seek(new_position_ms));
      drop(app_lock);
      mpris_manager.emit_seeked(new_position_ms as u64);
      true
    }
    MprisEvent::SetPosition(position_micros) => {
      let new_position_ms = (position_micros / 1000).max(0) as u32;
      app_lock.dispatch(IoEvent::Seek(new_position_ms));
      drop(app_lock);
      mpris_manager.emit_seeked(new_position_ms as u64);
      true
    }
    // Shuffle/repeat drive the player-global decoded state so an external
    // controller changes the audible decoded source, not the stale Spotify
    // context. A queueable source (Local/Subsonic/YouTube) consumes them; the
    // sources that cannot honour them reject them (below) rather than falling
    // through. Only Spotify (no decoded player at all, so this function returned
    // early) reaches the Spotify handling.
    // Volume is handled by the top-level `set_volume_percent`.
    MprisEvent::SetShuffle(on) => {
      if app_lock.set_decoded_shuffle(*on) {
        drop(app_lock);
        mpris_manager.set_shuffle(*on);
      } else {
        // A decoded source owns playback but has no shuffle of its own: radio is
        // an endless stream, and the queue slot plays an explicit list over a
        // suspended context. Consume the event instead of falling through to the
        // Spotify handler, which would flip shuffle on the user's real device for
        // a source they are not listening to (and persist it to their config).
        // Push the true value back so the client's optimistic flip is corrected:
        // the runner re-pushes only when the snapshot *changes* against its own
        // cache, and it never sees this out-of-band write, so leaving the client
        // at the rejected value would strand the property there for the session.
        drop(app_lock);
        mpris_manager.set_shuffle(false);
      }
      true
    }
    MprisEvent::SetLoopStatus(status) => {
      use crate::infra::queue::RepeatMode;
      let mode = match status {
        mpris::LoopStatusEvent::None => RepeatMode::Off,
        mpris::LoopStatusEvent::Track => RepeatMode::Track,
        mpris::LoopStatusEvent::Playlist => RepeatMode::Context,
      };
      if app_lock.set_decoded_repeat(mode) {
        drop(app_lock);
        mpris_manager.set_loop_status(*status);
      } else {
        // Rejected for the same reason as `SetShuffle` above, and corrected back
        // to the `None` the snapshot reports for these sources.
        drop(app_lock);
        mpris_manager.set_loop_status(mpris::LoopStatusEvent::None);
      }
      true
    }
    MprisEvent::SetVolume(_) => false,
  }
}

/// Handle macOS media events from external sources (media keys, Control Center, AirPods, etc.)
/// Routes control requests to the native streaming player
#[cfg(all(feature = "macos-media", target_os = "macos"))]
async fn handle_macos_media_events(
  mut event_rx: tokio::sync::mpsc::UnboundedReceiver<macos_media::MacMediaEvent>,
  app: Arc<Mutex<App>>,
  shared_is_playing: Arc<std::sync::atomic::AtomicBool>,
) {
  use macos_media::MacMediaEvent;
  use std::sync::atomic::Ordering;

  while let Some(event) = event_rx.recv().await {
    if !app.lock().await.user_config.behavior.enable_media_keys {
      continue;
    }

    if route_apple_music_macos_event(&event, &mut *app.lock().await) {
      continue;
    }

    // A decoded source (local file, Subsonic, radio, or YouTube) owns the
    // session: route transport through the same IoEvents the keyboard uses
    // (intercepted by the per-source route_*_event dispatchers before the
    // Spotify network) so media keys follow the audible source instead of
    // librespot. This must run *before* `active_streaming_player` below, since
    // a paused librespot stays active while a decoded source is playing.
    #[cfg(feature = "audio-decode")]
    if route_decoded_macos_event(&event, &app).await {
      continue;
    }

    let play_key = match &event {
      MacMediaEvent::PlayPause => Some(None),
      MacMediaEvent::Play => Some(Some(true)),
      MacMediaEvent::Pause => Some(Some(false)),
      _ => None,
    };
    if let Some(play) = play_key {
      if app.lock().await.relay_party_play_key(play) {
        continue;
      }
    }

    if route_remote_spotify_macos_event(&event, &mut *app.lock().await, &shared_is_playing) {
      continue;
    }

    // The local player takes the same paths as the TUI's play/pause, so the App
    // state and the playbar follow at once (#985). Checked under the lock that
    // runs the action: recovery can remove the player in between.
    let local_key = match event {
      MacMediaEvent::PlayPause => Some(None),
      MacMediaEvent::Play => Some(Some(true)),
      MacMediaEvent::Pause | MacMediaEvent::Stop => Some(Some(false)),
      MacMediaEvent::Next | MacMediaEvent::Previous => None,
    };
    if let Some(play) = local_key {
      let mut app_lock = app.lock().await;
      let has_player = app_lock
        .streaming_player
        .as_ref()
        .is_some_and(|player| player.is_available());
      if has_player {
        press_local_play_key(
          &mut app_lock,
          play,
          shared_is_playing.load(Ordering::Relaxed),
        );
      } else if play != Some(false) && app_lock.native_parked_here() {
        // A parked backend resumes through the fallback, which rebuilds it.
        app_lock.dispatch_spotify_fallback(IoEvent::StartPlayback(None, None, None));
      }
      continue;
    }

    if player::active_streaming_player(&app).await.is_none() {
      continue;
    }

    match event {
      MacMediaEvent::Next => app.lock().await.next_track(),
      MacMediaEvent::Previous => app.lock().await.previous_track(),
      MacMediaEvent::PlayPause
      | MacMediaEvent::Play
      | MacMediaEvent::Pause
      | MacMediaEvent::Stop => {}
    }
  }
}

/// While another Spotify device plays (a phone, a Connect speaker), a media key
/// drives it through the same transport the keyboard uses, not the idle local
/// player, which would swallow it (#797). Next/previous already went this way.
#[cfg(all(feature = "macos-media", target_os = "macos"))]
fn route_remote_spotify_macos_event(
  event: &macos_media::MacMediaEvent,
  app: &mut App,
  shared_is_playing: &std::sync::atomic::AtomicBool,
) -> bool {
  use macos_media::MacMediaEvent;
  use std::sync::atomic::Ordering;
  let native_playing = local_player_is_playing(
    shared_is_playing.load(Ordering::Relaxed),
    app.native_is_playing,
  );
  if local_player_takes_media_keys(app.playback_owner(), native_playing) {
    return false;
  }
  match event {
    MacMediaEvent::PlayPause => app.toggle_playback(),
    MacMediaEvent::Play => app.dispatch_spotify_fallback(IoEvent::StartPlayback(None, None, None)),
    MacMediaEvent::Pause | MacMediaEvent::Stop => {
      app.dispatch_spotify_fallback(IoEvent::PausePlayback)
    }
    MacMediaEvent::Next => app.next_track(),
    MacMediaEvent::Previous => app.previous_track(),
  }
  true
}

/// Whether a media key (MPRIS, macOS) goes to the local librespot player. Not
/// while another Spotify device owns playback: the local player is idle then and
/// ignores it (#797). A local player that is itself playing still takes it, as
/// in a pull-back that Spotify has not confirmed yet (#693).
#[cfg(all(
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
fn local_player_takes_media_keys(owner: PlaybackOwner, native_playing: bool) -> bool {
  native_playing || owner != PlaybackOwner::Spotify
}

/// The same choice as `current_player` in `handle_mpris_events`, made on the
/// locked `App` that runs the play/pause: recovery can remove the player
/// between the two locks, and a pause or resume without one would still flip
/// the play state.
#[cfg(all(feature = "streaming", feature = "mpris", target_os = "linux"))]
fn local_player_takes_play_key(
  app: &App,
  shared_is_playing: &std::sync::atomic::AtomicBool,
) -> bool {
  play_key_goes_to_local_player(
    app.streaming_player.is_some(),
    app.playback_owner(),
    shared_is_playing.load(std::sync::atomic::Ordering::Relaxed),
    app.native_is_playing,
  )
}

/// The decision behind `local_player_takes_play_key`, on plain values.
#[cfg(all(feature = "streaming", feature = "mpris", target_os = "linux"))]
fn play_key_goes_to_local_player(
  has_player: bool,
  owner: PlaybackOwner,
  shared_is_playing: bool,
  native_is_playing: Option<bool>,
) -> bool {
  has_player
    && local_player_takes_media_keys(
      owner,
      local_player_is_playing(shared_is_playing, native_is_playing),
    )
}

/// Whether the local player counts as playing when a media key picks its
/// target. `shared_is_playing` changes only on librespot's Playing/Paused
/// events, so it can still say playing after another device took over, when
/// `Stopped` has already set `native_is_playing` to false. Count the local
/// player as playing only while the App agrees, so PlayPause pauses the other
/// device instead of resuming here. An active pull-back (#693) has the App
/// flag set.
#[cfg(all(
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
fn local_player_is_playing(shared_is_playing: bool, native_is_playing: Option<bool>) -> bool {
  shared_is_playing && native_is_playing != Some(false)
}

/// A play key (`None` toggles, `Some(true)` plays, `Some(false)` pauses or
/// stops) on the local player, through the same App paths as the TUI's
/// play/pause, so the App's play state follows at once (#985).
#[cfg(all(
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
fn press_local_play_key(app: &mut App, play: Option<bool>, shared_is_playing: bool) {
  if play_key_resumes(play, app.native_is_playing, shared_is_playing) {
    app.resume_native_playback();
  } else {
    app.pause_native_playback();
  }
}

/// Whether a play key resumes. A toggle reads the App's own play state first:
/// librespot's last event can be stale.
#[cfg(all(
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
fn play_key_resumes(
  play: Option<bool>,
  native_is_playing: Option<bool>,
  shared_is_playing: bool,
) -> bool {
  play.unwrap_or_else(|| !native_is_playing.unwrap_or(shared_is_playing))
}

/// While Music owns playback, a media key that still reaches spotatui drives
/// Music through the same transport the keyboard uses. There is no native
/// player to toggle.
#[cfg(all(feature = "macos-media", target_os = "macos"))]
fn route_apple_music_macos_event(event: &macos_media::MacMediaEvent, app: &mut App) -> bool {
  use macos_media::MacMediaEvent;
  if !app.apple_music_owns_playback() {
    return false;
  }
  match event {
    MacMediaEvent::PlayPause => app.toggle_playback(),
    MacMediaEvent::Play => app.set_apple_music_playing(true),
    MacMediaEvent::Pause | MacMediaEvent::Stop => app.set_apple_music_playing(false),
    MacMediaEvent::Next => app.next_track(),
    MacMediaEvent::Previous => app.previous_track(),
  }
  true
}

/// Route a macOS media transport event through the standard dispatch path when
/// any decoded source (local file, Subsonic, internet radio, or YouTube) owns
/// the session.
///
/// Returns `true` if the event was consumed (and the caller must skip the
/// streaming-player branches). Play/pause/next/previous/stop map onto the same
/// `IoEvent`s the keyboard uses; the per-source `route_*_event` dispatchers
/// intercept them before the Spotify network, so the control lands on whichever
/// source is actually audible instead of the paused librespot session.
#[cfg(all(feature = "macos-media", target_os = "macos", feature = "audio-decode",))]
async fn route_decoded_macos_event(
  event: &macos_media::MacMediaEvent,
  app: &Arc<Mutex<App>>,
) -> bool {
  use macos_media::MacMediaEvent;

  let mut app_lock = app.lock().await;
  // Read the live source-player state up front, then drop the borrow so the
  // immutable read does not conflict with the `&mut self` dispatch calls below.
  // A decoded claim with no player (a start in flight, a lost output device)
  // consumes the event: nothing can serve it, and librespot must not.
  let Some(player) = app_lock.active_decoded_player() else {
    return app_lock.active_decoded_source();
  };
  let is_paused = app_lock.decoded_player_paused(player);

  match event {
    MacMediaEvent::PlayPause => {
      if is_paused {
        app_lock.dispatch(IoEvent::StartPlayback(None, None, None));
      } else {
        app_lock.dispatch(IoEvent::PausePlayback);
      }
    }
    MacMediaEvent::Play => {
      app_lock.dispatch(IoEvent::StartPlayback(None, None, None));
    }
    MacMediaEvent::Pause | MacMediaEvent::Stop => {
      app_lock.dispatch(IoEvent::PausePlayback);
    }
    MacMediaEvent::Next => {
      app_lock.dispatch(IoEvent::NextTrack);
    }
    MacMediaEvent::Previous => {
      app_lock.dispatch(IoEvent::PreviousTrack);
    }
  }
  true
}

#[cfg(all(feature = "windows-media", target_os = "windows"))]
async fn handle_windows_media_events(
  mut event_rx: tokio::sync::mpsc::UnboundedReceiver<smtc_tokio::WindowsMediaEvent>,
  app: Arc<Mutex<App>>,
) {
  use smtc_tokio::WindowsMediaEvent;

  while let Some(event) = event_rx.recv().await {
    if !app.lock().await.user_config.behavior.enable_media_keys {
      continue;
    }

    // A decoded source (local file, Subsonic, radio, or YouTube) owns the
    // session: route transport through the same IoEvents the keyboard uses
    // (intercepted by the per-source route_*_event dispatchers before the
    // Spotify network) so SMTC controls follow the audible source instead of
    // librespot. This must run *before* the streaming-player branches below,
    // since a paused librespot stays active while a decoded source is playing.
    #[cfg(feature = "audio-decode")]
    if route_decoded_windows_event(&event, &app).await {
      continue;
    }

    let play_key = match &event {
      WindowsMediaEvent::Play => Some(Some(true)),
      WindowsMediaEvent::Pause => Some(Some(false)),
      _ => None,
    };
    if let Some(play) = play_key {
      if app.lock().await.relay_party_play_key(play) {
        continue;
      }
    }

    // The local player takes the same paths as the TUI's play/pause, so the App
    // state and the playbar follow at once (#985). Checked under the lock that
    // runs the action: recovery can remove the player in between.
    let play = match event {
      WindowsMediaEvent::Play => Some(true),
      WindowsMediaEvent::Pause | WindowsMediaEvent::Stop => Some(false),
      _ => None,
    };
    if let Some(play) = play {
      let mut app_lock = app.lock().await;
      let has_player = app_lock
        .streaming_player
        .as_ref()
        .is_some_and(|player| player.is_available());
      if has_player && app_lock.native_track_info.is_some() {
        if play {
          app_lock.resume_native_playback();
        } else {
          app_lock.pause_native_playback();
        }
      } else if play {
        app_lock.dispatch_spotify_fallback(IoEvent::StartPlayback(None, None, None));
      } else {
        app_lock.dispatch_spotify_fallback(IoEvent::PausePlayback);
      }
      continue;
    }

    let player_opt = player::active_streaming_player(&app).await;

    let is_native_loaded = app.lock().await.native_track_info.is_some();

    match event {
      WindowsMediaEvent::Next => {
        app.lock().await.next_track();
      }
      WindowsMediaEvent::Previous => {
        app.lock().await.previous_track();
      }
      WindowsMediaEvent::Play | WindowsMediaEvent::Pause | WindowsMediaEvent::Stop => {}
      WindowsMediaEvent::SetPosition(pos) => {
        if let Some(player) = &player_opt {
          if is_native_loaded {
            player.seek(pos as u32);
            continue;
          }
        }
        let mut app_lock = app.lock().await;
        app_lock.song_progress_ms = pos as u128;
        app_lock.dispatch_spotify_fallback(IoEvent::Seek(pos as u32));
      }
    }
  }
}

/// Route a Windows SMTC media transport event through the standard dispatch
/// path when any decoded source (local file, Subsonic, internet radio, or
/// YouTube) owns the session.
///
/// Returns `true` if the event was consumed (and the caller must skip the
/// streaming-player branches). Play/pause/next/previous/stop/seek map onto the
/// same `IoEvent`s the keyboard uses; the per-source `route_*_event` dispatchers
/// intercept them before the Spotify network, so the control lands on whichever
/// source is actually audible instead of the paused librespot session.
#[cfg(all(
  feature = "windows-media",
  target_os = "windows",
  feature = "audio-decode",
))]
async fn route_decoded_windows_event(
  event: &smtc_tokio::WindowsMediaEvent,
  app: &Arc<Mutex<App>>,
) -> bool {
  use smtc_tokio::WindowsMediaEvent;

  let mut app_lock = app.lock().await;
  // Only consume the event while a decoded source owns the session; otherwise
  // fall through to the streaming-player branches for Spotify/librespot.
  // A decoded claim with no player (a start in flight, a lost output device)
  // consumes the event: nothing can serve it, and librespot must not.
  if app_lock.active_decoded_player().is_none() {
    return app_lock.active_decoded_source();
  }

  match event {
    WindowsMediaEvent::Play => {
      app_lock.dispatch(IoEvent::StartPlayback(None, None, None));
    }
    WindowsMediaEvent::Pause | WindowsMediaEvent::Stop => {
      app_lock.dispatch(IoEvent::PausePlayback);
    }
    WindowsMediaEvent::Next => {
      app_lock.dispatch(IoEvent::NextTrack);
    }
    WindowsMediaEvent::Previous => {
      app_lock.dispatch(IoEvent::PreviousTrack);
    }
    WindowsMediaEvent::SetPosition(pos) => {
      app_lock.song_progress_ms = *pos as u128;
      app_lock.dispatch(IoEvent::Seek(*pos as u32));
    }
  }
  true
}

#[cfg(all(test, feature = "macos-media", target_os = "macos"))]
mod macos_now_playing_tests {
  use super::*;
  use crate::core::test_helpers::playing_with_art;
  use macos_media::{MacMediaCommand, MacMediaManager};
  use std::time::{Duration, Instant};
  use tokio::sync::mpsc::UnboundedReceiver;

  struct Poll {
    manager: MacMediaManager,
    commands: UnboundedReceiver<MacMediaCommand>,
    last_metadata: Option<MacosMetadata>,
    last_play_state: Option<MacosPlayState>,
    now: Instant,
  }

  impl Poll {
    fn new() -> Self {
      let (manager, commands) = MacMediaManager::detached();
      Self {
        manager,
        commands,
        last_metadata: None,
        last_play_state: None,
        now: Instant::now(),
      }
    }

    /// One poll of `app`, and what it published.
    fn run(&mut self, app: &App) -> Vec<MacMediaCommand> {
      update_macos_metadata(
        &self.manager,
        &mut self.last_metadata,
        &mut self.last_play_state,
        app,
        self.now,
      );
      std::iter::from_fn(|| self.commands.try_recv().ok()).collect()
    }
  }

  /// Soloist, like any device but librespot, leaves `is_streaming_active` off.
  fn app_on_a_connect_device(is_playing: bool, position_ms: u128) -> App {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
    let mut context = playing_with_art("a", "u");
    context.is_playing = is_playing;
    app.current_playback_context = Some(context);
    app.song_progress_ms = position_ms;
    app
  }

  #[test]
  fn a_new_track_publishes_its_play_state_and_position_after_its_metadata() {
    let published = Poll::new().run(&app_on_a_connect_device(true, 42_000));

    assert!(
      matches!(
        published[..],
        [
          MacMediaCommand::SetMetadata { .. },
          MacMediaCommand::SetPlaybackStatus(true),
          MacMediaCommand::SetPosition(42_000),
        ]
      ),
      "{published:?}"
    );
  }

  #[test]
  fn a_pause_is_published_once() {
    let mut poll = Poll::new();
    poll.run(&app_on_a_connect_device(true, 42_000));
    let paused = app_on_a_connect_device(false, 42_500);

    let published = poll.run(&paused);
    assert!(
      matches!(
        published[..],
        [
          MacMediaCommand::SetPlaybackStatus(false),
          MacMediaCommand::SetPosition(42_500),
        ]
      ),
      "{published:?}"
    );
    assert!(poll.run(&paused).is_empty());
  }

  #[test]
  fn steady_playback_publishes_its_position_once_a_second() {
    let mut poll = Poll::new();
    poll.run(&app_on_a_connect_device(true, 42_000));

    poll.now += Duration::from_millis(900);
    // The app's own clock moves in ticks, so it can trail a little.
    let published = poll.run(&app_on_a_connect_device(true, 42_750));
    assert!(published.is_empty(), "{published:?}");

    poll.now += Duration::from_millis(100);
    let published = poll.run(&app_on_a_connect_device(true, 43_000));
    assert!(
      matches!(
        published[..],
        [
          MacMediaCommand::SetPlaybackStatus(true),
          MacMediaCommand::SetPosition(43_000),
        ]
      ),
      "{published:?}"
    );
  }

  #[test]
  fn a_seek_is_published_by_the_next_poll() {
    // Paused, macOS runs no clock, so even a short seek counts.
    for (is_playing, target) in [
      (true, 47_100),
      (true, 37_100),
      (false, 47_000),
      (false, 42_250),
    ] {
      let mut poll = Poll::new();
      poll.run(&app_on_a_connect_device(is_playing, 42_000));
      poll.now += Duration::from_millis(100);

      let published = poll.run(&app_on_a_connect_device(is_playing, target));
      assert!(
        matches!(
          published[..],
          [
            MacMediaCommand::SetPlaybackStatus(_),
            MacMediaCommand::SetPosition(position),
          ] if u128::from(position) == target
        ),
        "{published:?}"
      );
    }
  }

  /// New metadata replaces the whole entry and starts its clock.
  #[test]
  fn a_track_change_while_paused_publishes_the_pause_again() {
    let mut poll = Poll::new();
    let mut app = app_on_a_connect_device(false, 0);
    poll.run(&app);
    let mut next = playing_with_art("b", "v");
    next.is_playing = false;
    app.current_playback_context = Some(next);

    let published = poll.run(&app);
    assert!(
      matches!(
        published[..],
        [
          MacMediaCommand::SetMetadata { .. },
          MacMediaCommand::SetPlaybackStatus(false),
          MacMediaCommand::SetPosition(0),
        ]
      ),
      "{published:?}"
    );
  }

  #[test]
  fn librespot_play_state_is_left_to_its_player_events() {
    let mut app = app_on_a_connect_device(true, 42_000);
    app.is_streaming_active = true;

    let published = Poll::new().run(&app);
    assert!(
      matches!(published[..], [MacMediaCommand::SetMetadata { .. }]),
      "{published:?}"
    );
  }

  #[test]
  fn an_entry_with_nothing_left_to_describe_is_removed_once() {
    let mut poll = Poll::new();
    let mut app = app_on_a_connect_device(true, 42_000);
    poll.run(&app);
    app.current_playback_context = None;

    let published = poll.run(&app);
    assert!(
      matches!(published[..], [MacMediaCommand::SetStopped]),
      "{published:?}"
    );
    assert!(poll.run(&app).is_empty());
  }
}

#[cfg(all(
  test,
  feature = "streaming",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
mod media_key_tests {
  use super::*;

  #[test]
  fn another_spotify_device_takes_the_media_keys_from_the_idle_local_player() {
    assert!(!local_player_takes_media_keys(
      PlaybackOwner::Spotify,
      false
    ));
  }

  #[test]
  fn a_local_player_that_plays_keeps_the_media_keys_before_spotify_confirms_it() {
    assert!(local_player_takes_media_keys(PlaybackOwner::Spotify, true));
  }

  #[test]
  fn the_local_player_keeps_the_media_keys_for_every_other_owner() {
    for owner in [
      PlaybackOwner::NativeSpotify,
      PlaybackOwner::Queue,
      PlaybackOwner::Decoded,
      PlaybackOwner::AppleMusic,
      PlaybackOwner::None,
    ] {
      assert!(local_player_takes_media_keys(owner, false), "{owner:?}");
    }
  }

  /// Recovery can remove the player after `current_player` was picked; the
  /// recheck under the action's lock then sends the key to the fallback (#986).
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  #[test]
  fn a_play_key_without_a_local_player_takes_the_fallback() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
    let playing = std::sync::atomic::AtomicBool::new(true);

    assert!(!local_player_takes_play_key(&app, &playing));
  }

  /// Another device took over: `Stopped` cleared the App flag before a
  /// `Paused` cleared the shared one. PlayPause must pause that device.
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  #[test]
  fn after_another_device_takes_over_the_play_key_goes_to_that_device() {
    assert!(!play_key_goes_to_local_player(
      true,
      PlaybackOwner::Spotify,
      true,
      Some(false)
    ));
  }

  #[cfg(all(feature = "mpris", target_os = "linux"))]
  #[test]
  fn a_pull_back_that_plays_here_keeps_the_play_key() {
    for native in [Some(true), None] {
      assert!(
        play_key_goes_to_local_player(true, PlaybackOwner::Spotify, true, native),
        "{native:?}"
      );
    }
  }

  /// macOS reads the remote-device route the same way: a stale librespot flag
  /// after a takeover must not keep the keys on the local player.
  #[test]
  fn a_stale_librespot_playing_flag_does_not_keep_the_media_keys_after_a_takeover() {
    assert!(!local_player_takes_media_keys(
      PlaybackOwner::Spotify,
      local_player_is_playing(true, Some(false))
    ));
  }

  #[test]
  fn a_toggle_reads_the_app_play_state_before_librespot() {
    assert!(!play_key_resumes(None, Some(true), false));
    assert!(play_key_resumes(None, Some(false), true));
  }

  #[test]
  fn a_toggle_follows_librespot_until_the_app_knows_the_play_state() {
    assert!(!play_key_resumes(None, None, true));
    assert!(play_key_resumes(None, None, false));
  }

  #[test]
  fn play_and_pause_keys_ignore_the_play_state() {
    assert!(play_key_resumes(Some(true), Some(true), true));
    assert!(!play_key_resumes(Some(false), Some(false), false));
  }

  #[test]
  fn a_pause_key_then_a_toggle_pauses_then_resumes_the_last_playback() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));

    press_local_play_key(&mut app, Some(false), true);
    assert_eq!(app.native_is_playing, Some(false));

    // librespot still says playing; the App's paused state wins, and with
    // nothing loaded the resume asks Spotify for the last playback.
    press_local_play_key(&mut app, None, true);
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::StartPlayback(None, None, None))
    ));
  }

  #[cfg(all(feature = "mpris", target_os = "linux"))]
  #[test]
  fn a_paused_local_player_keeps_the_play_key_to_resume() {
    assert!(play_key_goes_to_local_player(
      true,
      PlaybackOwner::NativeSpotify,
      false,
      Some(false)
    ));
  }
}
