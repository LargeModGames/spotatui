use super::*;

struct LoadedVideo {
  uri: String,
  file: std::sync::Arc<tempfile::TempPath>,
  meta: Option<crate::core::video::VideoMeta>,
}

struct ActiveWorker {
  uri: String,
  class: crate::core::video::VideoClass,
  kitty_files: bool,
  clock: std::sync::Arc<crate::core::video::VideoClock>,
  slot: std::sync::Arc<crate::core::video::FrameSlot>,
  worker_status: std::sync::Arc<crate::core::video::VideoWorkerStatus>,
  decoder: crate::infra::video::VideoDecoder,
}

/// Private YouTube video download, cache, and decoder state held on `App`.
#[derive(Default)]
pub(super) struct VideoState {
  generation: u64,
  loaded: Option<LoadedVideo>,
  in_flight: Option<(String, tokio::sync::watch::Sender<()>)>,
  latched_uri: Option<String>,
  status: crate::core::video::VideoStatus,
  worker: Option<ActiveWorker>,
  last_playing: bool,
}

impl App {
  /// Reconcile the video download and decoder worker with this tick's playback snapshot.
  pub(crate) fn sync_video(
    &mut self,
    inputs: crate::core::video::VideoInputs<'_>,
  ) -> Option<IoEvent> {
    use crate::core::video::{
      decode_box, plan_video, target_fps, ClockSample, FrameSlot, VideoClock, VideoPlan,
      VideoSlotState, VideoStatus, VideoWorkerStatus,
    };
    use crate::infra::video::decoder::DecoderConfig;
    use crate::infra::video::VideoDecoder;

    self.video.last_playing = inputs.is_playing;

    // Poll terminal worker failures first and clear `loaded` so the latch holds across ticks.
    let worker_failure = self
      .video
      .worker
      .as_ref()
      .and_then(|w| w.worker_status.take_failure().map(|f| (w.uri.clone(), f)));
    if let Some((failed_uri, failure)) = worker_failure {
      self.stop_video_worker();
      let msg = failure.format(&self.strings().status.infra);
      self.video.loaded = None;
      self.video.latched_uri = Some(failed_uri);
      self.video.status = VideoStatus::Failed(msg.clone());
      self.set_error_status_message(msg, 8);
    }

    let slot = VideoSlotState {
      loaded_uri: self.video.loaded.as_ref().map(|v| v.uri.as_str()),
      in_flight_uri: self.video.in_flight.as_ref().map(|(uri, _)| uri.as_str()),
      latched_uri: self.video.latched_uri.as_deref(),
    };

    let dispatched = match plan_video(slot, inputs) {
      VideoPlan::Keep => None,
      VideoPlan::CancelFetch => {
        self.video.generation = self.video.generation.wrapping_add(1);
        self.video.in_flight = None;
        self.video.status = if self.video.loaded.is_some() {
          VideoStatus::Ready
        } else {
          VideoStatus::Idle
        };
        None
      }
      VideoPlan::ClearToNoVideo => {
        self.stop_video_worker();
        if self.video.in_flight.is_some()
          || self.video.loaded.is_some()
          || self.video.latched_uri.is_some()
        {
          self.video.generation = self.video.generation.wrapping_add(1);
          self.video.in_flight = None;
          self.video.loaded = None;
          self.video.latched_uri = None;
        }
        self.video.status = if inputs.need.is_some() {
          VideoStatus::NoVideo
        } else {
          VideoStatus::Idle
        };
        None
      }
      VideoPlan::ClearToIdle => {
        self.stop_video_worker();
        if self.video.in_flight.is_some()
          || self.video.loaded.is_some()
          || self.video.latched_uri.is_some()
        {
          self.video.generation = self.video.generation.wrapping_add(1);
          self.video.in_flight = None;
          self.video.loaded = None;
          self.video.latched_uri = None;
        }
        self.video.status = VideoStatus::Idle;
        None
      }
      VideoPlan::Fetch { uri, class } => {
        self.stop_video_worker();
        self.video.generation = self.video.generation.wrapping_add(1);
        let generation = self.video.generation;
        self.video.loaded = None;
        self.video.latched_uri = None;
        let (tx, rx) = tokio::sync::watch::channel(());
        self.video.in_flight = Some((uri.clone(), tx));
        self.video.status = VideoStatus::Fetching;
        Some(IoEvent::FetchYouTubeVideo {
          uri,
          generation,
          duration_ms: inputs.duration_ms,
          class,
          cancel: rx,
        })
      }
    };

    // Reconcile the decoder worker independently of `plan_video` (also on `Keep`).
    let sample = ClockSample {
      pos_ms: inputs.progress_ms,
      at: inputs.now,
      playing: inputs.is_playing,
      hold: inputs.hold,
    };
    if let (Some(need), true) = (inputs.need, self.video.loaded.is_some()) {
      let loaded_uri = self.video.loaded.as_ref().unwrap().uri.as_str();
      let worker_matches = self.video.worker.as_ref().is_some_and(|w| {
        w.uri == loaded_uri && w.class == need.class && w.kitty_files == need.kitty_files
      });
      if worker_matches {
        if let Some(worker) = self.video.worker.as_ref() {
          worker.clock.update(sample);
        }
        self.video.status = VideoStatus::Playing;
      } else {
        self.stop_video_worker();
        let loaded = self.video.loaded.as_ref().unwrap();
        let (width, height) = decode_box(
          loaded.meta.as_ref().and_then(|m| m.width),
          loaded.meta.as_ref().and_then(|m| m.height),
          need.class,
        );
        let fps = target_fps(
          loaded.meta.as_ref().and_then(|m| m.fps),
          need.class,
          need.kitty_files,
        );
        let clock = std::sync::Arc::new(VideoClock::new(sample));
        let frame_slot = std::sync::Arc::new(FrameSlot::default());
        let worker_status = std::sync::Arc::new(VideoWorkerStatus::default());
        let decoder = VideoDecoder::spawn(DecoderConfig {
          file: std::sync::Arc::clone(&loaded.file),
          width,
          height,
          fps,
          clock: std::sync::Arc::clone(&clock),
          slot: std::sync::Arc::clone(&frame_slot),
          status: std::sync::Arc::clone(&worker_status),
        });
        self.video.worker = Some(ActiveWorker {
          uri: loaded.uri.clone(),
          class: need.class,
          kitty_files: need.kitty_files,
          clock,
          slot: frame_slot,
          worker_status,
          decoder,
        });
        self.video.status = VideoStatus::Playing;
      }
    } else if self.video.worker.is_some() {
      self.stop_video_worker();
      if self.video.loaded.is_some() {
        self.video.status = VideoStatus::Ready;
      }
    }

    dispatched
  }

