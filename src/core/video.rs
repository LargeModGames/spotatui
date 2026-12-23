//! Pure scheduling types and planning helpers for YouTube video playback.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempPath;

const MIN_DOWNLOAD_TIMEOUT_SECS: u64 = 180;
const MAX_DOWNLOAD_TIMEOUT_SECS: u64 = 1800;
const RESTART_BACK_MS: i128 = -500;
const RESTART_AHEAD_MS: i128 = 1_500;

/// Terminal output class used to select the video resolution ceiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

  /// Maximum decoded RGBA frame box `(width, height)` for this output class.
  pub fn decode_bounds(self) -> (u32, u32) {
    match self {
      Self::Kitty => (640, 360),
      Self::Sixel | Self::Cells => (426, 240),
    }
  }
}

/// Frontend demand for a video stream on the current tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoNeed {
  pub class: VideoClass,
  pub kitty_files: bool,
}

/// Metadata printed by yt-dlp for the downloaded video-only format.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoMeta {
  pub vcodec: Option<String>,
  pub width: Option<u32>,
  pub height: Option<u32>,
  pub fps: Option<f64>,
  pub is_live: bool,
}

/// Structured video download or decoder failure rendered through localized status strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoFailure {
  FfmpegMissing,
  DecoderStopped(String),
  DownloadTimeout(u64),
  YtdlpMissing(String),
  YtdlpFailed(String),
}

impl VideoFailure {
  /// Render this failure using the active locale's infrastructure status strings.
  pub fn format(&self, strings: &crate::core::i18n::status_infra::InfraStatusStrings) -> String {
    match self {
      Self::FfmpegMissing => strings.youtube_video_ffmpeg_missing.to_string(),
      Self::DecoderStopped(detail) => strings.youtube_video_decoder_stopped(detail),
      Self::DownloadTimeout(secs) => strings.youtube_video_timeout(*secs),
      Self::YtdlpMissing(hint) => hint.clone(),
      Self::YtdlpFailed(detail) => strings.youtube_video_load_failed(detail),
    }
  }
}

/// User-facing state of the video layer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum VideoStatus {
  #[default]
  Idle,
  Fetching,
  Ready,
  Playing,
  NoVideo,
  Failed(String),
}

/// One decoded RGBA video frame shared between the decoder thread and the UI draw path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFrame {
  pub seq: u64,
  pub stamp: u64,
  pub width: u32,
  pub height: u32,
  pub rgba: Arc<[u8]>,
}

/// Single-slot mailbox holding only the newest decoded frame.
#[derive(Default)]
pub struct FrameSlot(Mutex<Option<Arc<VideoFrame>>>);

impl FrameSlot {
  /// Publish `frame`, replacing any unread earlier frame.
  pub fn publish(&self, frame: Arc<VideoFrame>) {
    let mut guard = self
      .0
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(frame);
  }

  /// Clone the latest published frame without removing it.
  pub fn latest(&self) -> Option<Arc<VideoFrame>> {
    self
      .0
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .clone()
  }
}

/// Audio playback clock sample updated on each tick.
#[derive(Clone, Copy, Debug)]
pub struct ClockSample {
  pub pos_ms: u64,
  pub at: Instant,
  pub playing: bool,
  pub hold: bool,
}

impl ClockSample {
  /// Extrapolate audio position at `now` while playing and not on hold.
  pub fn estimate_ms(self, now: Instant) -> u64 {
    if self.playing && !self.hold {
      let elapsed = now.saturating_duration_since(self.at).as_millis();
      self
        .pos_ms
        .saturating_add(u64::try_from(elapsed).unwrap_or(u64::MAX))
    } else {
      self.pos_ms
    }
  }
}

/// Shared audio playback clock read by the decoder worker without locking `App`.
pub struct VideoClock {
  sample: Mutex<ClockSample>,
  updated: Condvar,
}

impl VideoClock {
  /// Create a clock initialized from `sample`.
  pub fn new(sample: ClockSample) -> Self {
    Self {
      sample: Mutex::new(sample),
      updated: Condvar::new(),
    }
  }

  /// Store the latest tick sample and wake the waiters.
  pub fn update(&self, sample: ClockSample) {
    let mut guard = self
      .sample
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = sample;
    self.updated.notify_all();
  }

  /// Snapshot the latest clock sample.
  pub fn snapshot(&self) -> ClockSample {
    *self
      .sample
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
  }

