//! Pure scheduling types and planning helpers for YouTube video playback.

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempPath;

const MIN_DOWNLOAD_TIMEOUT_SECS: u64 = 180;
const MAX_DOWNLOAD_TIMEOUT_SECS: u64 = 1800;

/// Terminal output class used to select the video resolution ceiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Constructed once the terminal video renderer wires the probe.
pub enum VideoClass {
  Sixel,
  Kitty,
  Cells,
}

impl VideoClass {
  /// Maximum vertical resolution requested from yt-dlp for this output class.
  pub fn max_height(self) -> u16 {
    match self {
      Self::Kitty => 480,
      Self::Sixel | Self::Cells => 360,
    }
  }
}

/// Frontend demand for a video stream on the current tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Populated once the video route supplies its output class.
pub struct VideoNeed {
  pub class: VideoClass,
}

/// Metadata printed by yt-dlp for the downloaded video-only format.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // Read by the decoder worker when sizing ffmpeg output.
pub struct VideoMeta {
  pub format_id: Option<String>,
  pub vcodec: Option<String>,
  pub width: Option<u32>,
  pub height: Option<u32>,
  pub fps: Option<f64>,
  pub duration: Option<f64>,
  pub is_live: bool,
}

/// User-facing state of the video layer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)] // Rendered in the video pane once the TUI route exists.
pub enum VideoStatus {
  #[default]
  Idle,
  Fetching,
  Ready,
  NoVideo,
  Failed(String),
}

/// Result delivered from the service-lane video download back to `App`.
#[derive(Debug)]
#[allow(dead_code)] // Consumed by the decoder worker once decoding is wired.
pub enum VideoFetchOutcome {
  Ready {
    file: Arc<TempPath>,
    meta: Option<VideoMeta>,
  },
  NoVideo,
  Failed(String),
}

/// Classification of the currently playing item for the video planner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayingMedia<'a> {
  Nothing,
  NonYouTube,
  YouTube(&'a str),
}

/// Snapshot inputs the driver feeds into `App::sync_video` each tick.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // `hold` is forwarded to the decoder clock once decoding is wired.
pub struct VideoInputs<'a> {
  pub playing: PlayingMedia<'a>,
  pub duration_ms: u64,
  pub hold: bool,
  pub need: Option<VideoNeed>,
}

/// Current video slot URIs consulted by [`plan_video`].
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoSlotState<'a> {
  pub loaded_uri: Option<&'a str>,
  pub in_flight_uri: Option<&'a str>,
  pub latched_uri: Option<&'a str>,
}

/// Action planned for `App::sync_video` on a single tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoPlan {
  Keep,
  CancelFetch,
  Fetch { uri: String, class: VideoClass },
  ClearToNoVideo,
  ClearToIdle,
}

/// Decide how the video layer reacts to the current playback item and view demand.
pub fn plan_video(slot: VideoSlotState<'_>, inputs: VideoInputs<'_>) -> VideoPlan {
  let uri = match inputs.playing {
    PlayingMedia::Nothing => return VideoPlan::ClearToIdle,
    PlayingMedia::NonYouTube => return VideoPlan::ClearToNoVideo,
    PlayingMedia::YouTube(uri) => uri,
  };
  let Some(need) = inputs.need else {
    let stale_loaded = slot.loaded_uri.is_some_and(|u| u != uri);
    let stale_latched = slot.latched_uri.is_some_and(|u| u != uri);
    if stale_loaded || stale_latched {
      return VideoPlan::ClearToIdle;
    }
    if slot.in_flight_uri.is_some() {
      return VideoPlan::CancelFetch;
    }
    return VideoPlan::Keep;
  };
  if slot.loaded_uri == Some(uri)
    || slot.in_flight_uri == Some(uri)
    || slot.latched_uri == Some(uri)
  {
    return VideoPlan::Keep;
  }
  VideoPlan::Fetch {
    uri: uri.to_string(),
    class: need.class,
  }
}

