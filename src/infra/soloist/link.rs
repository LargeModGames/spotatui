//! The handle the App holds for the running Soloist child.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc::UnboundedSender, oneshot};

use super::protocol::{Command, Event, PositionAnchor, Repeat, Status};

/// What the WebSocket last said about Soloist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
  pub logged_in: bool,
  pub is_active: bool,
  pub status: Status,
  pub item_is_episode: bool,
  pub item_uri: Option<String>,
  pub position: Option<PositionAnchor>,
  pub volume: Option<u8>,
  pub shuffle: bool,
  pub repeat: Repeat,
}

impl Snapshot {
  fn apply(&mut self, event: &Event) {
    match event {
      Event::Auth {
        logged_in,
        is_active,
      } => {
        self.logged_in = *logged_in;
        self.is_active = *is_active;
      }
      Event::State(state) => {
        self.logged_in = true;
        self.is_active = state.is_active;
        self.status = state.status;
        self.item_is_episode = state.item_is_episode;
        self.item_uri = state.item_uri.clone();
        self.position = state.position;
        self.volume = state.volume.or(self.volume);
        self.shuffle = state.shuffle;
        self.repeat = state.repeat;
      }
      Event::Track { uri, is_episode } => {
        if self.item_uri != *uri {
          self.position = None;
        }
        self.item_uri = uri.clone();
        self.item_is_episode = *is_episode;
      }
      Event::Playback(status) => self.status = *status,
      Event::Volume(volume) => self.volume = Some(*volume),
      Event::Device { is_active } => self.is_active = *is_active,
      Event::Context(_) => {}
      Event::Options { shuffle, repeat } => {
        self.shuffle = shuffle.unwrap_or(self.shuffle);
        self.repeat = repeat.unwrap_or(self.repeat);
      }
      Event::Position(anchor) => self.position = Some(*anchor),
      Event::Error(_) => {}
    }
  }
}

/// The stream Soloist reports in its log for the current track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamQuality {
  pub codec: String,
  pub sample_rate: Option<u32>,
  pub bitrate: Option<u32>,
}

impl StreamQuality {
  pub fn is_lossless(&self) -> bool {
    self.codec == "flac"
  }

  /// `FLAC 44.1` or `Vorbis 320`, worded like the Qobuz badge.
  pub fn label(&self) -> String {
    if self.is_lossless() {
      return match self.sample_rate {
        Some(rate) if rate % 1000 == 0 => format!("FLAC {}", rate / 1000),
        Some(rate) => format!("FLAC {:.1}", f64::from(rate) / 1000.0),
        None => "FLAC".to_string(),
      };
    }
    let codec = match self.codec.as_str() {
      "vorbis" => "Vorbis".to_string(),
      "mp3" | "aac" => self.codec.to_ascii_uppercase(),
      other => other.to_string(),
    };
    match self.bitrate {
      Some(bitrate) => format!("{codec} {}", bitrate / 1000),
      None => codec,
    }
  }
}

const VOLUME_WINDOW: Duration = Duration::from_millis(150);
/// How long a volume echo that differs from the last request is ignored.
const VOLUME_ECHO: Duration = Duration::from_secs(1);

/// At most one volume send per window; the latest value wins.
#[derive(Debug, Default)]
pub struct VolumeGate {
  last_sent: Option<Instant>,
  pending: Option<u8>,
}

impl VolumeGate {
  /// The value to send now, or `None` when it waits for the window.
  pub fn offer(&mut self, volume: u8, now: Instant) -> Option<u8> {
    match self.last_sent {
      Some(sent) if now.saturating_duration_since(sent) < VOLUME_WINDOW => {
        self.pending = Some(volume);
        None
      }
      _ => {
        self.last_sent = Some(now);
        self.pending = None;
        Some(volume)
      }
    }
  }

  /// When the waiting value may go out.
  pub fn deadline(&self) -> Option<Instant> {
    self
      .pending
      .and(self.last_sent.map(|sent| sent + VOLUME_WINDOW))
  }

