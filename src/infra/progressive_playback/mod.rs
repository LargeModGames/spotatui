//! The playback session of the sources whose tracks play while they download:
//! Qobuz and YouTube Music. [`Provider`] holds what differs between them.
//!
//! The session is [`App::progressive_playback`]; it never writes Spotify or
//! librespot fields. It is published at once (marked `advancing`, like the
//! native queue slot) and a detached task opens the stream and builds the
//! decoder, which waits for the first bytes. The pump keeps serving every other
//! event, and a skip during that window supersedes it through `fetch_id`; the
//! superseded stream is dropped, which cancels its download.
//!
//! Failures are status messages (never `handle_error`): the CLI never reaches
//! this router, so no exit signal is lost. A failure before the first bytes
//! tears the session down instead of skipping (a skip would walk the queue at
//! tick speed); a failure after that ends the track early.

mod provider;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use provider::stream_cause;
pub use provider::{source_of, OpenTrack, Provider};

use crate::core::app::App;
use crate::core::persisted_playback::PersistedPlayback;
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::core::state::PersistedRuntimeState;
use crate::infra::audio::progressive::{Completion, QuickOpen};
use crate::infra::audio::{LocalPlayer, PreparedStream};
use crate::infra::network::IoEvent;
use crate::infra::queue::{
  advance_index, apply_resolved, placeholder_uri, replay_file, snapshot_tracks, toggle_shuffle,
  ResumePoint, ShuffleBackup,
};

/// The active session; the playbar reads position and pause live from `player`.
pub struct ProgressivePlayback {
  pub player: Arc<LocalPlayer>,
  /// Reused to open each track on Next/advance.
  pub provider: Arc<Provider>,
  /// The playing listing's tracks in order; the playbar reads `tracks[index]`.
  pub tracks: Vec<TrackInfo>,
  pub index: usize,
  /// Set until the track starts to play so the tick never reads the empty
  /// sink as end-of-track.
  pub advancing: bool,
  /// The current track's file, filled while it plays; `None` until playback
  /// starts.
  pub tempfile: Option<tempfile::NamedTempFile>,
  /// Set when `tempfile` holds the whole track; a dropped reader leaves it partial.
  pub complete: Completion,
  /// The delivered format of the current track, for example `FLAC 24/96`.
  pub quality: Option<String>,
  /// Backup of the pre-shuffle order while shuffle is on.
  pub shuffle_backup: Option<ShuffleBackup>,
  /// Stamp of the download in flight; a finished download with another stamp is dropped.
  pub fetch_id: u64,
  /// A seek and pause to apply when the next track is staged (session restore,
  /// device recovery, the native queue's resume).
  pub resume_at: Option<ResumePoint>,
  /// The download task in flight; aborted when the session is replaced or restamped.
  pub fetch: Option<tokio::task::AbortHandle>,
}

impl Drop for ProgressivePlayback {
  fn drop(&mut self) {
    if let Some(fetch) = self.fetch.take() {
      fetch.abort();
    }
  }
}

impl ProgressivePlayback {
  /// The currently playing track, if `index` is in range.
  pub fn current(&self) -> Option<&TrackInfo> {
    self.tracks.get(self.index)
  }

  /// The current track's file, only when the download filled all of it.
  pub fn finished_file(&self) -> Option<&std::path::Path> {
    self
      .tempfile
      .as_ref()
      .filter(|_| self.complete.load(std::sync::atomic::Ordering::Acquire))
      .map(|t| t.path())
  }

  /// The session file form of this session.
  pub(crate) fn persisted(
    &self,
    app: &App,
    index: usize,
    position_ms: u64,
    paused: bool,
  ) -> PersistedPlayback {
    let tracks = self.tracks.clone();
    let shuffle = self.shuffle_backup.clone();
    let (repeat, shuffle_on) = (app.decoded_repeat, app.decoded_shuffle);
    match self.provider.source() {
      Source::YouTubeMusic => PersistedPlayback::YouTubeMusic {
        tracks,
        index,
        position_ms,
        paused,
        repeat,
        shuffle_on,
        shuffle,
      },
      _ => PersistedPlayback::Qobuz {
        tracks,
        index,
        position_ms,
        paused,
        repeat,
        shuffle_on,
        shuffle,
      },
    }
  }

  /// Turn in-place shuffle on or off (see `infra::queue::toggle_shuffle`).
  pub fn set_shuffle(&mut self, on: bool) {
    toggle_shuffle(
      &mut self.tracks,
      &mut self.index,
      &mut self.shuffle_backup,
      on,
    );
  }
}

