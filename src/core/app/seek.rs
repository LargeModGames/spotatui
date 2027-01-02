use super::*;

/// How long to ignore position updates after a seek (ms)
/// This prevents the UI from jumping back to old positions while the seek completes
pub const SEEK_POSITION_IGNORE_MS: u128 = 500;

const API_SEEK_THROTTLE: Duration = Duration::from_millis(200);
const API_SEEK_SETTLE: Duration = Duration::from_millis(SEEK_POSITION_IGNORE_MS as u64);
#[cfg(feature = "streaming")]
const NATIVE_SEEK_THROTTLE: Duration = Duration::from_millis(50);

#[cfg(feature = "streaming")]
#[derive(Clone, Copy)]
pub(super) enum PendingNativeSeek {
  Direct(u32),
  Queue(u32),
  DispatchedToQueue { request_id: u64, position_ms: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SourceSeek {
  Position(u32),
  #[cfg(feature = "audio-decode-queue")]
  DecodedQueue {
    fetch_id: u64,
    position_ms: u32,
  },
}

impl SourceSeek {
  fn into_event(self) -> IoEvent {
    match self {
      Self::Position(position_ms) => IoEvent::Seek(position_ms),
      #[cfg(feature = "audio-decode-queue")]
      Self::DecodedQueue {
        fetch_id,
        position_ms,
      } => IoEvent::DecodedQueueSeek {
        fetch_id,
        position_ms,
      },
    }
  }
}

pub(super) struct ApiSeek {
  request: Arc<SpotifySeekRequest>,
  at: Instant,
  state: ApiSeekState,
}

enum ApiSeekState {
  Debouncing,
  InFlight,
  Settling(Instant),
}

impl App {
  pub(super) fn apply_seek(&mut self, seek_ms: u32) {
    // The audible track's duration decides between a seek and a skip; a
    // decoded owner seeks through its own latch and gets nothing here.
    let Some(duration_ms) = self.playing_duration_ms() else {
      return;
    };

    let command = if seek_ms < duration_ms {
      SpotifySeekCommand::Position(seek_ms)
    } else {
      SpotifySeekCommand::NextTrack
    };
    if let Some(target) = self.spotify_seek_target() {
      self.queue_api_seek(target, command, seek_ms);
    } else {
      let event = match command {
        #[cfg(feature = "streaming")]
        SpotifySeekCommand::Position(position_ms) if self.queue_now_is_spotify() => {
          self.dispatch_spotify_queue_seek(position_ms);
          return;
        }
        SpotifySeekCommand::Position(position_ms) => IoEvent::Seek(position_ms),
        SpotifySeekCommand::NextTrack => IoEvent::NextTrack,
      };
      self.try_dispatch(event);
    }
  }

  #[cfg(feature = "streaming")]
  fn dispatch_spotify_queue_seek(&mut self, position_ms: u32) {
    self.spotify_queue_seek_sequence = self.spotify_queue_seek_sequence.wrapping_add(1);
    let request_id = self.spotify_queue_seek_sequence;
    if self.try_dispatch(IoEvent::SpotifyQueueSeek {
      generation: self.spotify_queue_slot_generation,
      request_id,
      position_ms,
    }) {
      self.last_native_seek = Some(Instant::now());
      self.pending_native_seek = Some(PendingNativeSeek::DispatchedToQueue {
        request_id,
        position_ms,
      });
    }
  }

  /// The length of the Spotify item that plays, or `None` under another owner.
  pub(super) fn playing_duration_ms(&self) -> Option<u32> {
    match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => {
        Some(track.duration.num_milliseconds() as u32)
      }
      PlayingItem::Spotify(PlayableItem::Episode(episode)) => {
        Some(episode.duration.num_milliseconds() as u32)
      }
      PlayingItem::QueuedSpotify(track) => {
        Some(u32::try_from(track.duration_ms).unwrap_or(u32::MAX))
      }
      PlayingItem::Spotify(_) | PlayingItem::NotSpotify | PlayingItem::Nothing => None,
    }
  }

  pub fn seek_forwards(&mut self) {
    if self.apple_music_owns_playback() {
      self.seek_to(
        self
          .apple_music_position_ms()
          .saturating_add(self.user_config.behavior.seek_milliseconds),
      );
      return;
    }
    info!(
      "seeking forwards by {} ms",
      self.user_config.behavior.seek_milliseconds
    );
    // A decoded source owns the session: seek relative to *its* live position,
    // never from the stale/foreign Spotify progress. The source player clamps
    // to the track duration internally, so no upper clamp is needed (and we
    // must not read the stale Spotify context duration). Radio has no position
    // (not seekable): stop there instead of repositioning the paused Spotify
    // player underneath it.
    if self.active_decoded_source() {
      if let Some(pos) = self.active_source_position_ms() {
        let new_progress = (pos as u32).saturating_add(self.user_config.behavior.seek_milliseconds);
        self.song_progress_ms = new_progress as u128;
        self.seek_ms = None;
        self.dispatch_decoded_seek(new_progress);
      }
      return;
    }
    if let Some(duration_ms) = self.playing_duration_ms() {
      let new_progress = self
        .spotify_seek_position_ms()
        .saturating_add(self.user_config.behavior.seek_milliseconds)
        .min(duration_ms);
      self.seek_spotify(new_progress);
    }
  }

  pub fn seek_backwards(&mut self) {
    if self.apple_music_owns_playback() {
      self.seek_to(
        self
          .apple_music_position_ms()
          .saturating_sub(self.user_config.behavior.seek_milliseconds),
      );
      return;
    }
    info!(
      "seeking backwards by {} ms",
      self.user_config.behavior.seek_milliseconds
    );
    // A decoded source owns the session: seek relative to *its* live position,
    // never from the stale/foreign Spotify progress. Radio has no position (not
    // seekable): stop there instead of repositioning the paused Spotify player
    // underneath it.
    if self.active_decoded_source() {
      if let Some(pos) = self.active_source_position_ms() {
        let new_progress = (pos as u32).saturating_sub(self.user_config.behavior.seek_milliseconds);
        self.song_progress_ms = new_progress as u128;
        self.seek_ms = None;
        self.dispatch_decoded_seek(new_progress);
      }
      return;
    }
    let new_progress = self
      .spotify_seek_position_ms()
      .saturating_sub(self.user_config.behavior.seek_milliseconds);
    self.seek_spotify(new_progress);
  }

  /// Seek to an absolute position within the current track (e.g. from clicking or
  /// dragging on the playbar progress line). The target is clamped to the track
  /// duration. Mirrors the dispatch logic of [`Self::seek_forwards`].
  pub fn seek_to(&mut self, position_ms: u32) {
    if self.apple_music_owns_playback() {
      self.seek_apple_music(position_ms);
      return;
    }
    // A decoded source owns the session: seek it to the absolute target directly
    // (the source player clamps to the track duration internally). Never read
    // the stale Spotify context duration for a source. Radio has no position
    // (not seekable): stop there instead of repositioning the paused Spotify
    // player underneath it.
    if self.active_decoded_source() {
      if self.active_source_position_ms().is_some() {
        // Decoded `.seek()` can re-decode forward for many codecs, so a mouse
        // drag must not dispatch one seek per drag event; coalesce to the last
        // target with the same throttle-and-flush pattern as the other backends.
        self.queue_source_seek(position_ms);
      }
      return;
    }
    if let Some(duration_ms) = self.playing_duration_ms() {
      self.seek_spotify(position_ms.min(duration_ms));
    }
  }

  fn spotify_seek_position_ms(&self) -> u32 {
    #[cfg(feature = "streaming")]
    if self.queue_now_is_spotify() {
      if let Some(
        PendingNativeSeek::Queue(position)
        | PendingNativeSeek::DispatchedToQueue {
          position_ms: position,
          ..
        },
      ) = self.pending_native_seek
      {
        return position;
      }
    }
    self.seek_ms.unwrap_or(self.song_progress_ms) as u32
  }

  fn seek_spotify(&mut self, position_ms: u32) {
    self.seek_ms = None;
    #[cfg(feature = "streaming")]
    if self.queue_now_is_spotify() || self.is_native_streaming_active_for_playback() {
      let queue_slot = self.queue_now_is_spotify();
      if !queue_slot {
        self.song_progress_ms = position_ms as u128;
      }
      if self.streaming_player.is_none()
        || self
          .last_native_seek
          .is_none_or(|at| at.elapsed() >= NATIVE_SEEK_THROTTLE)
      {
        self.execute_native_seek(position_ms);
      } else {
        self.pending_native_seek = Some(if queue_slot {
          PendingNativeSeek::Queue(position_ms)
        } else {
          PendingNativeSeek::Direct(position_ms)
        });
      }
      return;
    }
    if self.native_parked_here() {
      self.refuse_parked_gesture();
      return;
    }
    self.apply_seek(position_ms);
  }

  fn decoded_source_seek(&self, position_ms: u32) -> SourceSeek {
    #[cfg(feature = "audio-decode-queue")]
    if let Some(QueueNowPlaying::Decoded(slot)) = self.queue_now.as_ref() {
      return SourceSeek::DecodedQueue {
        fetch_id: slot.fetch_id,
        position_ms,
      };
    }
    SourceSeek::Position(position_ms)
  }

  pub(crate) fn dispatch_decoded_seek(&mut self, position_ms: u32) {
    self.dispatch(self.decoded_source_seek(position_ms).into_event());
  }

  /// Queue a decoded-source (local/Subsonic/YouTube) seek with throttling
  fn queue_source_seek(&mut self, position_ms: u32) {
    // Always update UI immediately
    self.song_progress_ms = position_ms as u128;
    self.seek_ms = None;

    const SOURCE_SEEK_THROTTLE_MS: u128 = 50;
    let should_seek_now = self
      .last_source_seek
      .is_none_or(|t| t.elapsed().as_millis() >= SOURCE_SEEK_THROTTLE_MS);

    let seek = self.decoded_source_seek(position_ms);
    if should_seek_now {
      self.execute_source_seek(seek);
    } else {
      // Queue the seek - will be flushed by tick loop or next seek
      self.pending_source_seek = Some(seek);
    }
  }

  /// Dispatch the source seek and reset its throttle.
  pub(super) fn execute_source_seek(&mut self, seek: SourceSeek) {
    self.pending_source_seek = None;
    self.last_source_seek = Some(Instant::now());
    self.dispatch(seek.into_event());
  }

  /// Flush any pending decoded-source seek (called from tick loop)
  pub fn flush_pending_source_seek(&mut self) {
    // Queued for a decoded owner; once that owner is gone the value would
    // reach whoever holds the sink now.
    if self.apple_music_owns_playback() {
      self.flush_apple_music_seek();
      return;
    }
    if self.pending_source_seek.is_some() && !self.active_decoded_source() {
      self.pending_source_seek = None;
      return;
    }
    if let Some(seek) = self.pending_source_seek {
      const SOURCE_SEEK_THROTTLE_MS: u128 = 50;
      let should_flush = self
        .last_source_seek
        .is_none_or(|t| t.elapsed().as_millis() >= SOURCE_SEEK_THROTTLE_MS);

      if should_flush {
        self.execute_source_seek(seek);
      }
    }
  }

  /// The request's identity travels with it even after it leaves the App.
  fn queue_api_seek(
    &mut self,
    target: SpotifySeekTarget,
    command: SpotifySeekCommand,
    position_ms: u32,
  ) {
    self.discard_stale_api_seek();
    self.seek_ms = None;
    self.song_progress_ms = position_ms as u128;
    self.polled_progress_at = None;
    self.track_end_progress_at = None;
    let now = Instant::now();
    let should_seek_now = self
      .api_seek
      .as_ref()
      .is_none_or(|seek| now.duration_since(seek.at) >= API_SEEK_THROTTLE);
    let request = Arc::new(SpotifySeekRequest { target, command });
    if should_seek_now && !self.try_dispatch(IoEvent::SpotifySeek(Arc::clone(&request))) {
      self.api_seek = None;
      return;
    }
    self.api_seek = Some(ApiSeek {
      request,
      at: now,
      state: if should_seek_now {
        ApiSeekState::InFlight
      } else {
        ApiSeekState::Debouncing
      },
    });
  }

  pub(crate) fn spotify_seek_request_is_current(&self, request: &Arc<SpotifySeekRequest>) -> bool {
    self
      .api_seek
      .as_ref()
      .is_some_and(|seek| Arc::ptr_eq(&seek.request, request))
      && self.spotify_seek_is_current(&request.target)
  }

  pub(super) fn discard_stale_api_seek(&mut self) {
    if self
      .api_seek
      .as_ref()
      .is_some_and(|seek| !self.spotify_seek_is_current(&seek.request.target))
    {
      self.api_seek = None;
    }
  }

  /// Only the current seek may end its wait for the playback command.
  pub(crate) fn finish_spotify_seek(
    &mut self,
    request: &Arc<SpotifySeekRequest>,
    applied_at: Option<Instant>,
  ) {
    let Some(seek) = self
      .api_seek
      .as_mut()
      .filter(|seek| Arc::ptr_eq(&seek.request, request))
    else {
      return;
    };
    if let Some(applied_at) = applied_at {
      seek.state = ApiSeekState::Settling(applied_at);
    } else {
      self.api_seek = None;
    }
    self.poll_playback_soon();
  }

  pub(crate) fn apply_playback_poll(
    &mut self,
    context: CurrentPlaybackContext,
    requested_at: Instant,
    received_at: Instant,
    playback_id: Option<String>,
  ) {
    self.spotify_playback_id = playback_id;
    self.set_polled_playback(context, received_at);
    // A poll can outlive the seek or arrive while the seek waits in the pump.
    let suppress_progress = self.api_seek.as_ref().is_some_and(|seek| match seek.state {
      ApiSeekState::Debouncing | ApiSeekState::InFlight => true,
      // Connect snapshots the position before it awaits item metadata.
      ApiSeekState::Settling(applied_at) => requested_at < applied_at + API_SEEK_SETTLE,
    });
    if suppress_progress {
      self.polled_progress_at = None;
      self.track_end_progress_at = None;
    }
    #[cfg(feature = "soloist")]
    self.overlay_soloist_snapshot(SoloistSnapshotSource::Poll { suppress_progress });
  }

  pub(super) fn api_seek_settles_at(&self) -> Option<Instant> {
    match self.api_seek.as_ref()?.state {
      ApiSeekState::Settling(at) => Some(at + API_SEEK_SETTLE),
      ApiSeekState::Debouncing | ApiSeekState::InFlight => None,
    }
  }

  pub(super) fn api_seek_holds_progress(&self) -> bool {
    self.api_seek.is_some()
      && self
        .api_seek_settles_at()
        .is_none_or(|until| Instant::now() < until)
  }

  /// Flush a debounced seek only while its original item and device are current.
  pub fn flush_pending_api_seek(&mut self) {
    self.discard_stale_api_seek();
    if let Some(seek) = self.api_seek.as_mut().filter(|seek| {
      matches!(seek.state, ApiSeekState::Debouncing) && seek.at.elapsed() >= API_SEEK_THROTTLE
    }) {
      seek.state = ApiSeekState::InFlight;
      seek.at = Instant::now();
      let request = Arc::clone(&seek.request);
      if !self.try_dispatch(IoEvent::SpotifySeek(request)) {
        self.api_seek = None;
        self.poll_playback_soon();
      }
    }
  }

  /// Queue-slot seeks run behind the slot's load on the serial pump.
  #[cfg(feature = "streaming")]
  fn execute_native_seek(&mut self, position_ms: u32) {
    self.pending_native_seek = None;
    if self.queue_now_is_spotify() {
      if self.streaming_player.is_none() {
        self.refuse_parked_gesture();
      } else {
        self.dispatch_spotify_queue_seek(position_ms);
      }
    } else {
      self.seek_native_player(position_ms);
    }
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn apply_spotify_queue_seek(
    &mut self,
    position_ms: u32,
    generation: u64,
    request_id: u64,
  ) {
    if self.playback_owner() != PlaybackOwner::Queue
      || self.spotify_queue_slot_generation() != Some(generation)
    {
      return;
    }
    if matches!(self.pending_native_seek, Some(PendingNativeSeek::DispatchedToQueue { request_id: pending, .. }) if pending == request_id)
    {
      self.pending_native_seek = None;
    }
    if !self.seek_native_player(position_ms) {
      self.refuse_parked_gesture();
    }
  }

  #[cfg(feature = "streaming")]
  fn seek_native_player(&mut self, position_ms: u32) -> bool {
    let Some(player) = &self.streaming_player else {
      return false;
    };
    if !player.seek(position_ms) {
      return false;
    }
    self.song_progress_ms = position_ms as u128;
    self.record_native_seek(position_ms);

    // Notify MPRIS clients that position jumped
    #[cfg(all(feature = "mpris", target_os = "linux"))]
    if let Some(ref mpris) = self.mpris_manager {
      mpris.emit_seeked(position_ms as u64);
    }
    true
  }

  /// Flush any pending native seek (called from tick loop)
  #[cfg(feature = "streaming")]
  pub fn flush_pending_native_seek(&mut self) {
    let Some(seek) = self.pending_native_seek else {
      return;
    };
    let queue_slot = self.queue_now_is_spotify();
    let position = match seek {
      PendingNativeSeek::Direct(position) if !queue_slot && self.native_should_drive() => position,
      PendingNativeSeek::Queue(position) if queue_slot => position,
      PendingNativeSeek::DispatchedToQueue { .. } if queue_slot => return,
      _ => {
        self.pending_native_seek = None;
        return;
      }
    };
    if self
      .last_native_seek
      .is_none_or(|at| at.elapsed() >= NATIVE_SEEK_THROTTLE)
    {
      self.execute_native_seek(position);
    }
  }
}

#[cfg(test)]
mod remote_seek_tests {
  use super::*;
  use crate::core::test_helpers::playing_with_art;

  const TRACK_ID: &str = "0000000000000000000001";

  fn context(track_id: &str) -> CurrentPlaybackContext {
    playing_with_art(track_id, "https://example.com/cover")
  }

  fn app_with_debounced_seek(position_ms: u32) -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.current_playback_context = Some(context(TRACK_ID));
    app.seek_to(5_000);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(request))
      if matches!(request.command, SpotifySeekCommand::Position(5_000))));
    app.seek_to(position_ms);
    assert!(rx.try_recv().is_err());
    app.api_seek.as_mut().unwrap().at -= API_SEEK_THROTTLE;
    (app, rx)
  }

  #[test]
  fn a_debounced_remote_seek_does_not_move_the_next_track() {
    // A seek to the old track's end would have dispatched a skip on flush.
    for position in [45_000, 180_000] {
      let (mut app, rx) = app_with_debounced_seek(position);
      app.current_playback_context = Some(context("0000000000000000000002"));

      app.flush_pending_api_seek();

      assert!(rx.try_recv().is_err());
      assert!(app.api_seek.is_none());
    }
  }

  #[test]
  fn a_debounced_remote_seek_does_not_follow_playback_to_another_device() {
    let (mut app, rx) = app_with_debounced_seek(45_000);
    let mut context = context(TRACK_ID);
    context.device.id = Some("another-device".to_string());
    app.set_polled_playback(context, Instant::now());

    app.flush_pending_api_seek();

    assert!(rx.try_recv().is_err());
    assert!(app.api_seek.is_none());
  }

  #[test]
  fn a_debounced_remote_seek_survives_a_fresh_poll_of_the_same_track() {
    let (mut app, rx) = app_with_debounced_seek(45_000);
    app.set_polled_playback(context(TRACK_ID), Instant::now());

    app.flush_pending_api_seek();

    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(request))
      if matches!(request.command, SpotifySeekCommand::Position(45_000))));
  }

  #[test]
  fn a_skip_cancels_a_debounced_remote_seek_before_the_next_poll() {
    let (mut app, rx) = app_with_debounced_seek(45_000);

    app.next_track();
    app.flush_pending_api_seek();

    assert!(matches!(rx.try_recv(), Ok(IoEvent::NextTrack)));
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_bound_pause_preserves_a_debounced_seek_target() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.last_tick_at = Instant::now() - Duration::from_millis(250);
    app.toggle_playback();
    let Ok(IoEvent::SpotifyControl(pause)) = rx.try_recv() else {
      panic!("expected the bound Pause");
    };

    app.apply_spotify_control_result(&pause);
    app.finish_spotify_control(&pause);

    assert_eq!(
      app.spotify_control_state(SpotifyControl::Playing),
      Some(false)
    );
    assert_eq!(app.song_progress_ms, 60_000);
    assert!(app.api_seek_holds_progress());
  }

  #[test]
  fn a_remote_previous_discards_the_waiting_drag_position() {
    let (mut app, rx) = app_with_debounced_seek(45_000);

    app.previous_track();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::PreviousTrack)));
    app.flush_pending_api_seek();

    assert!(rx.try_recv().is_err(), "the drag overwrote Previous");
  }

  #[test]
  fn a_new_drag_supersedes_a_sent_seek_even_before_the_new_seek_flushes() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.current_playback_context = Some(context(TRACK_ID));
    app.seek_to(5_000);
    let Ok(IoEvent::SpotifySeek(first)) = rx.try_recv() else {
      panic!("expected the first seek");
    };
    assert!(app.spotify_seek_request_is_current(&first));

    app.seek_to(45_000);

    assert!(rx.try_recv().is_err());
    assert!(!app.spotify_seek_request_is_current(&first));
    app.finish_spotify_seek(&first, Some(Instant::now()));
    app.api_seek.as_mut().unwrap().at -= API_SEEK_THROTTLE;
    app.flush_pending_api_seek();
    let Ok(IoEvent::SpotifySeek(latest)) = rx.try_recv() else {
      panic!("expected the last seek");
    };
    assert!(app.spotify_seek_request_is_current(&latest));
    assert!(matches!(
      latest.command,
      SpotifySeekCommand::Position(45_000)
    ));
  }

  #[test]
  fn a_seek_to_end_survives_a_poll_of_the_same_occurrence_only() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let now = Instant::now();
    let mut playing = context(TRACK_ID);
    app.apply_playback_poll(playing.clone(), now, now, Some("first".into()));
    app.seek_to(180_000);
    let Ok(IoEvent::SpotifySeek(skip)) = rx.try_recv() else {
      panic!("expected the seek-based skip");
    };
    assert!(matches!(skip.command, SpotifySeekCommand::NextTrack));
    assert_eq!(skip.expected_playback_id(), Some("first"));

    playing.timestamp += chrono::TimeDelta::seconds(1);
    app.apply_playback_poll(playing.clone(), now, now, Some("first".into()));
    assert!(app.spotify_seek_request_is_current(&skip));
    app.apply_playback_poll(playing, now, now, Some("second".into()));
    assert!(!app.spotify_seek_request_is_current(&skip));
  }

  #[test]
  fn a_position_seek_survives_only_the_play_occurrence_it_targeted() {
    for position_ms in [0, 30_000] {
      let (tx, rx) = channel();
      let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      let now = Instant::now();
      let mut playing = context(TRACK_ID);
      app.apply_playback_poll(playing.clone(), now, now, Some("first".into()));
      app.seek_to(position_ms);
      let IoEvent::SpotifySeek(seek) = rx.try_recv().unwrap() else {
        panic!("expected a position seek");
      };
      assert_eq!(seek.expected_playback_id(), Some("first"));

      playing.timestamp += chrono::TimeDelta::seconds(1);
      app.apply_playback_poll(playing.clone(), now, now, Some("first".into()));
      assert!(app.spotify_seek_request_is_current(&seek));
      app.apply_playback_poll(playing, now, now, Some("second".into()));
      assert!(!app.spotify_seek_request_is_current(&seek));
    }
  }

  #[test]
  fn queuing_a_seek_invalidates_the_old_track_end_sample() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let now = Instant::now();
    let mut playing = context(TRACK_ID);
    playing.is_playing = true;
    playing.progress = Some(chrono::TimeDelta::milliseconds(179_500));
    app.apply_playback_poll(playing.clone(), now, now, None);
    assert_eq!(app.track_end_poll_sample(), Some((now, 500)));

    app.seek_to(30_000);
    assert!(app.track_end_poll_sample().is_none());

    let IoEvent::SpotifySeek(seek) = rx.try_recv().unwrap() else {
      panic!("expected a position seek");
    };
    app.finish_spotify_seek(&seek, Some(now));
    playing.progress = Some(chrono::TimeDelta::milliseconds(30_000));
    let fresh_at = now + API_SEEK_SETTLE;
    app.apply_playback_poll(playing, fresh_at, fresh_at, None);
    assert_eq!(app.track_end_poll_sample(), Some((fresh_at, 150_000)));
  }

  #[test]
  fn a_remote_seek_to_the_end_still_throttles_followup_input() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.current_playback_context = Some(context(TRACK_ID));

    app.seek_to(180_000);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(request))
      if matches!(request.command, SpotifySeekCommand::NextTrack)));
    app.seek_to(180_000);

    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_progress_sample_received_during_a_seek_does_not_rewind_after_it_settles() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.flush_pending_api_seek();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(request))
      if matches!(request.command, SpotifySeekCommand::Position(60_000))));
    app.user_config.behavior.keepawake_enabled = false;
    let now = Instant::now();
    app.api_seek.as_mut().unwrap().state = ApiSeekState::Settling(now - Duration::from_millis(550));
    let received_at = now - Duration::from_millis(100);
    let mut context = context(TRACK_ID);
    context.progress = Some(chrono::TimeDelta::milliseconds(10_000));
    app.instant_since_last_current_playback_poll = received_at;
    app.set_polled_playback(context, received_at);

    app.update_on_tick(Duration::from_millis(250));

    assert_eq!(app.song_progress_ms, 60_250);
  }

  #[test]
  fn the_playbar_holds_the_seek_target_while_debouncing_and_in_flight() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.user_config.behavior.keepawake_enabled = false;
    let elapsed = Duration::from_millis(500);

    app.update_on_tick(elapsed);
    assert_eq!(app.song_progress_ms, 60_000);

    app.flush_pending_api_seek();
    let Ok(IoEvent::SpotifySeek(request)) = rx.try_recv() else {
      panic!("expected the debounced seek to go in flight");
    };
    assert!(matches!(
      request.command,
      SpotifySeekCommand::Position(60_000)
    ));
    app.update_on_tick(elapsed);
    assert_eq!(app.song_progress_ms, 60_000);

    app.finish_spotify_seek(&request, Some(Instant::now() - API_SEEK_SETTLE));
    app.update_on_tick(elapsed);
    assert_eq!(app.song_progress_ms, 60_500);
  }

  #[test]
  fn a_late_pre_seek_poll_does_not_rewind_the_playbar() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.flush_pending_api_seek();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(request))
      if matches!(request.command, SpotifySeekCommand::Position(60_000))));
    app.user_config.behavior.keepawake_enabled = false;
    let received_at = Instant::now();
    let seek_at = received_at - Duration::from_millis(600);
    app.api_seek.as_mut().unwrap().state = ApiSeekState::Settling(seek_at);
    let mut stale = context(TRACK_ID);
    stale.progress = Some(chrono::TimeDelta::milliseconds(10_000));
    app.apply_playback_poll(stale, seek_at - Duration::from_millis(1), received_at, None);

    app.update_on_tick(Duration::from_millis(250));

    assert_eq!(app.song_progress_ms, 60_250);

    let mut fresh = context(TRACK_ID);
    fresh.is_playing = false;
    fresh.progress = Some(chrono::TimeDelta::milliseconds(61_000));
    app.apply_playback_poll(fresh, received_at, received_at, None);
    app.update_on_tick(Duration::from_millis(250));

    assert_eq!(app.song_progress_ms, 61_000);
  }

  #[test]
  fn a_poll_started_during_seek_settling_cannot_drive_progress_or_the_end_poll() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.flush_pending_api_seek();
    let Ok(IoEvent::SpotifySeek(request)) = rx.try_recv() else {
      panic!("expected the debounced seek");
    };
    app.user_config.behavior.keepawake_enabled = false;
    let received_at = Instant::now();
    let applied_at = received_at - API_SEEK_SETTLE - Duration::from_millis(100);
    app.finish_spotify_seek(&request, Some(applied_at));
    let mut stale = context(TRACK_ID);
    stale.progress = Some(chrono::TimeDelta::milliseconds(179_500));
    stale.shuffle_state = true;
    app.apply_playback_poll(
      stale,
      applied_at + Duration::from_millis(100),
      received_at,
      None,
    );

    assert!(app.track_end_poll_sample().is_none());
    assert_eq!(
      app.spotify_control_state(SpotifyControl::Shuffle),
      Some(true)
    );
    app.update_on_tick(Duration::ZERO);
    assert_eq!(app.song_progress_ms, 60_000);

    let mut fresh = context(TRACK_ID);
    fresh.progress = Some(chrono::TimeDelta::milliseconds(61_000));
    fresh.is_playing = false;
    app.apply_playback_poll(fresh, received_at, received_at, None);

    assert_eq!(app.track_end_progress_at, Some(received_at));
    app.update_on_tick(Duration::ZERO);
    assert_eq!(app.song_progress_ms, 61_000);
  }

  #[test]
  fn a_poll_started_while_a_seek_was_deferred_stays_stale_after_it_lands() {
    let (mut app, rx) = app_with_debounced_seek(60_000);
    app.flush_pending_api_seek();
    let Ok(IoEvent::SpotifySeek(request)) = rx.try_recv() else {
      panic!("expected the latest seek");
    };
    app.user_config.behavior.keepawake_enabled = false;
    let received_at = Instant::now();
    app.api_seek.as_mut().unwrap().at = received_at - Duration::from_secs(2);
    let requested_at = received_at - Duration::from_secs(1);
    let mut stale = context(TRACK_ID);
    stale.is_playing = false;
    stale.progress = Some(chrono::TimeDelta::milliseconds(10_000));

    app.apply_playback_poll(stale.clone(), requested_at, received_at, None);
    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, 60_000);

    let applied_at = received_at - Duration::from_millis(600);
    app.finish_spotify_seek(&request, Some(applied_at));
    app.apply_playback_poll(stale, requested_at, received_at, None);
    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, 60_000);

    let mut fresh = context(TRACK_ID);
    fresh.is_playing = false;
    fresh.progress = Some(chrono::TimeDelta::milliseconds(61_000));
    app.apply_playback_poll(fresh, received_at, received_at, None);
    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, 61_000);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_api_seek_queued_under_spotify_is_dropped_once_the_queue_slot_owns_playback() {
    let (mut app, rx) = app_with_debounced_seek(5_000);
    app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Spotify {
      track: crate::core::app::test_support::queue_track(Some("spotify:track:queued"), "Queued"),
    });

    app.flush_pending_api_seek();

    assert!(app.api_seek.is_none());
    assert!(rx.try_recv().is_err());
  }
}