/// Compute the total download deadline: max(180 s, duration_s * 0.5), capped at 30 min.
pub fn download_timeout(duration_ms: u64) -> Duration {
  let scaled_secs = duration_ms / 2_000;
  Duration::from_secs(scaled_secs.clamp(MIN_DOWNLOAD_TIMEOUT_SECS, MAX_DOWNLOAD_TIMEOUT_SECS))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn need(class: VideoClass) -> Option<VideoNeed> {
    Some(VideoNeed { class })
  }

  #[test]
  fn new_youtube_uri_fetches_even_while_hold_is_true() {
    let plan = plan_video(
      VideoSlotState::default(),
      VideoInputs {
        playing: PlayingMedia::YouTube("youtube:dQw4w9WgXcQ"),
        duration_ms: 212_000,
        hold: true,
        need: need(VideoClass::Sixel),
      },
    );
    assert_eq!(
      plan,
      VideoPlan::Fetch {
        uri: "youtube:dQw4w9WgXcQ".to_string(),
        class: VideoClass::Sixel,
      }
    );
  }

  #[test]
  fn same_youtube_uri_keeps_loaded_in_flight_and_latched_states() {
    let inputs = VideoInputs {
      playing: PlayingMedia::YouTube("youtube:abc12345678"),
      duration_ms: 180_000,
      hold: false,
      need: need(VideoClass::Kitty),
    };
    for slot in [
      VideoSlotState {
        loaded_uri: Some("youtube:abc12345678"),
        ..Default::default()
      },
      VideoSlotState {
        in_flight_uri: Some("youtube:abc12345678"),
        ..Default::default()
      },
      VideoSlotState {
        latched_uri: Some("youtube:abc12345678"),
        ..Default::default()
      },
    ] {
      assert_eq!(plan_video(slot, inputs), VideoPlan::Keep);
    }
  }

  #[test]
  fn non_youtube_uri_clears_to_no_video_and_nothing_playing_clears_to_idle() {
    let loaded = VideoSlotState {
      loaded_uri: Some("youtube:abc12345678"),
      ..Default::default()
    };
    assert_eq!(
      plan_video(
        loaded,
        VideoInputs {
          playing: PlayingMedia::NonYouTube,
          duration_ms: 200_000,
          hold: false,
          need: need(VideoClass::Sixel),
        },
      ),
      VideoPlan::ClearToNoVideo
    );
    assert_eq!(
      plan_video(
        loaded,
        VideoInputs {
          playing: PlayingMedia::Nothing,
          duration_ms: 0,
          hold: false,
          need: need(VideoClass::Sixel),
        },
      ),
      VideoPlan::ClearToIdle
    );
  }

  #[test]
  fn closing_view_keeps_loaded_file_cancels_fetch_and_drops_on_uri_change() {
    assert_eq!(
      plan_video(
        VideoSlotState {
          loaded_uri: Some("youtube:abc12345678"),
          ..Default::default()
        },
        VideoInputs {
          playing: PlayingMedia::YouTube("youtube:abc12345678"),
          duration_ms: 200_000,
          hold: false,
          need: None,
        },
      ),
      VideoPlan::Keep
    );
    assert_eq!(
      plan_video(
        VideoSlotState {
          in_flight_uri: Some("youtube:abc12345678"),
          ..Default::default()
        },
        VideoInputs {
          playing: PlayingMedia::YouTube("youtube:abc12345678"),
          duration_ms: 200_000,
          hold: false,
          need: None,
        },
      ),
      VideoPlan::CancelFetch
    );
    assert_eq!(
      plan_video(
        VideoSlotState {
          loaded_uri: Some("youtube:old12345678"),
          ..Default::default()
        },
        VideoInputs {
          playing: PlayingMedia::YouTube("youtube:new12345678"),
          duration_ms: 200_000,
          hold: false,
          need: None,
        },
      ),
      VideoPlan::ClearToIdle
    );
  }

  #[test]
  fn failed_uri_retries_only_after_uri_changes() {
    let latched = VideoSlotState {
      latched_uri: Some("youtube:failed12345"),
      ..Default::default()
    };
    assert_eq!(
      plan_video(
        latched,
        VideoInputs {
          playing: PlayingMedia::YouTube("youtube:failed12345"),
          duration_ms: 200_000,
          hold: false,
          need: need(VideoClass::Cells),
        },
      ),
      VideoPlan::Keep
    );
    assert_eq!(
      plan_video(
        latched,
        VideoInputs {
          playing: PlayingMedia::YouTube("youtube:next1234567"),
          duration_ms: 200_000,
          hold: false,
          need: need(VideoClass::Cells),
        },
      ),
      VideoPlan::Fetch {
        uri: "youtube:next1234567".to_string(),
        class: VideoClass::Cells,
      }
    );
  }

  #[test]
  fn download_timeout_enforces_floor_scale_and_cap() {
    assert_eq!(download_timeout(0), Duration::from_secs(180));
    assert_eq!(download_timeout(200_000), Duration::from_secs(180));
    assert_eq!(download_timeout(600_000), Duration::from_secs(300));
    assert_eq!(download_timeout(7_200_000), Duration::from_secs(1800));
  }
}