/// Skip direction within the queue.
#[derive(Clone, Copy)]
enum Direction {
  Next,
  Prev,
}

/// The name of a source in the playbar and in messages; a brand, so it has no translation.
pub fn source_name(source: Source) -> &'static str {
  match source {
    Source::YouTubeMusic => "YouTube Music",
    _ => "Qobuz",
  }
}

/// Handle a playback event of a source in [`source_of`], or of the live session.
///
/// Returns `true` if the event was handled (and must **not** be forwarded to
/// the Spotify network), `false` to let the normal dispatch run.
pub async fn route_event(app: &Arc<Mutex<App>>, event: &IoEvent) -> bool {
  match event {
    // Start a list of tracks: queue all and start at the offset.
    IoEvent::StartPlayback(None, Some(uris), offset)
      if uris.first().is_some_and(|u| source_of(u).is_some()) =>
    {
      start_queue(app, uris, offset.unwrap_or(0), None).await;
      true
    }
    // A single track with no surrounding list: a one-track queue.
    IoEvent::StartPlayback(Some(uri), _, _) if source_of(uri).is_some() => {
      start_queue(app, std::slice::from_ref(uri), 0, None).await;
      true
    }
    // Bare "resume current": ours only while this session exists.
    IoEvent::StartPlayback(None, None, None) => match player(app).await {
      Some(p) => {
        p.resume();
        true
      }
      None => false,
    },
    // Any other start is a foreign play: relinquish the device, then let the
    // normal dispatch run.
    IoEvent::StartPlayback(..) => {
      teardown(app).await;
      false
    }
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request) => {
      // A dead replay (expired, or its request cancelled or superseded in
      // flight) must not stop the session; the network handler applies
      // the same rule.
      if app.lock().await.retire_expired_replay(request) {
        return true;
      }
      teardown(app).await;
      false
    }
    IoEvent::PausePlayback => match player(app).await {
      Some(p) => {
        p.pause();
        true
      }
      None => false,
    },
    IoEvent::Seek(position_ms) => match player(app).await {
      Some(p) => {
        // A seek past the downloaded part waits for that segment: off the pump.
        let position = Duration::from_millis(*position_ms as u64);
        tokio::task::spawn_blocking(move || {
          let _ = p.seek(position);
        });
        true
      }
      None => false,
    },
    IoEvent::ChangeVolume(volume) => match player(app).await {
      Some(p) => {
        p.set_volume(*volume);
        let mut app = app.lock().await;
        app.runtime_state.volume_percent = *volume;
        app.schedule_state_save(PersistedRuntimeState::volume_percent(*volume));
        true
      }
      None => false,
    },
    IoEvent::NextTrack => skip(app, Direction::Next).await,
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => skip(app, Direction::Prev).await,
    IoEvent::ReplayCurrentTrack => replay_current(app).await,
    IoEvent::Repeat(state) => app.lock().await.set_decoded_repeat_from_state(*state),
    _ => false,
  }
}

async fn set_error(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_error_status_message(message, 6);
}

fn playable_uri(provider: &Provider, track: Option<&TrackInfo>) -> Option<String> {
  let uri = track?.uri.as_deref()?;
  provider.owns(uri).then(|| uri.to_string())
}

async fn report_invalid_uri(app: &Arc<Mutex<App>>, source: Source) {
  let strings = crate::infra::app_strings(app).await;
  let message = strings.status.infra.stream_uri_invalid(source_name(source));
  set_error(app, message).await;
}

/// The live player, if a session is active.
async fn player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  app
    .lock()
    .await
    .progressive_playback
    .as_ref()
    .map(|s| Arc::clone(&s.player))
}

/// Release every other backend so only `source` holds the output device.
async fn release_other_backends(app: &Arc<Mutex<App>>, source: Source) {
  // Take the sink from native Spotify so no rebuild resumes it under this
  // source.
  #[cfg(feature = "streaming")]
  app.lock().await.release_native_for_decoded();
  // The other decoded sources never see this start (the pump short-circuits), so their sessions are torn down here.
  let players = app.lock().await.take_decoded_sessions_except(Some(source));
  for player in players {
    player.stop_detached();
  }
}

