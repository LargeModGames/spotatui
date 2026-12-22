//! The frontend-neutral scheduler ("the driver"): everything the app must do
//! on a timer, extracted from the terminal event loop so any frontend can run
//! playback correctly by calling [`Driver::tick`] at its tick rate.
//!
//! One tick advances playback state (`App::update_on_tick` plus the debounced
//! seek/volume/state flushes), syncs OS presence (Discord, MPRIS, window title), detects track changes (lyrics + cover
//! art), counts plays for the global song counter, auto-advances the native
//! queue and the decoded sources, persists the non-Spotify session, and feeds
//! the audio visualizer.
//!
//! What stays with the frontend, injected through [`TickEnv`] or kept at the
//! call site: the visualizer bar count (a function of frontend geometry), the
//! terminal image-protocol probe behind `TickEnv::cover_art_full_image_support`,
//! and the macOS `NSRunLoop` pump (the frontend owns the main thread).
//!
//! A frontend that stops ticking is a bug this module makes loud:
//! `App::playback_position_ms` reports stale once no tick has run for two
//! seconds, instead of leaving a silently frozen playbar.

mod plan;
mod play_count;
mod presence;
#[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
mod viz_capture;

use crate::core::app::{App, RouteId};
#[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
use crate::infra::audio;
#[cfg(feature = "discord-rpc")]
use crate::infra::discord_rpc;
#[cfg(all(feature = "mpris", target_os = "linux"))]
use crate::infra::mpris;
use crate::infra::network::IoEvent;
#[cfg(feature = "scripting")]
use crate::infra::scripting::ScriptEngine;
#[cfg(feature = "scripting")]
use log::info;
use std::time::{Duration, Instant};

#[cfg(feature = "discord-rpc")]
pub type DiscordRpcHandle = Option<discord_rpc::DiscordRpcManager>;
#[cfg(not(feature = "discord-rpc"))]
pub type DiscordRpcHandle = Option<()>;

#[cfg(all(feature = "mpris", target_os = "linux"))]
pub type MprisHandle = Option<std::sync::Arc<mpris::MprisManager>>;
#[cfg(not(all(feature = "mpris", target_os = "linux")))]
pub type MprisHandle = Option<()>;

/// Identity of the currently-playing track, used by the shared track-change
/// detector to fire lyrics + cover-art fetches exactly once per track (rather
/// than every tick). Title + artists + album + duration distinguishes tracks
/// across every source without depending on a source-specific id.
type TrackIdentity = (String, Vec<String>, String, u32);

fn track_identity(snapshot: &crate::infra::media_metadata::PlaybackSnapshot) -> TrackIdentity {
  (
    snapshot.metadata.title.clone(),
    snapshot.metadata.artists.clone(),
    snapshot.metadata.album.clone(),
    snapshot.metadata.duration_ms,
  )
}

/// What gets the own lyrics of a source: the base62 id of a Spotify track or the
/// URI of a YouTube Music track. `None` keeps the LRCLIB lookup.
fn source_lyrics_id(item_uri: Option<&str>) -> Option<String> {
  if let Some(uri) = item_uri.filter(|uri| uri.starts_with("ytmusic:track:")) {
    return Some(uri.to_string());
  }
  let id = item_uri?.strip_prefix("spotify:track:")?;
  (id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| id.to_string())
}

/// Drop the last track's lyrics and fetch this track's, or publish "not found" at once when the user turned lyrics off.
fn request_track_lyrics(
  app: &mut App,
  title: String,
  artists: Vec<String>,
  duration_secs: f64,
  item_uri: Option<&str>,
) {
  app.desired_lyrics_identity = Some((title.clone(), artists.join(", ")));
  if app.user_config.behavior.enable_lyrics {
    app.set_lyrics(crate::core::app::LyricsStatus::Loading, None, false);
    app.dispatch(IoEvent::GetLyrics(
      title,
      artists,
      duration_secs,
      source_lyrics_id(item_uri),
    ));
  } else {
    app.set_lyrics(crate::core::app::LyricsStatus::NotFound, None, false);
    app
      .plugin_data_generations
      .bump(crate::core::app::PluginDataKind::Lyrics);
  }
}

/// Resolve what cover art to fetch for the track described by `snapshot`.
///
/// Local files carry embedded artwork read straight from the file (no URL), so
/// they take a dedicated `LocalFile` request. Every other source that can supply
/// art (Spotify album art, YouTube thumbnail, Subsonic getCoverArt) surfaces it
/// through `cover_fetch_url`. `None` means the current track has no art
/// to show (e.g. internet radio, or a Spotify item without images).
#[cfg(feature = "art-decode")]
fn cover_art_request_for(
  app: &App,
  snapshot: &crate::infra::media_metadata::PlaybackSnapshot,
) -> Option<crate::core::art::CoverArtRequest> {
  use crate::core::art::CoverArtRequest;

  #[cfg(feature = "local-files")]
  if let Some(local) = app.local_playback.as_ref() {
    let uri = local.queue.get(local.index)?;
    let path = crate::infra::local::file_uri_to_path(uri).ok()?;
    return Some(CoverArtRequest::LocalFile {
      key: uri.clone(),
      path,
    });
  }
  crate::infra::media_metadata::cover_fetch_url(app, snapshot).map(CoverArtRequest::Url)
}

/// Per-tick inputs only the frontend can supply.
pub struct TickEnv {
  /// Wall-clock instant of this tick; injected so the driver's throttling
  /// decisions stay deterministic under test.
  pub now: Instant,
  /// What the frontend's visualizer reads from the capture, or `None` while
  /// no visualizer shows (which releases the capture).
  #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
  pub viz: Option<VizNeed>,
  /// Whether the frontend renders real pixels for cover art (the terminal
  /// image-protocol probe); false in a decode-only build, where art is
  /// fetched solely for the adaptive theme.
  #[cfg(feature = "art-decode")]
  pub cover_art_full_image_support: bool,
  /// Video resolution class demanded by the frontend, or `None` while closed.
  #[cfg(feature = "youtube-video")]
  pub video: Option<crate::core::video::VideoNeed>,
}

#[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VizNeed {
  /// cava's bands, as many as the frontend's geometry fits, into `App::spectrum_data`.
  Bars(usize),
  /// Only the capture: the frontend reads `Driver::recent_audio` or
  /// `Driver::spectrum` itself and closes a failed capture to try again; no
  /// status message.
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  Samples,
}

