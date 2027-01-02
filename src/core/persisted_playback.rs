//! Persist non-Spotify playback and the native queue, with its playing Spotify song, across restarts.
//!
//! The browse-scope [`Source`](crate::core::source::Source) is already persisted
//! in `state.yml` (see [`RuntimeState::active_source`](crate::core::state::RuntimeState::active_source)).
//! What this module adds
//! is the *playback* side: which track/queue was playing, where in it, and
//! whether it was paused — so that after a restart the app can resume the exact
//! song on the same source.
//!
//! ## Why a side file and not `config.yml`
//!
//! A playback session is a machine-written, frequently-updated blob (a queue of
//! [`TrackInfo`], an index, a live position). Serializing that into the
//! hand-editable `config.yml` would bury the user's real settings under churning
//! metadata. So it lives in its own `last_session.yml` under the app state dir,
//! mirroring the `youtube_playlists.yml` precedent.
//!
//! ## Per-source shape
//!
//! The sources differ in what they need to reconstruct playback, so this is a
//! tagged enum rather than one struct that fits none of them:
//! - **Local** re-reads tags from disk, so only the `file://` URI queue + index
//!   are needed.
//! - **Subsonic / YouTube** got their metadata from a remote API / `yt-dlp`; it
//!   cannot be re-derived offline, so the full [`TrackInfo`] list is stored.
//! - **Radio** is one infinite stream — no queue, just the station row to
//!   reconnect to.

use crate::core::plugin_api::TrackInfo;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "last_session.yml";

/// The full persisted session: the active non-Spotify playback (if any) plus the
/// native cross-source queue. Wraps [`PersistedPlayback`] so the queue can be
/// persisted independently of whichever source (if any) owns playback.
///
/// `deny_unknown_fields` is load-bearing: [`load`] parses this wrapper *first*,
/// and a legacy file is a bare top-level [`PersistedPlayback`] whose `source`
/// tag key would otherwise be silently ignored here (serde ignores unknown
/// fields by default), yielding an empty session and dropping the saved
/// playback. Rejecting unknown fields forces the legacy file to fail this parse
/// so [`load`] falls through to the legacy path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SessionData<Q> {
  #[serde(default)]
  pub playback: Option<PersistedPlayback>,
  #[serde(default)]
  pub queue: Q,
}

pub type PersistedSession = SessionData<SessionQueue>;

/// Metadata for the playing Spotify slot. The queue stays a flat list of
/// tracks so older clients can still read it. Only its first row may carry
/// this marker. A waiting-only queue never implies a playback request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SpotifyQueueResume {
  #[serde(default)]
  pub account: String,
  pub position_ms: u32,
  pub paused: bool,
  pub context_uri: Option<String>,
  pub resume_track_uri: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct QueueHead<T> {
  #[serde(flatten)]
  track: T,
  #[serde(default)]
  queue_resume: Option<SpotifyQueueResume>,
}

/// Snapshot without cloning the list. The playing track has already been
/// popped. On load it rejoins the front until the native device is ready.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionQueue {
  pub(crate) current: Option<TrackInfo>,
  pub(crate) waiting: std::sync::Arc<Vec<TrackInfo>>,
  pub(crate) resume: Option<SpotifyQueueResume>,
}

impl Serialize for SessionQueue {
  fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut tracks = self.current.iter().chain(self.waiting.iter());
    let Some(resume) = &self.resume else {
      return serializer.collect_seq(tracks);
    };
    let mut seq = serializer.serialize_seq(Some(tracks.size_hint().0))?;
    if let Some(track) = tracks.next() {
      seq.serialize_element(&QueueHead {
        track,
        queue_resume: Some(resume.clone()),
      })?;
    }
    for track in tracks {
      seq.serialize_element(track)?;
    }
    seq.end()
  }
}

impl<'de> Deserialize<'de> for SessionQueue {
  fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct Rows;
    impl<'de> serde::de::Visitor<'de> for Rows {
      type Value = SessionQueue;

      fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str("a list of queued tracks")
      }

      fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut seq: A,
      ) -> Result<Self::Value, A::Error> {
        let Some(head) = seq.next_element::<QueueHead<TrackInfo>>()? else {
          return Ok(SessionQueue::default());
        };
        // Keep the normal TrackInfo decoder for every other row, including
        // duplicates of the playing URI. No search or deduplication is needed.
        let mut tracks = vec![head.track];
        while let Some(track) = seq.next_element()? {
          tracks.push(track);
        }
        Ok(SessionQueue {
          waiting: std::sync::Arc::new(tracks),
          resume: head.queue_resume,
          current: None,
        })
      }
    }
    deserializer.deserialize_seq(Rows)
  }
}

/// The rows of a playing list, shared with the snapshots of it. An edit copies
/// the rows only while a snapshot still has them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SharedTracks(std::sync::Arc<Vec<TrackInfo>>);