/// Reuse the live player, or open a fresh output device for one. A
/// freshly opened player is **not** published to `App` here.
async fn acquire_player(app: &Arc<Mutex<App>>, source: Source) -> Option<Arc<LocalPlayer>> {
  if let Some(p) = player(app).await {
    return Some(p);
  }
  match tokio::task::spawn_blocking(LocalPlayer::new).await {
    Ok(Ok(p)) => Some(Arc::new(p)),
    Ok(Err(e)) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .stream_audio_unavailable(source_name(source), &e.to_string()),
      )
      .await;
      None
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .audio_init_failed(&e.to_string()),
      )
      .await;
      None
    }
  }
}

static FETCH_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_fetch_id() -> u64 {
  FETCH_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Download the track at `uri` into a tempfile, for the native queue engine's
/// off-pump fetch (playing is the queue's job), and return its delivered
/// format label. Reads the progressive stream to its end, so its retries apply
/// here too.
pub(crate) async fn download_for_queue(
  provider: &Provider,
  uri: &str,
  quality: u8,
) -> Result<(NamedTempFile, Option<String>)> {
  let mut track = provider.open(uri, quality).await?;
  let _cancel_on_abort = track.reader.cancellation_token().drop_guard();
  let mut reader = track.reader;
  tokio::task::spawn_blocking(move || std::io::copy(&mut reader, &mut std::io::sink()))
    .await
    .context("download task")?
    .context("downloading the stream")
    .map_err(|e| stream_cause(&track.failure, e))?;
  Ok((track.file, track.quality.take()))
}

/// A track with its decoder, ready for the output.
struct ReadyTrack {
  file: NamedTempFile,
  complete: Completion,
  quality: Option<String>,
  stream: PreparedStream,
}

/// Open the track's stream and build its decoder, whose first read waits for
/// the prefetch.
async fn prepare_track(provider: &Provider, uri: &str, quality: u8) -> Result<ReadyTrack> {
  let track = provider.open(uri, quality).await?;
  let cancellation = track.reader.cancellation_token();
  let (mime, length) = (track.mime, track.length);
  let reader = QuickOpen::new(track.reader, track.fragments.unwrap_or(length), length);
  let stream = tokio::task::spawn_blocking(move || {
    LocalPlayer::prepare_stream(reader, Some(mime), Some(length))
  })
  .await
  .context("decoder task")?
  .map_err(|e| stream_cause(&track.failure, e))?;
  Ok(ReadyTrack {
    file: track.file,
    complete: track.complete,
    quality: track.quality,
    stream: stream.with_cancel(move || cancellation.cancel()),
  })
}

/// Open the track's stream on a detached task and build its decoder, then
/// play it when the session still waits for this fetch. Called under the
/// `App` lock that stamped `session.fetch_id`, so the abort handle is in
/// place before any skip looks for it: a skip, a new queue, a queue takeover,
/// or a teardown cancels the task, and a decoder build already in progress
/// ends on its own and drops its stream, which cancels that download.
fn spawn_fetch(app: &Arc<Mutex<App>>, session: &mut ProgressivePlayback, uri: String, quality: u8) {
  spawn_resolve(app, session);
  let app = Arc::clone(app);
  let provider = Arc::clone(&session.provider);
  let fetch_id = session.fetch_id;
  let task = tokio::spawn(async move {
    match prepare_track(&provider, &uri, quality).await {
      Ok(track) => commit_fetch(&app, fetch_id, track).await,
      Err(e) => fail_fetch(&app, fetch_id, &provider, e).await,
    }
  });
  session.fetch = Some(task.abort_handle());
}

/// Look the current track up in the catalogue when it is a placeholder (a URI
/// started from outside the track table, as an MCP or AI DJ `play_now` sends,
/// #716), so the playbar and the OS media controls show its title instead of
/// the URI. Runs on its own task: neither the pump nor the stream waits for
/// it. The answer lands only while the session still plays that fetch and
/// that row; a failed lookup keeps the placeholder and never stops playback.
fn spawn_resolve(app: &Arc<Mutex<App>>, session: &ProgressivePlayback) {
  let Some(uri) = placeholder_uri(&session.tracks, session.index) else {
    return;
  };
  let app = Arc::clone(app);
  let provider = Arc::clone(&session.provider);
  let fetch_id = session.fetch_id;
  tokio::spawn(async move {
    let track = match provider.track_info(&uri).await {
      Ok(track) => track,
      Err(e) => {
        log::info!("[progressive] no catalogue entry for {uri}: {e:#}");
        return;
      }
    };
    let mut guard = app.lock().await;
    if let Some(s) = guard
      .progressive_playback
      .as_mut()
      .filter(|s| s.fetch_id == fetch_id)
    {
      let index = s.index;
      apply_resolved(&mut s.tracks, index, &uri, track);
    }
  });
}

/// A failed fetch: tear the session down only if it still waits for this
/// fetch, and report the error. Under the native queue the session stays for
/// the queue's resume, which fetches again.
async fn fail_fetch(app: &Arc<Mutex<App>>, fetch_id: u64, provider: &Provider, err: anyhow::Error) {
  let mut guard = app.lock().await;
  if guard
    .progressive_playback
    .as_ref()
    .is_none_or(|s| s.fetch_id != fetch_id)
  {
    return;
  }
  if guard.queue_owns_playback() {
    log::warn!("[progressive] stream: {err:#}");
    return;
  }
  let session = guard.progressive_playback.take();
  provider.report(&mut guard, err);
  drop(guard);
  if let Some(s) = session {
    Arc::clone(&s.player).stop_detached();
  }
}

/// Play the prepared stream and finalize the session. The previous track is
/// cleared off the `App` lock first (the sink clear waits for the audio
/// thread, which a stalled stream holds), then the session is checked again
/// under the lock so a concurrent skip (which restamps `fetch_id`) cannot
/// interleave. A stale stream is dropped, which cancels its download.
async fn commit_fetch(app: &Arc<Mutex<App>>, fetch_id: u64, track: ReadyTrack) {
  let claimed = {
    let guard = app.lock().await;
    // The native queue owns the sink: the session stays for its resume.
    if guard.queue_owns_playback() {
      return;
    }
    guard
      .progressive_playback
      .as_ref()
      .filter(|s| s.fetch_id == fetch_id)
      // A pause pressed during the fetch window applies to the previous
      // track's sink; a fresh player starts paused, so only a session that
      // already played something counts.
      .map(|s| {
        (
          Arc::clone(&s.player),
          s.tempfile.is_some() && s.player.is_paused(),
        )
      })
  };
  let Some((player, was_paused)) = claimed else {
    return;
  };
  let stop_player = Arc::clone(&player);
  if tokio::task::spawn_blocking(move || stop_player.stop())
    .await
    .is_err()
  {
    return;
  }
  // Claim the session under the lock, stage off it: the clear inside
  // `stage_prepared` waits on the audio thread, and the runner takes this
  // lock on every frame.
  let (resume, volume) = {
    let mut guard = app.lock().await;
    let volume = guard.runtime_state.volume_percent;
    let Some(s) = guard
      .progressive_playback
      .as_mut()
      .filter(|s| s.fetch_id == fetch_id)
    else {
      return;
    };
    s.tempfile = Some(track.file);
    s.complete = track.complete;
    s.quality = track.quality;
    s.fetch = None;
    (s.resume_at.take(), volume)
  };
  let paused = was_paused || resume.is_some_and(|r| r.paused);
  let stage_player = Arc::clone(&player);
  let prepared = track.stream;
  let staged = tokio::task::spawn_blocking(move || {
    stage_player.stage_prepared(prepared)?;
    stage_player.set_volume(volume);
    if !paused {
      stage_player.resume();
    }
    Ok::<(), anyhow::Error>(())
  })
  .await;
  let staged = match staged {
    Ok(Ok(())) => true,
    Ok(Err(e)) => {
      log::warn!("[progressive] stage: {e:#}");
      false
    }
    Err(e) => {
      log::warn!("[progressive] stage task: {e}");
      false
    }
  };
  let mut guard = app.lock().await;
  let Some(s) = guard
    .progressive_playback
    .as_mut()
    .filter(|s| s.fetch_id == fetch_id)
  else {
    return;
  };
  if !staged {
    // The device went under the stage, and the dropped stream left the file
    // partial: the replay fetches it again, with the same pause. The advance
    // latch stays on until it plays.
    s.resume_at = Some(ResumePoint {
      position_ms: resume.map_or(0, |r| r.position_ms),
      paused,
    });
    guard.dispatch_decoded_followup(IoEvent::ReplayCurrentTrack);
    return;
  }
  s.advancing = false;
  let display = s.current().map(|t| t.name.clone());
  if let Some(display) = display {
    guard.set_status_message(format!("\u{266a} {display}"), 4);
  }
  drop(guard);
  // The restore seek waits for that part of the download: off the App lock.
  if let Some(position_ms) = resume.map(|r| r.position_ms).filter(|&ms| ms > 0) {
    tokio::task::spawn_blocking(move || {
      let _ = player.seek(Duration::from_millis(position_ms));
    });
  }
}

/// Begin playing a list of tracks of one source, taking over the session and starting
/// at `start_idx` (clamped into range). `resume` is applied when the first
/// track plays (session restore), so it is in place before the fetch starts.
pub(crate) async fn start_queue(
  app: &Arc<Mutex<App>>,
  uris: &[String],
  start_idx: usize,
  resume: Option<ResumePoint>,
) {
  let Some(source) = uris.first().and_then(|uri| source_of(uri)) else {
    return;
  };
  let tracks = {
    let guard = app.lock().await;
    let search = guard
      .search_results()
      .tracks
      .as_ref()
      .map(|p| p.items.as_slice());
    snapshot_tracks(&guard.track_table.tracks, search, uris)
  };
  if tracks.is_empty() {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .stream_no_tracks(source_name(source)),
    )
    .await;
    return;
  }
  let index = start_idx.min(tracks.len() - 1);
  let Some(provider) = Provider::new(app, source).await else {
    return;
  };
  let Some(uri) = playable_uri(&provider, tracks.get(index)) else {
    report_invalid_uri(app, source).await;
    return;
  };

  // Only one backend owns the device at a time.
  app.lock().await.claim_decoded_sink(source);
  release_other_backends(app, source).await;
  let Some(player) = acquire_player(app, source).await else {
    return;
  };

  // Publish the session now, marked advancing, so the playbar and the skip
  // keys see it during the download; `commit_fetch` finalizes it.
  let mut guard = app.lock().await;
  let quality = provider.quality(&guard);
  let mut state = ProgressivePlayback {
    player,
    provider: Arc::new(provider),
    tracks,
    index,
    advancing: true,
    tempfile: None,
    complete: Default::default(),
    quality: None,
    shuffle_backup: None,
    fetch_id: next_fetch_id(),
    resume_at: resume,
    fetch: None,
  };
  // Honor the player-global decoded shuffle for the freshly built queue.
  if guard.decoded_shuffle {
    state.set_shuffle(true);
  }
  spawn_fetch(app, &mut state, uri, quality);
  // Dropping a previous session aborts its download.
  guard.progressive_playback = Some(state);
}

