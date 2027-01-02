//! Local-file audio playback engine.
//!
//! [`LocalPlayer`] decodes an audio file and plays it through the system's
//! default output device, independent of librespot. The decoded audio reaches
//! the same default device the visualizer's loopback/monitor captures, so the
//! spectrum visualizer works for local playback without any extra wiring.
//!
//! ## Encapsulation
//!
//! All `rodio` types are contained inside this module. The public surface is a
//! small transport API (`play_file`/`pause`/`resume`/`seek`/`position`/
//! `is_finished`/`set_volume`) that speaks `std` types only. This keeps the
//! runtime free of `rodio` and makes the platform-specific output swap below a
//! single-file change.
//!
//! ## Cross-platform output
//!
//! `rodio` drives the default output device on all three platforms, CoreAudio
//! included. macOS was gated off here until the rodio 0.22 / cpal 0.17 output
//! path was measured on a Mac (the two `#[ignore]`d tests below): the crashes
//! behind that gate (issues #9/#20) were librespot's own `rodio-backend`, an
//! older rodio on the pre-`DeviceSinkBuilder` API. librespot still uses
//! `portaudio-backend` on macOS for that reason; this player does not share
//! that code path and does not need it.
//!
//! ## Losing the output device
//!
//! Losing the device mid-track takes two shapes, and only one of them is an
//! error anybody reports. cpal notices the device being *removed* and reports
//! `DeviceNotAvailable`. It cannot notice the far more common case: the OS
//! moving its **default output** somewhere else — headphones unplugged, AirPods
//! back in their case — which leaves the stream happily bound to a device
//! nobody is listening to. So the sink also remembers its device's id,
//! and [`device_lost`](LocalPlayer::device_lost) compares that against the
//! current default.
//!
//! Either way no audio callback runs again, and that matters far beyond
//! silence: rodio's
//! `clear` and `try_seek` *wait on that callback* (`sleep_until_end`, and the
//! seek feedback channel, neither with a timeout), and the transport methods
//! here are called straight from the serial IoEvent pump. A blocked one wedges
//! the pump, and with it every unrelated thing behind it — searches included.
//!
//! So every method that would wait on the audio thread refuses once the device
//! is gone, and — because a detector that misses one day would freeze the app
//! again — the wait itself is bounded: an audio thread that does not answer
//! *is* the last-resort detector. The driver's tick notices, calls
//! [`LocalPlayer::reopen`] to rebuild the output on the new default device, and
//! restages the track there.
//!
//! ## Threading
//!
//! `rodio::MixerDeviceSink` is `!Send`, so it cannot live on the shared player
//! struct (which is held behind an `Arc` across async tasks). Instead a
//! dedicated thread owns the `MixerDeviceSink` and keeps it alive; the player
//! holds only the `Send + Sync` [`rodio::Player`] plus a keepalive channel whose
//! drop tells the thread to release the device.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rodio::{Decoder, Player};

use super::volume_gain;

/// An audio player for local files, driving the system default output device.
///
/// Cheap to hold behind an `Arc`: the heavy `MixerDeviceSink` lives on a
/// dedicated thread, and the `Player` here is a lightweight `Arc`-backed handle.
pub struct LocalPlayer {
  /// Replaced wholesale by [`reopen`](LocalPlayer::reopen). Only ever locked to
  /// clone the `Arc` out, never held across a rodio call: `clear` waits on the
  /// audio thread while the render tick reads `position()` from another one.
  sink: Mutex<Sink>,
  /// The last percent handed to [`set_volume`](LocalPlayer::set_volume),
  /// re-applied to a reopened sink so a device change is not also a volume jump.
  volume_percent: AtomicU8,
  /// The cached answer of the default-output compare in
  /// [`device_lost`](LocalPlayer::device_lost).
  device_check: Mutex<Option<DeviceCheck>>,
  /// Reopen attempts since the device was lost.
  reopen: Mutex<ReopenState>,
  /// Bumped when a stage starts, so a stage that a later one overtook never
  /// touches the sink after it: two fetches can share one player and finish
  /// in the wrong order.
  stage_generation: AtomicU64,
  /// Serializes a stage's two sink transitions (the clear, and the append)
  /// with the generation check in front of each, so an overtaken stage can
  /// neither clear a newer track nor append behind it. The decode between
  /// them runs outside it.
  stage_transition: Mutex<()>,
  /// The stage and the target of a detached seek that is not done.
  pending_seek: Mutex<Option<(u64, Duration)>>,
  /// Held during a detached seek, so the seeks land one after the other.
  #[cfg_attr(not(feature = "audio-decode-queue"), allow(dead_code))]
  seek_turn: Mutex<()>,
  #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
  stop_calls: AtomicU64,
}

/// One default-output read, keyed on the opened device's id so a swapped
/// sink is never answered from the old sink's cache.
struct DeviceCheck {
  checked_at: Instant,
  opened: String,
  moved: bool,
}

#[derive(Default)]
struct ReopenState {
  attempts: u8,
  last_attempt: Option<Instant>,
}

/// What [`LocalPlayer::recover_device`] did this call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reopen {
  /// A fresh sink is in place, paused and empty: restage onto it.
  Reopened,
  /// An attempt just failed; another follows after [`DEVICE_REOPEN_RETRY_AFTER`].
  Retrying,
  /// Nothing happened: the next attempt is not due yet, or the device was
  /// already given up on.
  Waiting,
  /// The last attempt failed. Reported once; the caller ends the session.
  GaveUp,
}

/// One playback session's controls. A replacement gets its own controls on
/// the same output, so a late operation on the outgoing session cannot touch it.
struct Sink {
  player: Arc<Player>,
  output: Arc<Output>,
  retired: bool,
  /// Wakes a source that waits for the network: of the playing track, then of the next one.
  cancels: Vec<Cancel>,
  /// The format of the last track in the sink.
  #[cfg(feature = "progressive-playback")]
  format: Option<Format>,
}

#[cfg(feature = "progressive-playback")]
type Format = (rodio::ChannelCount, rodio::SampleRate);

type Cancel = Box<dyn FnOnce() + Send>;

impl Sink {
  fn new(output: Arc<Output>) -> Self {
    Self {
      player: Self::connect(&output),
      output,
      retired: false,
      cancels: Vec::new(),
      #[cfg(feature = "progressive-playback")]
      format: None,
    }
  }

  fn connect(output: &Output) -> Arc<Player> {
    let player = Player::connect_new(&output.mixer);
    player.pause();
    Arc::new(player)
  }
}

/// A single open device, shared across a handoff without a second device open
/// (which would fail on an exclusive output).
struct Output {
  mixer: rodio::mixer::Mixer,
  /// Dropping this sender signals the audio thread to drop its `OutputStream`
  /// and release the audio device. Held for the sink's lifetime.
  _keepalive: mpsc::Sender<()>,
  /// Raised by our cpal error callback when the device is *removed*.
  lost: Arc<AtomicBool>,
  /// The key identifying the device this sink was opened on (id on macOS,
  /// name elsewhere - see `device_key`), so a default-output change can be
  /// spotted (see module docs). `None` when the key could not be read, which
  /// only disables the comparison — never fakes a change.
  device_name: Option<String>,
  #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
  seek_probe: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// How often a wait on the audio thread stops to re-ask whether the device is
/// still there. Well above a healthy `clear` (one buffer, tens of milliseconds),
/// short enough that a real disconnect is noticed while the user still connects
/// it to what they just did.
const AUDIO_THREAD_POLL: Duration = Duration::from_secs(3);

/// The absolute ceiling on such a wait. Above Qobuz's 60s stream stall so a
/// slow network is never mistaken for a dead device, and finite so an audio
/// thread that wedges for a reason nothing here can name still cannot take the
/// app with it.
const AUDIO_THREAD_CEILING: Duration = Duration::from_secs(90);

/// How long to wait for the audio thread to hand back an opened device.
/// `reopen` runs from the driver's tick, on the UI thread under the `App` lock,
/// so this wait cannot be unbounded either. A healthy open is tens of
/// milliseconds; this is a backstop, not a deadline anybody should reach.
const DEVICE_OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// How often [`LocalPlayer::device_lost`] re-reads the default output device.
/// The tick asks on every frame, and the read talks to the OS's audio APIs.
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// The spacing between reopen attempts, and how many are made before the
/// device is given up on. A Bluetooth output takes a few seconds to negotiate
/// after it comes back, so one failed open is not the answer.
const DEVICE_REOPEN_RETRY_AFTER: Duration = Duration::from_secs(2);
const DEVICE_REOPEN_ATTEMPTS: u8 = 5;

/// Whether another reopen attempt is due: not within
/// [`DEVICE_REOPEN_RETRY_AFTER`] of the last one, and never past
/// [`DEVICE_REOPEN_ATTEMPTS`].
fn reopen_due(attempts: u8, since_last: Option<Duration>) -> bool {
  attempts < DEVICE_REOPEN_ATTEMPTS && since_last.is_none_or(|d| d >= DEVICE_REOPEN_RETRY_AFTER)
}

/// Audio whose file or stream has opened and whose decoder is ready.
pub struct PreparedStream {
  source: Box<dyn rodio::Source + Send>,
  cancel: Option<Cancel>,
}

#[cfg(any(feature = "internet-radio", feature = "progressive-playback"))]
impl PreparedStream {
  #[cfg(feature = "progressive-playback")]
  fn format(&self) -> Format {
    (self.source.channels(), self.source.sample_rate())
  }

