use super::analyzer::{
  create_shared_analyzer, recent_audio, spectrum_for, RecentAudio, SharedAnalyzer, SpectrumData,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_os = "windows"))]
use cpal::BufferSize;
use cpal::{Device, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Manages audio capture from system output (loopback)
pub struct AudioCaptureManager {
  _stream: Stream,
  analyzer: SharedAnalyzer,
  active: Arc<AtomicBool>,
}

impl AudioCaptureManager {
  /// Create a new audio capture manager sized for `display_bars`
  /// Returns None if no suitable audio device is found
  pub fn new(display_bars: usize) -> Option<Self> {
    let host = cpal::default_host();

    // Try to find a loopback/monitor device
    let device = Self::find_loopback_device(&host)?;

    // Device name is now stored internally for debugging if needed
    let _device_name = device
      .description()
      .ok()
      .map(|description| description.name().to_string());

    // Get a compatible config that won't interfere with playback
    let config = Self::get_compatible_config(&device)?;

    let analyzer = create_shared_analyzer(config.sample_rate, display_bars);
    let active = Arc::new(AtomicBool::new(true));

    let stream = Self::build_stream(&device, &config, analyzer.clone(), active.clone())?;

    // Start the stream
    if stream.play().is_err() {
      return None;
    }

    Some(Self {
      _stream: stream,
      analyzer,
      active,
    })
  }

  /// Get the current spectrum data, sized to `desired_bars` (the analyzer
  /// rebuilds its plan when the count changes, and clamps unsupportable counts)
  pub fn get_spectrum(&self, desired_bars: usize) -> Option<SpectrumData> {
    if !self.active.load(Ordering::Relaxed) {
      return None;
    }

    spectrum_for(&self.analyzer, desired_bars)
  }

  /// The newest tenth of a second as a mono mix, while the stream lives.
  pub fn recent_audio(&self) -> Option<RecentAudio> {
    if !self.active.load(Ordering::Relaxed) {
      return None;
    }

    recent_audio(&self.analyzer)
  }

  /// Check if audio capture is currently active
  pub fn is_active(&self) -> bool {
    self.active.load(Ordering::Relaxed)
  }

  /// Find system output capture without treating a microphone as a fallback.
  #[cfg_attr(
    not(any(target_os = "windows", target_os = "linux", target_os = "macos")),
    allow(unused_variables)
  )]
  fn find_loopback_device(host: &cpal::Host) -> Option<Device> {
    #[cfg(target_os = "windows")]
    {
      // WASAPI captures loopback from an output endpoint.
      host.default_output_device()
    }

    #[cfg(target_os = "linux")]
    {
      // CPAL's ALSA backend can expose explicit monitor or loopback inputs.
      host
        .input_devices()
        .ok()?
        .filter_map(|device| {
          let description = device.description().ok()?;
          linux_monitor_priority(description.name()).map(|rank| (rank, device))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, device)| device)
    }

    #[cfg(target_os = "macos")]
    {
      // macOS has no system loopback: the user routes output through a
      // virtual device (BlackHole, Loopback) and sets it as the default input.
      host.default_input_device()
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    None
  }

  /// Get a stream config that won't interfere with playback
  /// Uses default buffer size to let the audio server manage timing
  fn get_compatible_config(device: &Device) -> Option<StreamConfig> {
    #[cfg(target_os = "windows")]
    {
      if let Ok(config) = device.default_output_config() {
        return Some(config.into());
      }
    }

    #[cfg(not(target_os = "windows"))]
    {
      // Get the default config and ensure we use default buffer size
      if let Ok(config) = device.default_input_config() {
        let stream_config = StreamConfig {
          channels: config.channels(),
          sample_rate: config.sample_rate(),
          // Use Default buffer size - let PipeWire/PulseAudio manage this
          // This is critical for avoiding audio interference
          buffer_size: BufferSize::Default,
        };
        return Some(stream_config);
      }
    }

    None
  }

  /// Build the audio input stream
  fn build_stream(
    device: &Device,
    config: &StreamConfig,
    analyzer: SharedAnalyzer,
    active: Arc<AtomicBool>,
  ) -> Option<Stream> {
    let channels = config.channels as usize;
    let active_clone = active.clone();

    let data_callback = move |data: &[f32], _: &cpal::InputCallbackInfo| {
      if let Ok(mut analyzer) = analyzer.lock() {
        analyzer.push_frames(data, channels);
      }
    };

    let error_callback = move |_err: cpal::StreamError| {
      // Silently deactivate on error to avoid corrupting TUI
      active_clone.store(false, Ordering::Relaxed);
    };

    device
      .build_input_stream(config, data_callback, error_callback, None)
      .ok()
  }
}

impl Drop for AudioCaptureManager {
  fn drop(&mut self) {
    self.active.store(false, Ordering::Relaxed);
  }
}

#[cfg(any(target_os = "linux", test))]
fn linux_monitor_priority(name: &str) -> Option<u8> {
  let name = name.to_ascii_lowercase();
  if !name.contains("monitor") && !name.contains("loopback") {
    return None;
  }
  Some(if name.contains("bluez") || name.contains("bluetooth") {
    0
  } else if name.contains("speaker") || name.contains("analog") {
    1
  } else if name.contains("hdmi") {
    3
  } else {
    2
  })
}

#[cfg(test)]
mod device_selection_tests {
  use super::linux_monitor_priority;

  #[test]
  fn linux_recognizes_monitors_and_preserves_priority() {
    assert_eq!(linux_monitor_priority("bluez Bluetooth Monitor"), Some(0));
    assert_eq!(linux_monitor_priority("Analog Speakers Monitor"), Some(1));
    assert_eq!(linux_monitor_priority("ALSA Loopback"), Some(2));
    assert_eq!(linux_monitor_priority("HDMI Monitor"), Some(3));
  }

  #[test]
  fn linux_does_not_consider_normal_audio_inputs() {
    for name in [
      "default",
      "Built-in Analog Microphone",
      "Bluetooth Headset",
      "USB Webcam",
    ] {
      assert_eq!(linux_monitor_priority(name), None);
    }
  }
}
