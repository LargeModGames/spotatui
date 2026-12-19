use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::cavacore::{
  max_bars_per_channel, Cava, CavaBuilder, Channels, DEFAULT_NOISE_REDUCTION, MAX_SAMPLE_RATE,
};

/// cavacore was written for 16-bit-scale samples (cava's own f32 input path
/// multiplies by USHRT_MAX); cpal/PipeWire deliver f32 in [-1, 1], so scale up
/// before the f64 cast or autosens ramps against a mis-scaled noise floor.
const SAMPLE_SCALE: f64 = 32768.0;

/// Cap on cavacore's autosens gain. Uncapped autosens (cava's behavior)
/// normalizes ANY input level to full-scale bars given a few seconds; the cap
/// (~+15 dB of boost) still evens out track-to-track loudness but keeps
/// genuinely quiet audio rendering short bars instead of climbing to 100%.
const MAX_AUTOSENS_GAIN: f64 = 6.0;

/// Spectrum data for visualization
#[derive(Clone, Debug, Default)]
pub struct SpectrumData {
  /// Normalized bars (0.0-1.0) in cava's default stereo display order: left
  /// channel reversed on the left half (treble at the outer edge, bass at the
  /// center), right channel forward on the right half.
  pub bands: Vec<f32>,
  /// The newest stretch of the capture as a mono mix from -1 to 1, oldest
  /// first, thinned to `WAVE_POINTS`: what the terminal's oscilloscope-style
  /// visualizers trace.
  pub wave: Vec<f32>,
  /// How many capture frames came in so far: unchanged means no new audio.
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub written: u64,
}

/// Points in `SpectrumData::wave`, and the stretch of audio they cover.
const WAVE_POINTS: usize = 480;
const WAVE_SECONDS: f32 = 0.05;

/// The newest samples of the capture as a mono mix from -1 to 1, oldest first,
/// for a frontend that runs its own analysis.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub struct RecentAudio {
  pub samples: Vec<f32>,
  pub sample_rate: u32,
  /// How many frames came in so far: unchanged means no new audio.
  pub written: u64,
}

/// Audio analyzer wrapping the vendored cavacore engine: log-spaced per-bar
/// cutoffs over bass/mid/treble FFTs, integral smoothing, gravity fall-off and
/// autosens (one persistent gain, fast duck / slow recovery). Runs in stereo
/// and mirrors the two channels like cava's default display.
pub struct AudioAnalyzer {
  cava: Cava,
  sample_rate: u32,
  /// Bars per audio channel; the display shows twice this, mirrored.
  bars_per_channel: usize,
  /// Interleaved stereo 16-bit-scale samples awaiting the next `process()`.
  pending: Vec<f64>,
  /// Raw engine output: [left 0..bpc][right bpc..2bpc], each bass to treble.
  output: Box<[f64]>,
  spectrum: SpectrumData,
  /// The newest tenth of a second as a mono mix, read by `recent_audio`.
  recent: VecDeque<f32>,
  written: u64,
}

impl AudioAnalyzer {
  pub fn new(sample_rate: u32, display_bars: usize) -> Self {
    let sample_rate = clamp_sample_rate(sample_rate);
    Self::with_plan(
      sample_rate,
      clamp_bars_per_channel(sample_rate, display_bars / 2),
    )
  }

  /// Build the cavacore plan, the buffers it sizes, and an empty capture ring:
  /// a new sample rate starts from the same state a fresh analyzer does.
  fn with_plan(sample_rate: u32, bars_per_channel: usize) -> Self {
    let cava = build_cava(sample_rate, bars_per_channel);
    let output = cava.make_output();

    Self {
      spectrum: SpectrumData {
        bands: vec![0.0; output.len()],
        ..SpectrumData::default()
      },
      pending: Vec::new(),
      output,
      cava,
      sample_rate,
      bars_per_channel,
      recent: VecDeque::with_capacity(recent_len(sample_rate)),
      written: 0,
    }
  }