  /// Wake a reader blocked on the network when its player is retired.
  pub fn with_cancel(mut self, cancel: impl FnOnce() + Send + 'static) -> Self {
    self.cancel = Some(Box::new(cancel));
    self
  }

  /// Drop the silence that an encoder put in front of the track, at most
  /// `frames` of it. Blocking: it reads the first samples.
  #[cfg(feature = "progressive-playback")]
  pub fn without_lead_in(mut self, frames: usize) -> Self {
    let channels = usize::from(self.source.channels().get());
    let mut frame = Vec::with_capacity(channels);
    for _ in 0..frames {
      frame.clear();
      frame.extend(self.source.by_ref().take(channels));
      if frame.iter().any(|sample| sample.abs() > SILENCE) {
        break;
      }
      frame.clear();
    }
    self.source = Box::new(Led {
      lead: frame.into_iter(),
      source: self.source,
    });
    self
  }
}

/// -80 dB, below the noise of a lossy encoder.
#[cfg(feature = "progressive-playback")]
const SILENCE: f32 = 1e-4;

/// A source after the first samples that were already read from it.
#[cfg(feature = "progressive-playback")]
struct Led {
  lead: std::vec::IntoIter<f32>,
  source: Box<dyn rodio::Source + Send>,
}

#[cfg(feature = "progressive-playback")]
impl Iterator for Led {
  type Item = f32;

  fn next(&mut self) -> Option<f32> {
    self.lead.next().or_else(|| self.source.next())
  }
}

#[cfg(feature = "progressive-playback")]
impl rodio::Source for Led {
  fn current_span_len(&self) -> Option<usize> {
    Some(self.source.current_span_len()? + self.lead.len())
  }

  fn channels(&self) -> rodio::ChannelCount {
    self.source.channels()
  }

  fn sample_rate(&self) -> rodio::SampleRate {
    self.source.sample_rate()
  }

  fn total_duration(&self) -> Option<Duration> {
    self.source.total_duration()
  }

  fn try_seek(&mut self, position: Duration) -> Result<(), rodio::source::SeekError> {
    self.lead = Vec::new().into_iter();
    self.source.try_seek(position)
  }
}

/// A track that waits behind the playing one, so it starts with no gap.
/// A drop takes it back, unless it already plays.
#[cfg(feature = "progressive-playback")]
pub struct QueuedTrack(Arc<AtomicU8>);

#[cfg(feature = "progressive-playback")]
impl QueuedTrack {
  const WAITS: u8 = 0;
  const PLAYS: u8 = 1;
  const TAKEN_BACK: u8 = 2;

  pub fn plays(&self) -> bool {
    self.0.load(Ordering::SeqCst) == Self::PLAYS
  }

  /// False when the track already plays.
  pub fn take_back(&self) -> bool {
    Self::become_if_waiting(&self.0, Self::TAKEN_BACK)
  }

  /// Leaves the state "waits" for `state`. False when it was left before.
  fn become_if_waiting(track: &AtomicU8, state: u8) -> bool {
    track
      .compare_exchange(Self::WAITS, state, Ordering::SeqCst, Ordering::SeqCst)
      .is_ok()
  }
}

#[cfg(feature = "progressive-playback")]
impl Drop for QueuedTrack {
  fn drop(&mut self) {
    Self::become_if_waiting(&self.0, Self::TAKEN_BACK);
  }
}

/// The audio of a [`QueuedTrack`]: it ends at once when the track was taken back.
#[cfg(feature = "progressive-playback")]
struct Queued {
  state: Arc<AtomicU8>,
  started: bool,
  source: Box<dyn rodio::Source + Send>,
}

#[cfg(feature = "progressive-playback")]
impl Iterator for Queued {
  type Item = f32;

  fn next(&mut self) -> Option<f32> {
    if !self.started {
      self.started = QueuedTrack::become_if_waiting(&self.state, QueuedTrack::PLAYS);
      if !self.started {
        return None;
      }
    }
    self.source.next()
  }
}

#[cfg(feature = "progressive-playback")]
impl rodio::Source for Queued {
  fn current_span_len(&self) -> Option<usize> {
    if self.state.load(Ordering::SeqCst) == QueuedTrack::TAKEN_BACK {
      return Some(0);
    }
    self.source.current_span_len()
  }

  fn channels(&self) -> rodio::ChannelCount {
    self.source.channels()
  }

  fn sample_rate(&self) -> rodio::SampleRate {
    self.source.sample_rate()
  }

  fn total_duration(&self) -> Option<Duration> {
    self.source.total_duration()
  }

  fn try_seek(&mut self, position: Duration) -> Result<(), rodio::source::SeekError> {
    self.source.try_seek(position)
  }
}

impl LocalPlayer {
  /// A player with no device: the test pulls its audio out of the mixer.
  #[cfg(all(test, feature = "youtube-music"))]
  pub(crate) fn on_mixer() -> (Self, rodio::mixer::MixerSource) {
    Self::empty_for_test(false)
  }

  #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn playing_for_test() -> (Arc<Self>, rodio::mixer::MixerSource) {
    let (player, output) = Self::empty_for_test(false);
    player.player().append(rodio::buffer::SamplesBuffer::new(
      std::num::NonZeroU16::new(1).unwrap(),
      std::num::NonZeroU32::new(44_100).unwrap(),
      vec![0.25; 44_100],
    ));
    player.resume();
    (Arc::new(player), output)
  }

