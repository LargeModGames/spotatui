use super::*;

/// Debounce window for coalescing hot-path runtime-state saves (volume,
/// shuffle) into one disk write, and the retry delay after a failed save.
const STATE_SAVE_DEBOUNCE_MS: u64 = 500;

/// Ungated copy of the `radio:` scheme: favoriting persists stations in
/// builds without the radio player too.
const RADIO_URI_PREFIX: &str = "radio:";

/// The trimmed stream URL behind a `radio:` URI.
fn radio_stream_url(uri: &str) -> Option<&str> {
  uri
    .strip_prefix(RADIO_URI_PREFIX)
    .map(str::trim)
    .filter(|url| !url.is_empty())
}

impl App {
  /// Snapshot the currently-playing non-Spotify session for persistence, or
  /// `None` when Spotify (or nothing) owns playback. Reads the live position and
  /// pause state straight from whichever source's player is active, mirroring
  /// the source-ownership order the runner tick uses. Spotify playback is not
  /// persisted here — its resume is handled by `startup_behavior` device logic.
  /// The resume point (`resume_index`, `resume_position_ms`) recorded when the
  /// active decoded context was suspended under the native queue, or `None` when
  /// no decoded context is suspended. Only one context is ever active, so this
  /// unambiguously describes it.
  #[cfg(feature = "audio-decode-queue")]
  fn suspended_resume(&self) -> Option<(Option<usize>, u64)> {
    match self.queue_suspended.as_ref()? {
      #[cfg(feature = "local-files")]
      crate::core::queue::SuspendedContext::Local {
        resume_index,
        resume_position_ms,
      } => Some((*resume_index, *resume_position_ms)),
      #[cfg(feature = "subsonic")]
      crate::core::queue::SuspendedContext::Subsonic {
        resume_index,
        resume_position_ms,
      } => Some((*resume_index, *resume_position_ms)),
      #[cfg(feature = "qobuz")]
      crate::core::queue::SuspendedContext::Qobuz {
        resume_index,
        resume_position_ms,
      } => Some((*resume_index, *resume_position_ms)),
      #[cfg(feature = "youtube")]
      crate::core::queue::SuspendedContext::YouTube {
        resume_index,
        resume_position_ms,
      } => Some((*resume_index, *resume_position_ms)),
      #[allow(unreachable_patterns)]
      _ => None,
    }
  }