  /// A new cavacore plan for a new display bar count (a resize or a style
  /// switch), as cava does on resize. The capture ring is not the plan's and stays.
  pub fn set_bars(&mut self, display_bars: usize) {
    let bars_per_channel = clamp_bars_per_channel(self.sample_rate, display_bars / 2);
    if bars_per_channel != self.bars_per_channel {
      self.cava = build_cava(self.sample_rate, bars_per_channel);
      self.output = self.cava.make_output();
      self.spectrum.bands = vec![0.0; self.output.len()];
      self.pending.clear();
      self.bars_per_channel = bars_per_channel;
    }
  }

  /// Adopt the rate the audio server actually negotiated. Only the PipeWire
  /// backend renegotiates after construction, so cpal builds never call this.
  #[allow(dead_code)]
  pub fn set_sample_rate(&mut self, sample_rate: u32) {
    let sample_rate = clamp_sample_rate(sample_rate);
    if sample_rate != self.sample_rate {
      let bars_per_channel = clamp_bars_per_channel(sample_rate, self.bars_per_channel);
      *self = Self::with_plan(sample_rate, bars_per_channel);
    }
  }

  /// Push interleaved capture frames. Owning the channel rule here keeps both
  /// capture backends from restating it: channels 0/1 pass through to cava's
  /// stereo pipeline, a mono device duplicates. Deinterleaving and the 16-bit
  /// scaling happen in one pass into `pending`, so callers on the audio
  /// thread need no temporary buffer.
  pub fn push_frames(&mut self, data: &[f32], channels: usize) {
    let channels = channels.max(1);
    for frame in data.chunks_exact(channels) {
      let left = frame[0];
      let right = if channels > 1 { frame[1] } else { left };
      self.pending.push(f64::from(left) * SAMPLE_SCALE);
      self.pending.push(f64::from(right) * SAMPLE_SCALE);
      self.recent.push_back((left + right) / 2.0);
      self.written += 1;
    }
    let excess = self
      .recent
      .len()
      .saturating_sub(recent_len(self.sample_rate));
    self.recent.drain(..excess);

    // Keep only the newest samples, matching cavacore's own sliding window, so
    // a stalled UI cannot grow the backlog. Whole frames in means the cap (an
    // even number) stays channel-aligned.
    let max_pending = self.cava.input_len();
    if self.pending.len() > max_pending {
      let excess = self.pending.len() - max_pending;
      self.pending.drain(..excess);
    }
  }

  /// Process buffered samples and update spectrum
  pub fn process(&mut self) -> SpectrumData {
    // Zero new samples still executes: cavacore keeps applying gravity and the
    // integral filter to the stale window, which is what animates bars falling
    // after pause instead of freezing them.
    self.cava.execute(&self.pending, &mut self.output);
    self.pending.clear();

    mirror_stereo_bands(&self.output, &mut self.spectrum.bands);
    thin_wave(&self.recent, self.sample_rate, &mut self.spectrum.wave);
    self.spectrum.written = self.written;

    self.spectrum.clone()
  }

  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub fn recent(&self) -> RecentAudio {
    RecentAudio {
      samples: self.recent.iter().copied().collect(),
      sample_rate: self.sample_rate,
      written: self.written,
    }
  }
}

/// The newest `WAVE_SECONDS` of `recent`, thinned to `WAVE_POINTS` evenly
/// spaced samples, oldest first.
fn thin_wave(recent: &VecDeque<f32>, sample_rate: u32, wave: &mut Vec<f32>) {
  wave.clear();
  let span = ((sample_rate as f32 * WAVE_SECONDS) as usize).min(recent.len());
  if span == 0 {
    return;
  }
  let start = recent.len() - span;
  let points = WAVE_POINTS.min(span);
  wave.extend((0..points).map(|i| recent[start + i * span / points]));
}

fn recent_len(sample_rate: u32) -> usize {
  sample_rate as usize / 10
}

/// cava.c's default stereo display order (its `p.stereo` mirroring loop with
/// `reverse = 0`): display position n < bars/2 shows the left channel at index
/// bars/2 - n - 1 (reversed), position n >= bars/2 shows the right channel at
/// index n - bars/2 (forward). Bass meets in the middle.
fn mirror_stereo_bands(output: &[f64], bands: &mut [f32]) {
  let bars_per_channel = output.len() / 2;
  for n in 0..bars_per_channel {
    bands[n] = output[bars_per_channel - n - 1].clamp(0.0, 1.0) as f32;
    bands[bars_per_channel + n] = output[bars_per_channel + n].clamp(0.0, 1.0) as f32;
  }
}