  #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn stop_calls(&self) -> u64 {
    self.stop_calls.load(Ordering::Relaxed)
  }

  #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn probe_seek_for_test(&self, probe: impl FnOnce() + Send + 'static) {
    *self.sink.lock().unwrap().output.seek_probe.lock().unwrap() = Some(Box::new(probe));
  }

  /// Open the default audio output device and return a ready player.
  ///
  /// **Blocking:** waits for the audio thread to open the device. Call once at
  /// setup, off any latency-sensitive path. Returns an error if no output
  /// device is available (e.g. headless CI).
  pub fn new() -> Result<Self> {
    open_sink().map(Self::from_sink)
  }

  fn from_sink(sink: Sink) -> Self {
    Self {
      sink: Mutex::new(sink),
      volume_percent: AtomicU8::new(100),
      device_check: Mutex::new(None),
      reopen: Mutex::new(ReopenState::default()),
      stage_generation: AtomicU64::new(0),
      stage_transition: Mutex::new(()),
      pending_seek: Mutex::new(None),
      seek_turn: Mutex::new(()),
      #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
      stop_calls: AtomicU64::new(0),
    }
  }

  /// Stage a replacement on this device, leaving both players' play state alone.
  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(super) fn prepare_replacement(&self, stream: PreparedStream) -> Result<Self> {
    let output = Arc::clone(&self.sink.lock().unwrap().output);
    Self::from_sink(Sink::new(output)).with_prepared(stream)
  }

  /// Fill a fresh, paused player. Appending to an empty player does not wait
  /// for the audio thread.
  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(super) fn with_prepared(mut self, stream: PreparedStream) -> Result<Self> {
    let sink = self.sink.get_mut().unwrap();
    anyhow::ensure!(
      !sink.output.lost.load(Ordering::Relaxed),
      "audio output device disconnected"
    );
    sink.player.append(stream.source);
    sink.cancels.extend(stream.cancel);
    Ok(self)
  }

  /// Permanently silence this session. Unlike a transport stop, retirement
  /// cannot be undone by an in-flight stage or resume on the old handle.
  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn retire(&self) {
    let cancels = {
      let mut sink = self.sink.lock().unwrap();
      if sink.retired {
        return;
      }
      sink.retired = true;
      sink.player.pause();
      sink.player.stop();
      #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
      self.stop_calls.fetch_add(1, Ordering::Relaxed);
      std::mem::take(&mut sink.cancels)
    };
    for cancel in cancels {
      cancel();
    }
  }

  #[cfg(all(
    test,
    any(
      feature = "local-files",
      feature = "internet-radio",
      feature = "youtube",
      feature = "subsonic",
      feature = "progressive-playback",
      all(feature = "queue-download", feature = "streaming")
    )
  ))]
  #[allow(dead_code)]
  pub(crate) fn without_audio_device() -> Self {
    Self::empty_for_test(false).0
  }

  #[cfg(all(test, feature = "local-files"))]
  #[allow(dead_code)]
  pub(crate) fn with_removed_audio_device_for_test() -> Self {
    Self::empty_for_test(true).0
  }

  #[cfg(all(
    test,
    any(
      feature = "local-files",
      feature = "internet-radio",
      feature = "youtube",
      feature = "subsonic",
      feature = "progressive-playback",
      all(feature = "queue-download", feature = "streaming")
    )
  ))]
  fn empty_for_test(device_removed: bool) -> (Self, rodio::mixer::MixerSource) {
    let (mixer, output) = rodio::mixer::mixer(
      std::num::NonZeroU16::new(1).unwrap(),
      std::num::NonZeroU32::new(44_100).unwrap(),
    );
    let (keepalive, _) = mpsc::channel();
    let player = Self::from_sink(Sink::new(Arc::new(Output {
      mixer,
      _keepalive: keepalive,
      lost: Arc::new(AtomicBool::new(device_removed)),
      device_name: None,
      #[cfg(all(feature = "local-files", feature = "internet-radio"))]
      seek_probe: Mutex::new(None),
    })));
    (player, output)
  }

  /// Start a stage: the generation it must still hold at each sink transition.
  /// A caller that reserves it ahead of [`stage_file_at`](Self::stage_file_at)
  /// supersedes every stage that started before.
  pub(crate) fn begin_stage(&self) -> u64 {
    self.stage_generation.fetch_add(1, Ordering::SeqCst) + 1
  }

  /// No stage started after `stage`.
  #[cfg_attr(not(feature = "audio-decode-queue"), allow(dead_code))]
  pub(crate) fn stage_is_current(&self, stage: u64) -> bool {
    self.stage_generation.load(Ordering::SeqCst) == stage
  }

  /// Clear the sink for `stage`, unless a later stage started since it began.
  /// The next track gets a new rodio player: a track that ended before it did a
  /// seek or a clear leaves that order in its player, for the track after it.
  fn clear_for_stage(&self, stage: u64, sink: &Arc<Player>) -> Result<Arc<Player>> {
    let _transition = self.stage_transition.lock().unwrap();
    if self.stage_generation.load(Ordering::SeqCst) != stage {
      anyhow::bail!("superseded by a later track");
    }
    self.cancel_streams();
    let clearing = Arc::clone(sink);
    let cleared = self.bounded(move || {
      clearing.clear();
      // Replaces the order of a seek that still waits, which ends that wait.
      let _ = clearing.try_seek(Duration::ZERO);
    });
    if cleared.is_none() {
      anyhow::bail!("audio output device stopped responding");
    }
    let mut current = self.sink.lock().unwrap();
    if !Arc::ptr_eq(sink, &current.player) {
      anyhow::bail!("audio output device changed");
    }
    let next = Sink::connect(&current.output);
    next.set_volume(volume_gain(self.volume_percent.load(Ordering::Relaxed)));
    current.player = Arc::clone(&next);
    Ok(next)
  }

  /// Wake the sources that a clear is about to drop. The audio thread cannot
  /// drop one while it waits for bytes that a slow network does not send.
  fn cancel_streams(&self) {
    let cancels = std::mem::take(&mut self.sink.lock().unwrap().cancels);
    for cancel in cancels {
      cancel();
    }
  }

  /// Append `source` for `stage`, unless a later stage started since it began
  /// or the driver's tick reopened the device under it: either way the sink
  /// it cleared is no longer the one to play through.
  fn append_for_stage(&self, stage: u64, sink: &Arc<Player>, stream: PreparedStream) -> Result<()> {
    let _transition = self.stage_transition.lock().unwrap();
    {
      let mut current = self.sink.lock().unwrap();
      if current.retired || self.stage_generation.load(Ordering::SeqCst) != stage {
        anyhow::bail!("superseded by a later track");
      }
      if !Arc::ptr_eq(sink, &current.player) {
        anyhow::bail!("audio output device changed");
      }
      #[cfg(feature = "progressive-playback")]
      {
        current.format = Some(stream.format());
      }
      current.cancels.extend(stream.cancel);
    }
    // The sink is paused; `append` leaves it so.
    sink.append(stream.source);
    Ok(())
  }

  /// The rodio handle, for the calls that cannot block (they only touch
  /// atomics and short-lived mutexes, never the audio thread).
  fn player(&self) -> Arc<Player> {
    Arc::clone(&self.sink.lock().unwrap().player)
  }

  /// The rodio handle for calls that *do* wait on the audio thread, refusing
  /// once the device is gone — see the module docs: waiting there never
  /// returns, and would wedge the serial IoEvent pump rather than fall silent.
  fn live_player(&self) -> Result<Arc<Player>> {
    let sink = self.sink.lock().unwrap();
    if sink.retired {
      anyhow::bail!("superseded by a later track");
    }
    if sink.output.lost.load(Ordering::Relaxed) {
      anyhow::bail!("audio output device disconnected");
    }
    Ok(Arc::clone(&sink.player))
  }

  /// Whether cpal reported the device *removed* (headphones unplugged, a USB
  /// DAC pulled), as against the OS merely moving its default output somewhere
  /// else. Recovery pauses only for removal — that is what macOS itself does,
  /// and a device the user just *plugged in* should keep playing.
  #[cfg_attr(not(feature = "audio-decode-queue"), allow(dead_code))]
  pub fn device_removed(&self) -> bool {
    self
      .sink
      .lock()
      .unwrap()
      .output
      .lost
      .load(Ordering::Relaxed)
  }

  /// Whether the sink is still connected to something the user can hear. The
  /// driver's tick polls this to decide when to [`reopen`](Self::reopen).
  ///
  /// Two ways to fail (see module docs): the device was removed and cpal told
  /// us, or the OS quietly moved its default output elsewhere and nobody did.
  pub fn device_lost(&self) -> bool {
    // Read the sink's answer and release its lock: the default-output read
    // below queries the OS, and the render path waits on this mutex.
    let (removed, opened) = {
      let sink = self.sink.lock().unwrap();
      (
        sink.output.lost.load(Ordering::Relaxed),
        sink.output.device_name.clone(),
      )
    };
    if removed {
      return true;
    }
    // Only an id read successfully on *both* sides is evidence: a missing one
    // means "cannot tell", which must not read as "changed" — mid-switch there
    // is briefly no default device at all, and tearing playback down for that
    // would be worse than the silence this exists to catch.
    let Some(opened) = opened else {
      return false;
    };
    let mut check = self.device_check.lock().unwrap();
    if let Some(cached) = check.as_ref() {
      if cached.opened == opened && cached.checked_at.elapsed() < DEVICE_CHECK_INTERVAL {
        return cached.moved;
      }
    }
    let moved = default_output_key().is_some_and(|current| current != opened);
    *check = Some(DeviceCheck {
      checked_at: Instant::now(),
      opened,
      moved,
    });
    moved
  }

  /// Wait on the audio thread, but never forever.
  ///
  /// rodio's `clear` and `try_seek` block until the audio callback answers, and
  /// they run on the serial IoEvent pump: one that never returns takes every
  /// unrelated request behind it down too. `device_lost` normally catches a
  /// dead device before we get here — this is the backstop for a way of losing
  /// one that neither cpal nor the default-output check saw.
  ///
  /// A plain timeout would be wrong: a dead device and a source stalled on the
  /// network look identical from here (Qobuz gives its stream 60 seconds), and
  /// cutting the second one short would break slow playback to fix a freeze. So
  /// the wait re-*asks the device* every [`AUDIO_THREAD_POLL`] instead of
  /// guessing, gives up at once when it really went away, and only past
  /// [`AUDIO_THREAD_CEILING`] — nothing identifiably wrong, still no answer —
  /// declares it lost anyway, because a pump that never returns is worse than
  /// a track that never plays.
  ///
  /// A call that truly never returns leaves its worker parked for the life of
  /// the process. That is the cheap half of this trade.
  fn bounded<T: Send + 'static>(&self, op: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    // The sink this wait belongs to. `reopen` swaps in a whole new `Sink`, so
    // every check below must be about *this* one: a poll that read the fresh
    // sink would find it healthy, wait out the full ceiling, and then mark the
    // live sink lost.
    let (waited_on, lost) = {
      let sink = self.sink.lock().unwrap();
      (Arc::clone(&sink.player), Arc::clone(&sink.output.lost))
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
      let _ = tx.send(op());
    });

    let started = std::time::Instant::now();
    loop {
      match rx.recv_timeout(AUDIO_THREAD_POLL) {
        Ok(value) => return Some(value),
        // The worker vanished without answering; nothing left to wait for.
        Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        Err(mpsc::RecvTimeoutError::Timeout) => {
          // Reopened under us: the caller's result would land on a sink nobody
          // plays through any more, and the driver is already restaging.
          {
            let sink = self.sink.lock().unwrap();
            if sink.retired || !Arc::ptr_eq(&waited_on, &sink.player) {
              return None;
            }
          }
          if self.device_lost() {
            return None;
          }
          if started.elapsed() >= AUDIO_THREAD_CEILING {
            lost.store(true, Ordering::Relaxed);
            return None;
          }
        }
      }
    }
  }

  /// Rebuild the output on the *current* default device and drop the dead one.
  ///
  /// The new sink starts paused and empty, at the volume the old one had, so
  /// the caller restages whatever was playing (see the driver's tick). Dropping
  /// the old `Sink` releases its keepalive, which lets the old audio thread
  /// exit; `Player`'s own `Drop` only sets a flag, so nothing here blocks.
  ///
  /// **Blocking:** opens a device, like [`new`](Self::new).
  pub fn reopen(&self) -> Result<()> {
    let fresh = open_sink()?;
    // Configure before publishing: once swapped in, other threads can see it.
    fresh.player.pause();
    fresh
      .player
      .set_volume(volume_gain(self.volume_percent.load(Ordering::Relaxed)));
    *self.sink.lock().unwrap() = fresh;
    // A stage on the old sink no longer owns the one that plays.
    self.begin_stage();
    *self.device_check.lock().unwrap() = None;
    Ok(())
  }

  /// [`reopen`](Self::reopen) with retries, for the driver's tick: an attempt
  /// every [`DEVICE_REOPEN_RETRY_AFTER`] up to [`DEVICE_REOPEN_ATTEMPTS`], so a
  /// device that is still negotiating gets its chance, and one that never
  /// comes back is given up on exactly once.
  ///
  /// **Blocking:** an attempt opens a device, like [`new`](Self::new).
  ///
  /// Radio has no track to restage, so a build with just `internet-radio`
  /// never recovers a device.
  #[cfg_attr(not(feature = "audio-decode-queue"), allow(dead_code))]
  pub fn recover_device(&self) -> Reopen {
    let attempts = {
      let mut state = self.reopen.lock().unwrap();
      if !reopen_due(state.attempts, state.last_attempt.map(|t| t.elapsed())) {
        return Reopen::Waiting;
      }
      state.attempts += 1;
      state.last_attempt = Some(Instant::now());
      state.attempts
    };
    match self.reopen() {
      Ok(()) => {
        *self.reopen.lock().unwrap() = ReopenState::default();
        Reopen::Reopened
      }
      Err(e) => {
        log::warn!("[audio] reopen attempt {attempts}: {e:#}");
        if attempts >= DEVICE_REOPEN_ATTEMPTS {
          Reopen::GaveUp
        } else {
          Reopen::Retrying
        }
      }
    }
  }

  /// Decode the file at `path` and play it, replacing whatever was playing.
  ///
  /// The format is detected from the file's content (FLAC/MP3/MP4-AAC/Vorbis/
  /// WAV are supported by default). Returns an error if the file cannot be
  /// opened or its format is unsupported.
  ///
  #[cfg(any(test, feature = "subsonic", feature = "youtube"))]
  pub fn play_file(&self, path: &Path) -> Result<()> {
    self.stage_file(path)?;
    self.resume();
    Ok(())
  }

  /// [`play_file`](Self::play_file) without the final play: the track is
  /// queued and the sink left paused, so a caller that must seek first, or
  /// stay paused, never plays a burst of the track's start.
  #[cfg_attr(
    not(any(
      feature = "local-files",
      feature = "subsonic",
      feature = "progressive-playback"
    )),
    allow(dead_code)
  )]
  pub fn stage_file(&self, path: &Path) -> Result<()> {
    self.stage_file_at(self.begin_stage(), path)
  }

  /// [`stage_file`](Self::stage_file) under a stage reserved earlier with
  /// [`begin_stage`](Self::begin_stage). It refuses to touch the sink once a
  /// later stage started.
  pub(crate) fn stage_file_at(&self, stage: u64, path: &Path) -> Result<()> {
    let sink = self.live_player()?;
    // Stop whatever is currently playing *before* any fallible step (open or
    // decode), so a failure here can never leave the previous track audible. A
    // manual Next/Previous into a missing or undecodable file must fall silent:
    // `play_index`'s failure arm relies on the sink draining here so the runner
    // tick's `is_finished()` fires and auto-advance skips past the bad file
    // instead of dead-ending on a stale, still-playing track.
    let sink = self.clear_for_stage(stage, &sink)?;

    // On decode error we return with the sink already empty (no old track
    // playing); on success we append the new source below. The decode is
    // long enough for the tick to have reopened the device, or for a later
    // stage to have taken the sink; `append_for_stage` refuses both.
    self.append_for_stage(stage, &sink, Self::prepare_file(path)?)
  }

  /// Open and probe a file without changing any audio output. Blocking.
  pub fn prepare_file(path: &Path) -> Result<PreparedStream> {
    let file = std::fs::File::open(path)
      .with_context(|| format!("opening audio file {}", path.display()))?;
    // `try_from` gives the decoder the byte length and a seekable reader;
    // `Decoder::new` does not, so every backward seek failed.
    let decoder =
      Decoder::try_from(file).with_context(|| format!("decoding audio file {}", path.display()))?;
    Ok(PreparedStream {
      source: Box::new(decoder),
      cancel: None,
    })
  }

  /// Build the decoder for a stream without a sink change, so the caller can
  /// decide under its own lock if the stream is still wanted.
  ///
  /// With `byte_len` the reader is seekable and the decoder knows the total
  /// size (a progressive download of a known file). Without it the reader is
  /// treated as non-seekable: the decoder is built with `with_seekable(false)`
  /// so the symphonia probe never issues the `Seek` that breaks on an infinite
  /// HTTP (internet-radio) stream. The `Seek` bound is only there to satisfy
  /// rodio's type signature. A stream has no filename, so format detection is
  /// primed from `mime_type` (e.g. `"audio/mpeg"`) when available.
  ///
  /// **Blocking:** the probe reads from the network reader; call it off the
  /// async runtime (e.g. `spawn_blocking`) like `play_file`.
  #[cfg(any(feature = "internet-radio", feature = "progressive-playback"))]
  pub fn prepare_stream<R>(
    reader: R,
    mime_type: Option<&str>,
    byte_len: Option<u64>,
  ) -> Result<PreparedStream>
  where
    R: std::io::Read + std::io::Seek + Send + Sync + 'static,
  {
    let mut builder = Decoder::builder()
      .with_data(reader)
      .with_seekable(byte_len.is_some());
    if let Some(len) = byte_len {
      builder = builder.with_byte_len(len);
    }
    if let Some(mime) = mime_type {
      builder = builder.with_mime_type(mime);
    }
    let decoder = builder
      .build()
      .map_err(|e| anyhow::anyhow!("decoding audio stream: {e}"))?;
    Ok(PreparedStream {
      source: Box::new(decoder),
      cancel: None,
    })
  }

  /// Play a prepared stream, replacing whatever was playing. The clear waits
  /// for the audio thread to drop the previous source: call it off the `App`
  /// lock (see `stop_detached`). Fails once the device is gone.
  #[cfg(all(
    test,
    any(feature = "internet-radio", feature = "progressive-playback")
  ))]
  pub fn play_prepared(&self, stream: PreparedStream) -> Result<()> {
    self.stage_prepared(stream)?;
    self.resume();
    Ok(())
  }

  /// [`play_prepared`](Self::play_prepared) without the final play, like
  /// [`stage_file`](Self::stage_file).
  #[cfg(all(
    test,
    any(feature = "internet-radio", feature = "progressive-playback")
  ))]
  pub fn stage_prepared(&self, stream: PreparedStream) -> Result<()> {
    self.stage_prepared_at(self.begin_stage(), stream)
  }

  /// [`stage_prepared`](Self::stage_prepared) under a stage reserved earlier,
  /// like [`stage_file_at`](Self::stage_file_at).
  #[cfg(any(
    feature = "progressive-playback",
    all(test, feature = "internet-radio")
  ))]
  pub(crate) fn stage_prepared_at(&self, stage: u64, stream: PreparedStream) -> Result<()> {
    let sink = self.live_player()?;
    let sink = self.clear_for_stage(stage, &sink)?;
    self.append_for_stage(stage, &sink, stream)
  }

  /// Put a prepared stream behind the playing track. The caller must know that
  /// the playing track is the one that it comes after. Fails for another format:
  /// rodio plays the first samples of the stream in the format of the track before it.
  #[cfg(feature = "progressive-playback")]
  pub fn queue_next(&self, stream: PreparedStream) -> Result<QueuedTrack> {
    let mut sink = self.sink.lock().unwrap();
    anyhow::ensure!(
      !sink.retired && !sink.output.lost.load(Ordering::Relaxed),
      "audio output device disconnected"
    );
    let format = stream.format();
    anyhow::ensure!(
      sink.format.is_none_or(|playing| playing == format),
      "the next track has another format"
    );
    let state = Arc::new(AtomicU8::new(QueuedTrack::WAITS));
    // Only the last stream still plays; the ones before it ended.
    let ended = sink.cancels.len().saturating_sub(1);
    sink.cancels.drain(..ended);
    sink.cancels.extend(stream.cancel);
    sink.player.append(Queued {
      state: Arc::clone(&state),
      started: false,
      source: stream.source,
    });
    Ok(QueuedTrack(state))
  }

  /// Pause playback, keeping the current position.
  pub fn pause(&self) {
    self.player().pause();
  }

  /// Resume playback from the current position.
  pub fn resume(&self) {
    let sink = self.sink.lock().unwrap();
    if !sink.retired {
      sink.player.play();
    }
  }

  /// Whether playback is currently paused.
  pub fn is_paused(&self) -> bool {
    self.player().is_paused()
  }

  /// Stop playback and discard the current source.
  ///
  /// After this, [`is_finished`](Self::is_finished) reports `true`. A no-op
  /// once the device is gone — the sink it would drain is already dead.
  pub fn stop(&self) {
    let Ok(sink) = self.live_player() else { return };
    #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
    self.stop_calls.fetch_add(1, Ordering::Relaxed);
    self.cancel_streams();
    self.bounded(move || sink.clear());
  }

  /// [`stop`](Self::stop) that also supersedes every stage in flight, so none
  /// of them appends its track after the clear.
  #[cfg(feature = "youtube")]
  pub(crate) fn stop_stages(&self) {
    let stage = self.begin_stage();
    let Ok(sink) = self.live_player() else { return };
    let _ = self.clear_for_stage(stage, &sink);
  }

  /// Seek on the blocking pool and return at once: a seek past the downloaded
  /// part of a track waits for the network. Until it is done, [`position`](Self::position)
  /// tells the target. A later seek replaces one that waits for its turn.
  #[cfg(feature = "audio-decode-queue")]
  pub fn seek_detached(self: std::sync::Arc<Self>, position: Duration) {
    let stage = self.stage_generation.load(Ordering::SeqCst);
    let target = Some((stage, position));
    *self.pending_seek.lock().unwrap() = target;
    tokio::task::spawn_blocking(move || {
      let _turn = self.seek_turn.lock().unwrap();
      if *self.pending_seek.lock().unwrap() != target {
        return;
      }
      // A stage that started during the wait brings another track, in a player of its own.
      let sink = {
        let _transition = self.stage_transition.lock().unwrap();
        self.stage_is_current(stage).then(|| self.live_player())
      };
      if let Some(Ok(sink)) = sink {
        let _ = self.seek_in(sink, position);
      }
      self
        .pending_seek
        .lock()
        .unwrap()
        .take_if(|pending| Some(*pending) == target);
    });
  }

  /// Stop on the blocking pool and return at once. `stop` waits for the audio
  /// thread, which a stalled network source holds until its stall timeout.
  pub fn stop_detached(self: std::sync::Arc<Self>) {
    tokio::task::spawn_blocking(move || self.stop());
  }

  /// [`stop_detached`](Self::stop_detached) with `session` kept alive until
  /// the stop returns, so a tempfile the sink still reads is not deleted
  /// under it.
  pub fn stop_detached_holding<S: Send + 'static>(self: std::sync::Arc<Self>, session: S) {
    tokio::task::spawn_blocking(move || {
      self.stop();
      drop(session);
    });
  }

  /// Set the output volume from the user's percent, on the same logarithmic
  /// curve as native streaming, so one setting is equally loud on every source.
  pub fn set_volume(&self, percent: u8) {
    self.volume_percent.store(percent, Ordering::Relaxed);
    self.player().set_volume(volume_gain(percent));
  }

  /// The playback position of the current source.
  pub fn position(&self) -> Duration {
    let stage = self.stage_generation.load(Ordering::SeqCst);
    match *self.pending_seek.lock().unwrap() {
      Some((seek_stage, target)) if seek_stage == stage => target,
      _ => self.player().get_pos(),
    }
  }

  /// Whether the sink has no source loaded. A drained sink ends the current
  /// track or radio stream once the source has finished staging it.
  #[cfg_attr(
    not(any(feature = "audio-decode-queue", feature = "internet-radio")),
    allow(dead_code)
  )]
  pub fn is_finished(&self) -> bool {
    self.player().empty()
  }

  /// Seek to an absolute position within the current source.
  ///
  /// Radio consumes `Seek` as a no-op (nothing to seek within a live stream),
  /// so this is dead code in a build with just `internet-radio`.
  #[cfg_attr(
    not(any(
      feature = "local-files",
      feature = "subsonic",
      feature = "progressive-playback"
    )),
    allow(dead_code)
  )]
  pub fn seek(&self, pos: Duration) -> Result<()> {
    #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
    {
      let probe = self
        .sink
        .lock()
        .unwrap()
        .output
        .seek_probe
        .lock()
        .unwrap()
        .take();
      if let Some(probe) = probe {
        probe();
        return Ok(());
      }
    }
    self.seek_in(self.live_player()?, pos)
  }

  #[cfg_attr(
    not(any(
      feature = "local-files",
      feature = "subsonic",
      feature = "progressive-playback"
    )),
    allow(dead_code)
  )]
  fn seek_in(&self, sink: Arc<Player>, pos: Duration) -> Result<()> {
    // rodio keeps a seek queued on an empty player and applies it to the
    // next source appended. A seek with nothing loaded should have no effect.
    if sink.empty() {
      return Ok(());
    }
    match self.bounded(move || sink.try_seek(pos)) {
      Some(result) => result.map_err(|e| anyhow::anyhow!("seeking local audio: {e}")),
      None => anyhow::bail!("audio output device stopped responding"),
    }
  }
}