#[cfg(all(test, feature = "streaming"))]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  #[test]
  fn a_seek_on_the_parked_device_sends_no_web_api_seek() {
    let (mut app, rx, _recovery_rx) = parked_native_app();

    app.seek_to(30_000);

    assert!(rx.try_recv().is_err());
    assert!(app.seek_ms.is_none());
    assert_eq!(app.status_message(), Some("Press play to resume Spotify"));
  }

  fn app_with_spotify_queue_slot() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.publish_spotify_queue_slot(queue_track(Some("spotify:track:queued"), "Queued"));
    (app, rx)
  }

  #[test]
  fn a_parked_spotify_queue_seek_leaves_the_playbar_at_its_current_position() {
    let (mut app, rx) = app_with_spotify_queue_slot();
    app.seed_native_parked();
    app.song_progress_ms = 200;
    app.last_native_seek = Some(Instant::now());

    app.seek_to(500);

    assert_eq!(app.song_progress_ms, 200);
    assert_eq!(app.status_message(), Some("Press play to resume Spotify"));
    assert!(app.pending_native_seek.is_none());
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_source_seek_is_dropped_without_a_decoded_owner() {
    let (mut app, rx) = app_with_spotify_queue_slot();
    app.pending_source_seek = Some(SourceSeek::Position(5_000));

    app.flush_pending_source_seek();

    assert!(app.pending_source_seek.is_none());
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_throttled_spotify_queue_seek_is_refused_if_the_player_leaves() {
    let (mut app, rx) = app_with_spotify_queue_slot();
    app.anchor_native_position(100, false);
    app.song_progress_ms = 100;
    app.pending_native_seek = Some(PendingNativeSeek::Queue(500));
    app.last_native_seek = Some(Instant::now() - NATIVE_SEEK_THROTTLE);
    app.native_backend_pending = true;

    assert_eq!(app.native_position_ms(Instant::now()), Some(100));
    app.flush_pending_native_seek();

    assert_eq!(app.song_progress_ms, 100);
    assert_eq!(app.status_message(), Some("Reconnecting native streaming…"));
    assert!(app.pending_native_seek.is_none());
    assert!(rx.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_dispatched_spotify_queue_seek_keeps_its_target_until_the_pump_handles_it() {
    use crate::infra::queue::dispatch::route_queue_event;

    let (mut app, rx) = app_with_spotify_queue_slot();
    app.anchor_native_position(100, false);
    app.song_progress_ms = 100;
    app.apply_seek(500);
    let seek = rx.try_recv().unwrap();

    app.flush_pending_native_seek();

    assert!(rx.try_recv().is_err(), "the seek was already sent");
    assert_eq!(app.spotify_seek_position_ms(), 500);
    assert_eq!(app.native_position_ms(Instant::now()), Some(100));

    let app = Arc::new(tokio::sync::Mutex::new(app));
    assert!(route_queue_event(&app, &seek).await);

    let app = app.lock().await;
    assert_eq!(app.spotify_seek_position_ms(), 100);
    assert_eq!(app.song_progress_ms, 100);
  }

  #[tokio::test]
  async fn a_spotify_queue_seek_only_clears_its_own_pending_target() {
    use crate::infra::queue::dispatch::route_queue_event;

    let (mut app, rx) = app_with_spotify_queue_slot();
    let mut track = queue_track(Some("spotify:track:queued"), "Queued");
    track.duration_ms = 180_000;
    app.publish_spotify_queue_slot(track);
    for position in [10_000, 20_000, 10_000] {
      app.apply_seek(position);
    }
    let app = Arc::new(tokio::sync::Mutex::new(app));
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    {
      let mut guard = app.lock().await;
      // Simulate the playbar reflecting the second seek while the third waits.
      guard.song_progress_ms = 20_000;
      assert_eq!(guard.spotify_seek_position_ms(), 10_000);
    }
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert!(app.lock().await.pending_native_seek.is_none());
  }

  #[tokio::test]
  async fn replaying_a_playing_spotify_slot_preserves_its_queued_seek() {
    use crate::infra::queue::dispatch::route_queue_event;

    let (mut app, rx) = app_with_spotify_queue_slot();
    app.seed_native_parked();
    app.apply_seek(500);
    let seek = rx.try_recv().unwrap();
    let app = Arc::new(tokio::sync::Mutex::new(app));

    // Exercise the replay's playing path without a player or a recovery worker.
    assert!(route_queue_event(&app, &IoEvent::ReplayPublishedSpotifyQueueSlot).await);
    assert_eq!(app.lock().await.spotify_seek_position_ms(), 500);
    assert!(route_queue_event(&app, &seek).await);
    let guard = app.lock().await;
    assert!(guard.pending_native_seek.is_none());
    assert_eq!(guard.status_message(), Some("Press play to resume Spotify"));
  }

  #[tokio::test]
  async fn a_queued_seek_cannot_reach_a_replacement_slot_with_the_same_uri() {
    use crate::infra::queue::dispatch::route_queue_event;

    let (mut app, rx) = app_with_spotify_queue_slot();
    app.apply_seek(500);
    let stale = rx.try_recv().unwrap();
    app.publish_spotify_queue_slot(queue_track(Some("spotify:track:queued"), "Queued again"));
    app.apply_seek(500);
    let current = rx.try_recv().unwrap();
    let app = Arc::new(tokio::sync::Mutex::new(app));

    assert!(route_queue_event(&app, &stale).await);
    {
      let guard = app.lock().await;
      assert_eq!(guard.spotify_seek_position_ms(), 500);
      assert!(
        guard.status_message().is_none(),
        "the stale event tried to seek"
      );
    }

    assert!(route_queue_event(&app, &current).await);
    let guard = app.lock().await;
    assert!(guard.pending_native_seek.is_none());
    assert_eq!(guard.status_message(), Some("Press play to resume Spotify"));
  }

  #[test]
  fn apply_seek_under_a_spotify_queue_slot_uses_the_slot_track_duration() {
    let (mut app, rx) = app_with_spotify_queue_slot();
    // The slot supplies the track even without a suspended context.
    app.apply_seek(500);
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::SpotifyQueueSeek {
        position_ms: 500,
        ..
      })
    ));

    app.current_playback_context = Some(playing_track_context(full_track("ctx", "Context")));

    // Past the slot track's 1000 ms but inside the suspended context's track.
    app.apply_seek(2_000);

    assert!(matches!(rx.try_recv(), Ok(IoEvent::NextTrack)));
  }
}