  pub fn due(&mut self, now: Instant) -> Option<u8> {
    let volume = self.pending?;
    (now >= self.deadline()?).then(|| {
      self.pending = None;
      self.last_sent = Some(now);
      volume
    })
  }
}

pub(crate) struct QueuedCommand {
  pub(crate) command: Command,
  pub(super) target: CommandTarget,
  pub(super) written_at: Option<oneshot::Sender<Instant>>,
}

pub(super) enum CommandTarget {
  Any,
  ActiveGeneration(u64),
  Item {
    uri: String,
    generation: ItemGeneration,
  },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemGeneration {
  track: u64,
  activity: u64,
}

// A replacement link must never reuse the old link's track generation.
static NEXT_TRACK_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct LinkState {
  snapshot: Snapshot,
  activity_generation: u64,
  track_generation: u64,
}

impl LinkState {
  fn active_item_generation(&self) -> Option<ItemGeneration> {
    (self.snapshot.is_active && self.snapshot.item_uri.is_some()).then_some(ItemGeneration {
      track: self.track_generation,
      activity: self.activity_generation,
    })
  }

  fn is_current_item(&self, uri: &str, generation: ItemGeneration) -> bool {
    self.snapshot.item_uri.as_deref() == Some(uri)
      && self.active_item_generation() == Some(generation)
  }
}

pub struct SoloistLink {
  device_id: String,
  commands: UnboundedSender<QueuedCommand>,
  state: Mutex<LinkState>,
  wanted_volume: Mutex<Option<(u8, Instant)>>,
  quality: Mutex<Option<StreamQuality>>,
}

impl SoloistLink {
  pub(super) fn new(device_id: String, commands: UnboundedSender<QueuedCommand>) -> Self {
    Self {
      device_id,
      commands,
      state: Mutex::new(LinkState::default()),
      wanted_volume: Mutex::new(None),
      quality: Mutex::new(None),
    }
  }

  pub fn device_id(&self) -> &str {
    &self.device_id
  }

  pub fn send(&self, command: Command) {
    let target = match command {
      Command::Pause | Command::Deactivate => {
        let Ok(state) = self.state.lock() else {
          return;
        };
        if !state.snapshot.is_active
          || (command == Command::Pause && !state.snapshot.status.is_playing())
        {
          return;
        }
        CommandTarget::ActiveGeneration(state.activity_generation)
      }
      _ => CommandTarget::Any,
    };
    let _ = self.commands.send(QueuedCommand {
      command,
      target,
      written_at: None,
    });
  }

  pub(crate) fn active_item_generation(&self) -> Option<ItemGeneration> {
    self.state.lock().ok()?.active_item_generation()
  }

  /// Queue a seek or skip only while the same occurrence is active.
  pub(crate) fn send_for_item(
    &self,
    command: Command,
    uri: String,
    generation: ItemGeneration,
  ) -> Option<oneshot::Receiver<Instant>> {
    let state = self.state.lock().ok()?;
    if !state.is_current_item(&uri, generation) {
      return None;
    }
    let (written_at, completion) = oneshot::channel();
    self
      .commands
      .send(QueuedCommand {
        command,
        target: CommandTarget::Item { uri, generation },
        written_at: Some(written_at),
      })
      .ok()?;
    Some(completion)
  }

  /// Submit a transport under the same lock as the events that can invalidate it.
  pub(super) fn submit_if_current<T>(
    &self,
    queued: QueuedCommand,
    submit: impl FnOnce(Command) -> T,
  ) -> Option<T> {
    match queued.target {
      CommandTarget::Any => Some(submit(queued.command)),
      CommandTarget::ActiveGeneration(generation) => {
        let state = self.state.lock().ok()?;
        (state.snapshot.is_active && state.activity_generation == generation)
          .then(|| submit(queued.command))
      }
      CommandTarget::Item { uri, generation } => {
        let state = self.state.lock().ok()?;
        state
          .is_current_item(&uri, generation)
          .then(|| submit(queued.command))
      }
    }
  }