// ---------------------------------------------------------------------------
// Platform-specific output construction
// ---------------------------------------------------------------------------

/// Open the default output device on a dedicated thread and return the live
/// [`Sink`] (dropping its keepalive releases the device).
fn open_sink() -> Result<Sink> {
  use rodio::cpal::traits::HostTrait;
  use rodio::cpal::StreamError;
  use rodio::DeviceSinkBuilder;

  // Pick the device here rather than letting rodio do it, so the sink can
  // remember which one it got and notice the OS moving on from it later.
  let device = rodio::cpal::default_host()
    .default_output_device()
    .context("no audio output device available")?;
  let device_key = device_key(&device);

  let lost = Arc::new(AtomicBool::new(false));
  let on_error = {
    let lost = Arc::clone(&lost);
    move |err: StreamError| {
      // Ours only because rodio's default callback `eprintln!`s (its `tracing`
      // feature is off here) and raw stderr corrupts the TUI. The one error
      // worth recording is the device going away: cpal pauses the stream and
      // reports `DeviceNotAvailable`, after which no audio callback runs again
      // and every rodio call that waits on one would hang (see module docs).
      if matches!(err, StreamError::DeviceNotAvailable) {
        lost.store(true, Ordering::Relaxed);
      }
    }
  };

  let (init_tx, init_rx) = mpsc::channel::<std::result::Result<rodio::mixer::Mixer, String>>();
  let (keepalive_tx, keepalive_rx) = mpsc::channel::<()>();

  std::thread::Builder::new()
    .name("spotatui-local-audio".to_string())
    .spawn(move || {
      // `open_default_sink()` would install rodio's `eprintln!` callback and
      // pick the device itself, so build the same thing by hand: the default
      // device, falling back to its other supported configs. Unlike rodio's
      // helper this does not then sweep every *other* output device — a machine
      // whose default output cannot be opened gets a clear error instead of
      // audio from a surprise device.
      let opened = DeviceSinkBuilder::from_device(device)
        .map(|builder| builder.with_error_callback(on_error))
        .and_then(|builder| builder.open_sink_or_fallback());
      match opened {
        Ok(mut stream) => {
          // rodio prints a drop warning for the `MixerDeviceSink` to stderr by
          // default (it has no `tracing` feature enabled here). Raw stderr
          // output corrupts the TUI, and the drop is deliberate anyway (device
          // handoff between sources tears the player down) — silence it.
          stream.log_on_drop(false);
          if init_tx.send(Ok(stream.mixer().clone())).is_err() {
            return; // player was dropped before init completed
          }
          // Keep `stream` (and the device) alive until the player drops its
          // keepalive sender, at which point `recv` returns `Err` and we fall
          // through, dropping `stream` and releasing the device.
          let _ = keepalive_rx.recv();
        }
        Err(e) => {
          let _ = init_tx.send(Err(e.to_string()));
        }
      }
    })
    .context("spawning local audio output thread")?;

  let mixer = init_rx
    .recv_timeout(DEVICE_OPEN_TIMEOUT)
    .context("local audio output thread did not open a device")?
    .map_err(|e| anyhow::anyhow!("opening default audio output device: {e}"))?;

  Ok(Sink::new(Arc::new(Output {
    mixer,
    _keepalive: keepalive_tx,
    lost,
    device_name: device_key,
    #[cfg(all(test, feature = "local-files", feature = "internet-radio"))]
    seek_probe: Mutex::new(None),
  })))
}

