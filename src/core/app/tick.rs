use super::*;

/// Grace window after the last tick before playback-position reads go stale.
const STALE_TICK_AFTER: Duration = Duration::from_secs(2);

// The window must cover at least two of the slowest allowed ticks, so one
// missed frame can never read as stale. The tick rate is bounded on every
// path (config load rejects out-of-range values, the settings screen clamps),
// and this assertion keeps the two constants coupled if either ever moves.
const _: () = assert!(
  STALE_TICK_AFTER.as_millis() >= 2 * crate::core::user_config::MAX_TICK_RATE_MILLISECONDS as u128
);

/// How long Spotify takes to report a change made on another device.
const REMOTE_SETTLE: Duration = Duration::from_secs(1);

/// Next poll: the interval, or just after the track ends if that is sooner.
fn playback_poll_after_ms(interval_ms: u128, ms_left_on_other_device: Option<u128>) -> u128 {
  ms_left_on_other_device
    .filter(|&left| left > 0)
    .map_or(interval_ms, |left| {
      interval_ms.min(left + REMOTE_SETTLE.as_millis())
    })
}

/// Whether the machine must stay awake. The audible player answers first: a
/// decoded source that owns the sink overrides the suspended librespot flag and
/// the stale Spotify context it left behind.
fn playing_for_keepawake(
  decoded: Option<bool>,
  native: Option<bool>,
  spotify: Option<bool>,
) -> bool {
  decoded.or(native).or(spotify).unwrap_or(false)
}

impl App {
  /// Milliseconds into the current track, or `None` when no tick has run for
  /// over [`STALE_TICK_AFTER`]. A frontend that stops driving
  /// `core::driver::Driver::tick` (or never starts) would otherwise show a
  /// silently frozen playbar; `None` is the loud version of that failure,
  /// rendered as an explicit stall by the playbar.
  pub fn playback_position_ms(&self) -> Option<u128> {
    (self.last_tick_at.elapsed() <= STALE_TICK_AFTER).then_some(self.song_progress_ms)
  }

  /// Poll [`REMOTE_SETTLE`] from now, after a Web API command.
  /// Its own deadline, so the regular and the track-end poll keep their timing.
  pub(crate) fn poll_playback_soon(&mut self) {
    self.command_poll_at = Some(Instant::now() + REMOTE_SETTLE);
  }

  /// When the poll after a Web API command is due, for tests outside `core::app`.
  #[cfg(test)]
  pub(crate) fn command_poll_at(&self) -> Option<Instant> {
    self.command_poll_at
  }

  fn poll_current_playback(&mut self) {
    // No Spotify session (free-source launch): the poll would hit the auth gate
    // and re-flash a "connect Spotify" status message every interval. Free
    // sources drive their own playback state, so skip the Spotify poll entirely.
    // A decoded source that owns the sink has paused Spotify: the poll would
    // only spend rate limit and pump time on a context nothing renders. A poll
    // already in flight releases the latch itself.
    if !self.spotify_connected
      || self.apple_music_owns_playback()
      || self.active_decoded_source()
      || self.is_fetching_current_playback
    {
      return;
    }

    // Another device sends no track-change events: poll once more at its track end.
    let interval_ms = self.user_config.behavior.playback_poll_seconds as u128 * 1000;
    let regular_due = self
      .instant_since_last_current_playback_poll
      .elapsed()
      .as_millis()
      >= interval_ms;
    let track_end_due = !self.is_streaming_active
      && self
        .track_end_poll_sample()
        .is_some_and(|(sampled_at, left_ms)| {
          let delay_ms = playback_poll_after_ms(interval_ms, Some(left_ms));
          delay_ms < interval_ms && sampled_at.elapsed().as_millis() >= delay_ms
        });
    let command_due = self.command_poll_at.is_some_and(|at| Instant::now() >= at);
    let due = regular_due || track_end_due || command_due;
    // Read a pushed handoff on the next tick, without advancing a pending
    // seek or spending the fallback poll after a command. Only this poll
    // clears the push: another `me/player` reader does not update `App`.
    #[cfg(feature = "spotify-session")]
    let due = if self.seek_ms.is_none() && !self.queue_owns_playback() {
      let pushed = crate::infra::spotify::session::current_observer()
        .is_some_and(|observer| observer.take_playback_change());
      due || pushed
    } else {
      due
    };
    if due {
      self.is_fetching_current_playback = true;
      if command_due {
        self.command_poll_at = None;
      }
      if track_end_due {
        self.spend_track_end_poll();
      }
      // Trigger the seek if the user has set a new position
      match self.seek_ms {
        Some(seek_ms) => self.apply_seek(seek_ms as u32),
        None => self.dispatch(IoEvent::GetCurrentPlayback),
      }
    }
  }