  /// Wake the waiters without a new sample, for example to stop the decoder.
  pub fn wake(&self) {
    let _guard = self
      .sample
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    self.updated.notify_all();
  }

  /// Wait up to `timeout` for the next update, then snapshot the clock.
  pub fn wait_snapshot(&self, timeout: Duration) -> ClockSample {
    let guard = self
      .sample
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (guard, _) = self
      .updated
      .wait_timeout(guard, timeout)
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard
  }

  /// Extrapolated audio position in milliseconds at `now`.
  pub fn estimate_ms(&self, now: Instant) -> u64 {
    self.snapshot().estimate_ms(now)
  }
}

/// Shared failure cell written by the decoder worker and polled on the tick.
#[derive(Default)]
pub struct VideoWorkerStatus(Mutex<Option<VideoFailure>>);

impl VideoWorkerStatus {
  /// Record the first terminal worker failure.
  pub fn set_failed(&self, failure: VideoFailure) {
    let mut guard = self
      .0
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_none() {
      *guard = Some(failure);
    }
  }

  /// Take a pending failure once.
  pub fn take_failure(&self) -> Option<VideoFailure> {
    self
      .0
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .take()
  }
}

/// Scheduling decision for one decoded frame relative to the audio clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameAction {
  Drop,
  Wait(Duration),
  Publish,
}

/// Result delivered from the service-lane video download back to `App`.
#[derive(Debug)]
pub enum VideoFetchOutcome {
  Ready {
    file: Arc<TempPath>,
    meta: Option<VideoMeta>,
  },
  NoVideo,
  Failed(VideoFailure),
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
pub struct VideoInputs<'a> {
  pub playing: PlayingMedia<'a>,
  pub progress_ms: u64,
  pub is_playing: bool,
  pub duration_ms: u64,
  pub hold: bool,
  pub now: Instant,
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

/// The source size, when the two sides are known and not zero.
pub fn known_size(src_w: Option<u32>, src_h: Option<u32>) -> Option<(u32, u32)> {
  Some((src_w.filter(|&w| w > 0)?, src_h.filter(|&h| h > 0)?))
}

/// Compute even RGBA decode dimensions preserving source aspect within the output class ceiling.
pub fn decode_box(src_w: Option<u32>, src_h: Option<u32>, class: VideoClass) -> (u32, u32) {
  let (max_w, max_h) = class.decode_bounds();
  let Some((sw, sh)) = known_size(src_w, src_h) else {
    return (max_w & !1, max_h & !1);
  };
  let scale = (f64::from(max_w) / f64::from(sw))
    .min(f64::from(max_h) / f64::from(sh))
    .min(1.0);
  let even = |value: f64, limit: u32| -> u32 {
    let rounded = value.round().max(2.0) as u32;
    (rounded & !1).clamp(2, limit & !1)
  };
  (
    even(f64::from(sw) * scale, max_w),
    even(f64::from(sh) * scale, max_h),
  )
}

/// Select the ffmpeg output frame rate capped by output class and Kitty file transport support.
pub fn target_fps(src_fps: Option<f64>, class: VideoClass, kitty_files: bool) -> u32 {
  let cap = match class {
    VideoClass::Kitty if kitty_files => 30,
    VideoClass::Kitty => 15,
    VideoClass::Sixel | VideoClass::Cells => 25,
  };
  match src_fps {
    Some(fps) if fps.is_finite() && fps >= 1.0 => (fps.round() as u32).clamp(1, cap),
    _ => cap,
  }
}

/// True when the clock is more than 500 ms plus one frame period before `frame_ms`.
pub fn clock_went_back(clock_ms: u64, frame_ms: u64, period_ms: u64) -> bool {
  i128::from(clock_ms) - i128::from(frame_ms) < RESTART_BACK_MS - i128::from(period_ms)
}

/// True when the clock left the window around `frame_ms`: 500 ms back or 1500 ms ahead, each plus one frame period.
pub fn needs_restart(clock_ms: u64, frame_ms: u64, period_ms: u64) -> bool {
  clock_went_back(clock_ms, frame_ms, period_ms)
    || i128::from(clock_ms) - i128::from(frame_ms) > RESTART_AHEAD_MS + i128::from(period_ms)
}

/// True when a paused clock is more than two frame periods from `frame_ms`: a seek during the pause.
pub fn paused_seek(clock_ms: u64, frame_ms: u64, period_ms: u64) -> bool {
  clock_ms.abs_diff(frame_ms) > period_ms.saturating_mul(2)
}

/// Decide whether to drop, wait for, or publish a frame stamped at `frame_ms`.
pub fn frame_action(clock_ms: u64, frame_ms: u64, period_ms: u64) -> FrameAction {
  let period = i128::from(period_ms.max(1));
  let diff = i128::from(frame_ms) - i128::from(clock_ms);
  if diff < -period {
    FrameAction::Drop
  } else if diff > period / 2 {
    let wait_ms = u64::try_from(diff).unwrap_or(0).max(1);
    FrameAction::Wait(Duration::from_millis(wait_ms))
  } else {
    FrameAction::Publish
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn need(class: VideoClass) -> Option<VideoNeed> {
    Some(VideoNeed {
      class,
      kitty_files: false,
    })
  }

  fn inputs_with<'a>(
    playing: PlayingMedia<'a>,
    duration_ms: u64,
    hold: bool,
    need: Option<VideoNeed>,
  ) -> VideoInputs<'a> {
    VideoInputs {
      playing,
      progress_ms: 0,
      is_playing: true,
      duration_ms,
      hold,
      now: Instant::now(),
      need,
    }
  }