impl std::ops::Deref for SharedTracks {
  type Target = Vec<TrackInfo>;

  fn deref(&self) -> &Self::Target {
    &self.0
  }
}

impl std::ops::DerefMut for SharedTracks {
  fn deref_mut(&mut self) -> &mut Self::Target {
    std::sync::Arc::make_mut(&mut self.0)
  }
}

impl From<Vec<TrackInfo>> for SharedTracks {
  fn from(tracks: Vec<TrackInfo>) -> Self {
    Self(tracks.into())
  }
}

/// Environment override for users who keep their session elsewhere.
/// Ignored in tests, which pass temporary paths directly.
pub const PATH_ENV: &str = "SPOTATUI_LAST_SESSION_PATH";

/// A snapshot of the non-Spotify playback session, enough to resume it on the
/// next launch. One variant per source; the discriminant doubles as the source
/// marker (see [`PersistedPlayback::source`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source")]
pub enum PersistedPlayback {
  /// Local files: the `file://` URI queue is enough — tags are re-read from
  /// disk when the queue restarts.
  Local {
    queue: Vec<String>,
    index: usize,
    position_ms: u64,
    paused: bool,
    #[serde(default)]
    repeat: crate::infra::queue::RepeatMode,
    /// The user's shuffle *intent* (`decoded_shuffle`). Stored separately from
    /// `shuffle` because a toggle deferred while a track change is in flight can
    /// leave the two temporarily disagreeing; the restore trusts this flag and
    /// reconciles the queue order to it.
    #[serde(default)]
    shuffle_on: bool,
    /// The applied shuffle permutation, for restoring the original order on
    /// un-shuffle. May be absent while `shuffle_on` is set (deferred toggle).
    #[serde(default)]
    shuffle: Option<crate::infra::queue::ShuffleBackup>,
  },
  /// Subsonic: full track metadata (from the API) plus the queue position.
  Subsonic {
    tracks: Vec<TrackInfo>,
    index: usize,
    position_ms: u64,
    paused: bool,
    #[serde(default)]
    repeat: crate::infra::queue::RepeatMode,
    #[serde(default)]
    shuffle_on: bool,
    #[serde(default)]
    shuffle: Option<crate::infra::queue::ShuffleBackup>,
  },
  /// Qobuz: full track metadata (from the API) plus the queue position.
  Qobuz {
    tracks: SharedTracks,
    index: usize,
    position_ms: u64,
    paused: bool,
    #[serde(default)]
    repeat: crate::infra::queue::RepeatMode,
    #[serde(default)]
    shuffle_on: bool,
    #[serde(default)]
    shuffle: Option<crate::infra::queue::ShuffleBackup>,
  },
  /// YouTube Music: full track metadata (from the API) plus the queue position.
  YouTubeMusic {
    #[serde(default)]
    context: Option<String>,
    tracks: SharedTracks,
    index: usize,
    position_ms: u64,
    paused: bool,
    #[serde(default)]
    repeat: crate::infra::queue::RepeatMode,
    #[serde(default)]
    shuffle_on: bool,
    #[serde(default)]
    shuffle: Option<crate::infra::queue::ShuffleBackup>,
  },
  /// YouTube: full track metadata (from `yt-dlp`) plus the queue position.
  YouTube {
    tracks: Vec<TrackInfo>,
    index: usize,
    position_ms: u64,
    paused: bool,
    #[serde(default)]
    repeat: crate::infra::queue::RepeatMode,
    #[serde(default)]
    shuffle_on: bool,
    #[serde(default)]
    shuffle: Option<crate::infra::queue::ShuffleBackup>,
  },
  /// Radio: a single station to reconnect to. A stream has no seekable
  /// position, so none is stored.
  Radio { station: TrackInfo, paused: bool },
}

/// Location of the session file: `$SPOTATUI_LAST_SESSION_PATH` when set, else
/// `<state dir>/last_session.yml`.
pub fn default_session_path() -> Result<PathBuf> {
  if let Some(path) =
    crate::core::paths::path_override(PATH_ENV).and_then(|value| value.into_string().ok())
  {
    return Ok(PathBuf::from(path));
  }
  crate::core::paths::app_state_dir()
    .map(|dir| dir.join(FILE_NAME))
    .ok_or_else(|| anyhow!("cannot resolve the spotatui state directory"))
}

