//! Own librespot output sink for Windows, replacing the fork's rodio one.
//!
//! The fork's `RodioSink` has three faults when the output device is unplugged:
//! - rodio's default error callback `eprintln!`s into the TUI
//! - `write` spins on `Sink::len() > 26` forever (a dead device never drains).
//! - `stop` calls `sleep_until_end()`.
//!
//! This sink stays silent, notices `DeviceNotAvailable` and bounds every wait,
//! so `RecoveringSink` sees an `Err` and recovers.

use librespot_playback::{
  audio_backend::{Sink, SinkError, SinkResult},
  config::AudioFormat,
  convert::Converter,
  decoder::AudioPacket,
  NUM_CHANNELS, SAMPLE_RATE,
};
use log::{debug, info, warn};
use rodio::cpal::traits::HostTrait;
use rodio::cpal::{
  Device, DeviceDescription, SampleFormat, StreamConfig, StreamError, SupportedStreamConfig,
};
use rodio::{ChannelCount, DeviceSinkBuilder, DeviceTrait, Player};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Queued buffers above which `write` waits.
const MAX_QUEUED: usize = 26;
/// How long the queue may sit without shrinking before `write` gives up.
const WRITE_STALL_LIMIT: Duration = Duration::from_secs(2);
const STOP_STALL_LIMIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the device thread checks if the system default output moved.
const DEFAULT_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const REOPEN_RETRY_MAX: Duration = Duration::from_secs(30);

use super::sink_wait::{default_moved, wait_decision, WaitDecision};

/// The whole description, because its name is a generic label such as
/// "Headphones". Not `id()`: cpal's WASAPI `id()` leaks a COM string per call.
fn default_output_description() -> Option<DeviceDescription> {
  let device = rodio::cpal::default_host().default_output_device()?;
  device.description().ok()
}

/// Wait until at most `threshold` buffers are queued. Never blocks for longer
/// than `stall_limit` without the queue shrinking.
fn wait_for_queue(
  player: &Player,
  lost: &AtomicBool,
  threshold: usize,
  stall_limit: Duration,
) -> WaitDecision {
  let mut best = usize::MAX;
  let mut progress_at = Instant::now();
  loop {
    let queued = player.len();
    if queued < best {
      best = queued;
      progress_at = Instant::now();
    }
    let decision = wait_decision(
      queued,
      threshold,
      lost.load(Ordering::Relaxed),
      progress_at.elapsed(),
      stall_limit,
    );
    if decision != WaitDecision::KeepWaiting {
      return decision;
    }
    std::thread::sleep(POLL);
  }
}

pub struct SpotatuiSink {
  player: Player,
  lost: Arc<AtomicBool>,
  /// Dropping this lets the device thread release the stream.
  _keepalive: mpsc::Sender<()>,
  /// Set by the device thread when the system default output moved.
  default_moved: Arc<AtomicBool>,
  format: AudioFormat,
  retry_at: Instant,
  retry_delay: Duration,
}

/// Stands in when the device cannot be opened, so the failure reaches
/// `RecoveringSink` as an error instead of a panic.
struct UnavailableSink(String);

impl Sink for UnavailableSink {
  fn start(&mut self) -> SinkResult<()> {
    Err(SinkError::ConnectionRefused(self.0.clone()))
  }
  fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
    Err(SinkError::NotConnected(self.0.clone()))
  }
}

/// Builder with the signature of `audio_backend::SinkBuilder`.
pub fn mk_spotatui_sink(device: Option<String>, format: AudioFormat) -> Box<dyn Sink> {
  match SpotatuiSink::open(device, format) {
    Ok(sink) => Box::new(sink),
    Err(e) => {
      warn!("Could not open audio output: {e}");
      Box::new(UnavailableSink(e))
    }
  }
}

fn sample_format(format: AudioFormat) -> SampleFormat {
  match format {
    AudioFormat::F64 => SampleFormat::F64,
    AudioFormat::F32 => SampleFormat::F32,
    AudioFormat::S32 => SampleFormat::I32,
    AudioFormat::S24 | AudioFormat::S24_3 => SampleFormat::I24,
    AudioFormat::S16 => SampleFormat::I16,
  }
}

/// Try the source rate only for stereo devices that mix at a different rate.
fn native_stereo_config(default: &StreamConfig) -> Option<StreamConfig> {
  (default.channels == u16::from(NUM_CHANNELS) && default.sample_rate != SAMPLE_RATE).then_some(
    StreamConfig {
      sample_rate: SAMPLE_RATE,
      ..*default
    },
  )
}