/// Floor 4 (not 1): build_cava caps `freq_end` at Nyquist but never below 2,
/// so any admitted rate must keep Nyquist >= 2 or the builder's sanity check
/// rejects the range and the expect below panics.
fn clamp_sample_rate(sample_rate: u32) -> u32 {
  sample_rate.clamp(4, MAX_SAMPLE_RATE)
}

fn clamp_bars_per_channel(sample_rate: u32, bars_per_channel: usize) -> usize {
  bars_per_channel.clamp(1, max_bars_per_channel(sample_rate))
}

fn build_cava(sample_rate: u32, bars_per_channel: usize) -> Cava {
  // cava's default range, with the top capped at Nyquist for low-rate devices
  // (and the start kept under the top for absurdly low ones).
  let freq_end = 10_000.min(sample_rate / 2);
  let freq_start = 50.min(freq_end - 1).max(1);

  CavaBuilder::default()
    .bars_per_channel(bars_per_channel)
    .sample_rate(sample_rate)
    .audio_channels(Channels::Stereo)
    .enable_autosens(true)
    .max_sens(MAX_AUTOSENS_GAIN)
    .noise_reduction(DEFAULT_NOISE_REDUCTION)
    .frequency_range(freq_start..freq_end)
    .build()
    .expect("cavacore build with pre-clamped parameters")
}

/// Thread-safe wrapper for AudioAnalyzer
pub type SharedAnalyzer = Arc<Mutex<AudioAnalyzer>>;

pub fn create_shared_analyzer(sample_rate: u32, display_bars: usize) -> SharedAnalyzer {
  Arc::new(Mutex::new(AudioAnalyzer::new(sample_rate, display_bars)))
}

/// Resize to `desired_bars` and read the next frame of spectrum data. Both
/// capture backends share this so the "resize before you read" ordering is
/// stated once.
pub fn spectrum_for(analyzer: &SharedAnalyzer, desired_bars: usize) -> Option<SpectrumData> {
  let mut analyzer = analyzer.lock().ok()?;
  analyzer.set_bars(desired_bars);
  Some(analyzer.process())
}