/// Move the queue index in `direction` and play the new track. Returns `true`
/// if this session exists (so the event is consumed).
async fn skip(app: &Arc<Mutex<App>>, direction: Direction) -> bool {
  let target = {
    let mut guard = app.lock().await;
    let mode = guard.decoded_repeat;
    let Some(s) = guard.progressive_playback.as_mut() else {
      return false;
    };
    s.advancing = true;
    let forward = matches!(direction, Direction::Next);
    advance_index(s.index, s.tracks.len(), mode, forward)
  };
  match target {
    Some(idx) => play_index(app, idx, None).await,
    None => {
      // Queue boundary: clear the guard so auto-advance is not wedged off. A
      // pending first download keeps it (the sink is still empty).
      if let Some(s) = app.lock().await.progressive_playback.as_mut() {
        if s.tempfile.is_some() {
          s.advancing = false;
        }
      }
    }
  }
  true
}

/// Replay the current track (repeat-one) from its retained tempfile, with no
/// second download when the file is whole. Returns `true` if this session exists.
async fn replay_current(app: &Arc<Mutex<App>>) -> bool {
  let (player, path, resume) = {
    let mut guard = app.lock().await;
    let Some(s) = guard.progressive_playback.as_mut() else {
      return false;
    };
    s.advancing = true;
    // Still downloading: the commit applies `resume_at`, clears `advancing`
    // and starts playback.
    if s.tempfile.is_none() {
      return true;
    }
    let finished = s.finished_file().map(std::path::Path::to_path_buf);
    let resume = s.resume_at.take().unwrap_or(ResumePoint {
      position_ms: 0,
      paused: s.player.is_paused(),
    });
    match finished {
      Some(path) => (Arc::clone(&s.player), path, resume),
      // A partial file (a dropped reader cancelled its download): fetch again.
      None => {
        let index = s.index;
        drop(guard);
        play_index(app, index, Some(resume)).await;
        return true;
      }
    }
  };
  if replay_file(player, path, Some(resume)).await {
    if let Some(s) = app.lock().await.progressive_playback.as_mut() {
      s.advancing = false;
    }
  } else if let Some(source) = teardown(app).await {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .stream_replay_failed(source_name(source)),
    )
    .await;
  }
  true
}