  pub fn snapshot(&self) -> Snapshot {
    self
      .state
      .lock()
      .map(|state| state.snapshot.clone())
      .unwrap_or_default()
  }

  /// Pause only our active device while it is playing or buffering.
  pub fn pause(&self) {
    self.send(Command::Pause);
  }

  pub fn set_volume(&self, volume: u8) {
    if let Ok(mut wanted) = self.wanted_volume.lock() {
      *wanted = Some((volume, Instant::now()));
    }
    self.send(Command::SetVolume(volume));
  }

  /// Fold an event into the snapshot; a stale volume echo during a held key is dropped.
  pub fn apply(&self, event: &Event) {
    if let Event::Volume(volume) = event {
      if let Ok(mut wanted) = self.wanted_volume.lock() {
        match *wanted {
          Some((want, _)) if want == *volume => *wanted = None,
          Some((_, at)) if at.elapsed() < VOLUME_ECHO => return,
          _ => *wanted = None,
        }
      }
    }
    if let Ok(mut state) = self.state.lock() {
      // An explicit track-change event can announce another play of the same URI.
      let track_changed = match event {
        Event::Track { .. } => true,
        Event::State(next) => next.item_uri != state.snapshot.item_uri,
        _ => false,
      };
      let was_active = state.snapshot.is_active;
      state.snapshot.apply(event);
      if track_changed {
        state.track_generation = NEXT_TRACK_GENERATION.fetch_add(1, Ordering::Relaxed);
      }
      if state.snapshot.is_active != was_active {
        state.activity_generation = state.activity_generation.wrapping_add(1);
      }
    }
  }

  pub fn quality(&self) -> Option<StreamQuality> {
    self.quality.lock().ok().and_then(|q| q.clone())
  }

  pub fn set_quality(&self, quality: StreamQuality) {
    if let Ok(mut slot) = self.quality.lock() {
      *slot = Some(quality);
    }
  }