  #[test]
  fn new_youtube_uri_fetches_even_while_hold_is_true() {
    let plan = plan_video(
      VideoSlotState::default(),
      inputs_with(
        PlayingMedia::YouTube("youtube:dQw4w9WgXcQ"),
        212_000,
        true,
        need(VideoClass::Sixel),
      ),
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
    let inputs = inputs_with(
      PlayingMedia::YouTube("youtube:abc12345678"),
      180_000,
      false,
      need(VideoClass::Kitty),
    );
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
        inputs_with(
          PlayingMedia::NonYouTube,
          200_000,
          false,
          need(VideoClass::Sixel),
        ),
      ),
      VideoPlan::ClearToNoVideo
    );
    assert_eq!(
      plan_video(
        loaded,
        inputs_with(PlayingMedia::Nothing, 0, false, need(VideoClass::Sixel)),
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
        inputs_with(
          PlayingMedia::YouTube("youtube:abc12345678"),
          200_000,
          false,
          None,
        ),
      ),
      VideoPlan::Keep
    );
    assert_eq!(
      plan_video(
        VideoSlotState {
          in_flight_uri: Some("youtube:abc12345678"),
          ..Default::default()
        },
        inputs_with(
          PlayingMedia::YouTube("youtube:abc12345678"),
          200_000,
          false,
          None,
        ),
      ),
      VideoPlan::CancelFetch
    );
    assert_eq!(
      plan_video(
        VideoSlotState {
          loaded_uri: Some("youtube:old12345678"),
          ..Default::default()
        },
        inputs_with(
          PlayingMedia::YouTube("youtube:new12345678"),
          200_000,
          false,
          None,
        ),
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
        inputs_with(
          PlayingMedia::YouTube("youtube:failed12345"),
          200_000,
          false,
          need(VideoClass::Cells),
        ),
      ),
      VideoPlan::Keep
    );
    assert_eq!(
      plan_video(
        latched,
        inputs_with(
          PlayingMedia::YouTube("youtube:next1234567"),
          200_000,
          false,
          need(VideoClass::Cells),
        ),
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

  #[test]
  fn decode_box_preserves_aspect_with_even_sides_within_class_limits() {
    assert_eq!(
      decode_box(Some(640), Some(360), VideoClass::Sixel),
      (426, 240)
    );
    assert_eq!(
      decode_box(Some(640), Some(360), VideoClass::Cells),
      (426, 240)
    );
    assert_eq!(
      decode_box(Some(854), Some(480), VideoClass::Kitty),
      (640, 360)
    );
    assert_eq!(
      decode_box(Some(640), Some(480), VideoClass::Sixel),
      (320, 240)
    );
    assert_eq!(
      decode_box(Some(360), Some(640), VideoClass::Sixel),
      (134, 240)
    );
    assert_eq!(
      decode_box(Some(241), Some(181), VideoClass::Sixel),
      (240, 180)
    );
    assert_eq!(decode_box(None, None, VideoClass::Sixel), (426, 240));
    assert_eq!(
      decode_box(Some(0), Some(360), VideoClass::Kitty),
      (640, 360)
    );
  }

  #[test]
  fn a_missing_or_zero_side_makes_the_source_size_unknown() {
    assert_eq!(known_size(Some(640), Some(360)), Some((640, 360)));
    assert_eq!(known_size(Some(0), Some(360)), None);
    assert_eq!(known_size(Some(640), Some(0)), None);
    assert_eq!(known_size(None, Some(360)), None);
  }

  #[test]
  fn target_fps_respects_output_class_and_kitty_file_support() {
    assert_eq!(target_fps(Some(60.0), VideoClass::Sixel, false), 25);
    assert_eq!(target_fps(Some(24.0), VideoClass::Cells, false), 24);
    assert_eq!(target_fps(Some(60.0), VideoClass::Kitty, true), 30);
    assert_eq!(target_fps(Some(60.0), VideoClass::Kitty, false), 15);
    assert_eq!(target_fps(None, VideoClass::Kitty, false), 15);
    assert_eq!(target_fps(Some(0.0), VideoClass::Sixel, false), 25);
  }

  #[test]
  fn needs_restart_handles_near_zero_and_seeks_in_both_directions() {
    assert!(!needs_restart(0, 0, 40));
    assert!(!needs_restart(0, 540, 40));
    assert!(needs_restart(0, 541, 40));
    assert!(!needs_restart(1_540, 0, 40));
    assert!(needs_restart(1_541, 0, 40));
    assert!(needs_restart(2_000, 5_000, 40));
    assert!(needs_restart(8_000, 6_000, 40));
    assert!(!needs_restart(5_000, 5_000, 40));
  }

  #[test]
  fn a_paused_seek_is_more_than_two_frames_from_the_next_frame() {
    assert!(!paused_seek(10_000, 10_040, 40));
    assert!(!paused_seek(10_000, 10_080, 40));
    assert!(paused_seek(11_000, 10_040, 40));
    assert!(paused_seek(9_000, 10_040, 40));
    assert!(!needs_restart(11_000, 10_040, 40));
  }

  #[test]
  fn the_next_frame_of_a_one_fps_stream_does_not_restart_the_decoder() {
    assert!(!needs_restart(0, 1_000, 1_000));
    assert!(!needs_restart(80, 1_000, 1_000));
    assert!(!needs_restart(999, 0, 1_000));
    assert!(needs_restart(0, 1_501, 1_000));
  }

  #[test]
  fn only_a_jump_back_counts_as_the_clock_going_back() {
    assert!(clock_went_back(0, 5_000, 40));
    assert!(!clock_went_back(4_600, 5_000, 40));
    assert!(!clock_went_back(60_000, 5_000, 40));
  }

  #[test]
  fn frame_action_drops_late_waits_for_early_and_publishes_in_window() {
    assert_eq!(frame_action(100, 59, 40), FrameAction::Drop);
    assert_eq!(frame_action(100, 60, 40), FrameAction::Publish);
    assert_eq!(frame_action(100, 120, 40), FrameAction::Publish);
    assert_eq!(
      frame_action(100, 121, 40),
      FrameAction::Wait(Duration::from_millis(21))
    );
    assert_eq!(frame_action(0, 0, 40), FrameAction::Publish);
  }

  #[test]
  fn video_clock_extrapolates_only_while_playing_and_not_held() {
    let start = Instant::now();
    let clock = VideoClock::new(ClockSample {
      pos_ms: 1_000,
      at: start,
      playing: true,
      hold: false,
    });
    assert_eq!(clock.estimate_ms(start + Duration::from_millis(250)), 1_250);

    clock.update(ClockSample {
      pos_ms: 1_250,
      at: start,
      playing: false,
      hold: false,
    });
    assert_eq!(clock.estimate_ms(start + Duration::from_millis(250)), 1_250);

    clock.update(ClockSample {
      pos_ms: 1_250,
      at: start,
      playing: true,
      hold: true,
    });
    assert_eq!(clock.estimate_ms(start + Duration::from_millis(250)), 1_250);
  }

  #[test]
  fn frame_slot_keeps_only_the_newest_frame() {
    let slot = FrameSlot::default();
    assert!(slot.latest().is_none());
    let f1 = Arc::new(VideoFrame {
      seq: 1,
      stamp: 1,
      width: 2,
      height: 2,
      rgba: Arc::from([0u8; 16]),
    });
    let f2 = Arc::new(VideoFrame {
      seq: 2,
      stamp: 1,
      width: 2,
      height: 2,
      rgba: Arc::from([1u8; 16]),
    });
    slot.publish(f1);
    slot.publish(Arc::clone(&f2));
    assert_eq!(slot.latest(), Some(f2));
  }
}