/// The scheduler's own state: everything that used to live as locals of the
/// terminal event loop, one instance per frontend session.
pub struct Driver {
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  mpris_manager: MprisHandle,
  #[cfg(feature = "discord-rpc")]
  discord_rpc_manager: DiscordRpcHandle,
  #[cfg(feature = "scripting")]
  script_engine: Option<ScriptEngine>,
  #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
  audio_capture: viz_capture::VizCapture<audio::AudioCaptureManager>,
  /// Previous tick's `is_streaming_active`, so a native session that ends can
  /// push a final stopped state to MPRIS clients.
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  prev_is_streaming_active: bool,
  #[cfg(feature = "discord-rpc")]
  discord_presence: presence::DiscordPresenceState,
  #[cfg(all(feature = "mpris", target_os = "linux"))]
  mpris_state: presence::MprisState,
  window_title: presence::WindowTitleState,
  /// Last track the shared detector fired lyrics for, so the lookup re-fires
  /// only on an actual track change rather than every tick.
  last_track_identity: Option<TrackIdentity>,
  // A sidebar row and the time it became selected. None for the time once sent.
  #[cfg(all(feature = "tui", feature = "youtube-music"))]
  playlist_focus: Option<(usize, Option<Instant>)>,
  /// The item and position the last tick saw, so "Up next" refreshes on every
  /// playback transition, a repeated track included.
  last_playback_mark: plan::PlaybackMark,
  play_counter: play_count::PlayCounter,
  /// Cache key (URL / file URI) of the cover art last requested, so the
  /// per-tick cover-art evaluation dispatches a fetch only when the resolved
  /// art changes.
  #[cfg(feature = "art-decode")]
  last_cover_art_key: Option<String>,
  /// Throttle state for `last_session.yml` (see `plan::session_persist_action`):
  /// `last_session_save` spaces the periodic writes; `session_was_present`
  /// lets a Some -> None transition (queue ended, switched to Spotify) clear
  /// the file so a stale session is never resurrected.
  last_session_save: Option<Instant>,
  session_was_present: bool,
}

/// The startup route's data fetch, gated on what the route needs.
fn fetch_startup_route(app: &mut App) {
  let route = app.get_current_route().id.clone();
  if !app
    .availability(route.startup_requirement(app.active_source))
    .is_available()
  {
    return;
  }
  match route {
    RouteId::RecentlyPlayed => app.dispatch(IoEvent::GetRecentlyPlayed),
    RouteId::AlbumList => app.dispatch(IoEvent::GetCurrentUserSavedAlbums(None)),
    RouteId::Artists => app.dispatch(IoEvent::GetFollowedArtists(None)),
    RouteId::Podcasts => app.dispatch(IoEvent::GetCurrentUserSavedShows(None)),
    RouteId::Stats => app.reload_stats(),
    RouteId::Discover => app.fetch_discover(),
    _ => {}
  }
}

impl Driver {
  pub fn new(mpris_manager: MprisHandle, discord_rpc_manager: DiscordRpcHandle) -> Self {
    #[cfg(not(all(feature = "mpris", target_os = "linux")))]
    let _ = mpris_manager;
    #[cfg(not(feature = "discord-rpc"))]
    let _ = discord_rpc_manager;

    // The Lua VM (plus its HTTP client) is only constructed when the user
    // actually has script files; a zero-plugin install skips the engine — and
    // its per-tick `on_tick` dispatch — entirely.
    #[cfg(feature = "scripting")]
    let script_engine: Option<ScriptEngine> = {
      let config_dir = crate::core::user_config::default_app_config_dir();
      match config_dir {
        Some(config_dir) if ScriptEngine::has_user_scripts(&config_dir) => {
          match ScriptEngine::new() {
            Ok(mut engine) => {
              let loaded = engine.load_user_scripts(&config_dir);
              info!("loaded {loaded} lua plugin file(s)");
              Some(engine)
            }
            Err(e) => {
              log::error!("failed to initialize lua scripting engine: {e}");
              None
            }
          }
        }
        _ => {
          info!("no lua plugin files found; scripting engine not started");
          None
        }
      }
    };

    Driver {
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      mpris_manager,
      #[cfg(feature = "discord-rpc")]
      discord_rpc_manager,
      #[cfg(feature = "scripting")]
      script_engine,
      #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
      audio_capture: viz_capture::VizCapture::new(),
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      prev_is_streaming_active: false,
      #[cfg(feature = "discord-rpc")]
      discord_presence: presence::DiscordPresenceState::default(),
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      mpris_state: presence::MprisState::default(),
      window_title: presence::WindowTitleState::default(),
      last_track_identity: None,
      #[cfg(all(feature = "tui", feature = "youtube-music"))]
      playlist_focus: None,
      last_playback_mark: plan::PlaybackMark::default(),
      play_counter: play_count::PlayCounter::default(),
      #[cfg(feature = "art-decode")]
      last_cover_art_key: None,
      last_session_save: None,
      session_was_present: false,
    }
  }