  #[cfg(test)]
  pub fn test_pair(
    device_id: &str,
  ) -> (
    std::sync::Arc<Self>,
    tokio::sync::mpsc::UnboundedReceiver<QueuedCommand>,
  ) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (
      std::sync::Arc::new(Self::new(device_id.to_string(), tx)),
      rx,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn volume_gate_sends_only_the_latest_value_per_window() {
    let start = Instant::now();
    let mut gate = VolumeGate::default();
    assert_eq!(gate.offer(10, start), Some(10));
    assert_eq!(gate.offer(11, start + Duration::from_millis(20)), None);
    assert_eq!(gate.offer(12, start + Duration::from_millis(40)), None);
    assert_eq!(gate.due(start + Duration::from_millis(100)), None);
    assert_eq!(gate.deadline(), Some(start + VOLUME_WINDOW));
    assert_eq!(gate.due(start + VOLUME_WINDOW), Some(12));
    assert_eq!(gate.deadline(), None);
  }

  #[test]
  fn volume_echo_during_a_held_key_does_not_move_the_snapshot() {
    let (link, _rx) = SoloistLink::test_pair("dev");
    link.set_volume(40);
    link.apply(&Event::Volume(35));
    assert_eq!(link.snapshot().volume, None);
    link.apply(&Event::Volume(40));
    assert_eq!(link.snapshot().volume, Some(40));
    link.apply(&Event::Volume(30));
    assert_eq!(link.snapshot().volume, Some(30));
  }

  #[test]
  fn pause_reaches_only_an_active_playing_soloist() {
    let (link, mut rx) = SoloistLink::test_pair("dev");
    for is_active in [false, true] {
      link.apply(&Event::Device { is_active });
      for status in [
        Status::Idle,
        Status::Paused,
        Status::Playing,
        Status::Buffering,
      ] {
        link.apply(&Event::Playback(status));
        link.pause();
        let expected = (is_active && status.is_playing()).then_some(Command::Pause);
        assert_eq!(rx.try_recv().ok().map(|queued| queued.command), expected);
      }
    }
  }

  fn queue_for_active_item(link: &SoloistLink, command: Command, uri: &str) {
    let generation = link.active_item_generation().expect("an active item");
    assert!(link
      .send_for_item(command, uri.into(), generation)
      .is_some());
  }

  #[test]
  fn a_queued_seek_is_rechecked_when_the_soloist_socket_is_ready() {
    let (link, mut rx) = SoloistLink::test_pair("dev");
    link.apply(&Event::Device { is_active: true });
    let track = |uri: &str| Event::Track {
      uri: Some(uri.into()),
      is_episode: false,
    };
    let old_uri = "spotify:track:old";
    let new_uri = "spotify:track:new";
    link.apply(&track(old_uri));
    queue_for_active_item(&link, Command::SkipNext, old_uri);
    let stale = rx.try_recv().unwrap();
    link.apply(&track(new_uri));
    assert_eq!(link.submit_if_current(stale, |cmd| cmd), None);

    queue_for_active_item(&link, Command::Seek(450), new_uri);
    let current = rx.try_recv().unwrap();
    assert_eq!(
      link.submit_if_current(current, |cmd| cmd),
      Some(Command::Seek(450))
    );
  }

  #[test]
  fn a_queued_soloist_seek_or_skip_does_not_follow_a_repeated_track() {
    let (link, mut rx) = SoloistLink::test_pair("dev");
    let track = |uri: &str| Event::Track {
      uri: Some(uri.into()),
      is_episode: false,
    };
    let uri = "spotify:track:a";
    link.apply(&Event::Device { is_active: true });
    link.apply(&track(uri));
    queue_for_active_item(&link, Command::Seek(450), uri);
    queue_for_active_item(&link, Command::SkipNext, uri);
    link.apply(&track("spotify:track:b"));
    link.apply(&track(uri));

    for _ in 0..2 {
      assert_eq!(
        link.submit_if_current(rx.try_recv().unwrap(), |cmd| cmd),
        None
      );
    }
    queue_for_active_item(&link, Command::Seek(450), uri);
    link.apply(&Event::Device { is_active: true });
    assert_eq!(
      link.submit_if_current(rx.try_recv().unwrap(), |cmd| cmd),
      Some(Command::Seek(450))
    );
  }

  #[test]
  fn losing_soloist_playback_invalidates_queued_seeks_even_after_reactivation() {
    for reactivates in [false, true] {
      let (link, mut rx) = SoloistLink::test_pair("dev");
      let uri = "spotify:track:a";
      link.apply(&Event::Device { is_active: true });
      link.apply(&Event::Track {
        uri: Some(uri.into()),
        is_episode: false,
      });
      queue_for_active_item(&link, Command::Seek(450), uri);
      link.apply(&Event::Device { is_active: false });
      if reactivates {
        link.apply(&Event::Device { is_active: true });
      }

      assert_eq!(
        link.submit_if_current(rx.try_recv().unwrap(), |cmd| cmd),
        None
      );
      assert_eq!(link.snapshot().item_uri.as_deref(), Some(uri));
    }
  }

  #[test]
  fn quality_labels_follow_the_qobuz_wording() {
    let flac = StreamQuality {
      codec: "flac".to_string(),
      sample_rate: Some(44100),
      bitrate: Some(812_000),
    };
    assert_eq!(flac.label(), "FLAC 44.1");
    assert!(flac.is_lossless());
    let vorbis = StreamQuality {
      codec: "vorbis".to_string(),
      sample_rate: Some(44100),
      bitrate: Some(160_000),
    };
    assert_eq!(vorbis.label(), "Vorbis 160");
    assert!(!vorbis.is_lossless());
  }
}