/// Load the persisted session. A missing file means "no session to resume"
/// (`Ok(None)`); a malformed file is an error the caller logs and ignores
/// (never crash startup over an auto-written file).
///
/// Parses the current [`PersistedSession`] wrapper first, then falls back to a
/// legacy top-level [`PersistedPlayback`] (files written before the queue
/// existed), wrapping it with an empty queue. This is an explicit two-step
/// parse — see the note on [`PersistedSession`] for why the ordering is safe.
pub fn load(path: &Path) -> Result<Option<PersistedSession>> {
  match std::fs::read_to_string(path) {
    Ok(contents) => {
      // New flow-style snapshots are also JSON. Older block YAML and
      // hand-edited flow documents still use the full YAML reader below.
      if contents.starts_with('{') {
        if let Ok(session) = serde_json::from_str::<PersistedSession>(&contents) {
          return Ok(Some(session));
        }
      }
      if let Ok(session) = serde_yaml::from_str::<PersistedSession>(&contents) {
        return Ok(Some(session));
      }
      serde_yaml::from_str::<PersistedPlayback>(&contents)
        .map(|playback| {
          Some(PersistedSession {
            playback: Some(playback),
            queue: SessionQueue::default(),
          })
        })
        .with_context(|| format!("malformed session file: {}", path.display()))
    }
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
    Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
  }
}

/// Atomically save the session through any symlink at `path`.
pub fn save<Q: Serialize>(path: &Path, session: &SessionData<Q>) -> Result<()> {
  // This machine-written file can contain thousands of tracks. The
  // compact JSON subset of YAML is readable by previous clients too.
  let mut yaml = serde_json::to_string(session).context("serializing playback session")?;
  // YAML disallows some raw control characters and can normalize line
  // separators inside a quoted scalar. Let the original writer escape them.
  if yaml.chars().any(|c| {
    matches!(
      c,
      '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}'
    )
  }) {
    yaml = serde_yaml::to_string(session).context("serializing playback session")?;
  }
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
  }
  crate::core::auth::write_private_file_atomic(path, yaml.as_bytes())
    .with_context(|| format!("writing {}", path.display()))
}

/// The final position always wins over a late background save.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Checkpoint {
  Periodic(u64),
  Exit,
}

/// One instance per driver, locked only on the blocking pool. A late save
/// must not resurrect a cleared queue or overwrite the position saved on exit.
#[derive(Default)]
pub(crate) struct SessionFile {
  last: Option<Checkpoint>,
  written: Option<(Outline, FileStamp)>,
}

type FileStamp = (PathBuf, u64, std::time::SystemTime);

/// A session with its rows by address and its position apart, so two are cheap
/// to compare.
struct Outline {
  /// All the rest: here the lists are empty and the position is zero.
  rest: PersistedSession,
  rows: [std::sync::Weak<Vec<TrackInfo>>; 2],
  paused: bool,
  position_ms: u64,
  /// The position of the last checkpoint, which can be later than the written one.
  observed_ms: u64,
}

impl Outline {
  /// `None` for a playback whose rows have no shared address.
  fn of(session: &PersistedSession) -> Option<Self> {
    let mut rest = PersistedSession {
      playback: match &session.playback {
        None => None,
        Some(list @ (PersistedPlayback::Qobuz { .. } | PersistedPlayback::YouTubeMusic { .. })) => {
          Some(list.clone())
        }
        Some(_) => return None,
      },
      queue: session.queue.clone(),
    };
    // Arc::make_mut disconnects weak references even for in-place edits.
    let waiting = std::sync::Arc::downgrade(&std::mem::take(&mut rest.queue.waiting));
    let mut playing = std::sync::Weak::new();
    let (mut position, mut is_paused) = (0, false);
    if let Some(resume) = &mut rest.queue.resume {
      position = std::mem::take(&mut resume.position_ms).into();
      is_paused = resume.paused;
    }
    if let Some(
      PersistedPlayback::Qobuz {
        tracks,
        position_ms,
        paused,
        ..
      }
      | PersistedPlayback::YouTubeMusic {
        tracks,
        position_ms,
        paused,
        ..
      },
    ) = &mut rest.playback
    {
      playing = std::sync::Arc::downgrade(&std::mem::take(tracks).0);
      position = std::mem::take(position_ms);
      is_paused = *paused;
    }
    Some(Self {
      rest,
      rows: [waiting, playing],
      paused: is_paused,
      position_ms: position,
      observed_ms: position,
    })
  }

  /// Whether the written session can stand for `now`. A list can have thousands
  /// of rows, so plain progress waits up to 30 seconds. A pause, a backward seek,
  /// another track or context and a clean exit save the exact position at once.
  fn is_current(&self, checkpoint: Checkpoint, now: &Self) -> bool {
    let mut rows = self.rows.iter().zip(&now.rows);
    now.position_ms >= self.observed_ms
      && rows.all(|(last, now)| last.ptr_eq(now))
      && self.rest == now.rest
      && (self.position_ms == now.position_ms
        || (checkpoint != Checkpoint::Exit
          && !now.paused
          && now.position_ms - self.position_ms < 30_000))
  }
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
  let target = crate::core::auth::resolve_file_target(path).ok()?;
  let meta = std::fs::metadata(&target).ok()?;
  Some((target, meta.len(), meta.modified().ok()?))
}