  /// Apply a completed service-lane video fetch when its generation is still current.
  pub(crate) fn video_fetched(
    &mut self,
    generation: u64,
    outcome: crate::core::video::VideoFetchOutcome,
  ) {
    use crate::core::video::{VideoFetchOutcome, VideoStatus};

    if generation != self.video.generation {
      return;
    }
    let Some((uri, _cancel)) = self.video.in_flight.take() else {
      return;
    };
    match outcome {
      VideoFetchOutcome::Ready { file, meta } => {
        self.video.loaded = Some(LoadedVideo { uri, file, meta });
        self.video.latched_uri = None;
        self.video.status = VideoStatus::Ready;
      }
      VideoFetchOutcome::NoVideo => {
        self.video.loaded = None;
        self.video.latched_uri = Some(uri);
        self.video.status = VideoStatus::NoVideo;
      }
      VideoFetchOutcome::Failed(failure) => {
        let msg = failure.format(&self.strings().status.infra);
        self.video.loaded = None;
        self.video.latched_uri = Some(uri);
        self.video.status = VideoStatus::Failed(msg.clone());
        self.set_error_status_message(msg, 8);
      }
    }
  }

  /// Latest decoded video frame, if an active decoder has published one.
  pub(crate) fn video_frame(&self) -> Option<std::sync::Arc<crate::core::video::VideoFrame>> {
    self.video.worker.as_ref().and_then(|w| w.slot.latest())
  }

