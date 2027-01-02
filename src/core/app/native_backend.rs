use super::*;

#[cfg(feature = "streaming")]
const FRESH_NATIVE_ACTIVITY_WINDOW: Duration = Duration::from_secs(5);

/// How long a press may wait on a rebuild before it expires, ignoring credited
/// recovery time. Longer than a player build after the cache is ready.
#[cfg(feature = "streaming")]
pub(crate) fn parked_start_window() -> Duration {
  crate::infra::player::player_build_timeout().saturating_add(Duration::from_secs(15))
}

/// The hard limit on a parked start, measured from the press alone: the retry
/// chain is unbounded, so credit must never keep a request alive past this.
#[cfg(feature = "streaming")]
const MAX_PARKED_START_AGE: Duration = Duration::from_secs(120);

/// Never shorter than one player build after the cache, which a raised
/// `SPOTATUI_STREAMING_INIT_TIMEOUT_SECS` can stretch past the fixed limit.
#[cfg(feature = "streaming")]
pub(crate) fn max_parked_start_age() -> Duration {
  MAX_PARKED_START_AGE.max(parked_start_window())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativePlaybackOrigin {
  Context,
  #[default]
  RawList,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeTrackKind {
  #[default]
  Track,
  Episode,
}

/// Immediate track info from native player for instant UI updates
/// Used to display track info immediately when skipping, before API responds
#[derive(Clone, Debug, Default)]
pub struct NativeTrackInfo {
  pub name: String,
  /// Individual credited artist names, in order. Kept structured (not a
  /// pre-joined display string) so the LRCLIB lookup can fall back to the
  /// primary artist alone for collaborations (#410). Join with `", "` for
  /// display.
  pub artists: Vec<String>,
  #[allow(dead_code)]
  pub album: String, // Reserved for future use (e.g., displaying album in playbar)
  pub duration_ms: u32,
  pub kind: NativeTrackKind,
  /// Album art URL carried by librespot's own `TrackChanged` payload, so cover
  /// art follows the track librespot is actually decoding. The polled Spotify
  /// context is not a usable source here: it lags by seconds after a skip, and
  /// for a natively queued track (played via a direct `player.load`, which Spirc
  /// never reports) it stays on the *previous* track for the whole song. (#402)
  pub image_url: Option<String>,
}

/// One playback start: what to play, the press it belongs to, and the rebuild
/// time already credited back. The single carrier for a start's deadline, so a
/// fresh press, a replay, a shuffled start and an API fallback all age alike.
#[cfg(feature = "streaming")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartPlaybackRequest {
  pub context_uri: Option<String>,
  pub uris: Option<Vec<String>>,
  pub offset: Option<usize>,
  /// When the user pressed play. Fixed for the life of the request; the hard
  /// limit measures from here.
  pub pressed_at: Instant,
  /// Recovery time credited back, so a rebuild the press waited on does not age
  /// it out. Bounded by the request's own age.
  pub recovery_credit: Duration,
  pub recovery_attempts: u8,
}

#[cfg(feature = "streaming")]
impl StartPlaybackRequest {
  /// A fresh user press: its deadline starts now.
  pub fn pressed(
    context_uri: Option<String>,
    uris: Option<Vec<String>>,
    offset: Option<usize>,
  ) -> Self {
    Self {
      context_uri,
      uris,
      offset,
      pressed_at: Instant::now(),
      recovery_credit: Duration::ZERO,
      recovery_attempts: 0,
    }
  }

  /// Whether this request addresses the same target.
  pub(crate) fn same_target(
    &self,
    context_uri: Option<&str>,
    uris: Option<&[String]>,
    offset: Option<usize>,
  ) -> bool {
    self.context_uri.as_deref() == context_uri
      && self.uris.as_deref() == uris
      && self.offset == offset
  }

  /// Time since the press, less the credited recovery time. `extra_credit`
  /// covers a chain still running, whose wait is not recorded yet.
  fn uncredited_age(&self, now: Instant, extra_credit: Duration) -> Duration {
    now
      .saturating_duration_since(self.pressed_at)
      .saturating_sub(self.recovery_credit.saturating_add(extra_credit))
  }

  /// The hard limit comes first: a retry chain that outlives it drops the press
  /// however much it credited back.
  fn expired_at(&self, now: Instant, extra_credit: Duration) -> bool {
    now.saturating_duration_since(self.pressed_at) > max_parked_start_age()
      || self.uncredited_age(now, extra_credit) > parked_start_window()
  }
}

impl App {
  /// Whether librespot is still the configured playback engine; exists in
  /// every build so callers need no `#[cfg(feature = "soloist")]`.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_engine_still_selected(&self) -> bool {
    #[cfg(feature = "soloist")]
    {
      !self.soloist_engine_selected()
    }
    #[cfg(not(feature = "soloist"))]
    {
      true
    }
  }

  /// Identity of the native backend rebuild currently wanted.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_recovery_generation(&self) -> u64 {
    self.native_recovery_generation
  }

  /// Whether rebuild `generation` is still wanted under the librespot engine.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_rebuild_is_current(&self, generation: u64) -> bool {
    self.native_recovery_generation == generation && self.native_engine_still_selected()
  }

  /// Whether `player` is the published backend of the current rebuild `generation`.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_player_is_current(
    &self,
    player: &Arc<crate::infra::player::StreamingPlayer>,
    generation: u64,
  ) -> bool {
    self.native_rebuild_is_current(generation)
      && self
        .streaming_player
        .as_ref()
        .is_some_and(|published| Arc::ptr_eq(published, player))
  }

  /// Whether startup may still restore playback: no handoff and no start owns the device.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_startup_is_idle(&self) -> bool {
    self.native_context_should_drive()
      && !self.native_handed_off()
      && !self.is_streaming_active
      && self.pending_start_playback.is_none()
  }

  /// Start a new rebuild identity and return it.
  #[cfg(feature = "streaming")]
  pub(crate) fn begin_native_recovery(&mut self) -> u64 {
    self.native_recovery_generation = self.native_recovery_generation.wrapping_add(1);
    self.native_recovery_generation
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn mark_native_handed_off(&mut self) {
    self.native_handed_off = true;
    self.native_handoff_resume_tried = false;
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn clear_native_handoff(&mut self) {
    self.native_handed_off = false;
    self.native_handoff_resume_tried = false;
  }

  /// One sent transfer per handoff: a later resume takes the normal start path.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_handoff_resume_pending(&self) -> bool {
    self.native_handed_off && !self.native_handoff_resume_tried
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn mark_native_handoff_resume_sent(&mut self) {
    self.native_handoff_resume_tried = true;
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn native_handed_off(&self) -> bool {
    self.native_handed_off
  }

  #[cfg(feature = "streaming")]
  pub fn request_native_streaming_recovery_if_disconnected(
    &mut self,
    reselect_device: bool,
  ) -> bool {
    if !self.native_should_drive() {
      return false;
    }
    let Some(player) = self.streaming_player.as_ref() else {
      return false;
    };

    if player.is_available() {
      return false;
    }

    self.force_native_streaming_recovery(reselect_device);
    true
  }

  /// Whether this start must wait for a rebuild.
  #[cfg(feature = "streaming")]
  pub(crate) fn park_start_if_recovery_needed(
    &mut self,
    explicit: bool,
    context_uri: Option<String>,
    uris: Option<Vec<String>>,
    offset: Option<usize>,
    carried: Option<&StartPlaybackRequest>,
  ) -> bool {
    let wait = self.request_native_streaming_recovery_if_disconnected(true)
      || (explicit && !self.spotify_playing_elsewhere() && self.reacquire_parked_backend());
    if wait {
      self.park_start_playback(context_uri, uris, offset, carried);
    }
    wait
  }

  /// Tear down the current native session — even one that still passes
  /// `is_connected` — and request recovery. The disconnect check, the load
  /// watchdog (half-open TCP: `is_connected` true, Spirc commands silently
  /// dropped) and [`Self::reconnect_native_streaming`] all start here.
  #[cfg(feature = "streaming")]
  pub fn force_native_streaming_recovery(&mut self, reselect_device: bool) {
    // A librespot recovery would clear Soloist's device id.
    if !self.native_should_drive() || self.soloist_engine_installed() {
      return;
    }
    // Only copy the live position while native playback is live on this
    // device; an idle player or another device's poll would otherwise
    // overwrite the saved position.
    if self.native_playback_recovery.is_none() || self.has_fresh_native_activity() {
      let position_ms = u32::try_from(self.song_progress_ms).unwrap_or(u32::MAX);
      let is_playing = self.native_is_playing.unwrap_or(false);
      self.prepare_native_playback_recovery(position_ms, is_playing);
    }
    self.tear_down_native_for_recovery(reselect_device, true);
  }

  /// Rebuild the native backend on request: the way back after a start or a
  /// recovery that gave up, or for a session that looks live but is not.
  /// Under Soloist this restarts that engine instead (see
  /// `App::restart_soloist`). Exists in every build so the `Action` arm
  /// needs no `#[cfg]`.
  pub fn reconnect_native_streaming(&mut self) {
    if self.apple_music_owns_playback() || self.active_decoded_source() {
      self.set_status_message(self.strings().status.app.another_source_playing, 4);
      return;
    }
    #[cfg(feature = "streaming")]
    {
      // While a rebuild or a Soloist start or restart is in flight, a further request is ignored.
      if self.native_backend_pending {
        return;
      }
      if self.streaming_recovery_tx.is_some() && !self.soloist_engine_installed() {
        self.reconnect_native_backend();
        return;
      }
      #[cfg(feature = "soloist")]
      if self.soloist_engine_selected() && self.user_config.behavior.enable_streaming {
        self.restart_soloist();
        return;
      }
    }
    self.set_status_message(self.strings().status.app.native_reconnect_unavailable, 6);
  }

  /// The streaming half of [`Self::reconnect_native_streaming`], for a
  /// supervisor that can answer. Restores only spotatui's own snapshot, and
  /// never while another device plays: reconnecting is not a transfer.
  /// Debounced: while a rebuild is in flight a further request is ignored
  /// outright, so a key held or hammered down cannot restart (and re-tear
  /// down) the rebuild it is waiting on.
  #[cfg(feature = "streaming")]
  fn reconnect_native_backend(&mut self) {
    if self.native_backend_pending {
      return;
    }
    // A queued song over an idle app has no snapshot, for example after a startup restore.
    let restore = !self.spotify_playing_elsewhere()
      && (self.native_playback_recovery.is_some() || self.queue_now_is_spotify());
    match reconnect_route(
      restore,
      self.native_backend_parked(),
      self.streaming_player.is_some(),
    ) {
      ReconnectRoute::Reacquire => {
        self.reacquire_parked_backend();
      }
      ReconnectRoute::Force => self.force_native_streaming_recovery(true),
      ReconnectRoute::Resend { restore } => {
        self.tear_down_native_for_recovery(restore, restore);
      }
    }
  }

  /// The teardown half of a forced recovery, for a caller that chose the
  /// restore intent itself. `restore_playback` false asks for an idle device.
  #[cfg(feature = "streaming")]
  fn tear_down_native_for_recovery(&mut self, reselect_device: bool, restore_playback: bool) {
    self.hold_queue_slot_position();
    if !restore_playback {
      // Nothing loads the slot again, so its song goes back to the queue.
      self.requeue_restored_song();
    }
    if let Some(player) = self.streaming_player.take() {
      // Stop the old spirc before dropping our reference so the dead session
      // doesn't linger as a ghost Connect device (#297).
      player.shutdown();
    }
    // Unlike disconnect recovery, the shuffle session (and any shuffled queue
    // suspension bound to its generation) is deliberately kept: the session is
    // app-owned and player-independent, so a session-driven load resumes it on
    // the replacement player.
    self.is_streaming_active = false;
    self.native_activation_pending = false;
    self.native_device_id = None;
    self.native_is_playing = Some(false);
    self.native_track_info = None;
    self.native_playback_origin = None;
    self.song_progress_ms = 0;
    self.last_track_id = None;
    self.last_device_activation = None;
    self.seek_ms = None;
    self.native_load_watchdog = None;
    // Playback requests park for replay until recovery resolves (see
    // `replay_pending_start_playback`). Only enter the pending state when the
    // recovery request was actually accepted.
    if reselect_device {
      self.current_playback_context = None;
    }

    self.set_status_message(self.strings().status.app.native_disconnected, 8);
    // Cloned so starting the new rebuild identity can borrow `self` mutably.
    if let Some(tx) = self.streaming_recovery_tx.clone() {
      let generation = self.begin_native_recovery();
      self.native_backend_pending = tx
        .send(crate::infra::player::StreamingRecoveryRequest {
          generation,
          reselect_device,
          restore_playback,
          continue_after_track: None,
          reacquire: false,
        })
        .is_ok();
    } else {
      self.native_backend_pending = false;
    }
    self.dispatch(IoEvent::GetCurrentPlayback);
  }

  /// Shut librespot down for another owner of the sink. A shut-down player
  /// cannot resume: the next Spotify start rebuilds it.
  #[cfg(feature = "streaming")]
  pub(crate) fn park_native_backend(&mut self) {
    let Some(player) = self.streaming_player.take() else {
      return;
    };
    self.native_parked = true;
    self
      .native_device_id
      .get_or_insert_with(|| player.device_id());
    self.native_backend_pending = false;
    self.native_restore_pending = None;
    player.shutdown();
    // The last handle joins librespot's player thread: drop it off the lock.
    tokio::task::spawn_blocking(move || drop(player));
  }

  /// Preserve the absent backend when another owner interrupts recovery.
  #[cfg(feature = "streaming")]
  pub(crate) fn park_cancelled_native_recovery(&mut self) {
    if self.streaming_player.is_none() {
      self.native_parked = true;
    }
  }

  /// Whether the park took the player and no rebuild has installed a new one.
  #[cfg(feature = "streaming")]
  pub(crate) fn native_backend_parked(&self) -> bool {
    self.native_parked && self.streaming_player.is_none()
  }

  /// Ask the recovery loop to rebuild a parked backend. True while parked, so
  /// the caller holds its start back instead of routing it to another device.
  #[cfg(feature = "streaming")]
  pub(crate) fn reacquire_parked_backend(&mut self) -> bool {
    self.reacquire_parked_backend_with(true)
  }

  /// Rebuild for a published queue slot. The slot carries the play intent, so
  /// the rebuild must not restore a stale snapshot if the slot ends first.
  #[cfg(feature = "streaming")]
  pub(crate) fn reacquire_parked_backend_for_queue_slot(&mut self) -> bool {
    self.reacquire_parked_backend_with(false)
  }

  #[cfg(feature = "streaming")]
  fn reacquire_parked_backend_with(&mut self, reacquire: bool) -> bool {
    if !self.native_backend_parked() {
      return false;
    }
    if !self.native_backend_pending {
      let generation = self.begin_native_recovery();
      self.native_backend_pending = self.streaming_recovery_tx.as_ref().is_some_and(|tx| {
        tx.send(crate::infra::player::StreamingRecoveryRequest {
          generation,
          reselect_device: false,
          restore_playback: true,
          continue_after_track: None,
          reacquire,
        })
        .is_ok()
      });
      if self.native_backend_pending {
        self.set_status_message(self.strings().status.app.native_reconnecting, 6);
      }
    }
    true
  }

  /// Enter on the parked device row: rebuild the backend. When another device
  /// took the playback while parked, the rebuild comes back idle and a second
  /// Enter transfers it.
  #[cfg(feature = "streaming")]
  pub(crate) fn reacquire_parked_device(&mut self) -> bool {
    let parked_owns_playback = self.native_parked_owns_context();
    if !self.reacquire_parked_backend() {
      return false;
    }
    if !parked_owns_playback {
      self.clear_native_playback_recovery();
    }
    // Routing follows the rebuilt device, not the context from before the park.
    self.current_playback_context = None;
    true
  }

  /// Whether a finished build may be installed: not while parked under
  /// another owner of the sink. An install ends the park.
  #[cfg(feature = "streaming")]
  pub(crate) fn accept_rebuilt_native_backend(&mut self) -> bool {
    // A rebuild that started before a switch to Soloist must not register a second device.
    if !self.native_engine_still_selected() {
      return false;
    }
    // A rebuild may have started before Music took over. Park it, so an
    // explicit Spotify start later reacquires it instead of it resuming now.
    if self.apple_music_owns_playback() {
      self.park_native_backend();
      self.native_parked = true;
      self.native_backend_pending = false;
      return false;
    }
    if self.native_parked && !self.native_should_drive() {
      return false;
    }
    self.native_parked = false;
    true
  }

  /// Park a start for replay; a bare resume never replaces a live explicit target.
  /// `carried` is set only by a replay, which keeps that request's press time,
  /// credit and retries.
  #[cfg(feature = "streaming")]
  pub fn park_start_playback(
    &mut self,
    context_uri: Option<String>,
    uris: Option<Vec<String>>,
    offset: Option<usize>,
    carried: Option<&StartPlaybackRequest>,
  ) {
    let now = Instant::now();
    // A chain running since before the press credits its own wait.
    let credit = self.in_flight_recovery_credit(now);
    let same_target = |pending: &StartPlaybackRequest| {
      pending.same_target(context_uri.as_deref(), uris.as_deref(), offset)
    };
    let waiting = self
      .pending_start_playback
      .as_ref()
      .filter(|pending| !pending.expired_at(now, credit));
    let live = waiting.map(same_target);
    if context_uri.is_none() && uris.is_none() && offset.is_none() {
      if live == Some(false) {
        return;
      }
      self.arm_native_play_intent();
    }
    // A replay keeps the request it carries, so a stale replay cannot mint a
    // fresh window or reset its retry budget; a fresh press always starts its own.
    if let Some(carried) = carried {
      let already = self
        .pending_start_playback
        .as_ref()
        .is_some_and(|pending| pending.pressed_at == carried.pressed_at && same_target(pending));
      if !already {
        self.pending_start_playback = Some(carried.clone());
      }
      return;
    }
    if live != Some(true) {
      self.pending_start_playback = Some(StartPlaybackRequest::pressed(context_uri, uris, offset));
    }
  }

  /// The configured Spotify startup Play/Pause, sent once deferred native
  /// init is over (before that, the device transfer had not completed and
  /// these 404'd onto the Error screen). A start the user parked during init
  /// is newer, and so is Music started meanwhile: routed now, the pause or
  /// play would reach Music.
  #[cfg(feature = "streaming")]
  pub(crate) fn run_spotify_startup_behavior(
    &mut self,
    behavior: Option<crate::core::user_config::StartupBehavior>,
    shuffle: bool,
  ) {
    use crate::core::user_config::StartupBehavior;
    if self.pending_start_playback.is_some() || self.apple_music_owns_playback() {
      return;
    }
    match behavior {
      Some(StartupBehavior::Play) => {
        self.dispatch(IoEvent::Shuffle(shuffle));
        self.dispatch(IoEvent::StartPlayback(None, None, None));
      }
      Some(StartupBehavior::Pause) => self.dispatch(IoEvent::PausePlayback),
      Some(StartupBehavior::Continue) | None => {}
    }
  }

  /// A wait already in flight credits its time up to `started_at` first, so a
  /// recovery that takes over from startup does not drop startup's wait.
  #[cfg(feature = "streaming")]
  pub(crate) fn note_native_rebuild_started(&mut self, started_at: Instant) {
    if let Some(previous) = self.native_rebuild_started_at {
      self.exclude_recovery_time_from_parked_start(started_at.saturating_duration_since(previous));
    }
    self.native_rebuild_started_at = Some(started_at);
  }

  /// Recovery wait a rebuild in progress has not credited back yet. Every age
  /// check adds it, so a replay delivered during a second rebuild does not
  /// expire on time the park would have credited.
  #[cfg(feature = "streaming")]
  fn in_flight_recovery_credit(&self, now: Instant) -> Duration {
    self
      .native_rebuild_started_at
      .map_or(Duration::ZERO, |started| {
        now.saturating_duration_since(started)
      })
  }

  /// Credit a rebuild's retry time back to a parked start. The credit never
  /// exceeds the request's age, and only discounts the soft window: the hard
  /// limit still measures from the press.
  #[cfg(feature = "streaming")]
  pub(crate) fn exclude_recovery_time_from_parked_start(&mut self, duration: Duration) {
    self.native_rebuild_started_at = None;
    let Some(pending) = self.pending_start_playback.as_mut() else {
      return;
    };
    let age = Instant::now().saturating_duration_since(pending.pressed_at);
    pending.recovery_credit = pending.recovery_credit.saturating_add(duration).min(age);
  }

  /// Whether a parked start has aged past its replay window. The bare-resume
  /// restore route and the normal replay share this so neither can expire a
  /// request the other would still accept.
  #[cfg(feature = "streaming")]
  pub(crate) fn pending_start_is_expired(&self) -> bool {
    let now = Instant::now();
    let credit = self.in_flight_recovery_credit(now);
    self
      .pending_start_playback
      .as_ref()
      .is_some_and(|pending| pending.expired_at(now, credit))
  }

  /// Replay a parked StartPlayback through the normal dispatch path. No-op
  /// when nothing is parked.
  #[cfg(feature = "streaming")]
  pub fn replay_pending_start_playback(&mut self) {
    let Some(pending) = self.pending_start_playback.clone() else {
      return;
    };
    if self.pending_start_is_expired() {
      self.pending_start_playback = None;
      self.set_status_message(self.strings().status.app.native_request_expired, 6);
      return;
    }
    if !self.native_should_drive() {
      return;
    }
    self.set_status_message(self.strings().status.app.resuming_request, 4);
    self.dispatch(IoEvent::ReplayStartPlayback(pending));
  }

  /// Retire a replay whose press aged past its window: clear the matching
  /// parked request, report the expiry, and tell the caller to drop it.
  ///
  /// The rate-limit window can hold a `ReplayStartPlayback` between dispatch
  /// and delivery, so this re-applies the dispatch's expiry rule before any
  /// playback effect. It also credits a rebuild still in flight, exactly as
  /// parking does, so a replay delivered during a second rebuild is not aged
  /// out by time the park would have credited.
  #[cfg(feature = "streaming")]
  pub(crate) fn retire_expired_replay(&mut self, request: &StartPlaybackRequest) -> bool {
    let now = Instant::now();
    let credit = self.in_flight_recovery_credit(now);
    let matched = self
      .pending_start_playback
      .as_ref()
      .filter(|pending| pending.pressed_at == request.pressed_at);
    if let Some(pending) = matched {
      if !pending.expired_at(now, credit) {
        // Two starts during a handoff can share a clock tick. A different
        // target supersedes the replay even when the timestamps match.
        return !pending.same_target(
          request.context_uri.as_deref(),
          request.uris.as_deref(),
          request.offset,
        );
      }
      self.pending_start_playback = None;
    }
    self.set_status_message(self.strings().status.app.native_request_expired, 6);
    true
  }

  #[cfg(feature = "streaming")]
  pub fn mark_native_streaming_device_available(
    &mut self,
    device_id: String,
    device_name: String,
    volume_percent: u8,
  ) {
    self.native_device_id = Some(device_id.clone());
    self.is_streaming_active = true;
    self.native_activation_pending = false;
    // Only the polled "no active playback" answer reaches this, and that answer
    // is structurally wrong while a queued Spotify track plays: the queue starts
    // it with a direct `player.load`, which never enters Spirc's Connect state,
    // so the Web API reports the device idle over audible playback. Clearing the
    // play state here drew a paused playbar over that audio, and re-cleared it
    // on every poll after the user pressed play. The player's own events own
    // this field while the queue slot holds the sink. Connect can also report
    // idle during a transfer after the decoder has already started.
    let audio_running = self
      .native_clock
      .is_some_and(|clock| clock.running && clock.at.elapsed() < NATIVE_CLOCK_REACH);
    if !self.queue_now_is_spotify() && !audio_running {
      self.native_is_playing = Some(false);
    }

    if self
      .current_playback_context
      .as_ref()
      .and_then(|ctx| ctx.item.as_ref())
      .is_some()
    {
      return;
    }

    self.current_playback_context = Some(CurrentPlaybackContext {
      device: Device {
        id: Some(device_id),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: device_name,
        _type: if cfg!(any(target_os = "android", target_os = "ios")) {
          DeviceType::Smartphone
        } else {
          DeviceType::Computer
        },
        volume_percent: Some(u32::from(volume_percent)),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: self.runtime_state.shuffle_enabled,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing: false,
      item: None,
      currently_playing_type: CurrentlyPlayingType::Unknown,
      actions: Actions::default(),
    });
  }

  #[cfg(feature = "streaming")]
  pub fn has_fresh_native_activity(&self) -> bool {
    self.native_track_info.is_some()
      || self.native_is_playing == Some(true)
      || self
        .last_device_activation
        .is_some_and(|instant| instant.elapsed() < FRESH_NATIVE_ACTIVITY_WINDOW)
  }
}

/// How a reconnect reaches the recovery loop.
#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReconnectRoute {
  /// Ask for a rebuild, restoring the saved snapshot as it is: with no live
  /// player the app's position is a reset zero or another device's.
  Resend { restore: bool },
  /// A parked backend comes back as it was parked.
  Reacquire,
  /// Only a live player's state is worth reading into the snapshot first.
  Force,
}

/// Route for a reconnect that is not already in flight (the caller ignores
/// those), so no arm has to answer for a pending rebuild.
#[cfg(feature = "streaming")]
fn reconnect_route(restore: bool, parked: bool, live_player: bool) -> ReconnectRoute {
  if restore && parked {
    ReconnectRoute::Reacquire
  } else if restore && live_player {
    ReconnectRoute::Force
  } else {
    ReconnectRoute::Resend { restore }
  }
}

/// librespot reports about once a second; past this gap the clock waits for the next report.
#[cfg(feature = "streaming")]
const NATIVE_CLOCK_REACH: Duration = Duration::from_secs(2);

/// A position librespot reported, and when; `running` is librespot's own play state,
/// never the optimistic `native_is_playing`.
#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct NativeClock {
  ms: u32,
  at: Instant,
  running: bool,
}

/// A report this far from the clock is a jump (a seek elsewhere, a stall), not jitter.
#[cfg(feature = "streaming")]
const NATIVE_CLOCK_JUMP_MS: i64 = 1_500;

/// The clock after librespot reports `report_ms`. The decoder works in bursts, so a
/// report near the clock is jitter: half of it is taken, and never as a backward step.
#[cfg(feature = "streaming")]
fn observed_clock(
  clock: Option<NativeClock>,
  report_ms: u32,
  running: bool,
  now: Instant,
) -> NativeClock {
  let at_report = NativeClock {
    ms: report_ms,
    at: now,
    running,
  };
  let Some(clock) = clock else {
    return at_report;
  };
  let shown = native_position_at(clock, now, 0);
  let error = i64::from(report_ms) - i64::from(shown);
  if error.abs() >= NATIVE_CLOCK_JUMP_MS {
    return at_report;
  }
  let (ms, at) = if !(running && clock.running) || error == 0 {
    (shown, now)
  } else if error > 0 {
    (shown.saturating_add((error / 2) as u32), now)
  } else {
    (shown, now + Duration::from_millis((-error / 2) as u64))
  };
  NativeClock { ms, at, running }
}

/// The native position at `now`: the report plus the time since it while audio runs.
#[cfg(feature = "streaming")]
fn native_position_at(clock: NativeClock, now: Instant, duration_ms: u32) -> u32 {
  let ms = if clock.running {
    let ahead = now
      .saturating_duration_since(clock.at)
      .min(NATIVE_CLOCK_REACH);
    clock.ms.saturating_add(ahead.as_millis() as u32)
  } else {
    clock.ms
  };
  if duration_ms > 0 {
    ms.min(duration_ms)
  } else {
    ms
  }
}

#[cfg(feature = "streaming")]
impl App {
  /// Records that librespot is at `position_ms` now.
  pub(crate) fn anchor_native_position(&mut self, position_ms: u32, running: bool) {
    self.native_clock = Some(NativeClock {
      ms: position_ms,
      at: Instant::now(),
      running,
    });
  }

  /// Takes a librespot position report in the play state it gives.
  pub(crate) fn observe_native_position(&mut self, position_ms: u32, running: bool) {
    self.native_clock = Some(observed_clock(
      self.native_clock,
      position_ms,
      running,
      Instant::now(),
    ));
  }

  /// A local seek: librespot plays from `position_ms` now, and its reports for a moment are older.
  pub(crate) fn record_native_seek(&mut self, position_ms: u32) {
    self.last_native_seek = Some(Instant::now());
    if let Some(resume) = &mut self.loading_queue_resume {
      resume.position_ms = position_ms;
    }
    self.set_native_recovery_position(position_ms);
    self.jump_native_position(position_ms);
  }

  /// Moves the clock to `position_ms` at once, in the play state it had.
  pub(crate) fn jump_native_position(&mut self, position_ms: u32) {
    let running = self.native_clock.is_some_and(|clock| clock.running);
    self.anchor_native_position(position_ms, running);
  }

  /// Whether a local seek is recent enough that a librespot report can predate it.
  pub(crate) fn native_seek_settling(&self) -> bool {
    self
      .last_native_seek
      .is_some_and(|at| at.elapsed().as_millis() < SEEK_POSITION_IGNORE_MS)
  }

  pub(crate) fn clear_native_position(&mut self) {
    self.native_clock = None;
  }

  /// The native position at `now`, or `None` before librespot reported one.
  /// A seek the throttle still holds is where the playbar already is.
  pub(crate) fn native_position_ms(&self, now: Instant) -> Option<u32> {
    let clock = self.native_clock?;
    if let Some(pending) = self.pending_native_seek {
      return Some(pending);
    }
    let duration_ms = self
      .native_track_info
      .as_ref()
      .map(|info| info.duration_ms)
      .or_else(|| self.playing_duration_ms())
      .unwrap_or(0);
    Some(native_position_at(clock, now, duration_ms))
  }
}

#[cfg(all(test, feature = "streaming"))]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  fn clock(ms: u32, at: Instant, running: bool) -> NativeClock {
    NativeClock { ms, at, running }
  }

  #[test]
  fn a_repeated_native_report_still_advances_the_position() {
    let t0 = Instant::now();
    let report = clock(37_900, t0, true);
    let shown: Vec<u32> = [0, 250, 500, 750]
      .map(|ms| native_position_at(report, t0 + Duration::from_millis(ms), 180_000))
      .to_vec();
    assert_eq!(shown, vec![37_900, 38_150, 38_400, 38_650]);
  }

  #[test]
  fn the_native_position_holds_until_librespot_runs() {
    let t0 = Instant::now();
    let later = t0 + Duration::from_millis(900);
    assert_eq!(
      native_position_at(clock(37_900, t0, false), later, 180_000),
      37_900
    );
  }

  #[test]
  fn the_native_position_stops_two_seconds_past_the_last_report() {
    let t0 = Instant::now();
    let later = t0 + Duration::from_secs(10);
    assert_eq!(
      native_position_at(clock(37_900, t0, true), later, 180_000),
      39_900
    );
  }

  #[test]
  fn the_native_position_never_passes_the_track_duration() {
    let t0 = Instant::now();
    let later = t0 + Duration::from_millis(1_500);
    assert_eq!(
      native_position_at(clock(179_000, t0, true), later, 180_000),
      180_000
    );
  }

  #[test]
  fn a_report_a_little_behind_holds_the_clock_instead_of_stepping_back() {
    let t0 = Instant::now();
    let now = t0 + Duration::from_millis(1_000);
    let clock = observed_clock(Some(clock(10_000, t0, true)), 10_800, true, now);
    assert_eq!(native_position_at(clock, now, 0), 11_000);
    assert_eq!(
      native_position_at(clock, now + Duration::from_millis(100), 0),
      11_000
    );
    assert_eq!(
      native_position_at(clock, now + Duration::from_millis(300), 0),
      11_200
    );
  }

  #[test]
  fn a_report_a_little_ahead_moves_the_clock_half_way() {
    let t0 = Instant::now();
    let now = t0 + Duration::from_millis(1_000);
    let clock = observed_clock(Some(clock(10_000, t0, true)), 11_300, true, now);
    assert_eq!(native_position_at(clock, now, 0), 11_150);
  }

  #[test]
  fn a_report_far_from_the_clock_is_taken_at_once() {
    let t0 = Instant::now();
    let now = t0 + Duration::from_millis(1_000);
    let clock = observed_clock(Some(clock(10_000, t0, true)), 60_000, true, now);
    assert_eq!(native_position_at(clock, now, 0), 60_000);
  }

  #[test]
  fn a_pause_report_stops_the_clock_where_it_shows() {
    let t0 = Instant::now();
    let now = t0 + Duration::from_millis(1_000);
    let clock = observed_clock(Some(clock(10_000, t0, true)), 10_900, false, now);
    assert_eq!(
      native_position_at(clock, now + Duration::from_secs(5), 0),
      11_000
    );
  }

  #[test]
  fn a_native_seek_moves_the_clock_the_tick_reads() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.anchor_native_position(37_900, true);
    app.record_native_seek(90_000);
    let shown = app
      .native_position_ms(Instant::now() + Duration::from_millis(600))
      .unwrap();
    assert!((90_600..92_000).contains(&shown), "{shown}");
  }

  #[test]
  fn a_local_seek_settles_before_librespot_reports_count_again() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    assert!(!app.native_seek_settling());
    app.record_native_seek(45_000);
    assert!(app.native_seek_settling());
    app.last_native_seek = Some(Instant::now() - Duration::from_secs(1));
    assert!(!app.native_seek_settling());
  }

  #[test]
  fn a_seek_while_paused_keeps_the_clock_still() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.anchor_native_position(37_900, false);
    app.record_native_seek(90_000);
    let later = Instant::now() + Duration::from_millis(600);
    assert_eq!(app.native_position_ms(later), Some(90_000));
  }

  #[test]
  fn an_optimistic_resume_does_not_run_the_clock_before_librespot_plays() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.anchor_native_position(60_000, false);
    app.native_is_playing = Some(true);
    let later = Instant::now() + Duration::from_secs(5);
    assert_eq!(app.native_position_ms(later), Some(60_000));
  }

  #[test]
  fn a_throttled_seek_is_the_position_until_it_runs() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.anchor_native_position(15_000, true);
    app.pending_native_seek = Some(20_000);
    assert_eq!(app.native_position_ms(Instant::now()), Some(20_000));
  }

  #[test]
  fn spotify_startup_play_or_pause_never_reaches_music() {
    use crate::core::user_config::StartupBehavior;
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.run_spotify_startup_behavior(Some(StartupBehavior::Pause), false);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::PausePlayback)));
    // Music started while Spotify was still starting up: nothing is sent.
    app.claim_apple_music();
    app.run_spotify_startup_behavior(Some(StartupBehavior::Pause), false);
    app.run_spotify_startup_behavior(Some(StartupBehavior::Play), true);
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn parked_playback_retries_are_keyed_to_the_request() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(
      Some("spotify:playlist:first".to_string()),
      Some(vec!["spotify:track:first".to_string()]),
      Some(1),
      None,
    );
    app
      .pending_start_playback
      .as_mut()
      .unwrap()
      .recovery_attempts = 2;

    app.park_start_playback(
      Some("spotify:playlist:first".to_string()),
      Some(vec!["spotify:track:first".to_string()]),
      Some(1),
      None,
    );
    assert_eq!(
      app
        .pending_start_playback
        .as_ref()
        .unwrap()
        .recovery_attempts,
      2
    );

    app.park_start_playback(
      Some("spotify:playlist:second".to_string()),
      None,
      None,
      None,
    );
    assert_eq!(
      app
        .pending_start_playback
        .as_ref()
        .unwrap()
        .recovery_attempts,
      0
    );
  }

  /// The reviewer's case: a press on the same target, arriving through the
  /// playback handler while the rebuild is pending, after the previous request
  /// for that target expired. It must get its own deadline.
  #[cfg(feature = "streaming")]
  #[test]
  fn a_fresh_press_through_the_park_path_after_an_expired_one_gets_its_deadline() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, _recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    app.native_parked = true;
    // The first press expired while the rebuild was still pending.
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at =
      Instant::now() - max_parked_start_age() - Duration::from_secs(5);

    // The user presses play on the same playlist again: `start_playback` parks
    // it through `park_start_if_recovery_needed` with no carried press time.
    assert!(app.park_start_if_recovery_needed(
      true,
      Some("spotify:playlist:p".to_string()),
      None,
      None,
      None,
    ));

    let pending = app
      .pending_start_playback
      .as_ref()
      .expect("the new press is parked");
    assert!(
      !pending.expired_at(Instant::now(), Duration::ZERO),
      "a fresh press must not inherit the expired request's deadline"
    );
  }

  /// The re-park a replay takes through the real park path keeps its deadline:
  /// `park_start_if_recovery_needed` is what `start_playback` calls for a start
  /// that has to wait, and it must hand the carried press time to the park.
  #[cfg(feature = "streaming")]
  #[test]
  fn a_reacquired_backend_keeps_a_replays_deadline_when_it_parks() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, _recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    app.native_parked = true;
    let pressed_at = Instant::now() - max_parked_start_age() - Duration::from_secs(5);
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at = pressed_at;
    let carried = app.pending_start_playback.clone().unwrap();

    // The start_playback park: the backend is parked, so this waits.
    assert!(app.park_start_if_recovery_needed(
      true,
      Some("spotify:playlist:p".to_string()),
      None,
      None,
      Some(&carried),
    ));

    let pending = app
      .pending_start_playback
      .as_ref()
      .expect("the replay parked for the rebuild");
    assert_eq!(pending.pressed_at, pressed_at);
  }

  /// A replay that expires mid-flight keeps its press time instead of renewing.
  #[test]
  fn a_replay_that_expires_before_it_parks_keeps_its_deadline() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let pressed_at = Instant::now() - max_parked_start_age() - Duration::from_secs(5);
    app.pending_start_playback.as_mut().unwrap().pressed_at = pressed_at;
    let carried = app.pending_start_playback.clone().unwrap();

    // The replay expired in flight (a rate-limit window deferred it) and the
    // handler parks it again for another rebuild.
    app.park_start_playback(
      Some("spotify:playlist:p".to_string()),
      None,
      None,
      Some(&carried),
    );

    let pending = app.pending_start_playback.as_ref().unwrap();
    assert_eq!(pending.pressed_at, pressed_at);
    assert!(pending.expired_at(Instant::now(), Duration::ZERO));
  }

  /// A replayed press re-parks itself after the limit: it must keep its window.
  #[test]
  fn a_load_success_refresh_keeps_the_expired_press_time() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let pressed_at = Instant::now() - max_parked_start_age() - Duration::from_secs(5);
    app.pending_start_playback.as_mut().unwrap().pressed_at = pressed_at;
    let carried = app.pending_start_playback.clone().unwrap();

    // The dispatched load succeeded, so the success path parks it for the replay.
    app.park_start_playback(
      Some("spotify:playlist:p".to_string()),
      None,
      None,
      Some(&carried),
    );

    let pending = app.pending_start_playback.as_ref().unwrap();
    assert_eq!(pending.pressed_at, pressed_at);
    assert!(pending.expired_at(Instant::now(), Duration::ZERO));
  }

  /// A real press on the same target is not the request that expired.
  #[test]
  fn a_press_on_the_same_target_after_it_expired_gets_a_new_deadline() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at =
      Instant::now() - max_parked_start_age() - Duration::from_secs(5);

    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);

    let pending = app.pending_start_playback.as_ref().unwrap();
    assert!(!pending.expired_at(Instant::now(), Duration::ZERO));
  }

  #[test]
  fn a_decoded_owner_does_not_force_a_backend_rebuild() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.claim_decoded_sink(Source::Qobuz);
    app.is_streaming_active = true;

    app.force_native_streaming_recovery(true);

    assert!(app.is_streaming_active);
    assert!(rx.try_recv().is_err());
  }

  /// An app whose recovery supervisor can answer, with the request receiver.
  fn app_with_supervisor() -> (
    App,
    tokio::sync::mpsc::UnboundedReceiver<crate::infra::player::StreamingRecoveryRequest>,
  ) {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    (app, recovery_rx)
  }

  /// spotatui was 90 s into a playlist when its backend was lost.
  fn app_with_saved_playback() -> (
    App,
    tokio::sync::mpsc::UnboundedReceiver<crate::infra::player::StreamingRecoveryRequest>,
  ) {
    let (mut app, requests) = app_with_supervisor();
    app.record_native_playback_request(
      Some("spotify:playlist:p".to_string()),
      None,
      None,
      true,
      false,
      RepeatState::Off,
    );
    app.set_native_recovery_position(90_000);
    (app, requests)
  }

  /// Another device sits on a context, playing or paused.
  fn phone_playing(playing: bool) -> CurrentPlaybackContext {
    let mut context = make_external_context();
    context.is_playing = playing;
    context
  }

  fn saved_position(app: &App) -> Option<u32> {
    app
      .native_playback_recovery
      .as_ref()
      .map(|snapshot| snapshot.position_ms)
  }

  fn next_request(
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<
      crate::infra::player::StreamingRecoveryRequest,
    >,
  ) -> crate::infra::player::StreamingRecoveryRequest {
    requests.try_recv().expect("one rebuild request")
  }

  #[test]
  fn reconnect_restores_the_saved_position_after_a_recovery_gave_up() {
    let (mut app, mut requests) = app_with_saved_playback();
    // The teardown reset the live position; nothing is pending any more.
    app.song_progress_ms = 0;
    let generation = app.native_recovery_generation();

    app.reconnect_native_streaming();

    let request = next_request(&mut requests);
    assert!(request.restore_playback && request.reselect_device && !request.reacquire);
    assert!(request.generation > generation);
    assert!(app.native_backend_pending);
    assert_eq!(saved_position(&app), Some(90_000));
    assert!(requests.try_recv().is_err());
  }

  #[test]
  fn reconnect_while_a_rebuild_is_in_flight_is_ignored() {
    let (mut app, mut requests) = app_with_saved_playback();
    app.native_backend_pending = true;
    app.native_is_playing = Some(false);
    app.song_progress_ms = 0;
    let generation = app.native_recovery_generation();

    app.reconnect_native_streaming();

    assert!(
      requests.try_recv().is_err(),
      "no second rebuild request while one is in flight"
    );
    assert_eq!(app.native_recovery_generation(), generation);
    assert!(app.native_backend_pending);
    assert_eq!(saved_position(&app), Some(90_000));
  }

  #[test]
  fn a_second_reconnect_while_the_first_is_in_flight_is_ignored() {
    let (mut app, mut requests) = app_with_saved_playback();
    app.song_progress_ms = 0;

    app.reconnect_native_streaming();
    let first = next_request(&mut requests);
    assert!(first.restore_playback && first.reselect_device);
    assert!(app.native_backend_pending);
    let generation = app.native_recovery_generation();

    // The second press (a held or hammered keybind) asks for the same rebuild.
    app.reconnect_native_streaming();

    assert!(requests.try_recv().is_err());
    assert_eq!(app.native_recovery_generation(), generation);
    assert_eq!(saved_position(&app), Some(90_000));
  }

  #[test]
  fn forced_recovery_keeps_the_saved_position_when_no_native_playback_is_live() {
    let (mut app, mut requests) = app_with_saved_playback();
    // An idle replacement player: no track info, not playing. The live
    // position is another device's (or the teardown's reset zero), never the
    // saved playback's, so it must not overwrite the snapshot.
    app.native_is_playing = Some(false);
    app.song_progress_ms = 7_000;

    app.force_native_streaming_recovery(true);

    assert_eq!(saved_position(&app), Some(90_000));
    let request = next_request(&mut requests);
    assert!(request.restore_playback && request.reselect_device);
  }

  #[test]
  fn forced_recovery_reads_the_live_position_into_the_snapshot_when_native_playback_is_live() {
    let (mut app, _requests) = app_with_saved_playback();
    app.native_track_info = Some(NativeTrackInfo::default());
    app.song_progress_ms = 42_000;

    app.force_native_streaming_recovery(true);

    assert_eq!(saved_position(&app), Some(42_000));
  }

  #[test]
  fn reconnect_leaves_playback_on_another_device_alone() {
    let (mut app, mut requests) = app_with_saved_playback();
    app.current_playback_context = Some(phone_playing(true));

    app.reconnect_native_streaming();

    let request = next_request(&mut requests);
    assert!(!request.restore_playback && !request.reselect_device && !request.reacquire);
    assert_eq!(saved_position(&app), Some(90_000));
    assert!(
      app.spotify_playing_elsewhere(),
      "the other device still reads as the one playing"
    );
  }

  #[test]
  fn reconnect_while_in_flight_is_ignored_even_when_playback_moved() {
    let (mut app, mut requests) = app_with_saved_playback();
    app.native_backend_pending = true;
    app.current_playback_context = Some(phone_playing(true));

    app.reconnect_native_streaming();

    assert!(
      requests.try_recv().is_err(),
      "the in-flight rebuild is neither resent nor re-aimed"
    );
    assert!(app.native_backend_pending);
    assert_eq!(saved_position(&app), Some(90_000));
  }

  #[test]
  fn reconnect_builds_an_idle_device_when_spotatui_saved_no_playback() {
    let (mut app, mut requests) = app_with_supervisor();
    // A context another device sits on paused is not spotatui's to take.
    app.current_playback_context = Some(phone_playing(false));

    app.reconnect_native_streaming();

    let request = next_request(&mut requests);
    assert!(!request.restore_playback && !request.reselect_device && !request.reacquire);
    assert!(
      app.native_playback_recovery.is_none(),
      "no snapshot was adopted"
    );
    assert!(app.native_backend_pending);
  }

  /// What can wait under a queued Spotify song.
  fn suspended_contexts() -> Vec<Option<crate::core::queue::SuspendedContext>> {
    vec![
      None,
      #[cfg(feature = "local-files")]
      Some(crate::core::queue::SuspendedContext::Local {
        resume_index: Some(0),
        resume_position_ms: 0,
      }),
    ]
  }

  #[test]
  fn reconnect_replays_a_queued_song_at_its_position_without_a_snapshot() {
    for suspended in suspended_contexts() {
      let (mut app, mut requests) = app_with_supervisor();
      app.queue_suspended = suspended;
      app.start_spotify_queue_slot(queue_track(Some("spotify:track:queued"), "Queued"), 0, true);
      app.anchor_native_position(600, false);

      app.reconnect_native_streaming();

      assert!(next_request(&mut requests).restore_playback);
      assert_eq!(app.queue_slot_load_position(), 600);
      // A quit during the rebuild saves the same position.
      let saved = app.current_persisted_session().unwrap().queue.resume;
      assert_eq!(saved.unwrap().position_ms, 600);
    }
  }

  #[test]
  fn reconnect_returns_a_queued_song_to_the_queue_while_another_device_plays() {
    for suspended in suspended_contexts() {
      let decoded = suspended.is_some();
      let (mut app, mut requests) = app_with_supervisor();
      app.queue_suspended = suspended;
      app.start_spotify_queue_slot(
        queue_track(Some("spotify:track:queued"), "Queued"),
        0,
        false,
      );
      app.anchor_native_position(600, false);
      app.current_playback_context = Some(phone_playing(true));

      app.reconnect_native_streaming();

      assert!(!next_request(&mut requests).restore_playback);
      assert!(app.queue_now.is_none());
      assert_eq!(app.queue_suspended.is_some(), decoded);
      let saved = app.current_persisted_session().unwrap().queue;
      assert_eq!(saved.waiting[0].name, "Queued");
      assert_eq!(saved.resume.unwrap().position_ms, 600);
    }
  }

  #[test]
  fn reconnect_reacquires_a_parked_backend_as_it_was_parked() {
    let (mut app, _rx, mut requests) = parked_native_app();
    app.set_native_recovery_position(90_000);
    // Whatever plays now must not be read into the parked snapshot.
    app.song_progress_ms = 7_000;

    app.reconnect_native_streaming();

    let request = next_request(&mut requests);
    assert!(request.restore_playback && request.reacquire && !request.reselect_device);
    assert_eq!(saved_position(&app), Some(90_000));
    assert!(app.native_backend_pending);
    assert_eq!(app.status_message(), Some("Reconnecting native streaming…"));
  }

  #[test]
  fn reconnect_is_refused_while_a_decoded_source_owns_the_sink() {
    let (mut app, mut requests) = app_with_saved_playback();
    app.claim_decoded_sink(Source::Qobuz);

    app.reconnect_native_streaming();

    assert!(requests.try_recv().is_err());
    assert!(!app.native_backend_pending);
    assert_eq!(app.status_message(), Some("Another source owns playback"));
  }

  #[test]
  fn only_a_live_player_is_read_into_the_snapshot() {
    use ReconnectRoute::{Force, Reacquire, Resend};
    // A published player: refresh from it, or tear it down without a restore.
    assert_eq!(reconnect_route(true, false, true), Force);
    assert_eq!(
      reconnect_route(false, false, true),
      Resend { restore: false }
    );
    // A parked backend comes back as it was parked.
    assert_eq!(reconnect_route(true, true, false), Reacquire);
    // No player at all: the saved snapshot goes out as it is.
    assert_eq!(
      reconnect_route(true, false, false),
      Resend { restore: true }
    );
    assert_eq!(
      reconnect_route(false, true, false),
      Resend { restore: false }
    );
  }

  #[test]
  fn a_parked_start_is_not_replayed_over_a_decoded_source() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.claim_decoded_sink(Source::YouTube);

    app.replay_pending_start_playback();

    assert!(rx.try_recv().is_err());
    assert!(app.pending_start_playback.is_some());
  }

  #[test]
  fn a_refused_replay_still_expires_on_age() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    if let Some(pending) = app.pending_start_playback.as_mut() {
      pending.pressed_at = Instant::now() - max_parked_start_age() - Duration::from_secs(1);
    }
    app.claim_decoded_sink(Source::YouTube);

    app.replay_pending_start_playback();

    assert!(rx.try_recv().is_err());
    assert!(app.pending_start_playback.is_none());
  }

  #[test]
  fn an_expired_playlist_does_not_swallow_a_fresh_resume() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:old".to_string()), None, None, None);
    app.pending_start_playback.as_mut().unwrap().pressed_at =
      Instant::now() - max_parked_start_age() - Duration::from_secs(1);

    app.park_start_playback(None, None, None, None);
    app.replay_pending_start_playback();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ReplayStartPlayback(request))
        if request.context_uri.is_none() && request.uris.is_none() && request.offset.is_none()
    ));
  }

  #[test]
  fn a_long_running_rebuild_keeps_a_parked_playlist_ahead_of_bare_resume() {
    // Only the hard limit can expire the request.
    if parked_start_window() >= max_parked_start_age() {
      return;
    }
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let wait = parked_start_window() + (max_parked_start_age() - parked_start_window()) / 2;
    app.park_start_playback(
      Some("spotify:playlist:waiting".to_string()),
      None,
      None,
      None,
    );
    app.pending_start_playback.as_mut().unwrap().pressed_at = Instant::now() - wait;
    app.note_native_rebuild_started(Instant::now() - wait);

    app.park_start_playback(None, None, None, None);
    app.exclude_recovery_time_from_parked_start(wait);
    app.replay_pending_start_playback();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ReplayStartPlayback(request))
        if request.context_uri.as_deref() == Some("spotify:playlist:waiting")
    ));
  }

  #[test]
  fn a_start_parked_for_a_whole_rebuild_still_replays() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    if let Some(pending) = app.pending_start_playback.as_mut() {
      pending.pressed_at = Instant::now() - crate::infra::player::player_build_timeout();
    }

    app.replay_pending_start_playback();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ReplayStartPlayback(..))
    ));
  }

  /// An outage outlives the limit whatever the chain credits back.
  #[test]
  fn a_retry_chain_longer_than_the_limit_expires_a_parked_start() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let chain = max_parked_start_age() + Duration::from_secs(1);
    app.pending_start_playback.as_mut().unwrap().pressed_at = Instant::now() - chain;

    app.exclude_recovery_time_from_parked_start(chain);
    app.replay_pending_start_playback();

    assert!(rx.try_recv().is_err());
    assert!(app.pending_start_playback.is_none());
    assert_eq!(
      app.status_message(),
      Some(crate::core::i18n::EN.status.app.native_request_expired)
    );
  }

  /// A credit never moves the press time.
  #[test]
  fn a_start_parked_mid_chain_credits_no_more_time_than_it_has_lived() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let pressed_at = app.pending_start_playback.as_ref().unwrap().pressed_at;

    app.exclude_recovery_time_from_parked_start(Duration::from_secs(3600));

    let pending = app.pending_start_playback.as_ref().unwrap();
    assert_eq!(pending.pressed_at, pressed_at);
    assert!(
      pending.recovery_credit <= Instant::now().saturating_duration_since(pending.pressed_at),
      "the credit must never exceed the request's own age"
    );
    app.replay_pending_start_playback();
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ReplayStartPlayback(..))
    ));
  }

  /// The handler-side check retires a replay the rate window delivered late.
  #[test]
  fn an_expired_replay_arriving_at_the_handler_is_retired() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let pressed_at = Instant::now() - max_parked_start_age() - Duration::from_secs(1);
    app.pending_start_playback.as_mut().unwrap().pressed_at = pressed_at;

    let request = StartPlaybackRequest {
      pressed_at,
      ..StartPlaybackRequest::pressed(None, None, None)
    };
    assert!(app.retire_expired_replay(&request));
    assert!(app.pending_start_playback.is_none());
    assert_eq!(
      app.status_message(),
      Some(crate::core::i18n::EN.status.app.native_request_expired)
    );
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_fresh_replay_arriving_at_the_handler_is_not_retired() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let request = app.pending_start_playback.clone().unwrap();

    assert!(!app.retire_expired_replay(&request));
    assert!(app.pending_start_playback.is_some());
    assert!(rx.try_recv().is_err());
  }

  /// Delivery credits a rebuild in flight exactly as parking does: the park
  /// would have let the replay wait out that rebuild, so its age check must
  /// too. The age sits halfway into the soft-window overrun — past it the
  /// hard limit would expire the request however much was credited. Only the
  /// soft window can be credited; past the hard limit nothing helps.
  #[test]
  fn a_rebuild_in_flight_covers_a_replay_delivered_past_the_soft_window() {
    if parked_start_window() >= max_parked_start_age() {
      return;
    }
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let age = parked_start_window() + (max_parked_start_age() - parked_start_window()) / 2;
    let excess = age - parked_start_window();
    app.pending_start_playback.as_mut().unwrap().pressed_at = Instant::now() - age;
    app.note_native_rebuild_started(Instant::now() - excess - Duration::from_secs(5));
    let carried = app.pending_start_playback.clone().unwrap();

    assert!(!app.retire_expired_replay(&carried));
    assert!(app.pending_start_playback.is_some());
    assert!(rx.try_recv().is_err());
  }

  /// The credit only covers an actually-running rebuild, never ages a replay
  /// past its window on its own.
  #[test]
  fn a_replay_past_the_soft_window_without_a_rebuild_is_retired() {
    if parked_start_window() >= max_parked_start_age() {
      return;
    }
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    let age = parked_start_window() + (max_parked_start_age() - parked_start_window()) / 2;
    app.pending_start_playback.as_mut().unwrap().pressed_at = Instant::now() - age;
    let carried = app.pending_start_playback.clone().unwrap();

    assert!(app.retire_expired_replay(&carried));
    assert!(app.pending_start_playback.is_none());
  }

  /// A replay whose parked request vanished (a pause cancelled it, a newer
  /// press superseded it) is dead: only a live, matching request may replay.
  #[test]
  fn a_replay_with_no_matching_parked_request_is_rejected() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.park_start_playback(Some("spotify:playlist:live".to_string()), None, None, None);
    let orphan = StartPlaybackRequest {
      pressed_at: app.pending_start_playback.as_ref().unwrap().pressed_at,
      ..StartPlaybackRequest::pressed(None, None, None)
    };

    assert!(app.retire_expired_replay(&orphan));
    assert!(
      app
        .pending_start_playback
        .as_ref()
        .is_some_and(|pending| pending.context_uri.as_deref() == Some("spotify:playlist:live")),
      "the unrelated parked request survives"
    );
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_parked_backend_sends_one_reacquire_request_per_rebuild() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    assert!(!app.reacquire_parked_backend());
    app.native_parked = true;

    assert!(app.reacquire_parked_backend());
    assert!(app.reacquire_parked_backend());

    let request = recovery_rx.try_recv().expect("one reacquire request");
    assert!(request.reacquire && request.restore_playback && !request.reselect_device);
    assert!(recovery_rx.try_recv().is_err());
    assert!(app.native_backend_pending);
    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some("Reconnecting native streaming…"));
  }

  #[test]
  fn a_bare_resume_arms_a_paused_snapshot_before_parking() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, _recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);
    app.last_track_id = Some("spotify:track:old".to_string());
    assert!(app
      .prepare_native_playback_recovery(42_000, false)
      .is_some());
    assert!(
      !app
        .native_playback_recovery
        .as_ref()
        .unwrap()
        .desired_playing
    );
    app.park_cancelled_native_recovery();

    assert!(app.park_start_if_recovery_needed(true, None, None, None, None));

    assert!(
      app
        .native_playback_recovery
        .as_ref()
        .unwrap()
        .desired_playing,
      "the play press must restore the paused snapshot as playing"
    );
    assert!(app.pending_start_playback.is_some());
  }

  #[test]
  fn a_rebuild_under_a_decoded_owner_is_refused_only_while_parked() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.native_parked = true;
    app.claim_decoded_sink(Source::Qobuz);

    assert!(!app.accept_rebuilt_native_backend());
    assert!(app.native_parked);

    app.release_decoded_sink_claim();
    assert!(app.accept_rebuilt_native_backend());
    assert!(!app.native_parked);

    // A decoded queue slot over a Spotify context parks nothing.
    app.claim_decoded_sink(Source::YouTube);
    assert!(app.accept_rebuilt_native_backend());
  }

  #[test]
  fn closing_the_io_channel_drops_the_app_recovery_sender() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    app.streaming_recovery_tx = Some(recovery_tx);

    app.close_io_channel();

    assert!(matches!(
      recovery_rx.try_recv(),
      Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
    ));
  }

  #[test]
  fn the_parked_device_row_restores_only_playback_the_parked_device_held() {
    use crate::core::app::test_support::{make_external_context, parked_native_app};
    let (mut app, _rx, mut recovery_rx) = parked_native_app();
    assert!(app.reacquire_parked_device());
    assert!(recovery_rx
      .try_recv()
      .is_ok_and(|request| request.reacquire));
    assert!(app.native_playback_recovery.is_some());

    // A phone took the playback while parked: the rebuild comes back idle.
    let (mut app, _rx, _recovery_rx) = parked_native_app();
    app.current_playback_context = Some(make_external_context());
    assert!(app.reacquire_parked_device());
    assert!(app.native_playback_recovery.is_none());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn fresh_native_activity_is_true_when_native_metadata_exists() {
    let mut app = App {
      native_track_info: Some(NativeTrackInfo::default()),
      ..Default::default()
    };

    assert!(app.has_fresh_native_activity());

    app.native_track_info = None;
    assert!(!app.has_fresh_native_activity());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn fresh_native_activity_is_true_when_native_is_playing() {
    let app = App {
      native_is_playing: Some(true),
      ..Default::default()
    };

    assert!(app.has_fresh_native_activity());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn fresh_native_activity_uses_recent_activation_window() {
    let mut app = App {
      last_device_activation: Some(Instant::now()),
      ..Default::default()
    };

    assert!(app.has_fresh_native_activity());

    app.last_device_activation = Some(Instant::now() - Duration::from_secs(6));

    assert!(!app.has_fresh_native_activity());
  }

  /// The polled "device is idle" answer is the only caller, and it cannot see a
  /// queued Spotify track: the queue starts it with a direct `player.load`, so
  /// the Web API reports the device idle over audible playback. Believing it
  /// drew a paused playbar over that audio, and re-drew it every poll after the
  /// user pressed play.
  #[cfg(feature = "streaming")]
  #[test]
  fn marking_the_device_available_keeps_the_queue_slots_play_state() {
    use crate::core::app::test_support::queue_track;
    use crate::infra::queue::QueueNowPlaying;

    let mut app = App {
      native_is_playing: Some(true),
      queue_now: Some(QueueNowPlaying::Spotify {
        track: queue_track(Some("spotify:track:queued"), "Queued"),
      }),
      ..Default::default()
    };

    app.mark_native_streaming_device_available("device".to_string(), "spotatui".to_string(), 70);

    assert_eq!(app.native_is_playing, Some(true));
    assert!(app.is_streaming_active);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_idle_poll_cannot_pause_the_playbar_just_after_native_audio_started() {
    let mut app = App {
      native_is_playing: Some(true),
      ..Default::default()
    };
    app.observe_native_position(40, true);
    app.mark_native_streaming_device_available("device".into(), "spotatui".into(), 70);
    assert_eq!(app.native_is_playing, Some(true));

    app.native_clock.as_mut().unwrap().at -= NATIVE_CLOCK_REACH + Duration::from_secs(1);
    app.mark_native_streaming_device_available("device".into(), "spotatui".into(), 70);
    assert_eq!(app.native_is_playing, Some(false));
  }

  /// Without a queue slot or recent audio the API's idle answer is trustworthy again.
  #[cfg(feature = "streaming")]
  #[test]
  fn marking_the_device_available_clears_the_play_state_without_a_queue_slot() {
    let mut app = App {
      native_is_playing: Some(true),
      ..Default::default()
    };

    app.mark_native_streaming_device_available("device".to_string(), "spotatui".to_string(), 70);

    assert_eq!(app.native_is_playing, Some(false));
  }

  #[test]
  fn a_handoff_is_marked_until_cleared() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    assert!(!app.native_handed_off());

    app.mark_native_handed_off();
    assert!(app.native_handed_off());

    app.clear_native_handoff();
    assert!(!app.native_handed_off());
  }

  #[test]
  fn only_the_first_sent_transfer_after_a_handoff_uses_up_the_resume() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    assert!(!app.native_handoff_resume_pending());

    app.mark_native_handed_off();
    // A transfer that could not be sent leaves the resume pending.
    assert!(app.native_handoff_resume_pending());
    assert!(app.native_handoff_resume_pending());

    app.mark_native_handoff_resume_sent();
    assert!(!app.native_handoff_resume_pending());
    assert!(app.native_handed_off());

    app.mark_native_handed_off();
    assert!(app.native_handoff_resume_pending());
  }
}