/// What identifies the device for the default-output comparison.
///
/// On macOS the id is read: `description()` builds two AudioUnits through its
/// config queries, and re-reading it every check churns the device enough to
/// glitch USB outputs, while `id()` is a plain property read. Everywhere else
/// the name is kept: cpal's WASAPI `id()` leaks the COM string it copies on
/// every call, which a once-a-second poll would turn into a steady leak.
#[cfg(target_os = "macos")]
fn device_key(device: &rodio::Device) -> Option<String> {
  use rodio::DeviceTrait;
  device.id().ok().map(|id| id.to_string())
}

/// Non-macOS: the description works and carries no per-read side effect.
#[cfg(not(target_os = "macos"))]
fn device_key(device: &rodio::Device) -> Option<String> {
  use rodio::DeviceTrait;
  device.description().ok().map(|d| d.name().to_string())
}

/// The identifying key of the output device the OS currently calls its
/// default, which is what a sink opened earlier is compared against.
fn default_output_key() -> Option<String> {
  use rodio::cpal::traits::HostTrait;
  rodio::cpal::default_host()
    .default_output_device()
    .as_ref()
    .and_then(device_key)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, feature = "youtube-music"))]
pub(super) mod stream_tests {
  use super::*;

  #[tokio::test]
  async fn a_seek_that_is_not_done_already_moves_the_position() {
    let (player, mut output) = LocalPlayer::on_mixer();
    let player = Arc::new(player);
    player.player().append(rodio::buffer::SamplesBuffer::new(
      std::num::NonZeroU16::new(1).unwrap(),
      std::num::NonZeroU32::new(44_100).unwrap(),
      vec![0.25; 44_100 * 12],
    ));
    player.resume();
    for seconds in [5, 10] {
      let target = Duration::from_secs(seconds);
      Arc::clone(&player).seek_detached(target);
      assert_eq!(player.position(), target);
    }
    // The seeks need an audio thread that reads.
    while player.pending_seek.lock().unwrap().is_some() {
      output.by_ref().take(441).for_each(drop);
      tokio::task::yield_now().await;
    }
    output.by_ref().take(4_410).for_each(drop);
    assert_eq!(player.position().as_secs(), 10);
  }