  /// Current user-facing video layer status.
  pub(crate) fn video_status(&self) -> &crate::core::video::VideoStatus {
    &self.video.status
  }

  /// True when the video decoder is actively driving frames at animation tick rate.
  pub(crate) fn video_frames_live(&self) -> bool {
    self.is_video_route() && self.video.worker.is_some() && self.video.last_playing
  }

  /// True while the YouTube video view is the current route (pauses MilkDrop).
  pub(crate) fn is_video_route(&self) -> bool {
    self.get_current_route().id == RouteId::Video
  }

  /// Currently playing YouTube video URI, following playback ownership order.
  pub(crate) fn currently_playing_youtube_uri(&self) -> Option<String> {
    let snapshot = crate::infra::media_metadata::tracking_playback_snapshot(self)?;
    let uri = snapshot.item_uri?;
    crate::infra::youtube::video_id_from_uri(&uri)
      .is_ok()
      .then_some(uri)
  }

  /// Seed `state_path` in handler tests without a direct `app.<field> =` write.
  #[cfg(test)]
  pub(crate) fn set_test_state_path(&mut self, path: std::path::PathBuf) {
    self.state_path = Some(path);
  }

  /// Seed a live YouTube playback session in handler tests without direct field writes.
  #[cfg(test)]
  pub(crate) fn seed_test_youtube_playback(&mut self, video_id: &str) {
    use crate::core::plugin_api::TrackInfo;
    use crate::core::source::Source;
    use crate::infra::audio::LocalPlayer;
    use crate::infra::youtube::{YouTubePlaybackState, YouTubeSource};

    self.claim_decoded_sink(Source::YouTube);
    let track = TrackInfo {
      generated_name: None,
      uri: Some(format!("youtube:{video_id}")),
      name: video_id.to_string(),
      artists: vec!["Channel".to_string()],
      album: String::new(),
      duration_ms: 180_000,
      id: Some(video_id.to_string()),
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    };
    self.youtube_playback = Some(YouTubePlaybackState {
      player: std::sync::Arc::new(LocalPlayer::without_audio_device()),
      source: std::sync::Arc::new(YouTubeSource::new(None)),
      tracks: vec![track],
      index: 0,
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
  }

  /// Push a track into `native_queue` in handler tests without direct field writes.
  #[cfg(test)]
  pub(crate) fn push_test_native_queue_track(&mut self, track: crate::core::plugin_api::TrackInfo) {
    self.native_queue.push(track);
  }

  /// Inspect a dispatched playback-start event in TUI handler tests without naming `IoEvent::` there.
  #[cfg(test)]
  pub(crate) fn take_started_playback_uris(
    rx: &std::sync::mpsc::Receiver<IoEvent>,
  ) -> Option<(Vec<String>, Option<usize>)> {
    for event in rx.try_iter() {
      if let IoEvent::StartPlayback(None, Some(uris), offset) = event {
        return Some((uris, offset));
      }
    }
    None
  }

  /// Return true when a `PlayQueueItem` action dispatched `AdvanceNativeQueue`.
  #[cfg(test)]
  pub(crate) fn took_advance_native_queue(rx: &std::sync::mpsc::Receiver<IoEvent>) -> bool {
    rx.try_iter()
      .any(|event| matches!(event, IoEvent::AdvanceNativeQueue))
  }

  /// Stop and extract the active decoder handle for bounded off-lock shutdown join.
  pub(crate) fn take_video_decoder(&mut self) -> Option<crate::infra::video::VideoDecoder> {
    let worker = self.video.worker.take()?;
    worker.decoder.stop();
    Some(worker.decoder)
  }

  fn stop_video_worker(&mut self) {
    if let Some(worker) = self.video.worker.take() {
      worker.decoder.stop();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::video::{
    PlayingMedia, VideoClass, VideoFailure, VideoFetchOutcome, VideoInputs, VideoNeed, VideoStatus,
  };
  use tempfile::NamedTempFile;

  fn inputs(
    playing: PlayingMedia<'_>,
    need: Option<VideoNeed>,
    is_playing: bool,
  ) -> VideoInputs<'_> {
    VideoInputs {
      playing,
      progress_ms: 0,
      is_playing,
      duration_ms: 180_000,
      hold: false,
      now: std::time::Instant::now(),
      need,
    }
  }

  #[test]
  fn stale_video_fetch_generation_is_ignored_and_superseded_fetch_is_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.state_path = Some(dir.path().join("state.yml"));
    let event1 = app
      .sync_video(inputs(
        PlayingMedia::YouTube("youtube:first123456"),
        Some(VideoNeed {
          class: VideoClass::Sixel,
          kitty_files: false,
        }),
        true,
      ))
      .expect("dispatches first fetch");

    let (gen1, cancel1) = match event1 {
      IoEvent::FetchYouTubeVideo {
        generation, cancel, ..
      } => (generation, cancel),
      _ => panic!("expected FetchYouTubeVideo"),
    };
    assert_eq!(*app.video_status(), VideoStatus::Fetching);
    assert!(cancel1.has_changed().is_ok());

    let event2 = app
      .sync_video(inputs(
        PlayingMedia::YouTube("youtube:second12345"),
        Some(VideoNeed {
          class: VideoClass::Kitty,
          kitty_files: false,
        }),
        true,
      ))
      .expect("dispatches second fetch");

    assert!(cancel1.has_changed().is_err());
    let gen2 = match event2 {
      IoEvent::FetchYouTubeVideo { generation, .. } => generation,
      _ => panic!("expected FetchYouTubeVideo"),
    };

    let stale_tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    app.video_fetched(
      gen1,
      VideoFetchOutcome::Ready {
        file: std::sync::Arc::new(stale_tmp.into_temp_path()),
        meta: None,
      },
    );
    assert_eq!(*app.video_status(), VideoStatus::Fetching);

    let current_tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    app.video_fetched(
      gen2,
      VideoFetchOutcome::Ready {
        file: std::sync::Arc::new(current_tmp.into_temp_path()),
        meta: None,
      },
    );
    assert_eq!(*app.video_status(), VideoStatus::Ready);
  }

  #[test]
  fn decoder_failure_clears_loaded_and_latches_across_ticks_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.state_path = Some(dir.path().join("state.yml"));
    let need = Some(VideoNeed {
      class: VideoClass::Cells,
      kitty_files: false,
    });
    let uri = "youtube:fail1234567";

    let ev = app
      .sync_video(inputs(PlayingMedia::YouTube(uri), need, true))
      .unwrap();
    let gen = match ev {
      IoEvent::FetchYouTubeVideo { generation, .. } => generation,
      _ => unreachable!(),
    };
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    app.video_fetched(
      gen,
      VideoFetchOutcome::Ready {
        file: std::sync::Arc::new(tmp.into_temp_path()),
        meta: None,
      },
    );
    assert_eq!(*app.video_status(), VideoStatus::Ready);

    // Simulate a running worker reporting a fatal decoder error.
    let worker_status = std::sync::Arc::new(crate::core::video::VideoWorkerStatus::default());
    worker_status.set_failed(VideoFailure::FfmpegMissing);
    app.video.worker = Some(ActiveWorker {
      uri: uri.to_string(),
      class: VideoClass::Cells,
      kitty_files: false,
      clock: std::sync::Arc::new(crate::core::video::VideoClock::new(
        crate::core::video::ClockSample {
          pos_ms: 0,
          at: std::time::Instant::now(),
          playing: true,
          hold: false,
        },
      )),
      slot: std::sync::Arc::new(crate::core::video::FrameSlot::default()),
      worker_status,
      decoder: crate::infra::video::VideoDecoder::spawn(
        crate::infra::video::decoder::DecoderConfig {
          file: std::sync::Arc::clone(&app.video.loaded.as_ref().unwrap().file),
          width: 2,
          height: 2,
          fps: 25,
          clock: std::sync::Arc::new(crate::core::video::VideoClock::new(
            crate::core::video::ClockSample {
              pos_ms: 0,
              at: std::time::Instant::now(),
              playing: false,
              hold: true,
            },
          )),
          slot: std::sync::Arc::new(crate::core::video::FrameSlot::default()),
          status: std::sync::Arc::new(crate::core::video::VideoWorkerStatus::default()),
        },
      ),
    });

    // Next tick latches the failure, drops `loaded`, and does NOT respawn or refetch.
    assert!(app
      .sync_video(inputs(PlayingMedia::YouTube(uri), need, true))
      .is_none());
    assert!(matches!(app.video_status(), VideoStatus::Failed(_)));
    assert!(app.video.loaded.is_none());
    assert!(app.video.worker.is_none());
    assert!(app.status_message_is_error());

    // Closing and reopening the same failed URI keeps the latch without respawning.
    assert!(app
      .sync_video(inputs(PlayingMedia::YouTube(uri), None, true))
      .is_none());
    assert!(app
      .sync_video(inputs(PlayingMedia::YouTube(uri), need, true))
      .is_none());
    assert!(app.video.worker.is_none());
    assert!(matches!(app.video_status(), VideoStatus::Failed(_)));

    // Changing to a new YouTube URI clears the latch and dispatches a new fetch.
    assert!(app
      .sync_video(inputs(
        PlayingMedia::YouTube("youtube:other123456"),
        need,
        true
      ))
      .is_some());
    assert_eq!(*app.video_status(), VideoStatus::Fetching);
  }

  #[test]
  fn fetch_failure_localizes_and_sets_error_status_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.state_path = Some(dir.path().join("state.yml"));
    let ev = app
      .sync_video(inputs(
        PlayingMedia::YouTube("youtube:timeout1234"),
        Some(VideoNeed {
          class: VideoClass::Sixel,
          kitty_files: false,
        }),
        true,
      ))
      .unwrap();
    let gen = match ev {
      IoEvent::FetchYouTubeVideo { generation, .. } => generation,
      _ => unreachable!(),
    };
    app.video_fetched(
      gen,
      VideoFetchOutcome::Failed(VideoFailure::DownloadTimeout(180)),
    );
    assert_eq!(
      app.video_status(),
      &VideoStatus::Failed("Video download timed out after 180s".to_string())
    );
    assert!(app.status_message_is_error());
    assert_eq!(
      app.status_message(),
      Some("Video download timed out after 180s")
    );
  }

