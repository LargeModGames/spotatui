//! The last local song and position, for the first idle poll after an iOS force quit.
use super::PlayerEvent;
use librespot_connect::{LoadRequest, LoadRequestOptions, PlayingTrack};
use librespot_protocol::connect::Cluster;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Seek, Write};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
struct Position {
  account: String,
  uri: String,
  position_ms: u32,
  at_ms: i64,
  #[serde(default)]
  context: Option<String>,
  #[serde(default)]
  next: Vec<String>,
}

impl Position {
  fn correction(&self, account: &str, uri: &str, received: u32, now: i64) -> Option<u32> {
    let advance = received.checked_sub(self.position_ms)?;
    let elapsed = now.checked_sub(self.at_ms)?;
    // The local clock samples once per second. Allow for transfer and decoder startup.
    (self.account == account
      && self.uri == uri
      && advance > 1500
      && elapsed > 0
      && elapsed.abs_diff(i64::from(advance)) <= 5000)
      .then_some(self.position_ms)
  }
}

/// The context of `uri` only, or Connect's upcoming order for flat or shuffled play.
fn playback_context(cluster: &Cluster, uri: &str) -> (Option<String>, Vec<String>) {
  let state = &cluster.player_state;
  if state.track.uri != uri {
    return Default::default();
  }
  let context = &state.context_uri;
  if !state.options.shuffling_context
    && [
      "spotify:playlist:",
      "spotify:album:",
      "spotify:artist:",
      "spotify:show:",
    ]
    .iter()
    .any(|prefix| context.starts_with(prefix))
  {
    return (Some(context.clone()), Vec::new());
  }
  (
    None,
    state
      .next_tracks
      .iter()
      .map(|track| &track.uri)
      .filter(|uri| uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:"))
      .take(20)
      .cloned()
      .collect(),
  )
}

pub(super) struct Resume {
  path: PathBuf,
  writer: Option<(File, usize)>,
  account: String,
  previous: Option<Position>,
  requested: Option<(String, u32)>,
}

impl Resume {
  pub(super) fn open(path: PathBuf, account: String, startup: bool) -> Self {
    let previous = if startup {
      std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    } else {
      None
    };
    Self {
      path,
      writer: None,
      account,
      previous,
      requested: None,
    }
  }

  /// Only consider a recent local play on this account.
  pub(super) fn preload_uri(&self, now: i64) -> Option<&str> {
    let saved = self.previous.as_ref()?;
    let age = now.checked_sub(saved.at_ms)?;
    (saved.account == self.account
      && (0..=120_000).contains(&age)
      && matches!(
        librespot_core::SpotifyUri::from_uri(&saved.uri),
        Ok(librespot_core::SpotifyUri::Track { .. } | librespot_core::SpotifyUri::Episode { .. })
      ))
    .then_some(saved.uri.as_str())
  }

  pub(super) fn cancel_startup(&mut self) {
    self.previous = None;
  }

  /// A recent local play newer than Spotify's state, for the first idle poll only.
  pub(super) fn take_idle_load(&mut self, cluster: &Cluster, now: i64) -> Option<LoadRequest> {
    self.preload_uri(now)?;
    let saved = self.previous.take()?;
    let state = &cluster.player_state;
    if !cluster.active_device_id.is_empty()
      || (!state.track.uri.is_empty()
        && state.track.uri != saved.uri
        && state.timestamp > saved.at_ms)
    {
      return None;
    }
    self.requested = Some((saved.uri.clone(), saved.position_ms));
    let options = LoadRequestOptions {
      start_playing: true,
      seek_to: saved.position_ms,
      playing_track: Some(PlayingTrack::Uri(saved.uri.clone())),
      ..Default::default()
    };
    Some(match saved.context {
      Some(context) => LoadRequest::from_context_uri(context, options),
      None => {
        let tracks = std::iter::once(saved.uri).chain(saved.next).collect();
        LoadRequest::from_tracks(tracks, options)
      }
    })
  }

  pub(super) fn observe(&mut self, event: &PlayerEvent, idle: bool, now: i64) -> Option<u32> {
    match event {
      PlayerEvent::Playing {
        track_id,
        position_ms,
        ..
      }
      | PlayerEvent::Paused {
        track_id,
        position_ms,
        ..
      } => {
        let uri = track_id.to_string();
        let correction = self
          .previous
          .take()
          .filter(|_| idle)
          .and_then(|position| position.correction(&self.account, &uri, *position_ms, now));
        if let Some((expected, target)) = self.requested.take() {
          log::info!(
            "iOS resume: same track = {}, position difference = {} ms",
            uri == expected,
            target.abs_diff(*position_ms)
          );
        }
        if matches!(event, PlayerEvent::Playing { .. }) {
          self.sample(uri, correction.unwrap_or(*position_ms), now);
        } else {
          self.clear();
        }
        correction
      }
      PlayerEvent::PositionChanged {
        track_id,
        position_ms,
        ..
      } => {
        self.sample(track_id.to_string(), *position_ms, now);
        None
      }
      PlayerEvent::EndOfTrack { .. }
      | PlayerEvent::Stopped { .. }
      | PlayerEvent::SessionDisconnected { .. } => {
        self.clear();
        None
      }
      _ => None,
    }
  }

  fn sample(&mut self, uri: String, position_ms: u32, at_ms: i64) {
    let (context, next) = crate::infra::spotify::session::current_observer()
      .map(|observer| playback_context(&observer.cluster(), &uri))
      .unwrap_or_default();
    let _ = self.save(&Position {
      account: self.account.clone(),
      uri,
      position_ms,
      at_ms,
      context,
      next,
    });
  }

  fn clear(&mut self) {
    self.previous = None;
    self.writer = None;
    let _ = std::fs::remove_file(&self.path);
  }

  fn save(&mut self, position: &Position) -> anyhow::Result<()> {
    // Reuse the same page while playing instead of renaming a file every second.
    let mut bytes = serde_json::to_vec(position)?;
    if let Some((writer, len)) = &mut self.writer {
      // One padded write: a force quit right after it still leaves valid JSON.
      bytes.resize(bytes.len().max(*len), b' ');
      *len = bytes.len();
      writer.rewind()?;
      writer.write_all(&bytes)?;
    } else {
      crate::core::auth::write_private_file_atomic(&self.path, &bytes)?;
      self.writer = Some((File::options().write(true).open(&self.path)?, bytes.len()));
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_the_first_idle_transfer_after_force_quit_restores_the_last_sample() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("position");
    let open = || Resume::open(path.clone(), "me".into(), true);
    let track =
      || librespot_core::SpotifyUri::from_uri("spotify:track:0000000000000000000004").unwrap();
    let sample = |position_ms| PlayerEvent::PositionChanged {
      track_id: track(),
      play_request_id: 1,
      position_ms,
    };
    let continued = PlayerEvent::Paused {
      track_id: track(),
      play_request_id: 2,
      position_ms: 25000,
    };
    let mut playing = open();
    playing.observe(&sample(36000), false, 1000);
    playing.observe(&sample(5000), false, 2000);
    drop(playing);
    let saved: Position = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved.position_ms, 5000);
    let mut relaunched = open();
    assert_eq!(
      relaunched.preload_uri(23000),
      Some("spotify:track:0000000000000000000004")
    );
    assert_eq!(relaunched.preload_uri(1), None);
    assert_eq!(relaunched.preload_uri(200000), None);
    assert_eq!(
      Resume::open(path.clone(), "other".into(), true).preload_uri(23000),
      None
    );
    assert_eq!(
      Resume::open(path.clone(), "me".into(), false).preload_uri(23000),
      None
    );
    assert_eq!(relaunched.observe(&continued, true, 23000), Some(5000));
    assert_eq!(relaunched.preload_uri(23000), None);
    assert_eq!(relaunched.observe(&continued, true, 23000), None);
    assert!(!path.exists());
    relaunched.observe(&sample(5000), false, 2000);
    drop(relaunched);
    assert_eq!(open().observe(&continued, false, 23000), None);
  }

  #[test]
  fn a_recent_local_play_wins_over_the_previous_song_on_idle_relaunch() {
    const LOCAL: &str = "spotify:track:0000000000000000000004";
    const OLD: &str = "spotify:track:0000000000000000000005";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("position");
    let open = || Resume::open(path.clone(), "me".into(), true);
    open().observe(
      &PlayerEvent::PositionChanged {
        track_id: librespot_core::SpotifyUri::from_uri(LOCAL).unwrap(),
        play_request_id: 7,
        position_ms: 5000,
      },
      false,
      2000,
    );
    let mut cluster = Cluster::new();
    let state = cluster.player_state.mut_or_insert_default();
    state.track.mut_or_insert_default().uri = OLD.into();
    state.timestamp = 1000;
    let mut restart = open();
    let request = restart.take_idle_load(&cluster, 22000).unwrap();
    assert!(matches!(&request.playing_track, Some(PlayingTrack::Uri(uri)) if uri == LOCAL));
    assert_eq!(request.seek_to, 5000);
    assert!(request.start_playing);
    assert!(restart.take_idle_load(&cluster, 22000).is_none());
    assert!(open().take_idle_load(&cluster, 150000).is_none());
    assert!(Resume::open(path.clone(), "other".into(), true)
      .take_idle_load(&cluster, 22000)
      .is_none());
    assert!(Resume::open(path.clone(), "me".into(), false)
      .take_idle_load(&cluster, 22000)
      .is_none());
    cluster.active_device_id = "speaker".into();
    assert!(open().take_idle_load(&cluster, 22000).is_none());
    cluster.active_device_id.clear();
    cluster.player_state.mut_or_insert_default().timestamp = 12000;
    assert!(open().take_idle_load(&cluster, 22000).is_none());
    let mut manual = open();
    manual.cancel_startup();
    assert!(manual.take_idle_load(&Cluster::new(), 22000).is_none());
  }

  #[test]
  fn a_song_only_inherits_its_own_playlist_or_upcoming_play_order() {
    let mut cluster = Cluster::new();
    let state = cluster.player_state.mut_or_insert_default();
    state.track.mut_or_insert_default().uri = "spotify:track:current".into();
    state.context_uri = "spotify:playlist:list".into();
    state
      .next_tracks
      .push(librespot_protocol::player::ProvidedTrack {
        uri: "spotify:track:next".into(),
        ..Default::default()
      });
    assert_eq!(
      playback_context(&cluster, "spotify:track:other"),
      (None, vec![])
    );
    assert_eq!(
      playback_context(&cluster, "spotify:track:current"),
      (Some("spotify:playlist:list".into()), vec![])
    );
    cluster
      .player_state
      .mut_or_insert_default()
      .options
      .mut_or_insert_default()
      .shuffling_context = true;
    assert_eq!(
      playback_context(&cluster, "spotify:track:current"),
      (None, vec!["spotify:track:next".into()])
    );
  }

  #[test]
  fn unrelated_or_unadvanced_transfers_keep_their_own_position() {
    let saved = Position {
      account: "me".into(),
      uri: "song".into(),
      position_ms: 5000,
      at_ms: 1000,
      context: None,
      next: Vec::new(),
    };
    assert_eq!(saved.correction("other", "song", 25000, 22000), None);
    assert_eq!(saved.correction("me", "other", 25000, 22000), None);
    assert_eq!(saved.correction("me", "song", 5000, 22000), None);
    assert_eq!(saved.correction("me", "song", 0, 22000), None);
    assert_eq!(saved.correction("me", "song", 90000, 22000), None);
    assert_eq!(saved.correction("me", "song", 25000, 900000), None);
  }
}