  #[tokio::test]
  async fn a_seek_that_still_waits_does_not_move_the_next_track() {
    let (player, mut output) = LocalPlayer::on_mixer();
    let player = Arc::new(player);
    {
      let _turn = player.seek_turn.lock().unwrap();
      Arc::clone(&player).seek_detached(Duration::from_secs(10));
      player.play_prepared(tone(0.25, 44_100 * 12)).unwrap();
    }
    while player.pending_seek.lock().unwrap().is_some() {
      output.by_ref().take(441).for_each(drop);
      tokio::task::yield_now().await;
    }
    output.by_ref().take(4_410).for_each(drop);
    assert!(player.position() < Duration::from_secs(10));
  }

  /// Notes the end of the last byte range that a decoder read.
  struct Watched(std::io::Cursor<&'static [u8]>, Arc<AtomicU64>);

  impl std::io::Read for Watched {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
      let count = self.0.read(buffer)?;
      self.1.fetch_max(self.0.position(), Ordering::Relaxed);
      Ok(count)
    }
  }

  impl std::io::Seek for Watched {
    fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
      self.0.seek(position)
    }
  }

  /// A tone of 4 seconds in 4 fragments, the first one at byte 764.
  fn open_tone(audio: u64) -> (PreparedStream, Arc<AtomicU64>) {
    let file: &[u8] = include_bytes!("tone.m4a");
    let length = file.len() as u64;
    let read = Arc::new(AtomicU64::new(0));
    let reader = Watched(std::io::Cursor::new(file), Arc::clone(&read));
    let reader = super::super::progressive::QuickOpen::new(reader, audio, length);
    let stream = LocalPlayer::prepare_stream(reader, Some("audio/mp4"), Some(length)).unwrap();
    (stream, read)
  }

  #[test]
  fn a_fragmented_file_opens_from_its_first_bytes() {
    let (stream, read) = open_tone(764);
    let opened_with = read.load(Ordering::Relaxed);
    assert!(opened_with < 12_000, "read up to byte {opened_with}");
    let samples = stream.source.count();
    assert!(samples >= 4 * 44_100 * 2, "{samples} samples");
  }

  #[test]
  fn a_quickly_opened_file_seeks_in_both_directions() {
    let whole: Vec<f32> = open_tone(764).0.source.collect();
    let (mut stream, _) = open_tone(764);
    for second in [3u64, 1, 2, 0] {
      let position = Duration::from_secs(second);
      stream.source.try_seek(position).unwrap();
      // The decoder needs one packet to settle after a seek.
      let found: Vec<f32> = stream.source.by_ref().skip(4_096).take(2_000).collect();
      let start = second as usize * 44_100 * 2 + 4_096;
      let off = found
        .iter()
        .zip(&whole[start..])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
      assert!(off < 0.01, "second {second} is off by {off}");
    }
  }

  pub(crate) fn tone(level: f32, samples: usize) -> PreparedStream {
    PreparedStream {
      source: Box::new(rodio::buffer::SamplesBuffer::new(
        std::num::NonZeroU16::new(1).unwrap(),
        std::num::NonZeroU32::new(44_100).unwrap(),
        vec![level; samples],
      )),
      cancel: None,
    }
  }

  fn stage_on_empty(player: &LocalPlayer, stream: PreparedStream) {
    player.player().append(stream.source);
    player.resume();
  }

  #[test]
  fn a_queued_track_starts_with_no_gap() {
    let (player, mixer) = LocalPlayer::on_mixer();
    stage_on_empty(&player, tone(0.25, 5_000));
    let next = player.queue_next(tone(0.5, 5_000)).unwrap();
    let mut heard = mixer.skip_while(|sample| *sample == 0.0);
    assert!(heard.by_ref().take(4_000).all(|sample| sample == 0.25));
    assert!(!next.plays());
    let change = heard.by_ref().find(|sample| *sample != 0.25);
    assert_eq!(change, Some(0.5), "a gap between the two");
    assert!(heard.take(4_000).all(|sample| sample == 0.5));
    assert!(next.plays() && player.position() > Duration::from_millis(50));
  }

  #[test]
  fn a_track_of_another_format_does_not_wait_in_the_sink() {
    let (player, _mixer) = LocalPlayer::on_mixer();
    player.stage_prepared(tone(0.25, 5_000)).unwrap();
    let mut stereo = tone(0.0, 0);
    stereo.source = Box::new(rodio::buffer::SamplesBuffer::new(
      std::num::NonZeroU16::new(2).unwrap(),
      std::num::NonZeroU32::new(44_100).unwrap(),
      vec![0.5; 100],
    ));
    assert!(player.queue_next(stereo).is_err());
    assert!(player.queue_next(tone(0.5, 100)).is_ok());
  }

  #[test]
  fn a_queued_track_that_is_taken_back_stays_silent() {
    let (player, mixer) = LocalPlayer::on_mixer();
    stage_on_empty(&player, tone(0.25, 5_000));
    drop(player.queue_next(tone(0.5, 5_000)).unwrap());
    let heard: Vec<f32> = mixer.take(20_000).collect();
    assert!(heard.contains(&0.25) && !heard.contains(&0.5));
    assert!(player.is_finished());
  }

  #[test]
  fn only_the_silent_start_of_a_track_is_cut() {
    let with_start = |silent: usize| {
      let mut samples = vec![0.0; silent];
      samples.extend([0.5; 10]);
      let mut stream = tone(0.0, 0);
      stream.source = Box::new(rodio::buffer::SamplesBuffer::new(
        std::num::NonZeroU16::new(2).unwrap(),
        std::num::NonZeroU32::new(44_100).unwrap(),
        samples,
      ));
      stream.without_lead_in(1_600).source.collect::<Vec<f32>>()
    };
    assert_eq!(with_start(0), [0.5; 10]);
    assert_eq!(with_start(1_000), [0.5; 10]);
    assert_eq!(with_start(3_200), [0.5; 10]);
    assert_eq!(with_start(3_300).len(), 110);
  }

  /// The samples as a device plays them: silence while the mixer has no source.
  fn device(mut mixer: rodio::mixer::MixerSource) -> impl Iterator<Item = f32> {
    std::iter::from_fn(move || Some(mixer.next().unwrap_or(0.0)))
  }

  /// A source that waits for the network until its cancel runs.
  fn stalled() -> PreparedStream {
    struct Stalled(mpsc::Receiver<()>);
    impl Iterator for Stalled {
      type Item = f32;
      fn next(&mut self) -> Option<f32> {
        let _ = self.0.recv();
        None
      }
    }
    impl rodio::Source for Stalled {
      fn current_span_len(&self) -> Option<usize> {
        None
      }
      fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZeroU16::new(1).unwrap()
      }
      fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZeroU32::new(44_100).unwrap()
      }
      fn total_duration(&self) -> Option<Duration> {
        None
      }
    }
    let (wake, stalled) = mpsc::channel();
    PreparedStream {
      source: Box::new(Stalled(stalled)),
      cancel: None,
    }
    .with_cancel(move || drop(wake))
  }

  #[test]
  fn a_track_after_a_stalled_one_plays_in_full() {
    for _ in 0..20 {
      let (player, mixer) = LocalPlayer::on_mixer();
      let player = Arc::new(player);
      player.stage_prepared(stalled()).unwrap();
      player.resume();
      let device = std::thread::spawn(move || {
        let started = Instant::now();
        let mut heard = device(mixer)
          .skip_while(|sample| *sample != 0.5 && started.elapsed() < AUDIO_THREAD_POLL);
        heard
          .by_ref()
          .take(88_200)
          .filter(|sample| *sample == 0.5)
          .count()
      });
      std::thread::sleep(Duration::from_millis(5));
      let seeking = Arc::clone(&player);
      let seek = std::thread::spawn(move || seeking.seek(Duration::from_secs(1)));
      let stalled = player.player();
      while Arc::strong_count(&stalled) < 4 && !seek.is_finished() {
        std::thread::yield_now();
      }
      drop(stalled);
      std::thread::sleep(Duration::from_millis(5));
      player.stage_prepared(tone(0.5, 88_200)).unwrap();
      player.resume();
      let heard = device.join().unwrap();
      assert!(heard > 87_000, "{heard} of 88200 samples");
      let _ = seek.join().unwrap();
    }
  }

  #[test]
  fn a_track_change_does_not_wait_for_a_stalled_stream() {
    let (player, mixer) = LocalPlayer::on_mixer();
    player.stage_prepared(stalled()).unwrap();
    player.resume();
    let (heard, first) = mpsc::channel();
    std::thread::spawn(move || {
      if device(mixer).any(|sample| sample == 0.5) {
        let _ = heard.send(());
      }
    });
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    player.stage_prepared(tone(0.5, 100)).unwrap();
    player.resume();
    first.recv_timeout(AUDIO_THREAD_POLL).unwrap();
    assert!(started.elapsed() < AUDIO_THREAD_POLL);
  }
}