impl SessionFile {
  pub(crate) fn update(
    &mut self,
    checkpoint: Checkpoint,
    path: &Path,
    session: Option<&PersistedSession>,
  ) -> Result<bool> {
    if self.last.is_some_and(|last| checkpoint <= last) {
      return Ok(false);
    }
    let Some(session) = session else {
      clear(path)?;
      self.last = Some(checkpoint);
      self.written = None;
      return Ok(true);
    };
    let outline = Outline::of(session);
    if let (Some((last, stamp)), Some(now)) = (&mut self.written, &outline) {
      if last.is_current(checkpoint, now) && file_stamp(path).as_ref() == Some(stamp) {
        last.observed_ms = now.position_ms;
        self.last = Some(checkpoint);
        return Ok(false);
      }
    }
    save(path, session)?;
    self.last = Some(checkpoint);
    self.written = outline.zip(file_stamp(path));
    Ok(true)
  }
}

/// Remove the session file, keeping any symlink to it intact.
/// Clearing an already-absent session is a no-op.
pub fn clear(path: &Path) -> Result<()> {
  let target = crate::core::auth::resolve_file_target(path)?;
  match std::fs::remove_file(&target) {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(e) => Err(e).with_context(|| format!("removing {}", target.display())),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::infra::queue::RepeatMode;

  fn track(uri: &str, name: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(uri.to_string()),
      name: name.to_string(),
      artists: vec!["Artist".to_string()],
      album: "Album".to_string(),
      duration_ms: 1000,
      id: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    }
  }

  fn session(playback: Option<PersistedPlayback>, queue: Vec<TrackInfo>) -> PersistedSession {
    PersistedSession {
      playback,
      queue: SessionQueue {
        waiting: std::sync::Arc::new(queue),
        ..Default::default()
      },
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn reopening_a_playing_queue_restores_its_position_and_only_consumes_the_current_occurrence() {
    use crate::core::{app::App, queue::SuspendedContext, user_config::StartupBehavior};
    use crate::infra::queue::QueueNowPlaying;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut previous = App::default();
    let uri = "spotify:track:0000000000000000000001";
    let mut current = track(uri, "Current");
    current.duration_ms = 250_000;
    let waiting = [track(uri, "Duplicate"), track("spotify:track:next", "Next")];
    previous.set_native_account("listener".into());
    previous.restore_native_queue(waiting.to_vec());
    previous.queue_now = Some(QueueNowPlaying::Spotify {
      track: current.clone(),
    });
    previous.queue_suspended = Some(SuspendedContext::Spotify {
      context_uri: Some("spotify:playlist:original".to_owned()),
      resume_track_uri: Some("spotify:track:following".to_owned()),
    });
    let mut disk = SessionFile::default();
    let mut seq = 0;
    for paused in [true, false] {
      previous.queue_slot_desired_playing = !paused;
      for position in [9_012, 42_345] {
        previous.anchor_native_position(position, false);
        seq += 1;
        assert!(disk
          .update(
            Checkpoint::Periodic(seq),
            &path,
            previous.current_persisted_session().as_ref()
          )
          .unwrap());
        // A pre-marker client sees the same playing-first queue as before.
        let legacy: SessionData<Vec<TrackInfo>> =
          serde_yaml::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(legacy.queue[0], current);
        assert_eq!(&legacy.queue[1..], waiting.as_slice());

        for (policy, expected) in [
          (StartupBehavior::Play, true),
          (StartupBehavior::Pause, false),
          (StartupBehavior::Continue, !paused),
        ] {
          let mut next = App::default();
          next.set_native_account("listener".into());
          next.restore_session_queue(load(&path).unwrap().unwrap().queue);
          // The first checkpoint can precede the device decision.
          let early = next.current_persisted_session().unwrap();
          assert_eq!(early.queue.resume.unwrap().position_ms, position);
          let mut called = false;
          assert!(next.resume_saved_queue(policy, |loaded, playing, offset| {
            assert_eq!((loaded, playing, offset), (uri, expected, position));
            called = true;
            Ok(())
          }));
          assert!(called);
          assert!(next.queue_now_is_spotify());
          assert_eq!(next.native_is_playing, Some(expected));
          assert_eq!(next.queue_slot_desired_playing, expected);
          assert_eq!(next.song_progress_ms, u128::from(position));
          assert_eq!(next.native_queue(), waiting.as_slice());
          assert!(
            matches!(next.queue_suspended.as_ref(), Some(SuspendedContext::Spotify {
            context_uri: Some(context), resume_track_uri: Some(following)
          }) if context == "spotify:playlist:original" && following == "spotify:track:following")
          );
          assert!(!next.resume_saved_queue(policy, |_, _, _| panic!("already restored")));
        }
      }
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn waiting_queues_failed_commands_and_newer_actions_do_not_steal_playback() {
    use crate::core::{app::App, user_config::StartupBehavior};
    use crate::infra::network::IoEvent;
    let queued = track("spotify:track:0000000000000000000002", "A");
    let later = track("spotify:track:0000000000000000000003", "B");
    let mut queue = session(None, vec![queued.clone(), later.clone()]).queue;
    let no_load = |_: &str, _: bool, _: u32| -> anyhow::Result<()> { panic!("unexpected load") };
    let mut app = App::default();
    app.restore_session_queue(queue.clone());
    assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
    queue.resume = Some(SpotifyQueueResume {
      account: "listener".into(),
      position_ms: u32::MAX,
      paused: false,
      context_uri: None,
      resume_track_uri: None,
    });
    for account in ["", "other"] {
      app.set_native_account(account.into());
      app.restore_session_queue(queue.clone());
      assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
      assert_eq!(app.native_queue(), &[queued.clone(), later.clone()]);
    }
    app.set_native_account("listener".into());
    let mut legacy = queue.clone();
    legacy.resume.as_mut().unwrap().account.clear();
    app.restore_session_queue(legacy);
    assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
    app.restore_session_queue(queue.clone());
    assert!(app.resume_saved_queue(StartupBehavior::Play, |_, _, ms| {
      assert_eq!(ms, 999);
      anyhow::bail!("player was disconnected")
    }));
    assert_eq!(app.native_queue(), &[queued.clone(), later.clone()]);
    assert!(!app.queue_owns_playback());
    assert!(app.status_message_is_error());
    assert_eq!(
      app.current_persisted_session().unwrap().queue.resume,
      queue.resume
    );
    app.restore_session_queue(queue.clone());
    app.remove_queue_item(queued.uri.as_deref().unwrap(), 0);
    assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
    assert_eq!(app.native_queue(), &[later]);
    app.restore_session_queue(queue.clone());
    app.dispatch(IoEvent::PausePlayback);
    assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
    app.restore_session_queue(queue);
    app.mark_native_handed_off();
    assert!(!app.resume_saved_queue(StartupBehavior::Play, no_load));
  }

  #[test]
  fn progress_alone_can_wait_but_an_exit_or_change_saves_the_queue_position() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut disk = SessionFile::default();
    let mut snapshot = session(None, vec![track("spotify:track:next", "Next")]);
    snapshot.queue.current = Some(track("spotify:track:one", "One"));
    let mut save = |checkpoint, position_ms, paused, context: &str| {
      snapshot.queue.resume = Some(SpotifyQueueResume {
        account: "listener".into(),
        position_ms,
        paused,
        context_uri: Some(context.to_owned()),
        resume_track_uri: None,
      });
      disk.update(checkpoint, &path, Some(&snapshot)).unwrap()
    };
    use Checkpoint::{Exit, Periodic};
    assert!(save(Periodic(1), 0, false, "original"));
    assert!(!save(Periodic(2), 3_000, false, "original"));
    assert!(!save(Periodic(3), 29_999, false, "original"));
    assert!(save(Periodic(4), 30_000, false, "original"));
    assert!(save(Periodic(5), 33_000, true, "original"));
    assert!(save(Periodic(6), 33_000, false, "original"));
    assert!(save(Periodic(7), 12_500, false, "original"));
    assert!(save(Periodic(8), 13_500, false, "other"));
    assert!(save(Exit, 14_500, false, "other"));
    assert!(!save(Periodic(9), 60_000, false, "original"));
    let restored = load(&path).unwrap().unwrap().queue;
    assert_eq!(restored.resume.unwrap().position_ms, 14_500);
    assert_eq!(restored.waiting.len(), 2);
  }

  #[test]
  fn a_backward_seek_within_the_coalescing_window_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut disk = SessionFile::default();
    let mut snapshot = session(None, vec![track("spotify:track:one", "One")]);
    for (seq, position_ms, written) in [(1, 0, true), (2, 20_000, false), (3, 10_000, true)] {
      snapshot.queue.resume = Some(SpotifyQueueResume {
        account: "listener".into(),
        position_ms,
        paused: false,
        context_uri: None,
        resume_track_uri: None,
      });
      assert_eq!(
        disk
          .update(Checkpoint::Periodic(seq), &path, Some(&snapshot))
          .unwrap(),
        written
      );
    }
    assert_eq!(
      load(&path).unwrap().unwrap().queue.resume,
      snapshot.queue.resume
    );
  }

  #[test]
  fn a_playing_list_is_written_again_for_all_but_a_short_progress() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut disk = SessionFile::default();
    let rows = vec![track("ytmusic:track:a", "A"), track("ytmusic:track:b", "B")];
    let mut tracks = SharedTracks::from(rows.clone());
    let list = |tracks: &SharedTracks, index, position_ms, paused| {
      let playback = PersistedPlayback::YouTubeMusic {
        context: Some("ytmusic:playlist:PL1".to_string()),
        tracks: tracks.clone(),
        index,
        position_ms,
        paused,
        repeat: RepeatMode::Off,
        shuffle_on: false,
        shuffle: None,
      };
      session(Some(playback), Vec::new())
    };
    let waiting = list(&tracks, 0, 0, false).queue;
    let mut save = |checkpoint, mut session: PersistedSession| {
      session.queue = waiting.clone();
      let is_written = disk.update(checkpoint, &path, Some(&session)).unwrap();
      if is_written {
        assert_eq!(load(&path).unwrap(), Some(session));
      }
      is_written
    };
    use Checkpoint::{Exit, Periodic};
    assert!(save(Periodic(1), list(&tracks, 0, 0, false)));
    assert!(!save(Periodic(2), list(&tracks, 0, 29_999, false)));
    assert!(save(Periodic(3), list(&tracks, 0, 30_000, false)));
    assert!(!save(Periodic(4), list(&tracks, 0, 40_000, false)));
    assert!(save(Periodic(5), list(&tracks, 0, 35_000, false)));
    assert!(save(Periodic(6), list(&tracks, 0, 36_000, true)));
    assert!(!save(Periodic(7), list(&tracks, 0, 36_000, true)));
    assert!(save(Periodic(8), list(&tracks, 0, 37_000, true)));
    assert!(save(Periodic(9), list(&tracks, 1, 37_000, true)));
    tracks.push(track("ytmusic:track:c", "C"));
    assert!(save(Periodic(10), list(&tracks, 1, 37_000, true)));
    assert!(save(Periodic(11), list(&tracks, 1, 37_000, false)));
    assert!(save(Exit, list(&tracks, 1, 38_000, false)));

    // An older client reads the same plain list of rows.
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let rows = [rows, vec![track("ytmusic:track:c", "C")]].concat();
    assert_eq!(
      file["playback"]["tracks"],
      serde_json::to_value(rows).unwrap()
    );
  }

  #[test]
  fn a_failed_exit_write_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let mut disk = SessionFile::default();
    let snapshot = session(None, vec![track("spotify:track:one", "One")]);
    let path = dir.path().join(FILE_NAME);
    std::fs::create_dir(&path).unwrap();
    assert!(disk
      .update(Checkpoint::Exit, &path, Some(&snapshot))
      .is_err());
    std::fs::remove_dir(&path).unwrap();
    assert!(disk
      .update(Checkpoint::Exit, &path, Some(&snapshot))
      .unwrap());
    assert_eq!(load(&path).unwrap(), Some(snapshot));
  }

  #[test]
  fn missing_file_is_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("absent.yml");
    assert_eq!(load(&path).unwrap(), None);
  }

  #[test]
  fn checkpoint_keeps_a_consistent_queue_until_save_and_rewrites_after_an_edit_or_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut disk = SessionFile::default();
    let mut app = crate::core::app::App::default();
    let one = track("spotify:track:one", "One");
    let two = track("spotify:track:two", "Two");
    app.restore_native_queue(vec![one.clone(), two.clone()]);
    let before = app.current_persisted_session().unwrap();
    app.move_queue_item("spotify:track:one", 0, 1);
    assert!(disk
      .update(Checkpoint::Periodic(1), &path, Some(&before))
      .unwrap());
    assert_eq!(
      load(&path).unwrap().unwrap().queue.waiting.as_slice(),
      [one.clone(), two.clone()]
    );
    let write = |disk: &mut SessionFile, n, app: &crate::core::app::App| {
      disk
        .update(
          Checkpoint::Periodic(n),
          &path,
          app.current_persisted_session().as_ref(),
        )
        .unwrap()
    };
    assert!(write(&mut disk, 2, &app));
    assert!(!write(&mut disk, 3, &app));
    assert_eq!(
      load(&path).unwrap().unwrap().queue.waiting.as_slice(),
      [two.clone(), one.clone()]
    );
    // No strong snapshot is left for this edit. The weak key must still expire.
    app.remove_queue_item("spotify:track:one", 1);
    assert!(write(&mut disk, 4, &app));
    assert_eq!(
      load(&path).unwrap().unwrap().queue.waiting.as_slice(),
      [two]
    );
    clear(&path).unwrap();
    assert!(write(&mut disk, 5, &app));
    std::fs::write(&path, "external change").unwrap();
    assert!(write(&mut disk, 6, &app));
    assert!(!write(&mut disk, 7, &app));
    app.clear_native_queue();
    assert!(write(&mut disk, 9, &app));
    assert!(!disk
      .update(Checkpoint::Periodic(8), &path, Some(&before))
      .unwrap());
    assert_eq!(load(&path).unwrap(), None);
  }

  #[test]
  fn checkpoint_includes_the_playing_slot_and_retries_failed_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let mut disk = SessionFile::default();
    let mut pending = PersistedSession {
      playback: None,
      queue: SessionQueue {
        current: Some(track("file:///song", "Playing")),
        resume: None,
        waiting: std::sync::Arc::new(vec![track("file:///song", "Duplicate")]),
      },
    };
    std::fs::create_dir(&path).unwrap();
    assert!(disk
      .update(Checkpoint::Periodic(1), &path, Some(&pending))
      .is_err());
    std::fs::remove_dir(&path).unwrap();
    assert!(disk
      .update(Checkpoint::Periodic(2), &path, Some(&pending))
      .unwrap());
    let saved = load(&path).unwrap().unwrap();
    assert_eq!(saved.queue.waiting.len(), 2);
    assert_eq!(saved.queue.waiting[0].name, "Playing");
    assert_eq!(saved.queue.waiting[1].name, "Duplicate");
    pending.queue.current = None;
    assert!(disk
      .update(Checkpoint::Periodic(3), &path, Some(&pending))
      .unwrap());
    assert_eq!(load(&path).unwrap().unwrap().queue.waiting.len(), 1);
    pending.playback = Some(PersistedPlayback::Local {
      queue: vec!["file:///a".into()],
      index: 0,
      position_ms: 15,
      paused: false,
      repeat: RepeatMode::Off,
      shuffle_on: false,
      shuffle: None,
    });
    assert!(disk
      .update(Checkpoint::Periodic(4), &path, Some(&pending))
      .unwrap());
    if let Some(PersistedPlayback::Local { position_ms, .. }) = &mut pending.playback {
      *position_ms = 9123;
    }
    assert!(disk
      .update(Checkpoint::Periodic(5), &path, Some(&pending))
      .unwrap());
    assert_eq!(load(&path).unwrap().unwrap().playback, pending.playback);
    pending.playback = None;
    assert!(disk
      .update(Checkpoint::Periodic(6), &path, Some(&pending))
      .unwrap());
    assert!(load(&path).unwrap().unwrap().playback.is_none());
  }

  #[test]
  fn old_and_new_session_readers_preserve_unicode_control_codes_and_shuffled_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    for title in [
      "🟠 — Mix \"🍋\": x #1\\\n雪\t\u{0}?",
      "NEL\u{85}line\u{2028}paragraph\u{2029}",
      "DEL\u{7f}C1\u{91}",
    ] {
      let mut first = track("file:///song", title);
      first.generated_name = Some(crate::core::plugin_api::GeneratedTrackName::LocalUnknown);
      let mut s = session(
        Some(PersistedPlayback::Subsonic {
          tracks: vec![track("subsonic:1", title), track("subsonic:2", "—")],
          index: 1,
          position_ms: 789,
          paused: true,
          repeat: RepeatMode::Context,
          shuffle_on: true,
          shuffle: Some(serde_json::from_str(r#"{"perm":[1,0]}"#).unwrap()),
        }),
        vec![first],
      );
      std::sync::Arc::make_mut(&mut s.queue.waiting)[0].duration_ms = u64::MAX;
      save(&path, &s).unwrap();
      assert_eq!(load(&path).unwrap().as_ref(), Some(&s));
      let bytes = std::fs::read(&path).unwrap();
      assert_eq!(
        serde_yaml::from_slice::<PersistedSession>(&bytes).unwrap(),
        s
      );
    }
  }

  #[test]
  fn block_yaml_and_flow_yaml_with_unquoted_keys_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let s = session(None, vec![track("file:///song", "Track")]);
    std::fs::write(&path, serde_yaml::to_string(&s).unwrap()).unwrap();
    assert_eq!(load(&path).unwrap(), Some(s));
    std::fs::write(&path, b"{playback: null, queue: []}\n").unwrap();
    assert_eq!(load(&path).unwrap(), Some(PersistedSession::default()));
  }

  #[test]
  fn shuffle_intent_round_trips_independently_of_the_backup() {
    // A shuffle toggled while a track change is in flight is deferred, so the
    // intent (`shuffle_on: true`) can be persisted while the permutation
    // (`shuffle`) has not been applied yet. Both must survive independently so
    // the restore trusts the flag and reconciles the order to it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let s = session(
      Some(PersistedPlayback::Local {
        queue: vec!["file:///a.mp3".to_string(), "file:///b.mp3".to_string()],
        index: 0,
        position_ms: 0,
        paused: false,
        repeat: RepeatMode::Context,
        shuffle_on: true,
        shuffle: None,
      }),
      vec![],
    );
    save(&path, &s).unwrap();
    assert_eq!(load(&path).unwrap(), Some(s));
  }

  #[test]
  fn save_then_load_round_trips_a_youtube_playback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let s = session(
      Some(PersistedPlayback::YouTube {
        tracks: vec![track("youtube:aaa", "A"), track("youtube:bbb", "B")],
        index: 1,
        position_ms: 42_000,
        paused: true,
        repeat: RepeatMode::Track,
        shuffle_on: false,
        shuffle: None,
      }),
      vec![],
    );
    save(&path, &s).unwrap();
    assert_eq!(load(&path).unwrap(), Some(s));
  }

  #[test]
  fn save_then_load_round_trips_qobuz_playback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let s = session(
      Some(PersistedPlayback::Qobuz {
        tracks: vec![track("qobuz:track:1", "Hi-res")].into(),
        index: 0,
        position_ms: 12_000,
        paused: true,
        repeat: RepeatMode::Context,
        shuffle_on: false,
        shuffle: None,
      }),
      vec![],
    );
    save(&path, &s).unwrap();
    assert_eq!(load(&path).unwrap(), Some(s));
  }

  #[test]
  fn save_then_load_round_trips_playback_with_queue() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let s = session(
      Some(PersistedPlayback::Subsonic {
        tracks: vec![track("subsonic:track:1", "Sub")],
        index: 0,
        position_ms: 5_000,
        paused: false,
        repeat: RepeatMode::Off,
        shuffle_on: false,
        shuffle: None,
      }),
      vec![
        track("spotify:track:xyz", "Queued A"),
        track("file:///b.mp3", "Queued B"),
      ],
    );
    save(&path, &s).unwrap();
    assert_eq!(load(&path).unwrap(), Some(s));
  }

  #[test]
  fn save_then_load_round_trips_queue_only_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    // No active playback source, but the native queue has items to persist.
    let s = session(None, vec![track("spotify:track:only", "Just Queued")]);
    save(&path, &s).unwrap();
    let loaded = load(&path).unwrap().expect("should load");
    assert!(loaded.playback.is_none());
    assert_eq!(loaded.queue.waiting.len(), 1);
    assert_eq!(loaded.queue.waiting[0].name, "Just Queued");
  }

  #[test]
  fn concurrent_session_saves_both_write_complete_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let first = session(None, vec![track("spotify:track:first", "First"); 256]);
    let second = session(None, vec![track("spotify:track:second", "Second"); 256]);
    let start = std::sync::Barrier::new(2);

    for _ in 0..32 {
      std::thread::scope(|scope| {
        let first_save = scope.spawn(|| {
          start.wait();
          save(&path, &first)
        });
        let second_save = scope.spawn(|| {
          start.wait();
          save(&path, &second)
        });
        first_save.join().unwrap().unwrap();
        second_save.join().unwrap().unwrap();
      });

      let saved = load(&path).unwrap().unwrap();
      assert!(saved == first || saved == second);
    }
  }

  #[cfg(unix)]
  #[test]
  fn saving_and_clearing_a_symlinked_session_preserves_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("actual.yml");
    let alias = dir.path().join("last_session.yml");
    save(&target, &PersistedSession::default()).unwrap();
    std::os::unix::fs::symlink("actual.yml", &alias).unwrap();
    let updated = session(None, vec![track("spotify:track:queued", "Queued")]);

    save(&alias, &updated).unwrap();

    assert_eq!(load(&target).unwrap().as_ref(), Some(&updated));
    assert_eq!(std::fs::read_link(&alias).unwrap(), Path::new("actual.yml"));

    clear(&alias).unwrap();
    clear(&alias).unwrap();
    assert_eq!(std::fs::read_link(&alias).unwrap(), Path::new("actual.yml"));
    assert!(load(&target).unwrap().is_none());
    assert!(load(&alias).unwrap().is_none());

    save(&alias, &updated).unwrap();
    assert_eq!(load(&target).unwrap(), Some(updated));
    assert_eq!(std::fs::read_link(&alias).unwrap(), Path::new("actual.yml"));
  }

  #[test]
  fn legacy_top_level_playback_file_loads_with_empty_queue() {
    // A file written before the queue existed is a bare top-level enum with a
    // `source` tag; it must still resume playback (and load an empty queue).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    let legacy = PersistedPlayback::YouTube {
      tracks: vec![
        track("youtube:aaa", "Legacy A"),
        track("youtube:bbb", "Legacy B"),
      ],
      index: 1,
      position_ms: 12_345,
      paused: true,
      repeat: RepeatMode::Off,
      shuffle_on: false,
      shuffle: None,
    };
    let legacy_yaml = serde_yaml::to_string(&legacy).unwrap();
    std::fs::write(&path, legacy_yaml).unwrap();

    let loaded = load(&path).unwrap().expect("legacy file should load");
    assert!(loaded.queue.waiting.is_empty());
    // The discriminating assertion: the legacy playback survives the fallback.
    assert_eq!(loaded.playback, Some(legacy));
  }

  #[test]
  fn clear_removes_the_file_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    save(
      &path,
      &session(
        Some(PersistedPlayback::Local {
          queue: vec!["file:///music/a.mp3".to_string()],
          index: 0,
          position_ms: 0,
          paused: false,
          repeat: RepeatMode::Off,
          shuffle_on: false,
          shuffle: None,
        }),
        vec![],
      ),
    )
    .unwrap();
    assert!(path.exists());
    clear(&path).unwrap();
    assert!(!path.exists());
    // Clearing an absent file is a no-op, not an error.
    clear(&path).unwrap();
  }

  #[test]
  fn malformed_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last_session.yml");
    std::fs::write(&path, "this: is: not: valid: yaml: for: our: enum").unwrap();
    assert!(load(&path).is_err());
  }
}