/// Picks the output device and its mix configuration. Called on the audio
/// thread so the lookups are bounded by `OPEN_TIMEOUT` too.
fn select_device_and_config(
  requested: Option<&str>,
) -> Result<(Device, SupportedStreamConfig, Option<DeviceDescription>), String> {
  let host = rodio::cpal::default_host();
  let device = match requested {
    Some(name) => host
      .output_devices()
      .map_err(|e| format!("cannot list audio devices: {e}"))?
      .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
      .ok_or_else(|| format!("audio device \"{name}\" is not available"))?,
    None => host
      .default_output_device()
      .ok_or_else(|| "no audio output device available".to_string())?,
  };
  let description = device.description().ok();
  info!(
    "Using audio device: {}",
    description.as_ref().map_or("[unknown name]", |d| d.name())
  );

  let config = device
    .default_output_config()
    .map_err(|e| format!("no default output config: {e}"))?;
  Ok((device, config, description))
}

impl SpotatuiSink {
  fn open(requested: Option<String>, format: AudioFormat) -> Result<Self, String> {
    let lost = Arc::new(AtomicBool::new(false));
    let on_error = {
      let lost = Arc::clone(&lost);
      move |err: StreamError| {
        // rodio's default callback `eprintln!`s, which corrupts the TUI.
        if matches!(err, StreamError::DeviceNotAvailable) {
          lost.store(true, Ordering::Relaxed);
          warn!("Audio output device was removed");
        } else {
          debug!("audio stream error: {err}");
        }
      }
    };

    let moved = Arc::new(AtomicBool::new(false));
    let moved_flag = Arc::clone(&moved);
    let (init_tx, init_rx) = mpsc::channel::<Result<Player, String>>();
    let (keepalive_tx, keepalive_rx) = mpsc::channel::<()>();
    // The device lookup and config queries also run on this thread, so
    // OPEN_TIMEOUT bounds the entire open. cpal streams are not `Send` on
    // WASAPI: open and own it on its own thread.
    std::thread::Builder::new()
      .name("spotatui-stream-audio".to_string())
      .spawn(move || {
        let (device, config, mut seen) = match select_device_and_config(requested.as_deref()) {
          Ok(selected) => selected,
          Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
          }
        };
        // CPAL enumerates WASAPI formats by probing many combinations of
        // sample rate and sample type. Try native stereo directly, then the
        // device mix rate. Keep Rodio's full fallback if those fail.
        let build = || {
          DeviceSinkBuilder::default()
            .with_device(device.clone())
            .with_sample_format(sample_format(format))
            .with_error_callback(on_error.clone())
        };
        let default = config.config();
        let fallback = || build().with_config(&default).open_sink_or_fallback();
        let opened = if let Some(native) = native_stereo_config(&default) {
          build()
            .with_config(&native)
            .open_stream()
            .or_else(|_| fallback())
        } else {
          fallback()
        };
        match opened {
          Ok(mut stream) => {
            // Its drop warning goes to stderr by default.
            stream.log_on_drop(false);
            debug!("Opened streaming audio output: {:?}", stream.config());
            let player = Player::connect_new(stream.mixer());
            if init_tx.send(Ok(player)).is_err() {
              return;
            }
            // Each change of the default raises the flag once.
            while requested.is_none()
              && keepalive_rx.recv_timeout(DEFAULT_CHECK_INTERVAL)
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
              let now = default_output_description();
              if default_moved(seen.as_ref(), now.as_ref()) {
                moved_flag.store(true, Ordering::Relaxed);
              }
              seen = now.or(seen);
            }
            let _ = keepalive_rx.recv();
          }
          Err(e) => {
            let _ = init_tx.send(Err(e.to_string()));
          }
        }
      })
      .map_err(|e| format!("spawning audio thread: {e}"))?;

    let player = init_rx
      .recv_timeout(OPEN_TIMEOUT)
      .map_err(|_| "audio output thread did not open a device".to_string())??;
    debug!("Streaming audio sink was created");
    Ok(Self {
      player,
      lost,
      _keepalive: keepalive_tx,
      default_moved: moved,
      format,
      retry_at: Instant::now(),
      retry_delay: DEFAULT_CHECK_INTERVAL,
    })
  }

  /// Reopen on the system default output when it moved to another device that
  /// is still available, so no stream error ever reports the move.
  /// A failed open stays pending and is retried with a doubling delay, because
  /// a Bluetooth output can become the default before it can open.
  fn follow_default_output(&mut self) {
    if Instant::now() < self.retry_at || !self.default_moved.swap(false, Ordering::Relaxed) {
      return;
    }
    info!("Default audio output changed; reopening the streaming output");
    match Self::open(None, self.format) {
      Ok(reopened) => {
        reopened.player.play();
        *self = reopened;
      }
      Err(e) => {
        warn!("Could not open the new default audio output: {e}");
        self.default_moved.store(true, Ordering::Relaxed);
        self.retry_at = Instant::now() + self.retry_delay;
        self.retry_delay = (self.retry_delay * 2).min(REOPEN_RETRY_MAX);
      }
    }
  }

  fn removed() -> SinkError {
    SinkError::OnWrite("audio output device was removed".to_string())
  }
}