#[cfg(test)]
pub(super) mod tests {
  use super::*;

  #[cfg(feature = "qobuz")]
  #[test]
  fn a_seek_on_an_empty_player_does_not_move_the_next_track() {
    use std::num::{NonZeroU16, NonZeroU32};

    let (player, samples) = LocalPlayer::empty_for_test(false);
    assert!(player.is_finished());
    player.seek(Duration::from_secs(1)).unwrap();

    let data = [vec![0.25; 44_100], vec![0.75; 44_100]].concat();
    let track = rodio::buffer::SamplesBuffer::new(
      NonZeroU16::new(1).unwrap(),
      NonZeroU32::new(44_100).unwrap(),
      data,
    );
    player
      .play_prepared(PreparedStream {
        source: Box::new(track),
        cancel: None,
      })
      .unwrap();

    // The in-memory mixer can start with a keepalive buffer of silence.
    assert_eq!(
      samples.take(44_100).find(|sample| *sample != 0.0),
      Some(0.25),
      "the new track must start at zero"
    );
  }

  #[test]
  fn the_first_reopen_is_due_at_once() {
    assert!(reopen_due(0, None));
  }

  #[test]
  fn reopens_are_spaced_out() {
    assert!(!reopen_due(1, Some(DEVICE_REOPEN_RETRY_AFTER / 2)));
    assert!(reopen_due(1, Some(DEVICE_REOPEN_RETRY_AFTER)));
  }

  #[test]
  fn reopens_stop_after_the_attempt_budget() {
    let long_ago = Some(Duration::from_secs(60));
    assert!(reopen_due(DEVICE_REOPEN_ATTEMPTS - 1, long_ago));
    assert!(!reopen_due(DEVICE_REOPEN_ATTEMPTS, long_ago));
  }

  use std::io::Write;