  #[test]
  fn closing_and_reopening_video_stops_worker_keeps_file_and_restarts_without_refetch() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.state_path = Some(dir.path().join("state.yml"));
    let uri = "youtube:reopen12345";
    let need = Some(VideoNeed {
      class: VideoClass::Cells,
      kitty_files: false,
    });

    let ev = app
      .sync_video(inputs(PlayingMedia::YouTube(uri), need, true))
      .unwrap();
    let gen = match ev {
      IoEvent::FetchYouTubeVideo { generation, .. } => generation,
      _ => unreachable!(),
    };
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    app.video_fetched(
      gen,
      VideoFetchOutcome::Ready {
        file: std::sync::Arc::new(tmp.into_temp_path()),
        meta: None,
      },
    );

    // Tick while held so the spawned worker sleeps on hold without touching ffmpeg.
    let mut open_inputs = inputs(PlayingMedia::YouTube(uri), need, true);
    open_inputs.hold = true;
    assert!(app.sync_video(open_inputs).is_none());
    assert!(app.video.worker.is_some());
    assert_eq!(*app.video_status(), VideoStatus::Playing);

    // Closing the view stops the worker but retains the downloaded file as Ready.
    let mut close_inputs = inputs(PlayingMedia::YouTube(uri), None, true);
    close_inputs.hold = true;
    assert!(app.sync_video(close_inputs).is_none());
    assert!(app.video.worker.is_none());
    assert!(app.video.loaded.is_some());
    assert_eq!(*app.video_status(), VideoStatus::Ready);

    // Reopening starts a fresh worker immediately with no new FetchYouTubeVideo.
    assert!(app.sync_video(open_inputs).is_none());
    assert!(app.video.worker.is_some());
    assert_eq!(*app.video_status(), VideoStatus::Playing);

    if let Some(mut decoder) = app.take_video_decoder() {
      decoder.stop_and_join(std::time::Duration::from_secs(1));
    }
  }
}