impl Sink for SpotatuiSink {
  fn start(&mut self) -> SinkResult<()> {
    if self.lost.load(Ordering::Relaxed) {
      return Err(Self::removed());
    }
    self.player.play();
    Ok(())
  }

  fn stop(&mut self) -> SinkResult<()> {
    // Let the tail play out, but never wait on a device that cannot.
    wait_for_queue(&self.player, &self.lost, 0, STOP_STALL_LIMIT);
    self.player.pause();
    Ok(())
  }

  fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
    if self.lost.load(Ordering::Relaxed) {
      return Err(Self::removed());
    }
    let samples = packet
      .samples()
      .map_err(|e| SinkError::OnWrite(e.to_string()))?;
    let samples_f32 = converter.f64_to_f32(samples);
    let (Some(channels), Some(rate)) = (
      ChannelCount::new(u16::from(NUM_CHANNELS)),
      std::num::NonZero::new(SAMPLE_RATE),
    ) else {
      return Err(SinkError::InvalidParams("bad audio format".to_string()));
    };
    self.follow_default_output();
    self.player.append(rodio::buffer::SamplesBuffer::new(
      channels,
      rate,
      samples_f32,
    ));

    match wait_for_queue(&self.player, &self.lost, MAX_QUEUED, WRITE_STALL_LIMIT) {
      WaitDecision::Lost => Err(Self::removed()),
      WaitDecision::Stalled => Err(SinkError::OnWrite(
        "audio output stopped consuming samples".to_string(),
      )),
      WaitDecision::Done | WaitDecision::KeepWaiting => Ok(()),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_stereo_at_a_different_mix_rate_needs_a_native_rate_attempt() {
    let mut mix = StreamConfig {
      channels: 2,
      sample_rate: 48_000,
      buffer_size: rodio::cpal::BufferSize::Default,
    };
    let native = native_stereo_config(&mix).unwrap();
    assert_eq!(native.sample_rate, 44_100);
    assert_eq!(native.channels, mix.channels);
    assert_eq!(native.buffer_size, mix.buffer_size);
    assert!(native_stereo_config(&native).is_none());
    for channels in [1, 6, 8] {
      mix.channels = channels;
      assert!(native_stereo_config(&mix).is_none());
    }
  }

  #[test]
  #[ignore = "offline performance benchmark"]
  fn perf_windows_packet() {
    let mut converter = Converter::new(None);
    let samples = std::hint::black_box([0.3; 2048]);
    crate::core::test_helpers::measure("convert_stereo_1024", 1000, || {
      converter.f64_to_f32(&samples)
    });
  }

  #[test]
  fn an_unopenable_device_sink_fails_start_instead_of_panicking() {
    let mut sink = UnavailableSink("gone".into());
    assert!(sink.start().is_err());
  }

  #[test]
  #[ignore = "opens the default Windows output and sends only silence"]
  fn measure_windows_output_open_and_first_mixer_pull() {
    use rodio::Source;
    use std::sync::atomic::AtomicU64;

    let mut opens = Vec::new();
    let mut pulls = Vec::new();
    for i in 0..34 {
      let start = Instant::now();
      let mut sink = SpotatuiSink::open(None, AudioFormat::default()).unwrap();
      let opened = start.elapsed().as_nanos();
      sink.start().unwrap();
      let first = Arc::new(AtomicU64::new(0));
      let stamp = Arc::clone(&first);
      let silence = rodio::buffer::SamplesBuffer::new(
        ChannelCount::new(2).unwrap(),
        std::num::NonZero::new(SAMPLE_RATE).unwrap(),
        vec![0.0f32; 2048],
      );
      // The period exceeds the entire buffer, so only its first read is timed.
      sink
        .player
        .append(silence.periodic_access(Duration::from_secs(2), move |_| {
          stamp.store(start.elapsed().as_nanos() as u64, Ordering::Release);
        }));
      sink.stop().unwrap();
      let pulled = first.load(Ordering::Acquire);
      assert!(u128::from(pulled) >= opened);
      if i >= 3 {
        opens.push(opened);
        pulls.push(pulled);
      }
      drop(sink);
      std::thread::sleep(Duration::from_millis(100));
    }
    println!("perf windows_output_open batch=1 ns={opens:?}");
    println!("perf windows_first_mixer_pull batch=1 ns={pulls:?}");
  }

  #[test]
  #[ignore = "requires an audio output device"]
  fn the_default_device_opens_and_stops_without_hanging() {
    let mut sink = SpotatuiSink::open(None, AudioFormat::default()).expect("open default device");
    sink.start().unwrap();
    sink.stop().unwrap();
  }
}