  /// Write a minimal valid WAV file (44-byte header + silence) that symphonia
  /// can decode. Mirrors the helper in the parent module's tests.
  pub(crate) fn write_wav(path: &Path, sample_rate: u32, num_samples: u32) {
    let data_size = num_samples * 2; // 16-bit mono
    let file_size = 36 + data_size;
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&file_size.to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&sample_rate.to_le_bytes()).unwrap();
    f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_size.to_le_bytes()).unwrap();
    f.write_all(&vec![0u8; data_size as usize]).unwrap();
  }

  #[test]
  fn a_prepared_file_seeks_back_to_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("long.wav");
    write_wav(&wav, 44_100, 44_100 * 2);
    // Mark the first sample, so the test sees where the seek landed.
    {
      use std::io::{Seek, SeekFrom};
      let mut f = std::fs::OpenOptions::new().write(true).open(&wav).unwrap();
      f.seek(SeekFrom::Start(44)).unwrap();
      f.write_all(&16_384i16.to_le_bytes()).unwrap();
    }

    let mut prepared = LocalPlayer::prepare_file(&wav).unwrap();
    assert_eq!(prepared.source.next(), Some(0.5));
    for _ in 0..44_100 {
      prepared.source.next().unwrap();
    }

    prepared.source.try_seek(Duration::ZERO).unwrap();
    assert_eq!(prepared.source.next(), Some(0.5));
  }

  /// End-to-end smoke test: open the default device, play a generated WAV, and
  /// confirm the transport responds.
  ///
  /// `#[ignore]` because it requires a real audio output device, which is
  /// absent in CI / headless sandboxes. Run locally with:
  /// `cargo test --features local-files -- --ignored plays_wav`
  #[test]
  #[ignore = "requires an audio output device"]
  fn plays_wav_through_sink() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sample.wav");
    write_wav(&wav, 44_100, 44_100); // ~1s of silence

    let player = LocalPlayer::new().expect("open default output device");
    player.play_file(&wav).expect("play wav");

    assert!(
      !player.is_paused(),
      "playback should be running after play_file"
    );
    assert!(
      !player.is_finished(),
      "a freshly started ~1s track should not be finished immediately"
    );

    player.pause();
    assert!(player.is_paused(), "pause should take effect");

    player.stop();
    assert!(
      player.is_finished(),
      "stop should clear the source so the sink reports finished"
    );
  }

  /// The anti-hang guarantee. Once the device is gone, the calls that wait on
  /// the audio thread must refuse rather than block: they run on the serial
  /// IoEvent pump, so one that never returns takes the whole app down with it,
  /// searches included. A regression does not fail loudly — it deadlocks — so
  /// the assertion is a timeout around a worker thread.
  #[test]
  #[ignore = "requires an audio output device"]
  fn a_lost_device_refuses_the_calls_that_wait_on_the_audio_thread() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sample.wav");
    write_wav(&wav, 44_100, 44_100 * 30); // still playing when the device drops

    let player = Arc::new(LocalPlayer::new().expect("open default output device"));
    player.play_file(&wav).expect("play wav");

    // Raise exactly the flag cpal's error callback raises on a disconnect.
    player
      .sink
      .lock()
      .unwrap()
      .output
      .lost
      .store(true, Ordering::Relaxed);
    assert!(player.device_lost());

    let (tx, rx) = mpsc::channel();
    let worker = Arc::clone(&player);
    let path = wav.clone();
    std::thread::spawn(move || {
      let refused = (
        worker.play_file(&path).is_err(),
        worker.seek(Duration::from_secs(1)).is_err(),
      );
      worker.stop(); // must return instead of draining a sink nothing feeds
      let _ = tx.send(refused);
    });

    match rx.recv_timeout(Duration::from_secs(5)) {
      Ok((play_refused, seek_refused)) => {
        assert!(play_refused, "play_file should refuse a lost device");
        assert!(seek_refused, "seek should refuse a lost device");
      }
      Err(_) => panic!("a transport call blocked on the dead audio thread"),
    }
  }

  /// The detector that matters most in practice. cpal reports nothing when the
  /// OS moves its default output elsewhere — the stream stays bound to a device
  /// nobody can hear — so comparing against the current default is what catches
  /// headphones unplugged or AirPods going back in their case.
  #[test]
  #[ignore = "requires an audio output device"]
  fn a_default_output_change_reads_as_a_lost_device() {
    let player = LocalPlayer::new().expect("open default output device");
    assert!(
      !player.device_lost(),
      "a sink freshly opened on the current default is not lost"
    );

    // Stand in for the OS switching away: the sink holds the id of a device
    // that is no longer the default.
    set_device_name(&player, Some("a device that went away".to_string()));
    assert!(
      player.device_lost(),
      "a default that moved is a lost device"
    );

    // An id we could not read means "cannot tell", never "changed": mid-switch
    // there is briefly no default at all, and tearing playback down for that
    // would be worse than the silence this exists to catch.
    set_device_name(&player, None);
    assert!(!player.device_lost(), "an unreadable id is not evidence");

    player.reopen().expect("reopen on the default device");
    assert!(
      !player.device_lost(),
      "reopen re-anchors the sink to the new default"
    );
  }

  /// The backstop, on the path that matters: the audio thread stops answering
  /// *because* the device went away. The wait must notice at its first check
  /// rather than sit out a stall timeout meant for slow networks — this is the
  /// difference between a stutter and the frozen app the user reported.
  #[test]
  #[ignore = "requires an audio output device"]
  fn a_wait_gives_up_as_soon_as_the_device_is_gone() {
    let player = LocalPlayer::new().expect("open default output device");
    // The device moved out from under the sink, as it does when headphones go.
    set_device_name(&player, Some("a device that went away".to_string()));

    let started = std::time::Instant::now();
    let answered = player.bounded(|| std::thread::sleep(Duration::from_secs(120)));

    assert!(answered.is_none(), "the wait must give up, not block");
    assert!(
      started.elapsed() < AUDIO_THREAD_POLL + Duration::from_secs(2),
      "it must give up at the first check, got {:?}",
      started.elapsed()
    );
  }

  fn set_device_name(player: &LocalPlayer, name: Option<String>) {
    let mut sink = player.sink.lock().unwrap();
    Arc::get_mut(&mut sink.output).unwrap().device_name = name;
  }

  /// The reopen window. `reopen` swaps in a whole `Sink`, and a wait already
  /// running belongs to the old one: it must give up at once rather than sit
  /// out the ceiling and then mark the *live* sink lost — the driver is
  /// already restaging onto that sink.
  #[test]
  #[ignore = "requires an audio output device"]
  fn a_wait_gives_up_when_the_sink_is_reopened_under_it() {
    let player = Arc::new(LocalPlayer::new().expect("open default output device"));

    let waiting = Arc::clone(&player);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
      let gave_up = waiting
        .bounded(|| std::thread::sleep(Duration::from_secs(120)))
        .is_none();
      let _ = tx.send(gave_up);
    });

    // Reopen while that wait is parked, before its first poll.
    std::thread::sleep(AUDIO_THREAD_POLL / 2);
    player.reopen().expect("reopen on the default device");

    match rx.recv_timeout(AUDIO_THREAD_POLL + Duration::from_secs(2)) {
      Ok(gave_up) => assert!(gave_up, "a wait on a replaced sink must give up"),
      Err(_) => panic!("the wait outlived the sink it belonged to"),
    }
    assert!(
      !player.device_lost(),
      "the ceiling must never be charged to the fresh sink"
    );
  }

  /// Recovery: a reopened sink is alive, empty, paused and at the volume the
  /// dead one had, ready for the driver to restage the track onto.
  #[test]
  #[ignore = "requires an audio output device"]
  fn reopening_gives_a_live_empty_sink_at_the_same_volume() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sample.wav");
    write_wav(&wav, 44_100, 44_100);

    let player = LocalPlayer::new().expect("open default output device");
    player.set_volume(40);
    player.play_file(&wav).expect("play wav");
    player
      .sink
      .lock()
      .unwrap()
      .output
      .lost
      .store(true, Ordering::Relaxed);

    player.reopen().expect("reopen on the default device");

    assert!(!player.device_lost(), "the fresh sink starts alive");
    assert!(player.is_finished(), "the fresh sink starts empty");
    assert!(player.is_paused(), "the fresh sink waits to be restaged");
    let gain = player.player().volume();
    assert!(
      (gain - volume_gain(40)).abs() < 0.0001,
      "a device change should not also be a volume jump: {gain}"
    );
    // And it is usable: the restage the driver dispatches must land.
    player
      .play_file(&wav)
      .expect("reopened sink accepts a track");
  }

  #[test]
  #[ignore = "requires an audio output device"]
  fn position_advances_while_playing() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sample.wav");
    write_wav(&wav, 44_100, 44_100 * 3); // ~3s

    let player = LocalPlayer::new().expect("open default output device");
    let start = player.position();
    player.play_file(&wav).expect("play wav");

    std::thread::sleep(Duration::from_millis(600));
    let after = player.position();

    assert!(
      after >= Duration::from_millis(300),
      "position should advance to roughly playback time, got {after:?} (started at {start:?})"
    );
    assert!(
      after < Duration::from_secs(3),
      "position should not exceed the track duration, got {after:?}"
    );
  }
}