  pub fn current_persisted_playback(
    &self,
  ) -> Option<crate::core::persisted_playback::PersistedPlayback> {
    if !self.has_persistable_playback() {
      return None;
    }
    #[cfg(feature = "audio-decode")]
    use crate::core::persisted_playback::PersistedPlayback;
    #[cfg(feature = "youtube")]
    if let Some(s) = self.youtube_playback.as_ref() {
      // While suspended under the queue, the context's player is playing a
      // *queued* track, so read the resume point from `queue_suspended` instead
      // of the (repurposed) live player. A `None` resume_index means the context
      // was exhausted — don't persist it (the queue itself still persists).
      match self.suspended_resume() {
        Some((Some(index), position_ms)) => {
          return Some(PersistedPlayback::YouTube {
            tracks: s.tracks.clone(),
            index,
            position_ms,
            paused: false,
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
        Some((None, _)) => {}
        None => {
          let (index, point) = s.restore_point();
          return Some(PersistedPlayback::YouTube {
            tracks: s.tracks.clone(),
            index,
            position_ms: point.position_ms,
            paused: point.paused,
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
      }
    }
    #[cfg(feature = "subsonic")]
    if let Some(s) = self.subsonic_playback.as_ref() {
      match self.suspended_resume() {
        Some((Some(index), position_ms)) => {
          return Some(PersistedPlayback::Subsonic {
            tracks: s.tracks.clone(),
            index,
            position_ms,
            paused: false,
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
        Some((None, _)) => {}
        None => {
          return Some(PersistedPlayback::Subsonic {
            tracks: s.tracks.clone(),
            index: s.index,
            position_ms: s.player.position().as_millis() as u64,
            paused: s.player.is_paused(),
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
      }
    }
    #[cfg(feature = "qobuz")]
    if let Some(s) = self.qobuz_playback.as_ref() {
      match self.suspended_resume() {
        Some((Some(index), position_ms)) => {
          return Some(PersistedPlayback::Qobuz {
            tracks: s.tracks.clone(),
            index,
            position_ms,
            paused: false,
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
        Some((None, _)) => {}
        None => {
          return Some(PersistedPlayback::Qobuz {
            tracks: s.tracks.clone(),
            index: s.index,
            position_ms: s.player.position().as_millis() as u64,
            paused: s.player.is_paused(),
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
      }
    }
    #[cfg(feature = "local-files")]
    if let Some(s) = self.local_playback.as_ref() {
      match self.suspended_resume() {
        Some((Some(index), position_ms)) => {
          return Some(PersistedPlayback::Local {
            queue: s.queue.clone(),
            index,
            position_ms,
            paused: false,
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
        Some((None, _)) => {}
        None => {
          return Some(PersistedPlayback::Local {
            queue: s.queue.clone(),
            index: s.index,
            position_ms: s.player.position().as_millis() as u64,
            paused: s.player.is_paused(),
            repeat: self.decoded_repeat,
            shuffle_on: self.decoded_shuffle,
            shuffle: s.shuffle_backup.clone(),
          });
        }
      }
    }
    #[cfg(feature = "internet-radio")]
    if let Some(s) = self.radio_playback.as_ref() {
      return Some(PersistedPlayback::Radio {
        station: s.station.clone(),
        paused: s.player.is_paused(),
      });
    }
    None
  }

  /// Snapshot the full session to persist: the active non-Spotify playback (if
  /// any) plus the native queue. Returns `None` only when there is nothing to
  /// save (no active source *and* an empty queue), so the caller clears the
  /// session file — preserving the existing Some→None clear semantics.
  pub fn current_persisted_session(
    &self,
  ) -> Option<crate::core::persisted_playback::PersistedSession> {
    let playback = self.current_persisted_playback();
    let queue_now_track = self.queue_now_track();
    if playback.is_none() && self.native_queue.is_empty() && queue_now_track.is_none() {
      return None;
    }
    let queue = crate::core::persisted_playback::SessionQueue {
      current: queue_now_track.cloned(),
      waiting: Arc::clone(&self.native_queue),
      resume: if playback.is_none() {
        self.spotify_queue_checkpoint()
      } else {
        None
      },
    };
    Some(crate::core::persisted_playback::PersistedSession { playback, queue })
  }

  pub(super) fn spotify_queue_checkpoint(
    &self,
  ) -> Option<crate::core::persisted_playback::SpotifyQueueResume> {
    if !self.queue_owns_playback() {
      // The deferred player has not registered yet, or this launch cannot resume the song.
      return self.pending_queue_resume.clone();
    }
    #[cfg(feature = "streaming")]
    {
      use crate::core::queue::SuspendedContext;
      if !self.queue_now_is_spotify() {
        return None;
      }
      if let Some(resume) = &self.loading_queue_resume {
        return Some(resume.clone());
      }
      // After the guard gave up, the clock belongs to a song that is not in the slot.
      if self.native_unavailable_halt.is_some() || self.queue_guard_gave_up() {
        return None;
      }
      let (context_uri, resume_track_uri) = match &self.queue_suspended {
        // A client-side shuffle generation is process-local. Use its saved
        // fallback, just as when that generation is retired during recovery.
        Some(
          SuspendedContext::Spotify {
            context_uri,
            resume_track_uri,
          }
          | SuspendedContext::SpotifyShuffled {
            context_uri,
            resume_track_uri,
            ..
          },
        ) => (context_uri.clone(), resume_track_uri.clone()),
        None => (None, None),
        #[allow(unreachable_patterns)]
        _ => return None,
      };
      Some(crate::core::persisted_playback::SpotifyQueueResume {
        account: self.native_account.clone(),
        position_ms: self
          .native_position_ms(Instant::now())
          .unwrap_or_else(|| u32::try_from(self.song_progress_ms).unwrap_or(u32::MAX)),
        paused: !self.queue_slot_desired_playing,
        context_uri,
        resume_track_uri,
      })
    }
    #[cfg(not(feature = "streaming"))]
    {
      None
    }
  }

  /// Cheap presence check for `current_persisted_session`: same decision
  /// logic, no snapshot allocation. Lets the tick loop skip building the
  /// snapshot (which may clone decoded context tracks) unless a save is due.
  pub fn has_persistable_session(&self) -> bool {
    self.has_persistable_playback()
      || !self.native_queue.is_empty()
      || self.queue_now_track().is_some()
  }

  fn has_persistable_playback(&self) -> bool {
    // Mirrors `current_persisted_playback`: a decoded context suspended past
    // its end (resume_index == None) does not persist.
    #[cfg(feature = "audio-decode-queue")]
    {
      let context_resumable = !matches!(self.suspended_resume(), Some((None, _)));
      #[cfg(feature = "youtube")]
      if self.youtube_playback.is_some() && context_resumable {
        return true;
      }
      #[cfg(feature = "subsonic")]
      if self.subsonic_playback.is_some() && context_resumable {
        return true;
      }
      #[cfg(feature = "qobuz")]
      if self.qobuz_playback.is_some() && context_resumable {
        return true;
      }
      #[cfg(feature = "local-files")]
      if self.local_playback.is_some() && context_resumable {
        return true;
      }
    }
    #[cfg(feature = "internet-radio")]
    {
      self.radio_playback.is_some()
    }
    #[cfg(not(feature = "internet-radio"))]
    {
      false
    }
  }

  /// Schedule a debounced state save. Hot paths (volume, shuffle) call this
  /// instead of `save_runtime_state()` so a held key doesn't pay
  /// disk + YAML work on every auto-repeat; the save lands once, shortly
  /// after the last change.
  pub fn schedule_state_save(&mut self, patch: PersistedRuntimeState) {
    if patch.is_empty() {
      return;
    }
    self.pending_state_save_patch.merge_patch(&patch);
    self.state_save_due = Some(Instant::now() + Duration::from_millis(STATE_SAVE_DEBOUNCE_MS));
  }

  /// The Spotify Connect device playback goes to by default.
  pub fn saved_spotify_device_id(&self) -> Option<String> {
    self.runtime_state.spotify_device_id.clone()
  }

  pub fn remember_spotify_device(&mut self, device_id: &str) {
    let patch = PersistedRuntimeState::spotify_device_id(device_id);
    if let Some(device_id) = patch.spotify_device_id.clone() {
      self.runtime_state.spotify_device_id = Some(device_id);
      self.schedule_state_save(patch);
    }
  }

  pub fn save_runtime_state(&self, patch: &PersistedRuntimeState) -> anyhow::Result<()> {
    self.save_runtime_state_with_lock(patch, true)
  }

  fn save_runtime_state_with_lock(
    &self,
    patch: &PersistedRuntimeState,
    wait_for_lock: bool,
  ) -> anyhow::Result<()> {
    if patch.is_empty() {
      return Ok(());
    }
    let path = match &self.state_path {
      Some(path) => path.clone(),
      None => crate::core::state::default_state_path()?,
    };
    crate::core::state::save_with_lock(&path, patch, wait_for_lock)
  }

  pub(super) fn save_removed_pinned_playlist(&self, uri: &str) -> anyhow::Result<()> {
    let path = match &self.state_path {
      Some(path) => path.clone(),
      None => crate::core::state::default_state_path()?,
    };
    crate::core::state::save_removing_pinned_playlist(&path, uri)
  }

  pub(super) fn save_pruned_playlist_pins(
    &self,
    uris: &[String],
    account: &str,
  ) -> anyhow::Result<()> {
    let path = match &self.state_path {
      Some(path) => path.clone(),
      None => crate::core::state::default_state_path()?,
    };
    crate::core::state::save_removing_pinned_playlists(&path, uris, Some(account))
  }

  fn save_removed_radio_station(&self, url: &str) -> anyhow::Result<()> {
    let path = match &self.state_path {
      Some(path) => path.clone(),
      None => crate::core::state::default_state_path()?,
    };
    crate::core::state::save_removing_radio_station(&path, url)
  }

  pub fn add_radio_station(
    &mut self,
    name: impl AsRef<str>,
    url: impl AsRef<str>,
  ) -> anyhow::Result<RadioStationAddOutcome> {
    if self.is_configured_radio_station_url(url.as_ref()) {
      return Ok(RadioStationAddOutcome::AlreadyExists);
    }
    let before_len = self.runtime_state.radio_stations.len();
    let outcome = self.runtime_state.add_radio_station(name, url)?;
    if outcome == RadioStationAddOutcome::Added {
      let Some(station) = self.runtime_state.radio_stations.get(before_len).cloned() else {
        // `Added` promises the station was appended at `before_len`; if it is
        // not there, don't report success for a station that was never saved.
        self.runtime_state.radio_stations.truncate(before_len);
        return Err(anyhow!(self.strings().status.app.radio_position_missing));
      };
      if let Err(error) = self.save_runtime_state(&PersistedRuntimeState::radio_station(station)) {
        self.runtime_state.radio_stations.truncate(before_len);
        return Err(error);
      }
    }
    Ok(outcome)
  }

  pub fn is_configured_radio_station_url(&self, url: &str) -> bool {
    let url = url.trim();
    self.is_config_owned_radio_station_url(url) && !self.is_state_owned_radio_station_url(url)
  }

  pub fn is_config_owned_radio_station_url(&self, url: &str) -> bool {
    let url = url.trim();
    !url.is_empty()
      && self
        .user_config
        .behavior
        .radio_stations
        .iter()
        .any(|station| station.url.trim() == url)
  }

  pub fn is_state_owned_radio_station_url(&self, url: &str) -> bool {
    let url = url.trim();
    !url.is_empty()
      && self
        .runtime_state
        .radio_stations
        .iter()
        .any(|station| station.url.trim() == url)
  }

  pub fn remove_radio_station_by_url(
    &mut self,
    url: impl AsRef<str>,
  ) -> anyhow::Result<Option<RadioStationConfig>> {
    let url = url.as_ref().trim().to_string();
    let Some(index) = self
      .runtime_state
      .radio_stations
      .iter()
      .position(|station| station.url.trim() == url)
    else {
      return Ok(None);
    };
    let removed = self.runtime_state.remove_radio_station_by_url(&url)?;
    if let Err(error) = self.save_removed_radio_station(&url) {
      if let Some(removed) = removed {
        self.runtime_state.radio_stations.insert(index, removed);
      }
      return Err(error);
    }
    Ok(removed)
  }

  fn add_station_to_sidebar(&mut self, mut station: TrackInfo, name: String, url: &str) {
    let uri = format!("{}{url}", RADIO_URI_PREFIX);
    if self
      .radio_stations
      .iter()
      .any(|existing| existing.uri.as_deref() == Some(uri.as_str()))
    {
      return;
    }

    station.name = name;
    station.uri = Some(uri);
    self.radio_stations.push(station);
    self.display_revisions.bump(DisplayDomain::Library);
    if self.view.selected_playlist_index.is_none() {
      self.view.selected_playlist_index = Some(0);
    }
  }

  /// Favorite one radio station: persist it and mirror it into the sidebar.
  pub(crate) fn favorite_radio_station(&mut self, station: TrackInfo) {
    let Some(url) = station.uri.as_deref().and_then(radio_stream_url) else {
      self.set_status_message(self.strings().status.app.radio_no_url.to_string(), 4);
      return;
    };

    let trimmed = station.name.trim();
    let name = if trimmed.is_empty() { url } else { trimmed }.to_string();
    let url = url.to_string();

    let message = match self.add_radio_station(&name, &url) {
      Ok(RadioStationAddOutcome::Added) => self.strings().status.app.radio_favorited(&name),
      Ok(RadioStationAddOutcome::AlreadyExists) => {
        self.strings().status.app.radio_already_favorited(&name)
      }
      Err(error) => {
        self.set_error_status_message(
          self
            .strings()
            .status
            .app
            .radio_favorite_failed(&error.to_string()),
          6,
        );
        return;
      }
    };

    self.add_station_to_sidebar(station, name, &url);
    self.set_status_message(message, 4);
  }

  /// Remove a saved radio station by `radio:` URI; a config.yml station is
  /// reported, not removed.
  pub(crate) fn remove_saved_radio_station(&mut self, uri: String) {
    let Some(url) = radio_stream_url(&uri) else {
      self.set_status_message(self.strings().status.app.radio_no_url.to_string(), 4);
      return;
    };
    let station_name = |app: &Self| {
      app
        .radio_stations
        .iter()
        .find(|station| station.uri.as_deref() == Some(uri.as_str()))
        .map(|station| station.name.clone())
        .unwrap_or_default()
    };
    let config_owned = self.is_config_owned_radio_station_url(url);
    if config_owned && !self.is_state_owned_radio_station_url(url) {
      let name = station_name(self);
      self.set_status_message(self.strings().status.app.radio_configured(&name), 4);
      return;
    }

    match self.remove_radio_station_by_url(url) {
      Ok(Some(removed)) => {
        if !config_owned {
          self
            .radio_stations
            .retain(|station| station.uri.as_deref() != Some(uri.as_str()));
          self.display_revisions.bump(DisplayDomain::Library);
        }
        // The saved copy's name, not the sidebar row's: a station configured in
        // config.yml keeps its configured name while its saved duplicate goes.
        self.set_status_message(self.strings().status.app.radio_removed(&removed.name), 4);
      }
      Ok(None) => {
        let name = station_name(self);
        self.set_status_message(self.strings().status.app.radio_not_favorited(&name), 4);
      }
      Err(error) => {
        self.set_error_status_message(
          self
            .strings()
            .status
            .app
            .radio_remove_failed(&error.to_string()),
          6,
        );
      }
    }
  }

  /// Flush a scheduled state save once its debounce window has passed, or
  /// immediately when `force` is set (shutdown).
  pub fn flush_state_save(&mut self, force: bool) {
    let Some(due) = self.state_save_due else {
      return;
    };
    if force || Instant::now() >= due {
      let patch = std::mem::take(&mut self.pending_state_save_patch);
      self.state_save_due = None;
      // A regular tick must keep rendering if another process holds the lock.
      match self.save_runtime_state_with_lock(&patch, force) {
        Ok(()) => self.state_save_error_reported = false,
        Err(e) => {
          self.pending_state_save_patch.merge_patch(&patch);
          // Keep the save scheduled: with the deadline cleared the retained patch
          // would never be retried (this fn returns early on a `None` deadline),
          // and the forced shutdown flush would silently drop it.
          self.state_save_due =
            Some(Instant::now() + Duration::from_millis(STATE_SAVE_DEBOUNCE_MS));
          // Reported to the status bar, not as an error page: the tick calls
          // this every frame and the retry above re-arms twice a second, so as
          // a modal an unwritable state dir is an unusable app, and as an
          // `api_error` it is one no frontend can clear because every retry
          // restamps the lifetime. Latched to one report per failure run, or
          // the same rate would pin the status bar into error mode and drop
          // every ordinary message for the rest of the session.
          if !e.is::<crate::core::state::StateLockBusy>() && !self.state_save_error_reported {
            self.state_save_error_reported = true;
            self.set_error_status_message(
              self.strings().status.app.state_save_failed(&e.to_string()),
              8,
            );
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  /// An `App` whose state saves always fail: the save path's parent is a
  /// regular file, so creating the directory for it cannot succeed on any
  /// platform.
  fn app_with_unwritable_state_path() -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();

    let mut app = make_app_simple();
    app.state_path = Some(blocker.join("state.yml"));
    (app, dir)
  }

  fn schedule_a_save(app: &mut App) {
    app.pending_state_save_patch = PersistedRuntimeState {
      volume_percent: Some(42),
      ..PersistedRuntimeState::default()
    };
    app.state_save_due = Some(Instant::now());
  }

  #[test]
  fn a_busy_state_file_defers_the_tick_save_until_the_lock_is_free() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let mut app = make_app_simple();
    app.state_path = Some(path.clone());
    schedule_a_save(&mut app);

    let lock = std::fs::File::create(dir.path().join("state.yml.lock")).unwrap();
    lock.lock().unwrap();
    let (tick_finished, wait_for_tick) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
      let finished_while_locked = wait_for_tick.recv_timeout(Duration::from_secs(2)).is_ok();
      lock.unlock().unwrap();
      finished_while_locked
    });

    app.flush_state_save(false);

    let _ = tick_finished.send(());
    assert!(holder.join().unwrap(), "the tick waited for the lock");
    assert!(!path.exists());
    assert!(app.state_save_due.is_some());
    assert!(app.status_message().is_none());

    app.state_save_due = Some(Instant::now());
    app.flush_state_save(false);
    assert_eq!(
      crate::core::state::load(&path).unwrap().volume_percent,
      Some(42)
    );
    assert!(app.state_save_due.is_none());
  }

  #[test]
  fn a_failed_state_save_reports_to_the_status_bar_instead_of_the_error_page() {
    let (mut app, _dir) = app_with_unwritable_state_path();
    schedule_a_save(&mut app);

    app.flush_state_save(false);

    assert!(app
      .status_message
      .as_deref()
      .is_some_and(|message| message.starts_with("Failed to save state")));
    assert!(app.status_message_is_error);
    // Not the modal: the tick retries twice a second, so an error page here
    // is an app the user cannot escape.
    assert!(app.api_error.is_empty());
    assert_ne!(app.get_current_route().id, RouteId::Error);
  }

  // The regression the latch exists to prevent: an unlatched report re-fires
  // at the tick's retry rate, and a live error message holds
  // `status_message_is_error`, which makes `set_status_message` drop every
  // ordinary message for the rest of the session.
  //
  // Asserted through a sentinel rather than by expiring the message and
  // watching the bar recover: backdating `status_message_expires_at` opens the
  // priority guard whether or not the latch is there, so that version of this
  // test passes with the latch deleted. A second report would replace the
  // sentinel, because an error always overwrites a live error.
  #[test]
  fn repeated_state_save_failures_report_only_once() {
    let (mut app, _dir) = app_with_unwritable_state_path();
    schedule_a_save(&mut app);
    app.flush_state_save(false);
    app.set_error_status_message("sentinel", 8);

    // The retry the failed flush re-armed, as the tick would drive it.
    app.state_save_due = Some(Instant::now());
    app.flush_state_save(false);

    assert_eq!(app.status_message.as_deref(), Some("sentinel"));
  }

  #[test]
  fn a_successful_state_save_re_arms_the_failure_report() {
    let (mut app, dir) = app_with_unwritable_state_path();
    schedule_a_save(&mut app);
    app.flush_state_save(false);
    assert!(app.state_save_error_reported);

    app.state_path = Some(dir.path().join("state.yml"));
    app.state_save_due = Some(Instant::now());
    app.flush_state_save(false);

    assert!(!app.state_save_error_reported);
  }
}