  pub fn update_on_tick(&mut self, elapsed: Duration) {
    self.last_tick_at = Instant::now();

    // Increment global animation tick (wraps after ~9.4 quintillion ticks, effectively never)
    self.view.animation_tick = self.view.animation_tick.wrapping_add(1);

    // Advance an adaptive-theme fade. Real elapsed time, not tick count, so
    // the fade speed is independent of the configured tick rates.
    #[cfg(feature = "art-decode")]
    if let Some(transition) = self.theme_transition.as_mut() {
      transition.advance(elapsed);
      let current = transition.current();
      if self.user_config.theme != current {
        self.user_config.theme = current;
        self.display_revisions.bump(DisplayDomain::Theme);
      }
      if transition.is_complete() {
        self.theme_transition = None;
        // A finished fade-out means the user's own theme is back in place.
        if let crate::core::cover_theme::CoverThemeState::Restoring { .. } = self.cover_theme_state
        {
          self.cover_theme_state = crate::core::cover_theme::CoverThemeState::Inactive;
        }
      }
    }

    // Periodic party sync: host broadcasts state about every 2 seconds.
    // Keep this before early-return paths so sync still happens during native-streaming fast paths.
    if *self.party_status() == PartyStatus::Hosting
      && self.last_party_sync_at.elapsed() >= Duration::from_secs(2)
    {
      self.last_party_sync_at = Instant::now();
      self.dispatch(IoEvent::SyncPlayback);
    }

    // Periodic friends refresh: re-fetch when the Friends screen is active, every 30 seconds.
    if self.get_current_route().id == RouteId::Friends
      && self.last_friends_refresh_at.elapsed() >= Duration::from_secs(30)
      && !self.friends_loading
      && self.user_config.behavior.sync_token.is_some()
    {
      self.last_friends_refresh_at = Instant::now();
      self.dispatch(IoEvent::GetFriends);
    }

    if let Some(expires_at) = self.status_message_expires_at {
      if Instant::now() >= expires_at {
        self.clear_status_message();
      }
    }

    // Must stay above the early returns further down this fn, or the backstop
    // would silently stop running during playback.
    self.expire_api_error();

    if let Some(frame) = self.view.liked_song_animation_frame {
      if frame > 0 {
        self.view.liked_song_animation_frame = Some(frame - 1);
      } else {
        self.view.liked_song_animation_frame = None;
      }
    }

    self.advance_lyrics_scroll(elapsed);

    // Load watchdog: a native load that produces no Playing/TrackChanged
    // event within the window means the session is a zombie (passes
    // `is_connected`, drops Spirc commands) — force recovery; the parked
    // request replays once the new session is up.
    #[cfg(feature = "streaming")]
    {
      const NATIVE_LOAD_WATCHDOG: Duration = Duration::from_secs(5);
      let restore_attempts = self
        .native_restore_pending
        .as_ref()
        .and_then(|attempt| {
          self
            .native_playback_recovery
            .as_ref()
            .filter(|snapshot| snapshot.generation == attempt.generation)
        })
        .map_or(0, |snapshot| snapshot.recovery_attempts.saturating_sub(1));
      let watchdog_window = NATIVE_LOAD_WATCHDOG.saturating_mul(
        u32::from(
          self
            .pending_start_playback
            .as_ref()
            .map_or(restore_attempts, |pending| pending.recovery_attempts),
        ) + 1,
      );
      let native_reconnecting = self
        .streaming_player
        .as_ref()
        .is_some_and(|player| player.is_recovering());
      if native_reconnecting {
        // A command accepted during the bounded fast-reconnect window is
        // intentionally deferred by StreamingPlayer. Start its response window
        // after the replacement Spirc exists, not while it is still connecting.
        if let Some(watchdog) = self.native_load_watchdog.as_mut() {
          *watchdog = Instant::now();
        }
      } else if self
        .native_load_watchdog
        .is_some_and(|armed| armed.elapsed() >= watchdog_window)
      {
        self.native_load_watchdog = None;
        const MAX_RECOVERY_ATTEMPTS: u8 = 2;
        if self.native_should_drive() {
          if let Some(pending) = self.pending_start_playback.as_mut() {
            if pending.recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
              self.pending_start_playback = None;
              self.set_status_message(self.strings().status.app.native_no_response, 8);
            } else {
              pending.recovery_attempts += 1;
              log::warn!(
                "no player event within {}s of native load; forcing recovery attempt {}",
                NATIVE_LOAD_WATCHDOG.as_secs(),
                pending.recovery_attempts
              );
              self.force_native_streaming_recovery(true);
            }
          } else if let Some(attempt) = self.native_restore_pending.clone() {
            let recovery_attempts = self
              .native_playback_recovery
              .as_ref()
              .filter(|snapshot| snapshot.generation == attempt.generation)
              .map_or(0, |snapshot| snapshot.recovery_attempts);
            if recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
              self.native_restore_pending = None;
              self.set_status_message(self.strings().status.app.native_restore_failed, 8);
            } else {
              log::warn!(
                "native restore generation {} produced no matching player event; forcing recovery attempt {}",
                attempt.generation,
                recovery_attempts + 1
              );
              self.force_native_streaming_recovery(true);
            }
          }
        }
      }
    }

    self.poll_current_playback();
    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(unused_variables))]
    let playing_now = self.user_config.behavior.keepawake_enabled
      && if self.apple_music_owns_playback() {
        self
          .apple_music
          .snapshot
          .as_ref()
          .is_some_and(|snapshot| snapshot.playing)
      } else {
        playing_for_keepawake(
          self.decoded_playing_state(),
          self.native_is_playing,
          self.current_playback_context.as_ref().map(|c| c.is_playing),
        )
      };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    self.keepawake.request(playing_now);

    self.discard_stale_api_seek();

    // Music's last reported position, advanced while it plays.
    if self.apple_music_owns_playback() {
      self.song_progress_ms = self.apple_music_position_ms() as u128;
      return;
    }
    if self.queue_owns_playback() || self.active_decoded_source() {
      return;
    }

    let polled_at = self.polled_progress_at.take();
    if let Some(CurrentPlaybackContext {
      item: Some(item),
      progress,
      is_playing,
      ..
    }) = &self.current_playback_context
    {
      // When native streaming is active, skip API-based progress calculation
      // The native player's PositionChanged events update song_progress_ms directly
      if self.is_streaming_active {
        let ms_since_poll = self
          .instant_since_last_current_playback_poll
          .elapsed()
          .as_millis();
        if ms_since_poll < 2000 {
          return; // Recent native update - don't overwrite
        }
        // No recent native update - fall through to API-based calculation as fallback
      }

      if self.api_seek_holds_progress() {
        return;
      }
      let seek_settles_at = self.api_seek_settles_at();

      let duration_ms = match item {
        PlayableItem::Track(track) => track.duration.num_milliseconds() as u128,
        PlayableItem::Episode(episode) => episode.duration.num_milliseconds() as u128,
        _ => return,
      };

      // A slow tick can use a real position once the seek has settled.
      // Keep the older zero fallback for polls within the original 300 ms window.
      if let Some(polled_at) = polled_at.filter(|at| {
        !self.is_streaming_active
          && seek_settles_at.is_none_or(|until| *at >= until)
          && (progress.is_some() || at.elapsed() < Duration::from_millis(300))
      }) {
        let polled_ms = progress
          .as_ref()
          .map(|p| p.num_milliseconds() as u128)
          .unwrap_or(0);
        self.song_progress_ms = if *is_playing {
          (polled_ms + polled_at.elapsed().as_millis()).min(duration_ms)
        } else {
          polled_ms
        };
      } else if *is_playing {
        // Smooth incremental updates between API polls
        let elapsed_ms = elapsed.as_millis();
        self.song_progress_ms = (self.song_progress_ms + elapsed_ms).min(duration_ms);
      }
      // When paused, keep song_progress_ms unchanged
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A 180 s track playing on another device, `progress_ms` in at the last poll.
  fn elsewhere_context(progress_ms: i64) -> CurrentPlaybackContext {
    let mut context = crate::core::app::test_support::make_external_context();
    context.is_playing = true;
    context.progress = Some(chrono::TimeDelta::milliseconds(progress_ms));
    context.item = Some(PlayableItem::Track(crate::core::test_helpers::full_track(
      "4uLU6hMCjMI75M1A2tKUQC",
      "Elsewhere",
    )));
    context
  }

  fn app_playing_elsewhere(
    progress_ms: i64,
    polled_ago: Duration,
  ) -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
    let polled_at = Instant::now() - polled_ago;
    app.set_polled_playback(elsewhere_context(progress_ms), polled_at);
    app.is_streaming_active = false;
    app.instant_since_last_current_playback_poll = polled_at;
    (app, rx)
  }

  #[test]
  fn the_next_poll_is_the_interval_or_the_track_end() {
    assert_eq!(playback_poll_after_ms(5_000, None), 5_000);
    assert_eq!(playback_poll_after_ms(5_000, Some(60_000)), 5_000);
    assert_eq!(playback_poll_after_ms(5_000, Some(2_000)), 3_000);
    // A track Spotify still reports at its end gets the regular interval.
    assert_eq!(playback_poll_after_ms(5_000, Some(0)), 5_000);
  }

  #[test]
  fn another_device_is_polled_at_the_configured_interval() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::from_millis(1_500));
    app.poll_current_playback();
    assert!(rx.try_recv().is_err(), "no 1 s poll for another device");

    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(5_100);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn another_device_is_polled_once_more_at_its_track_end() {
    // 2 s left: the extra poll comes 1 s after the end, before the 5 s one.
    let (mut app, rx) = app_playing_elsewhere(178_000, Duration::from_millis(2_500));
    app.poll_current_playback();
    assert!(rx.try_recv().is_err(), "the track has not ended yet");

    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(3_100);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_bound_resume_reanchors_the_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(178_000, Duration::from_millis(3_500));
    let mut paused = elsewhere_context(178_000);
    paused.is_playing = false;
    app.set_polled_playback(paused, app.instant_since_last_current_playback_poll);
    app.toggle_playback();
    let Ok(IoEvent::SpotifyControl(play)) = rx.try_recv() else {
      panic!("expected bound Play");
    };
    app.apply_spotify_control_result(&play);
    app.finish_spotify_control(&play);
    app.command_poll_at = None; // Exercise the track-end deadline alone.
    app.user_config.behavior.keepawake_enabled = false;
    app.update_on_tick(Duration::ZERO);
    assert!(app.polled_progress_at.is_none());
    app.poll_current_playback();
    assert!(rx.try_recv().is_err(), "the track has not ended yet");

    app.instant_since_last_current_playback_poll = Instant::now();
    *app.track_end_progress_at.as_mut().unwrap() -= Duration::from_millis(3_100);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn an_empty_poll_does_not_earn_a_second_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(179_500, Duration::from_millis(1_600));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));

    // Spotify answered 204: the stale context stays, only the poll time moves.
    app.is_fetching_current_playback = false;
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(1_600);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(rx.try_recv().is_err(), "back to the regular interval");
  }

  #[test]
  fn a_paused_device_gets_no_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(179_000, Duration::from_millis(2_100));
    let mut paused = elsewhere_context(179_000);
    paused.is_playing = false;
    app.current_playback_context = Some(paused);
    app.poll_current_playback();
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_spotify_progress_sample_survives_a_tick_under_a_decoded_owner() {
    let (mut app, _rx) = app_playing_elsewhere(100_000, Duration::from_secs(1));
    app.user_config.behavior.keepawake_enabled = false;
    app.claim_decoded_sink(Source::Local);
    app.song_progress_ms = 20_000;
    let mut paused = elsewhere_context(100_000);
    paused.is_playing = false;
    let sampled_at = Instant::now() - Duration::from_secs(1);
    app.apply_playback_poll(paused, sampled_at, sampled_at, None);

    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, 20_000);

    app.release_decoded_sink_claim();
    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, 100_000);
    assert!(app.polled_progress_at.is_none());
  }

  #[test]
  fn a_bound_play_resumes_from_the_paused_position_sample() {
    let (mut app, rx) = app_playing_elsewhere(10_000, Duration::ZERO);
    app.user_config.behavior.keepawake_enabled = false;
    let mut paused = elsewhere_context(10_000);
    paused.is_playing = false;
    let before_play = Instant::now() - Duration::from_millis(800);
    app.set_polled_playback(paused.clone(), before_play);
    app.update_on_tick(Duration::from_millis(800));
    assert_eq!(app.song_progress_ms, 10_000);

    app.song_progress_ms = 9_000;
    app.last_tick_at = before_play;
    app.set_polled_playback(paused, before_play);
    app.toggle_playback();
    let Ok(IoEvent::SpotifyControl(play)) = rx.try_recv() else {
      panic!("expected the bound Play");
    };
    assert!(play.enabled && app.spotify_control_is_current(&play));
    let resume_started = Instant::now();
    app.apply_spotify_control_result(&play);
    assert_eq!(app.song_progress_ms, 10_000);
    app.update_on_tick(Duration::from_millis(800));

    let after_play = app.song_progress_ms;
    let max_position = 10_000 + resume_started.elapsed().as_millis();
    assert!(
      (10_000..=max_position).contains(&after_play),
      "{after_play} ms"
    );
    app.update_on_tick(Duration::from_millis(50));
    assert_eq!(app.song_progress_ms, after_play + 50);
  }

  #[test]
  fn a_bound_pause_without_polled_progress_freezes_the_displayed_position() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::ZERO);
    app.user_config.behavior.keepawake_enabled = false;
    app.update_on_tick(Duration::ZERO);
    let displayed_ms = app.song_progress_ms;

    let mut polled = elsewhere_context(0);
    polled.progress = None;
    let received_at = Instant::now();
    app.apply_playback_poll(polled, received_at, received_at, None);
    app.toggle_playback();
    let Ok(IoEvent::SpotifyControl(pause)) = rx.try_recv() else {
      panic!("expected the bound Pause");
    };
    assert!(!pause.enabled && app.spotify_control_is_current(&pause));

    let min_position = displayed_ms + app.last_tick_at.elapsed().as_millis();
    app.apply_spotify_control_result(&pause);
    let paused_ms = app.song_progress_ms;
    let max_position = displayed_ms + app.last_tick_at.elapsed().as_millis();
    assert!(
      (min_position..=max_position).contains(&paused_ms),
      "{paused_ms} ms"
    );

    app.update_on_tick(Duration::from_millis(250));
    assert_eq!(app.song_progress_ms, paused_ms);
  }

  #[test]
  fn native_streaming_gets_no_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(179_000, Duration::from_millis(2_100));
    app.is_streaming_active = true;
    app.poll_current_playback();
    assert!(
      rx.try_recv().is_err(),
      "native track changes arrive as events"
    );
  }

  #[test]
  fn the_next_track_earns_its_own_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(179_500, Duration::from_millis(1_600));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));

    // The poll brought a new state near its end: Spotify's timestamp moved.
    app.is_fetching_current_playback = false;
    let mut next = elsewhere_context(179_500);
    next.timestamp += chrono::TimeDelta::seconds(180);
    app.current_playback_context = Some(next);
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(1_600);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  /// Let `by` pass for both poll deadlines.
  fn let_time_pass(app: &mut App, by: Duration) {
    app.instant_since_last_current_playback_poll -= by;
    if let Some(at) = app.command_poll_at.as_mut() {
      *at -= by;
    }
  }

  #[test]
  fn a_command_never_delays_a_poll_that_is_already_due() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::from_secs(10));
    app.poll_playback_soon();
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_second_command_moves_the_poll_to_a_second_after_it() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::ZERO);
    app.poll_playback_soon();
    let_time_pass(&mut app, Duration::from_millis(500));
    app.poll_playback_soon();

    let_time_pass(&mut app, Duration::from_millis(600));
    app.poll_current_playback();
    assert!(
      rx.try_recv().is_err(),
      "1.1 s after the first, 0.6 s after the second"
    );

    let_time_pass(&mut app, Duration::from_millis(500));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_web_api_command_polls_a_second_later() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::ZERO);
    app.poll_playback_soon();
    app.poll_current_playback();
    assert!(
      rx.try_recv().is_err(),
      "Spotify needs a moment to report it"
    );

    let_time_pass(&mut app, Duration::from_millis(1_100));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_command_during_a_poll_in_flight_still_polls_after_it() {
    let (mut app, rx) = app_playing_elsewhere(60_000, Duration::ZERO);
    app.is_fetching_current_playback = true;
    app.poll_playback_soon();

    // The poll in flight answers with the state from before the command.
    app.is_fetching_current_playback = false;
    let_time_pass(&mut app, Duration::from_millis(1_100));
    app.instant_since_last_current_playback_poll = Instant::now();
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_podcast_episode_on_another_device_gets_its_track_end_poll() {
    let (mut app, rx) = app_playing_elsewhere(0, Duration::from_millis(2_500));
    let mut episode = elsewhere_context(2_398_000);
    episode.item = Some(PlayableItem::Episode(
      crate::infra::media_metadata::tests::episode(),
    ));
    app.current_playback_context = Some(episode);
    app.poll_current_playback();
    assert!(rx.try_recv().is_err(), "the episode has not ended yet");

    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(3_100);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn an_item_without_a_duration_gets_the_regular_interval() {
    let (mut app, rx) = app_playing_elsewhere(0, Duration::from_millis(3_100));
    let mut unknown = elsewhere_context(0);
    unknown.item = Some(PlayableItem::Unknown(serde_json::json!({})));
    app.current_playback_context = Some(unknown);
    app.poll_current_playback();
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_command_poll_before_the_track_end_poll_keeps_it() {
    let (mut app, rx) = app_playing_elsewhere(177_000, Duration::ZERO);
    let state = elsewhere_context(177_000);
    app.current_playback_context = Some(state.clone());
    app.poll_playback_soon();
    let_time_pass(&mut app, Duration::from_millis(1_100));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));

    // Same timestamp, 2 s left: the track-end poll is still owed.
    app.is_fetching_current_playback = false;
    let mut near_end = state;
    near_end.progress = Some(chrono::TimeDelta::milliseconds(178_000));
    app.current_playback_context = Some(near_end);
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(3_100);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn a_command_early_in_the_track_keeps_its_end_poll() {
    // Volume, shuffle and repeat leave Spotify's timestamp alone: the follow-up
    // poll brings back the same state, so the timestamp must stay fixed here.
    let (mut app, rx) = app_playing_elsewhere(120_000, Duration::ZERO);
    let state = elsewhere_context(120_000);
    app.current_playback_context = Some(state.clone());
    app.poll_playback_soon();
    let_time_pass(&mut app, Duration::from_millis(1_100));
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));

    // The follow-up poll answered: same timestamp, 2 s left.
    app.is_fetching_current_playback = false;
    let mut near_end = state;
    near_end.progress = Some(chrono::TimeDelta::milliseconds(178_000));
    app.current_playback_context = Some(near_end);
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_millis(3_100);
    app.track_end_progress_at = Some(app.instant_since_last_current_playback_poll);
    app.poll_current_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
  }

  #[test]
  fn poll_current_playback_skips_when_spotify_disconnected() {
    let (tx, rx) = channel();
    // No Spotify session (free-source launch): spotify_connected == false.
    let mut app = App::new(tx, UserConfig::new(), None);
    assert!(!app.spotify_connected);
    // Force the poll interval to have elapsed so only the connection gate matters.
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_secs(10);

    app.poll_current_playback();

    // Nothing dispatched: no per-tick "connect Spotify" auth-spam for free sources.
    assert!(rx.try_recv().is_err());
    assert!(!app.is_fetching_current_playback);
  }

  #[test]
  fn playback_position_goes_stale_without_ticks_and_recovers_on_one() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.song_progress_ms = 1234;
    assert_eq!(app.playback_position_ms(), Some(1234));

    // A frontend that stops ticking: the position must read as stale rather
    // than freeze at its last value.
    app.last_tick_at = Instant::now() - Duration::from_secs(3);
    assert_eq!(app.playback_position_ms(), None);

    app.update_on_tick(Duration::from_millis(500));
    assert!(app.playback_position_ms().is_some());
  }

  #[test]
  fn a_resync_after_a_remote_poll_counts_the_time_since_the_poll() {
    let (mut app, _rx) = app_playing_elsewhere(60_000, Duration::from_millis(100));
    app.user_config.behavior.keepawake_enabled = false;
    app.update_on_tick(Duration::from_millis(250));
    assert!(
      (60_100..60_300).contains(&app.song_progress_ms),
      "{}",
      app.song_progress_ms
    );
  }

  #[test]
  fn a_slow_first_tick_consumes_a_new_remote_progress_snapshot() {
    let tick_elapsed = Duration::from_millis(500);
    let (mut app, _rx) = app_playing_elsewhere(10_000, Duration::from_millis(400));
    app.user_config.behavior.keepawake_enabled = false;
    app.song_progress_ms = 170_000;

    let polled_at = app.instant_since_last_current_playback_poll;
    let expected_min = 10_000 + polled_at.elapsed().as_millis();
    app.update_on_tick(tick_elapsed);
    let expected_max = 10_000 + polled_at.elapsed().as_millis();
    assert!((expected_min..=expected_max).contains(&app.song_progress_ms));

    // A retry can reset the poll timer without publishing another position.
    let progress = app.song_progress_ms;
    app.instant_since_last_current_playback_poll = Instant::now();
    app.update_on_tick(tick_elapsed);
    assert_eq!(app.song_progress_ms, progress + 500);
  }

  #[test]
  fn a_slow_tick_without_polled_progress_advances_the_displayed_position() {
    let (mut app, _rx) = app_playing_elsewhere(60_000, Duration::ZERO);
    app.user_config.behavior.keepawake_enabled = false;
    app.song_progress_ms = 60_000;

    let mut polled = elsewhere_context(0);
    polled.progress = None;
    let received_at = Instant::now() - Duration::from_millis(400);
    app.instant_since_last_current_playback_poll = received_at;
    app.apply_playback_poll(polled, received_at, received_at, None);
    app.update_on_tick(Duration::from_millis(500));

    assert_eq!(app.song_progress_ms, 60_500);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_decoded_owner_does_not_spend_a_native_load_watchdog_attempt() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
    app.native_load_watchdog = Some(Instant::now() - Duration::from_secs(60));
    app.claim_decoded_sink(Source::YouTube);

    app.update_on_tick(Duration::from_millis(500));

    let pending = app.pending_start_playback.as_ref().expect("still parked");
    assert_eq!(pending.recovery_attempts, 0);
    assert!(app.native_load_watchdog.is_none());
  }

  #[test]
  fn a_live_error_survives_a_tick() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.handle_error(anyhow!("boom"));

    app.update_on_tick(Duration::from_millis(500));

    assert_eq!(app.api_error, "boom");
    assert_eq!(app.get_current_route().id, RouteId::Error);
  }

  #[test]
  fn an_expired_error_is_retired_by_the_tick_and_handed_to_the_status_bar() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.handle_error(anyhow!("boom"));
    app.api_error_expires_at = Some(Instant::now() - Duration::from_secs(1));

    app.update_on_tick(Duration::from_millis(500));

    assert!(app.api_error.is_empty());
    assert!(app.api_error_expires_at.is_none());
    assert_ne!(app.get_current_route().id, RouteId::Error);
    assert_eq!(app.status_message.as_deref(), Some("boom"));
    assert!(app.status_message_is_error);
  }

  // The load-bearing case for a frontend that never dismisses: a buried error
  // frame must not survive the expiry, or it resurfaces later rendering an
  // error page with nothing on it. It expires silently, because a toast about
  // a minute-old failure on a screen the user already left is noise.
  #[test]
  fn expiring_an_error_removes_an_error_route_left_under_another_screen() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.handle_error(anyhow!("boom"));
    app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
    app.api_error_expires_at = Some(Instant::now() - Duration::from_secs(1));

    app.update_on_tick(Duration::from_millis(500));

    assert!(app.api_error.is_empty());
    assert_eq!(app.get_current_route().id, RouteId::SelectedDevice);
    assert!(app.status_message.is_none());

    app.pop_navigation_stack();
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn poll_current_playback_dispatches_when_spotify_connected() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    assert!(app.spotify_connected);
    app.instant_since_last_current_playback_poll = Instant::now() - Duration::from_secs(10);

    app.poll_current_playback();

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
    assert!(app.is_fetching_current_playback);
  }

  #[test]
  fn a_paused_decoded_source_overrides_the_suspended_spotify_state() {
    // A handoff that only pauses librespot (a queue slot) can leave both the
    // native flag and the context it left behind reading as playing.
    assert!(!playing_for_keepawake(Some(false), Some(true), Some(true)));
  }

  #[test]
  fn a_playing_decoded_source_keeps_the_machine_awake() {
    assert!(playing_for_keepawake(Some(true), Some(false), Some(false)));
  }

  #[test]
  fn without_a_decoded_owner_the_native_flag_decides() {
    assert!(playing_for_keepawake(None, Some(true), Some(false)));
    assert!(!playing_for_keepawake(None, Some(false), Some(true)));
  }

  #[test]
  fn without_a_decoded_owner_or_a_native_flag_spotify_decides() {
    assert!(playing_for_keepawake(None, None, Some(true)));
    assert!(!playing_for_keepawake(None, None, Some(false)));
  }

  #[test]
  fn nothing_playing_lets_the_machine_sleep() {
    assert!(!playing_for_keepawake(None, None, None));
  }
}
