//! Own librespot output sink for Windows, replacing the fork's rodio one.
//!
//! This sink keeps Rodio's errors out of the TUI, notices device loss and bounds every wait,
//! so `RecoveringSink` sees an `Err` and recovers.

use librespot_playback::{
  audio_backend::{PcmQueue, Sink, SinkError, SinkResult},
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
use rodio::{ChannelCount, DeviceSinkBuilder, DeviceTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Queued buffers above which `write` waits.
const MAX_QUEUED: usize = 26;
/// Let the new decoder fill more than a single short packet before the
/// next mixer callback returns the old generation (8 x 128 frames = 23 ms).
const SWITCH_RESERVE: usize = 8;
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

// Expose one fixed stereo stream to the mixer. Otherwise an empty queue
// initially reports mono, and each packet boundary can reset the resampler.
struct Stereo<I>(I);

impl<I: Iterator<Item = f32>> Iterator for Stereo<I> {
  type Item = f32;

  #[inline]
  fn next(&mut self) -> Option<f32> {
    self.0.next()
  }
}

impl<I: Iterator<Item = f32>> rodio::Source for Stereo<I> {
  fn current_span_len(&self) -> Option<usize> {
    None
  }

  fn channels(&self) -> ChannelCount {
    ChannelCount::new(u16::from(NUM_CHANNELS)).unwrap()
  }

  fn sample_rate(&self) -> rodio::SampleRate {
    std::num::NonZero::new(SAMPLE_RATE).unwrap()
  }

  fn total_duration(&self) -> Option<Duration> {
    None
  }
}

fn packet_queue(mixer: &rodio::mixer::Mixer, capacity: usize) -> PcmQueue {
  let (queue, read) = PcmQueue::pair(capacity);
  mixer.add(Stereo(read));
  queue
}

/// Wait until at most `threshold` buffers are queued. Never blocks for longer
/// than `stall_limit` without the queue shrinking.
fn wait_for_queue(
  queue: &PcmQueue,
  lost: &AtomicBool,
  threshold: usize,
  stall_limit: Duration,
) -> WaitDecision {
  let mut best = usize::MAX;
  let mut progress_at = Instant::now();
  loop {
    // Bound the total number of occupied slots, but do not penalize new
    // audio for the stale packets that fit in the switching reserve.
    let queued = queue
      .playable_packets()
      .max(queue.pending_packets().saturating_sub(SWITCH_RESERVE));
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
  queue: PcmQueue,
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
    Self::open_with(requested, format, |mixer| {
      packet_queue(mixer, MAX_QUEUED + SWITCH_RESERVE + 1)
    })
  }

  fn open_with(
    requested: Option<String>,
    format: AudioFormat,
    attach: impl FnOnce(&rodio::mixer::Mixer) -> PcmQueue + Send + 'static,
  ) -> Result<Self, String> {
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
    let (init_tx, init_rx) = mpsc::channel::<Result<PcmQueue, String>>();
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
            let queue = attach(stream.mixer());
            if init_tx.send(Ok(queue)).is_err() {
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

    let queue = init_rx
      .recv_timeout(OPEN_TIMEOUT)
      .map_err(|_| "audio output thread did not open a device".to_string())??;
    debug!("Streaming audio sink was created");
    Ok(Self {
      queue,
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
    Ok(())
  }

  fn stop(&mut self) -> SinkResult<()> {
    // Let the tail play out, but never wait on a device that cannot.
    wait_for_queue(&self.queue, &self.lost, 0, STOP_STALL_LIMIT);
    Ok(())
  }

  fn write_delay(&mut self) -> Duration {
    if self.queue.playable_packets() >= MAX_QUEUED {
      self.queue.write_delay()
    } else {
      Duration::ZERO
    }
  }

  fn discard_pending(&mut self) {
    self.queue.discard();
  }

  fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
    if self.lost.load(Ordering::Relaxed) {
      return Err(Self::removed());
    }
    let samples = packet
      .samples()
      .map_err(|e| SinkError::OnWrite(e.to_string()))?;
    self.follow_default_output();
    self.queue.append(samples, converter)?;

    match wait_for_queue(&self.queue, &self.lost, MAX_QUEUED, WRITE_STALL_LIMIT) {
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
  fn a_switch_allows_short_packets_before_the_old_generation_returns() {
    let (mut queue, _reader) = PcmQueue::pair(MAX_QUEUED + SWITCH_RESERVE + 1);
    let mut converter = Converter::new(None);
    let lost = AtomicBool::new(false);
    for _ in 0..MAX_QUEUED {
      queue.append(&[0.1; 256], &mut converter).unwrap();
    }
    queue.discard();
    for _ in 0..SWITCH_RESERVE {
      queue.append(&[0.2; 256], &mut converter).unwrap();
      assert_eq!(
        wait_for_queue(&queue, &lost, MAX_QUEUED, Duration::ZERO),
        WaitDecision::Done
      );
    }
    queue.append(&[0.2; 256], &mut converter).unwrap();
    assert_eq!(
      wait_for_queue(&queue, &lost, MAX_QUEUED, Duration::ZERO),
      WaitDecision::Stalled
    );
  }

  #[test]
  fn discarding_an_active_packet_keeps_the_next_generation_intact() {
    let channels = ChannelCount::new(2).unwrap();
    let rate = std::num::NonZero::new(44100).unwrap();
    let (mixer, mut output) = rodio::mixer::mixer(channels, rate);
    let mut queue = packet_queue(&mixer, MAX_QUEUED + 1);
    let mut converter = Converter::new(None);
    queue.append(&[0.25; 8192], &mut converter).unwrap();
    queue.append(&[0.5; 8192], &mut converter).unwrap();
    assert!(output.by_ref().take(2048).any(|s| s == 0.25));
    queue.discard();
    assert_eq!(queue.pending_packets(), 2);
    let stereo = [0.75, -0.75].repeat(4096);
    queue.append(&stereo, &mut converter).unwrap();
    let next: Vec<_> = output.by_ref().take(11_000).collect();
    assert!(!next.contains(&0.5));
    let first = next.iter().position(|&s| s == 0.75).unwrap();
    // One sample was consumed before requesting the discard.
    assert_eq!((first + 1) % 2, 0);
    assert!(first < 1024);
    assert_eq!(
      &next[first..first + stereo.len()],
      converter.f64_to_f32(&stereo)
    );
    assert_eq!(queue.pending_packets(), 0);
    queue.discard();
    assert_eq!(queue.pending_packets(), 0);
  }

  #[test]
  fn continuous_stereo_does_not_depend_on_decoder_packet_boundaries() {
    let samples: Vec<_> = (0..10_000)
      .flat_map(|i| {
        [
          0.25 + (i % 201) as f64 / 500.0,
          -0.3 - (i % 59) as f64 / 200.0,
        ]
      })
      .collect();
    for rate in [44100, 48000, 96000] {
      let render = |chunk| {
        let (mixer, mut output) = rodio::mixer::mixer(
          ChannelCount::new(2).unwrap(),
          std::num::NonZero::new(rate).unwrap(),
        );
        let mut queue = packet_queue(&mixer, samples.len().div_ceil(chunk));
        let mut converter = Converter::new(None);
        for packet in samples.chunks(chunk) {
          queue.append(packet, &mut converter).unwrap();
        }
        output.by_ref().take(12_000).collect::<Vec<_>>()
      };
      let whole = render(samples.len());
      assert!(whole
        .as_chunks::<2>()
        .0
        .iter()
        .all(|s| s[0] >= 0. && s[1] <= 0.));
      assert!(whole[whole.len() - 2] > 0.0 && whole[whole.len() - 1] < 0.0);
      if rate == 44100 {
        assert!(whole.iter().zip(&samples).all(|(&x, &y)| x == y as f32));
      }
      for len in [256, 2048, 8192] {
        assert!(render(len) == whole, "rate {rate}, packet size {len}");
      }
    }
  }

  #[test]
  fn a_disconnected_mixer_cannot_strand_a_writer() {
    let (mixer, mut output) = rodio::mixer::mixer(
      ChannelCount::new(2).unwrap(),
      std::num::NonZero::new(44100).unwrap(),
    );
    let mut queue = packet_queue(&mixer, MAX_QUEUED + 1);
    queue
      .append(&[0.25, -0.5], &mut Converter::new(None))
      .unwrap();
    let lost = AtomicBool::new(false);
    assert_eq!(
      wait_for_queue(&queue, &lost, 0, Duration::ZERO),
      WaitDecision::Stalled
    );
    lost.store(true, Ordering::Relaxed);
    assert_eq!(
      wait_for_queue(&queue, &lost, 0, Duration::ZERO),
      WaitDecision::Lost
    );
    assert_eq!(output.next(), Some(0.25));
    assert_eq!(output.next(), Some(-0.5));
    assert_eq!(output.next(), Some(0.0));
    assert_eq!(queue.pending_packets(), 0);
  }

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
  fn perf_windows_mixer() {
    // One second split across packets, including a partial final packet.
    let samples = [0.25, -0.5].repeat(SAMPLE_RATE as usize);
    for hz in [44100, 48000] {
      let (mixer, mut output) = rodio::mixer::mixer(
        ChannelCount::new(2).unwrap(),
        std::num::NonZero::new(hz).unwrap(),
      );
      let mut queue = packet_queue(&mixer, 64);
      let mut converter = Converter::new(None);
      crate::core::test_helpers::measure(&format!("stereo_mixer_{hz}"), 1, || {
        for packet in samples.chunks(2048) {
          queue.append(packet, &mut converter).unwrap();
        }
        for _ in 0..2 * hz {
          std::hint::black_box(output.next().unwrap());
        }
      });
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
    use std::sync::atomic::AtomicU64;

    let mut opens = Vec::new();
    let mut pulls = Vec::new();
    for i in 0..34 {
      let start = Instant::now();
      let first = Arc::new(AtomicU64::new(0));
      let stamp = Arc::clone(&first);
      let mut sink = SpotatuiSink::open_with(None, AudioFormat::default(), move |mixer| {
        let (queue, read) = PcmQueue::pair(MAX_QUEUED + 1);
        // Distinguish the first submitted sample from keep-alive silence. Send
        // only positive zero to the output, including at the marker.
        mixer.add(Stereo(read.map(move |sample| {
          if sample.is_sign_negative() {
            stamp.store(start.elapsed().as_nanos() as u64, Ordering::Release);
          }
          0.0
        })));
        queue
      })
      .unwrap();
      let opened = start.elapsed().as_nanos();
      sink.start().unwrap();
      let mut silence = vec![0.0; 2048];
      silence[0] = -0.0;
      sink
        .queue
        .append(&silence, &mut Converter::new(None))
        .unwrap();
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