/// The newest tenth of a second, without running cava.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn recent_audio(analyzer: &SharedAnalyzer) -> Option<RecentAudio> {
  Some(analyzer.lock().ok()?.recent())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  #[ignore = "offline performance benchmark"]
  fn perf_spectrum() {
    crate::core::test_helpers::measure("analyzer_setup_48k", 20, || {
      AudioAnalyzer::new(48_000, 150)
    });
    let mut analyzer = AudioAnalyzer::new(48_000, 150);
    let packet: Vec<_> = (0..1600).map(|i| (i as f32 * 0.04).sin()).collect();
    crate::core::test_helpers::measure("spectrum_48k", 20, || {
      analyzer.push_frames(&packet, 2);
      analyzer.process()
    });
  }

  #[test]
  fn push_scales_samples_to_16_bit_range() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[1.0, -0.5], 2);
    assert_eq!(analyzer.pending, vec![32_768.0, -16_384.0]);
  }

  #[test]
  fn a_new_band_count_keeps_the_recent_audio_and_its_count() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[0.5, 0.5, -0.25, -0.25], 2);

    analyzer.set_bars(40);

    let recent = analyzer.recent();
    assert_eq!(recent.written, 2);
    assert_eq!(recent.samples, vec![0.5, -0.25]);
    assert!(analyzer.pending.is_empty());
  }

  #[test]
  fn mono_capture_frames_are_duplicated_to_both_channels() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[1.0, -0.5], 1);
    assert_eq!(
      analyzer.pending,
      vec![32_768.0, 32_768.0, -16_384.0, -16_384.0]
    );
  }

  #[test]
  fn extra_capture_channels_are_dropped_after_the_stereo_pair() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    // One 5.1 frame: only front left/right reach the engine.
    analyzer.push_frames(&[1.0, -1.0, 0.5, 0.25, 0.125, 0.0625], 6);
    assert_eq!(analyzer.pending, vec![32_768.0, -32_768.0]);
  }

  #[test]
  fn pending_backlog_keeps_the_newest_samples() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    let max_pending = analyzer.cava.input_len();
    analyzer.push_frames(&vec![0.0; max_pending], 2);
    analyzer.push_frames(&[1.0, 1.0], 2);

    assert_eq!(analyzer.pending.len(), max_pending);
    assert_eq!(analyzer.pending.last(), Some(&32_768.0));
  }

  #[test]
  fn process_drains_pending_and_reports_requested_bars() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[0.25; 512], 2);

    let spectrum = analyzer.process();

    assert!(analyzer.pending.is_empty());
    assert_eq!(spectrum.bands.len(), 12);
  }

  #[test]
  fn set_bars_rebuilds_the_plan_for_the_new_count() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.set_bars(40);
    assert_eq!(analyzer.process().bands.len(), 40);
  }

  #[test]
  fn bands_are_mirrored_like_cavas_stereo_display() {
    // Engine output: [left: 0.1, 0.2, 0.3][right: 0.4, 0.5, 0.6].
    let mut bands = vec![0.0f32; 6];
    mirror_stereo_bands(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], &mut bands);

    // Left half reversed (treble at the outer edge), right half forward.
    assert_eq!(bands, vec![0.3, 0.2, 0.1, 0.4, 0.5, 0.6]);
  }

  #[test]
  fn bars_are_clamped_to_what_the_sample_rate_supports() {
    // 8 kHz -> treble buffer 128 -> at most 65 bars per channel.
    let analyzer = AudioAnalyzer::new(8_000, 512);
    assert_eq!(analyzer.bars_per_channel, 65);
    assert_eq!(analyzer.spectrum.bands.len(), 130);
  }

  #[test]
  fn degenerate_sample_rates_never_panic_the_builder() {
    for rate in [0, 1, 2, 3, 4, 7_999] {
      let mut analyzer = AudioAnalyzer::new(rate, 12);
      analyzer.set_sample_rate(5);
      let _ = analyzer.process();
    }
  }

  #[test]
  fn recent_audio_is_a_mono_mix_oldest_first_with_a_count_of_frames() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[1.0, 0.0, -0.5, -0.5], 2);
    analyzer.push_frames(&[0.25, 0.25], 2);

    let recent = analyzer.recent();

    assert_eq!(recent.samples, vec![0.5, -0.5, 0.25]);
    assert_eq!(recent.sample_rate, 48_000);
    assert_eq!(recent.written, 3);
  }

  #[test]
  fn the_wave_is_the_newest_stretch_thinned_and_oldest_first() {
    let recent: VecDeque<f32> = (0..10_000).map(|i| i as f32).collect();
    let mut wave = Vec::new();
    thin_wave(&recent, 48_000, &mut wave);
    // 50 ms at 48 kHz is 2400 samples, thinned to 480 points.
    assert_eq!(wave.len(), WAVE_POINTS);
    assert_eq!(wave[0], 7_600.0);
    assert!(wave.windows(2).all(|p| p[1] > p[0]));
    assert!(*wave.last().unwrap() <= 9_999.0);

    thin_wave(&VecDeque::new(), 48_000, &mut wave);
    assert!(wave.is_empty());
  }

  #[test]
  fn recent_audio_keeps_only_the_newest_tenth_of_a_second() {
    let mut analyzer = AudioAnalyzer::new(8_000, 12);
    analyzer.push_frames(&vec![1.0; 2 * 900], 2);
    analyzer.push_frames(&[0.25, 0.25], 2);

    let recent = analyzer.recent();

    assert_eq!(recent.samples.len(), 800);
    assert_eq!(recent.samples.last(), Some(&0.25));
  }

  #[test]
  fn sample_rate_change_rebuilds_without_panicking() {
    let mut analyzer = AudioAnalyzer::new(48_000, 12);
    analyzer.push_frames(&[0.5; 256], 2);
    analyzer.set_sample_rate(44_100);

    let spectrum = analyzer.process();
    assert_eq!(spectrum.bands.len(), 12);
  }
}