/// Play the queued track at `target` in the published session: the index moves
/// at once and the download runs off the pump. Used by Next/Previous, the tick's
/// auto-advance, and the native queue's resume, which passes how the track
/// starts as `resume`.
pub(crate) async fn play_index(app: &Arc<Mutex<App>>, target: usize, resume: Option<ResumePoint>) {
  let mut guard = app.lock().await;
  let Some(provider) = guard
    .progressive_playback
    .as_ref()
    .map(|s| Arc::clone(&s.provider))
  else {
    return; // session torn down between dispatch and here
  };
  let quality = provider.quality(&guard);
  let Some(s) = guard.progressive_playback.as_mut() else {
    return;
  };
  if target >= s.tracks.len() {
    s.advancing = false;
    return;
  }
  let Some(uri) = playable_uri(&provider, s.tracks.get(target)) else {
    drop(guard);
    teardown(app).await;
    report_invalid_uri(app, provider.source()).await;
    return;
  };
  // Cancel a superseded download; the file, format, and restore point of the
  // previous track go with it, so the session never describes two tracks.
  if let Some(fetch) = s.fetch.take() {
    fetch.abort();
  }
  s.tempfile = None;
  s.quality = None;
  s.resume_at = resume;
  s.index = target;
  s.advancing = true;
  s.fetch_id = next_fetch_id();
  spawn_fetch(app, s, uri, quality);
}

