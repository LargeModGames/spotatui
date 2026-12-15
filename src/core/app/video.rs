use super::*;

#[allow(dead_code)] // Read by the decoder worker once ffmpeg playback is wired.
struct LoadedVideo {
  uri: String,
  file: std::sync::Arc<tempfile::TempPath>,
  meta: Option<crate::core::video::VideoMeta>,
}

/// Private YouTube video download and cache state held on `App`.
#[derive(Default)]
pub(super) struct VideoState {
  generation: u64,
  loaded: Option<LoadedVideo>,
  in_flight: Option<(String, tokio::sync::watch::Sender<()>)>,
  latched_uri: Option<String>,
  status: crate::core::video::VideoStatus,
}

impl App {
  /// Reconcile the video slot with this tick's playback snapshot and frontend demand.
  pub(crate) fn sync_video(
    &mut self,
    inputs: crate::core::video::VideoInputs<'_>,
  ) -> Option<IoEvent> {
    use crate::core::video::{plan_video, VideoPlan, VideoSlotState, VideoStatus};

    let slot = VideoSlotState {
      loaded_uri: self.video.loaded.as_ref().map(|v| v.uri.as_str()),
      in_flight_uri: self.video.in_flight.as_ref().map(|(uri, _)| uri.as_str()),
      latched_uri: self.video.latched_uri.as_deref(),
    };

    match plan_video(slot, inputs) {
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
    }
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
      VideoFetchOutcome::Failed(message) => {
        self.video.loaded = None;
        self.video.latched_uri = Some(uri);
        self.video.status = VideoStatus::Failed(message);
      }
    }
  }

  /// Current video layer status, for tests until the TUI pane renders it.
  #[cfg(test)]
  pub(crate) fn video_status(&self) -> &crate::core::video::VideoStatus {
    &self.video.status
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::video::{
    PlayingMedia, VideoClass, VideoFetchOutcome, VideoInputs, VideoNeed, VideoStatus,
  };
  use tempfile::NamedTempFile;

  #[test]
  fn stale_video_fetch_generation_is_ignored_and_superseded_fetch_is_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.state_path = Some(dir.path().join("state.yml"));
    let event1 = app
      .sync_video(VideoInputs {
        playing: PlayingMedia::YouTube("youtube:first123456"),
        progress_ms: 0,
        is_playing: true,
        duration_ms: 180_000,
        hold: false,
        now: std::time::Instant::now(),
        need: Some(VideoNeed {
          class: VideoClass::Sixel,
          kitty_files: false,
        }),
      })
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
      .sync_video(VideoInputs {
        playing: PlayingMedia::YouTube("youtube:second12345"),
        progress_ms: 0,
        is_playing: true,
        duration_ms: 200_000,
        hold: false,
        now: std::time::Instant::now(),
        need: Some(VideoNeed {
          class: VideoClass::Kitty,
          kitty_files: false,
        }),
      })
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
}