  /// Wait for a pause in scrolling before resolving the row in sidebar order.
  #[cfg(all(feature = "tui", feature = "youtube-music"))]
  fn playlist_focus_due(&mut self, selected: Option<usize>, now: Instant) -> bool {
    match (selected, self.playlist_focus) {
      (Some(row), Some((old, start))) if old == row => {
        if start.is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(200)) {
          self.playlist_focus = Some((row, None));
          return true;
        }
      }
      _ => self.playlist_focus = selected.map(|row| (row, Some(now))),
    }
    false
  }

  /// One tick. The frontend calls this at its tick rate with the `App` lock
  /// held; everything slow (file I/O, network) is dispatched off-lock. Must
  /// run inside a Tokio runtime: session persistence goes through
  /// `tokio::task::spawn_blocking`, which panics without one.
  pub fn tick(&mut self, app: &mut App, elapsed: Duration, env: TickEnv) {
    #[cfg(feature = "streaming")]
    if let Some(player) = app.streaming_player.clone() {
      if let Some(error) = player.take_audio_backend_error(app.strings()) {
        app.pause_native_playback();
        app.set_status_message(error, 15);
      }
    }

    #[cfg(all(feature = "mpris", target_os = "linux"))]
    {
      let current_is_streaming_active = app.is_streaming_active;
      if self.prev_is_streaming_active && !current_is_streaming_active {
        if let Some(ref mpris) = self.mpris_manager {
          mpris.set_stopped();
        }
      }
      self.prev_is_streaming_active = current_is_streaming_active;
    }

    app.update_on_tick(elapsed);
    #[cfg(all(feature = "tui", feature = "youtube-music"))]
    {
      let focused = app.active_source == crate::core::source::Source::YouTubeMusic
        && app.get_current_route().active_block == crate::core::app::ActiveBlock::MyPlaylists;
      if self.playlist_focus_due(
        app.view.selected_playlist_index.filter(|_| focused),
        env.now,
      ) {
        if let Some(uri) = app.selected_sidebar_playlist_id() {
          app.prefetch_playlist(uri);
        }
      }
    }

    #[cfg(feature = "streaming")]
    app.flush_pending_native_seek();
    app.flush_pending_api_seek();
    app.flush_pending_source_seek();
    app.flush_apple_music_volume();
    app.flush_pending_volume();
    app.flush_state_save(false);

    #[cfg(feature = "scripting")]
    if let Some(engine) = self.script_engine.as_mut() {
      engine.on_tick(app);
    }

    #[cfg(feature = "discord-rpc")]
    if let Some(ref manager) = self.discord_rpc_manager {
      presence::update_discord_presence(manager, &mut self.discord_presence, app);
    }

    #[cfg(all(feature = "mpris", target_os = "linux"))]
    if let Some(ref mpris) = self.mpris_manager {
      presence::update_mpris_state(mpris, &mut self.mpris_state, app);
    }

    // Shared track-change detector. One place decides "the playing track
    // changed" off the source-agnostic snapshot, then drives BOTH lyrics
    // (every source) and cover art (cover-art feature) — so both light up
    // for Spotify, local files, Subsonic, radio and YouTube through a single
    // path.
    let playing = {
      let snapshot = crate::infra::media_metadata::tracking_playback_snapshot(app);

      self.play_counter.tick(app, snapshot.as_ref());

      // Lyrics fire once per track (identity latch): their inputs — title,
      // artist, duration — ARE the identity, so they are correct at the
      // instant the identity changes.
      let identity = snapshot.as_ref().map(track_identity);
      if identity != self.last_track_identity {
        self.last_track_identity = identity;
        app.view.lyrics_view.reset();
        match snapshot.as_ref() {
          Some(snapshot) => {
            use crate::infra::media_metadata::PlaybackItemKind;
            // LRCLIB lookup by title + artist + duration. Source agnostic;
            // radio (duration 0) simply resolves to "not found". Podcast
            // episodes have no lyrics, so skip the lookup and show the
            // not-found message rather than stale lyrics.
            if snapshot.item_kind == PlaybackItemKind::Track {
              let title = snapshot.metadata.title.clone();
              // The identity latch keys on the joined display credit, but the
              // LRCLIB lookup needs the structured artist list so it can fall
              // back to the primary artist alone for collaborations (#410).
              let artists = snapshot.metadata.artists.clone();
              request_track_lyrics(
                app,
                title,
                artists,
                snapshot.metadata.duration_ms as f64 / 1000.0,
                snapshot.item_uri.as_deref(),
              );
            } else {
              app.desired_lyrics_identity = None;
              app.set_lyrics(crate::core::app::LyricsStatus::NotFound, None, false);
              app
                .plugin_data_generations
                .bump(crate::core::app::PluginDataKind::Lyrics);
            }
          }
          None => {
            app.desired_lyrics_identity = None;
            // Nothing is playing: reset so no stale lyrics linger.
            app.set_lyrics(crate::core::app::LyricsStatus::NotStarted, None, false);
            app
              .plugin_data_generations
              .bump(crate::core::app::PluginDataKind::Lyrics);
          }
        }
      }

      // "Up next" follows every playback transition, including the same
      // track starting again, which leaves the lyrics identity unchanged.
      let mark = snapshot
        .as_ref()
        .map_or_else(plan::PlaybackMark::default, |snapshot| plan::PlaybackMark {
          uri: snapshot.item_uri.clone(),
          progress_ms: snapshot.progress_ms,
        });
      if plan::playback_transition(&self.last_playback_mark, &mark) {
        app.request_up_next();
      }
      self.last_playback_mark = mark;
      app.follow_up_next(snapshot.as_ref().and_then(|s| s.item_id.as_deref()));

      // Cover art is re-evaluated EVERY tick against the desired image key,
      // NOT latched to the identity change. With native streaming the
      // snapshot's `image_url` comes from the polled Spotify context, which
      // catches up seconds *after* `native_track_info` flips the identity —
      // an identity-latched fetch would fire once with the previous track's
      // URL (or none at startup) and never see the real one, leaving the art
      // stuck or missing until restart. Comparing against
      // `last_cover_art_key` keeps this a no-op on quiet ticks and fires
      // exactly once whenever the resolved art actually changes.
      #[cfg(feature = "art-decode")]
      {
        use crate::core::art::CoverArtStatus;
        let enabled = app
          .user_config
          .needs_cover_art(env.cover_art_full_image_support);
        let desired = if enabled {
          snapshot
            .as_ref()
            .and_then(|snapshot| cover_art_request_for(app, snapshot))
        } else {
          None
        };
        match plan::cover_art_action(
          desired.as_ref().map(|request| request.key()),
          self.last_cover_art_key.as_deref(),
          app.cover_art.available(),
          enabled,
          snapshot.is_some(),
        ) {
          plan::CoverArtAction::Fetch => {
            let request = desired.expect("Fetch is only planned with a desired request");
            app.desired_cover_art_key = Some(request.key().to_string());
            self.last_cover_art_key = Some(request.key().to_string());
            // Keep the previous image on screen until the new one
            // resolves (smooth swap); the fetch runs off-lock.
            app.cover_art.status = CoverArtStatus::Loading;
            app.dispatch(IoEvent::FetchCoverArt(request));
          }
          plan::CoverArtAction::Keep => {
            app.desired_cover_art_key = desired.map(|request| request.key().to_string());
          }
          plan::CoverArtAction::Drop { clear, status } => {
            app.desired_cover_art_key = None;
            self.last_cover_art_key = None;
            // No art to show (radio, art disabled, nothing playing): drop
            // any stale image once, so the pane shows the placeholder.
            if clear {
              app.clear_cover_art();
            }
            app.cover_art.status = status;
          }
        }
      }

      let (is_track, item_id) = snapshot.as_ref().map_or((false, None), |snapshot| {
        (
          snapshot.item_kind == crate::infra::media_metadata::PlaybackItemKind::Track,
          snapshot.item_id.as_deref(),
        )
      });
      let track = plan::audio_analysis_track(app.spotify_connected, is_track, item_id);
      app.sync_audio_analysis(track);
      #[cfg(feature = "youtube-video")]
      {
        use crate::core::video::PlayingMedia;
        let (playing, progress_ms, is_playing, duration_ms) = match snapshot.as_ref() {
          None => (PlayingMedia::Nothing, 0, false, 0),
          Some(snap) => (
            match snap.item_uri.as_deref() {
              Some(uri) if crate::infra::youtube::video_id_from_uri(uri).is_ok() => {
                PlayingMedia::YouTube(uri)
              }
              _ => PlayingMedia::NonYouTube,
            },
            u64::try_from(snap.progress_ms).unwrap_or(u64::MAX),
            snap.is_playing,
            u64::from(snap.metadata.duration_ms),
          ),
        };
        let inputs = crate::core::video::VideoInputs {
          playing,
          progress_ms,
          is_playing,
          duration_ms,
          hold: app.decoded_change_pending(),
          now: env.now,
          need: env.video,
        };
        if let Some(event) = app.sync_video(inputs) {
          app.dispatch_without_spinner(event);
        }
      }
      snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.is_playing)
    };

    // Output device lost mid-track (Bluetooth headphones disconnected, a USB
    // DAC unplugged). cpal pauses the stream and reports it, after which no
    // audio callback runs again: `LocalPlayer` then refuses the transport calls
    // that would wait on one, so nothing hangs, but the session sits silent and
    // still looks like it is playing (`is_finished` stays false — the source is
    // queued on a sink that will never drain it). That is why this runs before
    // every advance block below: a dead device must not read as end-of-track.
    //
    // Rebuild the output on the new default device (with retries: a Bluetooth
    // output takes seconds to come back) and restage the track there, at the
    // position it stopped. Whether it stays paused depends on which of the
    // two shapes this was: cpal reporting the device *removed* (headphones
    // out) pauses, like macOS itself does — nobody wants the music jumping to
    // the laptop speakers. A default that merely moved (headphones *in*) keeps
    // whatever play/pause state the session had. The seek and the pause ride
    // on the session as `resume_at`, applied by the path that stages the
    // track, never as events queued behind it.
    #[cfg(feature = "audio-decode-queue")]
    macro_rules! decoded_device_recovery {
      ($app:ident, $playback:ident) => {
        // Not while the queue owns the sink: the session below is suspended, and
        // its player is the *same* handle the queue slot is using (see
        // `suspended_context_player`). The queue branch further down recovers it.
        if !$app.queue_owns_playback()
          && $app
            .$playback
            .as_ref()
            .is_some_and(|s| s.player.device_lost())
        {
          use crate::infra::audio::Reopen;
          // Read before the reopen: it swaps in a fresh sink that is paused,
          // empty, and reports no removal. A change already in flight stages a
          // different track, so its position is where that one starts.
          let (position_ms, paused) = $app.$playback.as_ref().map_or((0, false), |s| {
            (
              if s.advancing {
                s.resume_at.map_or(0, |start| start.position_ms)
              } else {
                s.player.position().as_millis() as u64
              },
              s.player.device_removed() || $app.decoded_player_paused(&s.player),
            )
          });
          match $app.$playback.as_ref().map(|s| s.player.recover_device()) {
            Some(Reopen::Reopened) => {
              // The fresh sink is empty, so `is_finished()` is true from here
              // on: hold the advance latch or the block below would read that
              // as end-of-track and skip a song while the replay is in flight.
              if let Some(s) = $app.$playback.as_mut() {
                s.advancing = true;
                s.resume_at = Some(crate::infra::queue::ResumePoint {
                  position_ms,
                  paused,
                });
              }
              $app.dispatch_decoded_followup(IoEvent::ReplayCurrentTrack);
              $app.set_status_message(
                if paused {
                  $app.strings().status.app.audio_device_paused
                } else {
                  $app.strings().status.app.audio_device_moved
                },
                8,
              );
            }
            Some(Reopen::Retrying) => {
              $app.set_status_message($app.strings().status.app.audio_device_waiting, 8);
            }
            Some(Reopen::GaveUp) => {
              $app.$playback = None;
              $app.set_status_message($app.strings().status.infra.audio_disconnected, 8);
            }
            Some(Reopen::Waiting) | None => {}
          }
        }
      };
    }
    #[cfg(feature = "local-files")]
    decoded_device_recovery!(app, local_playback);
    #[cfg(feature = "subsonic")]
    decoded_device_recovery!(app, subsonic_playback);
    #[cfg(feature = "progressive-playback")]
    decoded_device_recovery!(app, progressive_playback);
    #[cfg(feature = "youtube")]
    decoded_device_recovery!(app, youtube_playback);

    // Radio has no track to restage: a station is an infinite stream with no
    // position, and pausing one only stalls its ring buffer. Drop the session
    // and say so, rather than leave a dead player behind the playbar.
    #[cfg(feature = "internet-radio")]
    if app
      .radio_playback
      .as_ref()
      .is_some_and(|s| s.player.device_lost())
    {
      app.radio_playback = None;
      app.set_status_message(app.strings().status.app.radio_device_lost, 8);
    }

    // The native queue slot's own sink. There is no "replay this queued item"
    // event, so recovery here reopens the device and lets the advance block
    // below take it from the top of the next item: the interrupted queued track
    // is skipped rather than restaged. Same split as the context path above:
    // a removal clears the slot's desired play state, which every path that
    // stages the next item (and the suspended context's resume) reads, so the
    // queue does not play out loud on a device the user just left.
    #[cfg(feature = "audio-decode-queue")]
    {
      use crate::infra::audio::Reopen;
      use crate::infra::queue::QueueNowPlaying;
      let lost = match app.queue_now.as_ref() {
        Some(QueueNowPlaying::Decoded(d)) if d.player.device_lost() => Some((
          std::sync::Arc::clone(&d.player),
          d.player.device_removed() || d.player.is_paused(),
        )),
        _ => None,
      };
      if let Some((player, paused)) = lost {
        match player.recover_device() {
          Reopen::Reopened => {
            if paused {
              app.queue_slot_desired_playing = false;
            }
            app.set_status_message(
              if paused {
                app.strings().status.app.audio_device_paused
              } else {
                app.strings().status.app.audio_device_moved
              },
              8,
            );
          }
          Reopen::Retrying => {
            app.set_status_message(app.strings().status.app.audio_device_waiting, 8);
          }
          // No device to play on. Hand the slot to the same teardown a drained
          // queue uses: clearing `queue_now` here would strand the suspended
          // context (latched `advancing`) and the remaining queued items.
          Reopen::GaveUp => {
            if paused {
              app.queue_slot_desired_playing = false;
            }
            app.dispatch_decoded_followup(IoEvent::FinishNativeQueue);
            app.set_status_message(app.strings().status.infra.audio_disconnected, 8);
          }
          Reopen::Waiting => {}
        }
      }
    }

    // Native queue slot: when the queued track finishes, advance the queue
    // (play the next queued item, or resume the suspended context). Runs
    // before the per-source blocks so it takes precedence over them.
    #[cfg(feature = "audio-decode-queue")]
    {
      use crate::infra::queue::QueueNowPlaying;
      let advance = match app.queue_now.as_mut() {
        Some(QueueNowPlaying::Decoded(d))
          if plan::native_queue_advance_due(d.player.is_finished(), d.advancing) =>
        {
          #[cfg(feature = "youtube-music")]
          if app.user_config.behavior.stop_after_current_track
            && d
              .track
              .uri
              .as_deref()
              .is_some_and(|uri| uri.starts_with("ytmusic:"))
          {
            app.queue_slot_desired_playing = false;
          }
          d.advancing = true; // atomic check-and-set: one dispatch only
          true
        }
        _ => false,
      };
      if advance {
        app.dispatch_decoded_followup(IoEvent::AdvanceNativeQueue);
      }
    }

    // Auto-queue refill. Dispatch only: this path holds `&mut App`, so the
    // brain call itself must happen on the detached service lane. The
    // generation goes along for the ride so a refill the user has since
    // abandoned (DJ off, vibe shift, source change) can be dropped when it
    // lands instead of queueing tracks for a session that is gone.
    #[cfg(feature = "ai-dj")]
    {
      if crate::infra::network::dj::wants_top_up(
        app.native_queue.len(),
        &app.dj,
        app.dj_refill_paused(),
        crate::infra::network::requests::shared_rate_gate().rate_limit_deadline(),
      ) {
        let turn_seq = app.dj.begin_turn(crate::infra::dj::TurnKind::Refill);
        let generation = app.dj.generation;
        // Not `dispatch`: that pins the global `is_loading` spinner until the
        // service-lane task finishes, which for a brain call is minutes. The
        // DJ's own `thinking` flag is the progress surface here.
        app.dispatch_without_spinner(IoEvent::DjTopUp(generation, turn_seq));
      }
    }

    // Decoded-source auto-advance, one macro invocation per source (the
    // blocks are identical except for which `*_playback` session and queue
    // field they read). Each session reads its progress live from the
    // player at render time; the only state self-managed here is
    // end-of-track. When the sink drains and no track change is already in
    // flight (`!advancing`), `plan::decoded_advance` picks the move: advance /
    // replay (repeat-one) / suspend to the native queue / tear down.
    //
    // Decide under one borrow, then act after the borrow ends. `advancing`
    // is set *synchronously here* (atomic check-and-set, before
    // dispatching) because the sink stays empty for the whole decode — or,
    // for Subsonic/YouTube, multi-second download — window; without it the
    // next tick would re-dispatch and skip several tracks per advance.
    #[cfg(feature = "audio-decode-queue")]
    macro_rules! decoded_auto_advance {
      ($app:ident, $playback:ident, $queue:ident) => {
        if !$app.queue_owns_playback() {
          use crate::infra::queue::next_index;
          let queue_len = $app.native_queue.len();
          let repeat = $app.decoded_repeat;
          let advance = $app.$playback.as_ref().map(|s| {
            plan::decoded_advance(
              s.player.is_finished(),
              s.advancing,
              next_index(s.index, s.$queue.len()).is_some(),
              queue_len,
              repeat,
            )
          });
          match advance {
            Some(plan::DecodedAdvance::Dispatch { replay }) => {
              if let Some(s) = $app.$playback.as_mut() {
                s.advancing = true; // atomic check-and-set: one dispatch only
              }
              $app.dispatch_decoded_followup(if replay {
                IoEvent::ReplayCurrentTrack
              } else {
                IoEvent::NextTrack
              });
            }
            Some(plan::DecodedAdvance::SuspendToQueue) => {
              // End-of-track handoff: under Repeat One the context resumes
              // the same track, so a queued song can't consume the repeat.
              $app.suspend_active_decoded_context_for_skip(
                crate::infra::queue::SuspendCause::AutoAdvance,
              );
              $app.dispatch_decoded_followup(IoEvent::AdvanceNativeQueue);
            }
            Some(plan::DecodedAdvance::Teardown) => {
              $app.$playback = None;
              $app.release_decoded_sink_claim();
            }
            Some(plan::DecodedAdvance::None) | None => {}
          }
        }
      };
    }
    #[cfg(feature = "local-files")]
    decoded_auto_advance!(app, local_playback, queue);
    #[cfg(feature = "subsonic")]
    decoded_auto_advance!(app, subsonic_playback, tracks);
    #[cfg(feature = "progressive-playback")]
    {
      crate::infra::progressive_playback::on_tick(app);
      decoded_auto_advance!(app, progressive_playback, tracks);
    }
    #[cfg(feature = "youtube")]
    decoded_auto_advance!(app, youtube_playback, tracks);

    // Apply any shuffle toggle that was deferred while a track change was in
    // flight, now that the advance may have committed (a cheap no-op when the
    // queue order already matches the decoded shuffle state).
    #[cfg(feature = "audio-decode-queue")]
    app.reconcile_decoded_shuffle();

    // A radio session is published after its decoder is attached. An empty
    // sink then means the stream ended, unless the pump is retuning it.
    #[cfg(feature = "internet-radio")]
    if !app.radio_retuning()
      && app
        .radio_playback
        .as_ref()
        .is_some_and(|radio| radio.player.is_finished())
    {
      app.radio_playback = None;
      app.release_decoded_sink_claim();
      app.set_status_message(app.strings().status.app.radio_ended, 4);
    }

    // A decoded non-Spotify source owns the sink while its `*_playback` is
    // `Some`. Drive `song_progress_ms` from its live player, and do NOT let
    // the (paused) librespot position below clobber it. Music's position was
    // set by `update_on_tick`.
    #[allow(unused_mut)]
    let mut source_owns_playback = app.apple_music_owns_playback();
    // The native queue slot owns the sink when playing a decoded track; read
    // progress from its player first (it may share the suspended context's
    // player, in which case a per-source block below reads the same value).
    #[cfg(feature = "audio-decode-queue")]
    if let Some(crate::infra::queue::QueueNowPlaying::Decoded(d)) = app.queue_now.as_ref() {
      source_owns_playback = true;
      app.song_progress_ms = d.player.position().as_millis();
    }
    #[allow(unused_variables)]
    let spotify_queue_slot = app.queue_now_is_spotify();
    #[cfg(feature = "local-files")]
    if !spotify_queue_slot {
      if let Some(local) = app.local_playback.as_ref() {
        source_owns_playback = true;
        let position_ms = local.player.position().as_millis();
        app.song_progress_ms = position_ms;
      }
    }
    #[cfg(feature = "subsonic")]
    if !spotify_queue_slot {
      if let Some(subsonic) = app.subsonic_playback.as_ref() {
        source_owns_playback = true;
        let position_ms = subsonic.player.position().as_millis();
        app.song_progress_ms = position_ms;
      }
    }
    #[cfg(feature = "progressive-playback")]
    if !app.queue_owns_playback() {
      if let Some(session) = app.progressive_playback.as_ref() {
        source_owns_playback = true;
        app.song_progress_ms = u128::from(session.restore_point().position_ms);
      }
    }
    #[cfg(feature = "internet-radio")]
    if !spotify_queue_slot {
      if let Some(radio) = app.radio_playback.as_ref() {
        source_owns_playback = true;
        let position_ms = radio.player.position().as_millis();
        app.song_progress_ms = position_ms;
      }
    }
    #[cfg(feature = "youtube")]
    if !spotify_queue_slot {
      if let Some(youtube) = app.youtube_playback.as_ref() {
        source_owns_playback = true;
        let position_ms = youtube.player.position().as_millis();
        app.song_progress_ms = position_ms;
      }
    }

    // Persist the active non-Spotify session so it resumes on next launch.
    // Throttled to avoid churning the file every tick; a Some -> None
    // transition (queue ended, or switched to Spotify) clears it instead.
    let has_session = app.has_persistable_session();
    match plan::session_persist_action(
      has_session,
      self.session_was_present,
      self.last_session_save,
      env.now,
    ) {
      plan::SessionPersist::Save => {
        self.last_session_save = Some(env.now);
        // Snapshot (clones the queue) only when a save is actually due,
        // not on every tick.
        if let Some(session) = app.current_persisted_session() {
          // Fire-and-forget on the blocking pool: file I/O never blocks the
          // UI tick, and a dropped handle still runs to completion.
          tokio::task::spawn_blocking(move || {
            if let Ok(path) = crate::core::persisted_playback::default_session_path() {
              if let Err(e) = crate::core::persisted_playback::save(&path, &session) {
                log::warn!("[session] failed to persist playback session: {e}");
              }
            }
          });
        }
      }
      plan::SessionPersist::Clear => {
        self.last_session_save = None;
        tokio::task::spawn_blocking(|| {
          if let Ok(path) = crate::core::persisted_playback::default_session_path() {
            if let Err(e) = crate::core::persisted_playback::clear(&path) {
              log::warn!("[session] failed to clear playback session: {e}");
            }
          }
        });
      }
      plan::SessionPersist::None => {}
    }
    self.session_was_present = has_session;

    // Only the native position below reads the flag.
    #[cfg(not(feature = "streaming"))]
    let _ = source_owns_playback;
    #[cfg(feature = "streaming")]
    if !source_owns_playback && app.is_streaming_active {
      if let Some(position_ms) = app.native_position_ms(env.now) {
        app.song_progress_ms = position_ms as u128;
      }
    }
    app.note_analysis_clock(playing, env.now);
    if app.pitch_view_shows() {
      app.step_pitch_levels(env.now, elapsed);
    }

    // The terminal's pitch view draws Spotify's analysis, so its bars need no capture.
    #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
    match env
      .viz
      .filter(|need| *need == VizNeed::Samples || !app.pitch_view_shows())
    {
      Some(need) => {
        // Built at the count we are about to ask for, so the first frame
        // does not immediately throw the fresh cavacore plan away. Samples
        // start at the smallest plan; `Driver::spectrum` sizes it later.
        let desired_bars = match need {
          VizNeed::Bars(bars) => bars,
          VizNeed::Samples => 2,
        };
        // A frontend that reads samples retries a failed capture by itself, quietly.
        let report = matches!(need, VizNeed::Bars(_));
        let capture = self.audio_capture.poll(app, report, move || {
          audio::AudioCaptureManager::new(desired_bars)
        });
        match capture {
          Some(capture) => {
            if let VizNeed::Bars(bars) = need {
              if let Some(spectrum) = capture.get_spectrum(bars) {
                app.spectrum_data = Some(spectrum);
              }
            }
            // Kept outside the spectrum arm: a dead stream must drop the
            // "Capturing audio" status instead of freezing it on.
            app.audio_capture_active = capture.is_active();
          }
          None => app.audio_capture_active = false,
        }
      }
      None => {
        if self.audio_capture.close() {
          app.audio_capture_active = false;
          app.spectrum_data = None;
        }
      }
    }

    app.note_display_changes();
  }

  /// The open capture's newest tenth of a second, for `VizNeed::Samples`.
  #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub fn recent_audio(&self) -> Option<audio::RecentAudio> {
    self.audio_capture.current()?.recent_audio()
  }

  /// cava's next frame from the open capture at `bars` bands, for a frontend
  /// that asked for `VizNeed::Samples` and draws the terminal's styles.
  #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub fn spectrum(&self, bars: usize) -> Option<audio::SpectrumData> {
    self.audio_capture.current()?.get_spectrum(bars)
  }

  /// The one-shot startup dispatch, fired by the frontend right after its
  /// first frame: initial Spotify fetches, the startup route's data, the
  /// persisted active source's sidebar data, and `--play-file`.
  pub fn dispatch_startup(&mut self, app: &mut App) {
    // Spotify-only startup fetches: skip them entirely when launched against a
    // free source with no Spotify session, so the network layer doesn't reject
    // three events with "connect Spotify" status flashes on every launch.
    if app.spotify_connected {
      // Hand the sidebar to the Spotify worker before the pump waits for
      // Connect registration and the playing track's metadata.
      app.with_library(crate::core::source::Source::Spotify, |app| {
        app.dispatch(IoEvent::GetPlaylists);
        app.dispatch(IoEvent::GetUser);
        app.fetch_mobile_home();
      });
      app.dispatch(IoEvent::GetCurrentPlayback);
    }
    // startup_route seeds the nav stack directly (App::new), bypassing the
    // handlers that normally fetch a screen's data on navigation — kick
    // off that fetch here or the screen renders empty until re-entered.
    // (Home needs nothing extra.)
    fetch_startup_route(app);
    // A persisted non-Spotify active source needs its sidebar data loaded
    // too (all of these are inert no-ops when the feature is off).
    app.load_source_sidebar(app.active_source);
    if app.user_config.behavior.enable_global_song_count {
      app.dispatch(IoEvent::FetchGlobalSongCount);
    }
    app.dispatch(IoEvent::FetchAnnouncements);

    // `--play-file`: kick off local playback now that dispatch is wired.
    if let Some(uri) = app.pending_play_file.take() {
      app.dispatch(IoEvent::StartPlayback(Some(uri), None, None));
    }

    #[cfg(feature = "scripting")]
    if let Some(engine) = self.script_engine.as_mut() {
      engine.on_start(app);
    }
  }

  /// Run any plugin commands a keypress queued; the frontend calls this after
  /// each key event. No-op without the `scripting` feature.
  pub fn run_pending_script_commands(&mut self, app: &mut App) {
    #[cfg(feature = "scripting")]
    if let Some(engine) = self.script_engine.as_mut() {
      engine.run_pending_commands(app);
    }
    #[cfg(not(feature = "scripting"))]
    let _ = app;
  }

  /// The window title the frontend should apply now, or `None` when it is
  /// unchanged. Called once per frame (cheaper than a tick, and a title
  /// change should not wait for one).
  pub fn next_window_title(&mut self, app: &App) -> Option<String> {
    presence::next_window_title(&mut self.window_title, app)
  }

  /// On teardown: the default title to restore if this session changed it.
  pub fn window_title_reset(&mut self) -> Option<&'static str> {
    presence::window_title_reset(&mut self.window_title)
  }

  /// The scripting quit hook. No-op without the `scripting` feature.
  pub fn on_quit(&mut self, app: &mut App) {
    #[cfg(feature = "scripting")]
    if let Some(engine) = self.script_engine.as_mut() {
      engine.on_quit(app);
    }
    #[cfg(not(feature = "scripting"))]
    let _ = app;
  }

  /// Clear any published rich presence on the way out.
  pub fn clear_presence(&self) {
    #[cfg(feature = "discord-rpc")]
    if let Some(ref manager) = self.discord_rpc_manager {
      manager.clear();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::ActiveBlock;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::{channel, Receiver};
  use std::time::SystemTime;

  #[cfg(feature = "internet-radio")]
  #[tokio::test]
  async fn radio_that_drained_before_the_first_tick_leaves_no_playback_session() {
    use crate::core::source::Source;
    use crate::infra::audio::LocalPlayer;
    use crate::infra::radio::{config_station_to_track_info, RadioPlaybackState};
    use std::sync::{Arc, Mutex};

    let mut driver = Driver::new(None, None);
    let mut app = App::default();
    app.user_config.behavior.keepawake_enabled = false;
    app.claim_decoded_sink(Source::Radio);
    // The router publishes a session only after appending its decoder. The
    // empty sink here represents that decoder reaching EOF before the tick.
    app.radio_playback = Some(RadioPlaybackState {
      player: Arc::new(LocalPlayer::without_audio_device()),
      station: config_station_to_track_info("Station", "https://station.invalid/live"),
      now_playing: Arc::new(Mutex::new(None)),
    });

    let tick_env = || TickEnv {
      now: Instant::now(),
      #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
      viz: None,
      #[cfg(feature = "art-decode")]
      cover_art_full_image_support: false,
      #[cfg(feature = "youtube-video")]
      video: None,
    };
    app.set_radio_retuning(true);
    driver.tick(&mut app, Duration::from_millis(100), tick_env());
    assert!(app.radio_playback.is_some());
    assert!(app.decoded_sink_claimed());

    app.set_radio_retuning(false);
    driver.tick(&mut app, Duration::from_millis(100), tick_env());

    assert!(
      app.radio_playback.is_none(),
      "the drained station is still shown as current"
    );
    assert!(!app.decoded_sink_claimed());
    assert_eq!(
      app.status_message(),
      Some(app.strings().status.app.radio_ended)
    );
  }

  fn app_on(route: RouteId, block: ActiveBlock, connected: bool) -> (App, Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), connected.then(SystemTime::now));
    app.push_navigation_stack(route, block);
    (app, rx)
  }

  #[test]
  fn a_spotify_track_uri_gives_a_lyrics_id() {
    assert_eq!(
      source_lyrics_id(Some("spotify:track:0DiWol3AO6WpXZgp0goxAV")).as_deref(),
      Some("0DiWol3AO6WpXZgp0goxAV")
    );
  }

  #[test]
  fn a_youtube_music_track_asks_for_its_lyrics_by_uri() {
    let uri = Some("ytmusic:track:dQw4w9WgXcQ");
    assert_eq!(source_lyrics_id(uri).as_deref(), uri);
  }

  #[test]
  fn local_files_episodes_and_other_sources_give_no_lyrics_id() {
    for uri in [
      Some("spotify:local:Daft+Punk:Discovery:One+More+Time:320"),
      // What a native Spotify local file reports: the local URI behind the track prefix.
      Some("spotify:track:spotify:local:Daft+Punk:Discovery:One+More+Time:320"),
      Some("spotify:episode:4rOoJ6Egrf8K2IrywzwOMk"),
      Some("file:///music/one-more-time.flac"),
      Some("youtube:FGBhQbmPwH8"),
      None,
    ] {
      assert_eq!(source_lyrics_id(uri), None, "{uri:?}");
    }
  }

  #[test]
  fn a_track_change_fetches_lyrics_when_lyrics_are_on() {
    let (mut app, rx) = app_on(RouteId::Home, ActiveBlock::Home, false);

    request_track_lyrics(&mut app, "One".into(), vec!["Two".into()], 180.0, None);

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetLyrics(..))));
  }

  #[test]
  fn a_track_change_drops_the_last_tracks_lyrics_before_the_fetch() {
    let (mut app, _rx) = app_on(RouteId::Home, ActiveBlock::Home, false);
    app.set_lyrics(
      crate::core::app::LyricsStatus::Found,
      Some(vec![(0, "the last song".to_string())]),
      true,
    );

    request_track_lyrics(&mut app, "One".into(), vec!["Two".into()], 180.0, None);

    assert_eq!(app.lyrics_status(), crate::core::app::LyricsStatus::Loading);
    assert!(app.lyrics().is_none());
  }

  #[test]
  fn a_track_change_sends_no_lyrics_request_when_lyrics_are_off() {
    let (mut app, rx) = app_on(RouteId::Home, ActiveBlock::Home, false);
    app.user_config.behavior.enable_lyrics = false;

    request_track_lyrics(&mut app, "One".into(), vec!["Two".into()], 180.0, None);

    assert!(rx.try_recv().is_err());
    assert_eq!(
      app.lyrics_status(),
      crate::core::app::LyricsStatus::NotFound
    );
    assert_eq!(
      app.desired_lyrics_identity,
      Some(("One".to_string(), "Two".to_string()))
    );
  }

  #[cfg(all(feature = "tui", feature = "youtube-music"))]
  #[test]
  fn a_pause_in_sidebar_scrolling_prefetches_only_the_final_playlist_once() {
    let now = Instant::now();
    let mut driver = Driver::new(None, None);
    let mut due = |row, ms| driver.playlist_focus_due(row, now + Duration::from_millis(ms));
    assert!(!due(Some(1), 0));
    assert!(!due(Some(2), 100));
    assert!(!due(Some(2), 210));
    assert!(due(Some(2), 301));
    assert!(!due(Some(2), 2000));
    assert!(!due(None, 2100));
    assert!(!due(Some(2), 2500));
    assert!(due(Some(2), 2700));
  }

  #[cfg(feature = "tui")]
  #[test]
  fn youtube_music_startup_uses_its_own_login_and_discover_works_for_guests() {
    use crate::core::test_helpers::{app_on_youtube_music, youtube_music_events};
    for signed_in in [false, true] {
      let (mut app, rx) = app_on_youtube_music(signed_in);
      app.spotify_connected = !signed_in;
      app.push_navigation_stack(RouteId::Podcasts, ActiveBlock::Podcasts);
      fetch_startup_route(&mut app);
      assert_eq!(
        youtube_music_events(&rx)
          .iter()
          .any(|e| matches!(e, IoEvent::GetCurrentUserSavedShows(None))),
        signed_in
      );
      app.push_navigation_stack(RouteId::Discover, ActiveBlock::Discover);
      fetch_startup_route(&mut app);
      assert!(youtube_music_events(&rx)
        .iter()
        .any(|e| matches!(e, IoEvent::GetMadeForYou)));
    }
  }

  #[test]
  fn a_spotify_startup_route_fetches_nothing_without_a_session() {
    let (mut app, rx) = app_on(RouteId::AlbumList, ActiveBlock::AlbumList, false);

    fetch_startup_route(&mut app);

    assert!(!rx
      .try_iter()
      .any(|event| matches!(event, IoEvent::GetCurrentUserSavedAlbums(_))));
  }

  #[test]
  fn a_spotify_startup_route_fetches_its_data_with_a_session() {
    let (mut app, rx) = app_on(RouteId::AlbumList, ActiveBlock::AlbumList, true);

    fetch_startup_route(&mut app);

    assert!(rx
      .try_iter()
      .any(|event| matches!(event, IoEvent::GetCurrentUserSavedAlbums(_))));
  }

  #[test]
  fn the_stats_startup_route_loads_without_a_session() {
    let (mut app, rx) = app_on(RouteId::Stats, ActiveBlock::Stats, false);

    fetch_startup_route(&mut app);

    assert!(app.stats_loading());
    assert!(rx
      .try_iter()
      .any(|event| matches!(event, IoEvent::LoadListeningStats(_))));
  }

  #[test]
  fn the_discover_startup_route_fetches_made_for_you_with_a_session() {
    let (mut app, rx) = app_on(RouteId::Discover, ActiveBlock::Discover, true);

    fetch_startup_route(&mut app);

    assert!(rx
      .try_iter()
      .any(|event| matches!(event, IoEvent::GetMadeForYou)));
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_track_that_failed_to_open_stays_saved_and_does_not_advance() {
    use crate::infra::audio::{tone, LocalPlayer};
    use crate::infra::queue::{DecodedQueuePlayback, QueueNowPlaying};
    let test = crate::infra::progressive_playback::testing::failed_session().await;
    let mut app = test.mock.app.lock().await;
    app.user_config.behavior.keepawake_enabled = false;
    let now = Instant::now();
    let mut driver = Driver::new(None, None);
    // Suppress real last_session.yml persistence during the unit test.
    driver.last_session_save = Some(now);
    let env = || TickEnv {
      now,
      #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
      viz: None,
      #[cfg(feature = "art-decode")]
      cover_art_full_image_support: false,
      #[cfg(feature = "youtube-video")]
      video: None,
    };
    for _ in 0..3 {
      driver.tick(&mut app, Duration::from_millis(16), env());
    }
    let is_playback = |event: &IoEvent| {
      matches!(
        event,
        IoEvent::DecodedFollowup(..) | IoEvent::PrepareNextTrack
      )
    };
    assert!(!test.mock.events.try_iter().any(|event| is_playback(&event)));
    assert_eq!(app.progressive_playback.as_ref().unwrap().index, 1);
    assert_eq!(app.song_progress_ms, 90_000);
    assert_eq!(
      plan::session_persist_action(app.has_persistable_session(), true, Some(now), now),
      plan::SessionPersist::None
    );

    // A queued track plays over the failed one.
    app.suspend_active_decoded_context_mid_track();
    let (player, mixer) = LocalPlayer::on_mixer();
    player.stage_prepared(tone(0.25, 44_100)).unwrap();
    player.resume();
    mixer.take(22_050).count();
    let position_ms = player.position().as_millis();
    assert!(position_ms > 0);
    app.queue_now = Some(QueueNowPlaying::Decoded(DecodedQueuePlayback {
      player: std::sync::Arc::new(player),
      track: crate::core::test_helpers::queued_track("ytmusic:track:q", "Queued"),
      advancing: false,
      fetch_id: 0,
      tempfile: None,
      abort_handle: None,
      quality: None,
    }));
    driver.tick(&mut app, Duration::from_millis(16), env());
    assert_eq!(app.song_progress_ms, position_ms);
  }

  #[cfg(feature = "youtube-video")]
  #[test]
  fn youtube_video_tick_dispatches_and_cancels_when_superseded() {
    use crate::core::plugin_api::TrackInfo;
    use crate::core::source::Source;
    use crate::core::video::{VideoClass, VideoFetchOutcome, VideoNeed, VideoStatus};
    use crate::infra::audio::LocalPlayer;
    use crate::infra::network::Network;
    use crate::infra::youtube::{YouTubePlaybackState, YouTubeSource};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.state_path = Some(dir.path().join("state.yml"));
    app.user_config.behavior.keepawake_enabled = false;
    app.claim_decoded_sink(Source::YouTube);

    let track = |id: &str| TrackInfo {
      generated_name: None,
      uri: Some(format!("youtube:{id}")),
      name: id.to_string(),
      artists: vec!["Channel".to_string()],
      album: String::new(),
      duration_ms: 210_000,
      id: Some(id.to_string()),
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    };
    app.youtube_playback = Some(YouTubePlaybackState {
      player: Arc::new(LocalPlayer::without_audio_device()),
      source: Arc::new(YouTubeSource::new(None)),
      tracks: vec![track("dQw4w9WgXcQ"), track("9bZkp7q19f0")],
      index: 0,
      // Keep advancing true so the empty stub sink does not trigger auto-advance.
      advancing: true,
      tempfile: tempfile::NamedTempFile::new().unwrap(),
      shuffle_backup: None,
      resume_at: None,
      fetch_id: 1,
      fetch: None,
      pending_index: None,
      staging: None,
      replay_waits: false,
    });

    let now = Instant::now();
    let mut driver = Driver::new(None, None);
    // Suppress real last_session.yml persistence during the unit test.
    driver.last_session_save = Some(now);
    driver.session_was_present = true;
    let env = |need: Option<VideoNeed>| TickEnv {
      now,
      #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
      viz: None,
      #[cfg(feature = "art-decode")]
      cover_art_full_image_support: false,
      video: need,
    };

    // Settle the initial track-change lyrics dispatch so we observe only the video dispatch.
    driver.tick(&mut app, Duration::from_millis(16), env(None));
    for _ in rx.try_iter() {}
    app.is_loading = false;

    driver.tick(
      &mut app,
      Duration::from_millis(16),
      env(Some(VideoNeed {
        class: VideoClass::Sixel,
        kitty_files: false,
      })),
    );
    let first = rx
      .try_iter()
      .find(|e| matches!(e, IoEvent::FetchYouTubeVideo { .. }))
      .expect("dispatched FetchYouTubeVideo");
    assert!(Network::runs_on_service_lane(&first));
    assert!(!Network::event_is_transport(&first));
    assert!(!first.runs_on_spotify_lane());
    assert!(!app.is_loading);

    let (gen1, cancel1) = match first {
      IoEvent::FetchYouTubeVideo {
        uri,
        generation,
        duration_ms,
        class,
        cancel,
      } => {
        assert_eq!(uri, "youtube:dQw4w9WgXcQ");
        assert_eq!(duration_ms, 210_000);
        assert_eq!(class, VideoClass::Sixel);
        (generation, cancel)
      }
      _ => unreachable!(),
    };
    assert!(cancel1.has_changed().is_ok());

    // Switching to track 2 cancels the first fetch and dispatches a new generation.
    app.youtube_playback.as_mut().unwrap().index = 1;
    driver.tick(
      &mut app,
      Duration::from_millis(16),
      env(Some(VideoNeed {
        class: VideoClass::Kitty,
        kitty_files: false,
      })),
    );
    assert!(cancel1.has_changed().is_err());
    let second = rx
      .try_iter()
      .find(|e| matches!(e, IoEvent::FetchYouTubeVideo { .. }))
      .expect("dispatched second FetchYouTubeVideo");
    let gen2 = match second {
      IoEvent::FetchYouTubeVideo {
        uri,
        generation,
        class,
        ..
      } => {
        assert_eq!(uri, "youtube:9bZkp7q19f0");
        assert_eq!(class, VideoClass::Kitty);
        generation
      }
      _ => unreachable!(),
    };

    // Stale result for gen1 is ignored; gen2 completes to Ready.
    app.video_fetched(
      gen1,
      VideoFetchOutcome::Failed(crate::core::video::VideoFailure::YtdlpFailed(
        "stale".to_string(),
      )),
    );
    assert_eq!(*app.video_status(), VideoStatus::Fetching);
    let tmp = tempfile::NamedTempFile::with_suffix(".mp4").unwrap();
    app.video_fetched(
      gen2,
      VideoFetchOutcome::Ready {
        file: Arc::new(tmp.into_temp_path()),
        meta: None,
      },
    );
    assert_eq!(*app.video_status(), VideoStatus::Ready);
  }
}