/// End the session, releasing the output device and the tempfile. The player
/// stops off the `App` lock. Returns the source that played.
async fn teardown(app: &Arc<Mutex<App>>) -> Option<Source> {
  let session = app.lock().await.progressive_playback.take()?;
  let source = session.provider.source();
  Arc::clone(&session.player).stop_detached_holding(session);
  Some(source)
}

#[cfg(test)]
mod tests {
  use super::*;
  use anyhow::anyhow;

  #[test]
  fn a_source_is_known_by_its_scheme() {
    #[cfg(feature = "qobuz")]
    assert_eq!(source_of("qobuz:track:1"), Some(Source::Qobuz));
    #[cfg(feature = "youtube-music")]
    assert_eq!(source_of("ytmusic:track:a"), Some(Source::YouTubeMusic));
    assert_eq!(source_of("subsonic:track:1"), None);
    assert_eq!(source_of("youtube:a"), None);
  }

  #[test]
  fn a_segment_failure_replaces_the_decoder_error() {
    let failure = crate::infra::audio::progressive::Failure::default();
    let decoder = || anyhow!("decoding audio stream: format not recognized");
    assert!(stream_cause(&failure, decoder())
      .to_string()
      .starts_with("decoding"));
    failure
      .set("segment 1 returned HTTP 403 Forbidden".to_string())
      .unwrap();
    assert_eq!(
      stream_cause(&failure, decoder()).to_string(),
      "segment 1 returned HTTP 403 Forbidden"
    );
  }

  /// A dead replay (expired in a rate-limit window, or superseded in flight)
  /// is swallowed here: with a session live, this consume is what keeps
  /// it playing — the event must never reach the Spotify handler.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_dead_replay_is_consumed_before_it_reaches_spotify() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let app = Arc::new(Mutex::new(App::new(
      tx,
      crate::core::user_config::UserConfig::new(),
      Some(std::time::SystemTime::now()),
    )));
    let request = {
      let mut guard = app.lock().await;
      guard.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
      let mut request = guard.pending_start_playback.clone().unwrap();
      request.pressed_at = std::time::Instant::now()
        - crate::core::app::max_parked_start_age()
        - std::time::Duration::from_secs(5);
      guard.pending_start_playback = Some(request.clone());
      request
    };

    assert!(route_event(&app, &IoEvent::ReplayStartPlayback(request)).await);
    assert!(app.lock().await.pending_start_playback.is_none());
  }

  /// A live replay takes the session over: the teardown runs and the
  /// event falls through to the network handler.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_live_replay_relinquishes_the_session() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let app = Arc::new(Mutex::new(App::new(
      tx,
      crate::core::user_config::UserConfig::new(),
      Some(std::time::SystemTime::now()),
    )));
    let request = {
      let mut guard = app.lock().await;
      guard.park_start_playback(Some("spotify:playlist:p".to_string()), None, None, None);
      guard.pending_start_playback.clone().unwrap()
    };

    assert!(!route_event(&app, &IoEvent::ReplayStartPlayback(request)).await);
  }
}
