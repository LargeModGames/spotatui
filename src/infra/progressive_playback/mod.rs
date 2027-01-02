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
//! this router, so no exit signal is lost. A track that its source says nobody
//! can play is stepped over, [`MAX_FAILURES`] in a row at most. After any other
//! failure before the first bytes, the session waits: it is silent and paused at
//! the start of the track, and Play opens the track again. It does not go on by
//! itself, because that would walk the queue at tick speed. A later failure ends
//! the track early.
//!
//! The next track is opened before the current one ends (`ahead`), and a list
//! can grow while it plays (`list`).

mod ahead;
#[cfg(feature = "youtube-music")]
mod list;
mod provider;
#[cfg(all(test, feature = "youtube-music"))]
pub(crate) mod testing;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

pub use ahead::on_tick;
use ahead::Ahead;
use provider::stream_cause;
pub use provider::{source_of, OpenTrack, Provider};

use crate::core::app::App;
use crate::core::persisted_playback::{PersistedPlayback, SharedTracks};
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::core::state::PersistedRuntimeState;
use crate::infra::audio::progressive::{Completion, QuickOpen};
use crate::infra::audio::{LocalPlayer, PreparedStream};
use crate::infra::network::IoEvent;
use crate::infra::queue::{
  advance_index, apply_resolved, placeholder_uri, replay_file, resume_index_after_queue,
  snapshot_tracks, toggle_shuffle, RepeatMode, ResumePoint, ShuffleBackup, SuspendCause,
};

/// The active session; the playbar reads position and pause live from `player`.
pub struct ProgressivePlayback {
  pub player: Arc<LocalPlayer>,
  /// Reused to open each track on Next/advance.
  pub provider: Arc<Provider>,
  /// The playing listing's tracks in order; the playbar reads `tracks[index]`.
  pub tracks: SharedTracks,
  pub index: usize,
  /// Set until the track starts to play so the tick never reads the empty
  /// sink as end-of-track.
  pub advancing: bool,
  /// The tick reserved a Next event that has not started a track change yet.
  pub(crate) auto_next_pending: bool,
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
  /// The open and the stage in flight; aborted when the session is replaced or restamped.
  pub fetch: Option<tokio::task::AbortHandle>,
  /// The URI of the playlist, album or artist that the tracks come from.
  pub context: Option<String>,
  /// The start that this session belongs to: a list that still loads compares it.
  list: u64,
  /// More rows are on the way, of the list or of the radio.
  growing: bool,
  /// The last row is over, and playback goes on when the next one arrives.
  wants_row: bool,
  /// The native queue has the sink.
  pub suspended: bool,
  ahead: Ahead,
  /// The tracks in a row that could not play.
  failures: u8,
  /// Previous chose the row, so a track that cannot play is stepped over backward.
  backward: bool,
}

impl Drop for ProgressivePlayback {
  fn drop(&mut self) {
    if let Some(fetch) = self.fetch.take() {
      fetch.abort();
    }
  }
}

impl ProgressivePlayback {
  /// A session that loads the track at `index`.
  fn new(player: Arc<LocalPlayer>, provider: Provider, tracks: SharedTracks, index: usize) -> Self {
    Self {
      player,
      provider: Arc::new(provider),
      tracks,
      index,
      advancing: true,
      auto_next_pending: false,
      tempfile: None,
      complete: Default::default(),
      quality: None,
      shuffle_backup: None,
      fetch_id: next_fetch_id(),
      resume_at: None,
      fetch: None,
      context: None,
      list: next_fetch_id(),
      growing: false,
      wants_row: false,
      suspended: false,
      ahead: Ahead::Idle,
      failures: 0,
      backward: false,
    }
  }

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
        context: self.context.clone(),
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

  /// The queue takes the sink: no track of this session may still arrive there.
  /// Returns the current row and where to resume it.
  pub fn leave_sink(&mut self) -> (usize, ResumePoint) {
    self.take_started();
    let point = self.restore_point();
    if let Some(fetch) = self.fetch.take() {
      fetch.abort();
    }
    self.fetch_id = next_fetch_id();
    self.ahead = Ahead::Idle;
    self.resume_at = None;
    self.wants_row = false;
    self.auto_next_pending = false;
    self.advancing = true;
    self.suspended = true;
    (self.index, point)
  }

  /// Until the track plays, the sink still has the one before it.
  fn is_loading(&self) -> bool {
    self.tempfile.is_none()
  }

  /// The current track did not open, and nothing opens it again before Play.
  pub(crate) fn has_failed(&self) -> bool {
    self.is_loading() && self.fetch.is_none() && !self.wants_row && !self.suspended
  }

  /// Where the current track starts when it loads, or where it is.
  pub(crate) fn restore_point(&self) -> ResumePoint {
    self.resume_at.unwrap_or_else(|| match self.is_loading() {
      true => ResumePoint::default(),
      false => ResumePoint {
        position_ms: self.player.position().as_millis() as u64,
        paused: self.player.is_paused(),
      },
    })
  }

  /// Paused as the user sees it: how a track that loads will start, or the sink.
  pub(crate) fn is_paused(&self) -> bool {
    match self.resume_at {
      Some(start) => start.paused,
      None => !self.is_loading() && self.player.is_paused(),
    }
  }

  /// Pause or resume. During a load it also decides how the new track starts.
  pub(crate) fn set_paused(&mut self, paused: bool) {
    if self.is_loading() || self.resume_at.is_some() {
      self.resume_at.get_or_insert_default().paused = paused;
    }
    if paused {
      self.player.pause();
    } else {
      self.player.resume();
    }
  }

  /// Seek, or move the start of a track that is not in the sink yet.
  fn seek(&mut self, position_ms: u64) {
    // The last row is over, and the next one starts at its top.
    if self.wants_row {
      return;
    }
    if self.is_loading() || self.resume_at.is_some() {
      self.resume_at.get_or_insert_default().position_ms = position_ms;
    } else {
      Arc::clone(&self.player).seek_detached(Duration::from_millis(position_ms));
    }
  }

  /// Silent and paused at the start of a track that did not open (see [`Self::has_failed`]).
  fn wait_for_play(&mut self) {
    self.fetch = None;
    self.set_paused(true);
    Arc::clone(&self.player).stop_detached();
  }

  fn wait_for_rows(&mut self) {
    self.tempfile = None;
    self.fetch = None;
    self.advancing = true;
    self.wants_row = true;
  }

  /// A list that still grows does not repeat yet: its last row is not there.
  fn repeat_now(&self, repeat: RepeatMode) -> RepeatMode {
    match repeat {
      RepeatMode::Context if self.growing => RepeatMode::Off,
      _ => repeat,
    }
  }

  /// The row after or before the current one.
  fn next_row(&self, repeat: RepeatMode, forward: bool) -> Option<usize> {
    let count = self.tracks.len();
    advance_index(self.index, count, self.repeat_now(repeat), forward)
  }

  /// The row that plays after the native queue. For a list that still grows, it
  /// can be the one after the last row (see [`begin_index`]).
  pub(crate) fn row_after_queue(&self, repeat: RepeatMode, cause: SuspendCause) -> Option<usize> {
    let count = self.tracks.len();
    if self.growing && self.index + 1 >= count && matches!(cause, SuspendCause::ManualSkip) {
      return Some(count);
    }
    resume_index_after_queue(self.index, count, self.repeat_now(repeat), cause)
      .or(self.growing.then_some(count))
  }

  /// Turn in-place shuffle on or off (see `infra::queue::toggle_shuffle`).
  pub fn set_shuffle(&mut self, on: bool) {
    self.take_started();
    self.ahead = Ahead::Idle;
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
      start_queue(app, uris, offset.unwrap_or(0)).await;
      true
    }
    // A list by its URI, from one of its tracks or from an offset.
    #[cfg(feature = "youtube-music")]
    IoEvent::StartPlayback(Some(uri), tracks, offset) if crate::infra::ytmusic::is_list(uri) => {
      let track = tracks.as_ref().and_then(|tracks| tracks.first());
      list::start(app, uri, track, *offset).await;
      true
    }
    // A single track with no surrounding list: a one-track queue.
    IoEvent::StartPlayback(Some(uri), _, _) if source_of(uri).is_some() => {
      start_queue(app, std::slice::from_ref(uri), 0).await;
      true
    }
    // Bare "resume current": ours only while this session exists.
    IoEvent::StartPlayback(None, None, None) => set_paused(app, false).await,
    // Any other start is a foreign play: relinquish the device, then let the
    // normal dispatch run.
    IoEvent::StartPlayback(..) => {
      app.lock().await.end_progressive_session();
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
      app.lock().await.end_progressive_session();
      false
    }
    IoEvent::PausePlayback => set_paused(app, true).await,
    IoEvent::Seek(position_ms) => match app.lock().await.progressive_playback.as_mut() {
      Some(s) => {
        s.seek(u64::from(*position_ms));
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
    IoEvent::NextTrack => skip(app, Direction::Next, false).await,
    IoEvent::AdvanceRemoteContext => skip(app, Direction::Next, true).await,
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => skip(app, Direction::Prev, false).await,
    IoEvent::ReplayCurrentTrack => replay_current(app).await,
    IoEvent::PrepareNextTrack => {
      ahead::prepare(app).await;
      true
    }
    IoEvent::Repeat(state) => app.lock().await.set_decoded_repeat_from_state(*state),
    _ => false,
  }
}

/// Pause or resume the session. Play opens a track that failed again. False when
/// there is no session.
async fn set_paused(app: &Arc<Mutex<App>>, paused: bool) -> bool {
  let mut guard = app.lock().await;
  let Some(s) = guard.progressive_playback.as_mut() else {
    return false;
  };
  if paused || !s.has_failed() {
    s.set_paused(paused);
    return true;
  }
  let start = ResumePoint {
    paused: false,
    ..s.restore_point()
  };
  let index = s.index;
  begin_index(app, &mut guard, index, Some(start));
  true
}

async fn set_error(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_error_status_message(message, 6);
}

fn playable_uri(provider: &Provider, track: Option<&TrackInfo>) -> Option<String> {
  let uri = track?.uri.as_deref()?;
  provider.owns(uri).then(|| uri.to_string())
}

fn report_invalid_uri(app: &mut App, source: Source) {
  let strings = app.strings();
  let message = strings
    .status
    .infra
    .stream_uri_invalid(strings.sidebar.source_label(source));
  app.set_error_status_message(message, 6);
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
      let strings = crate::infra::app_strings(app).await;
      let label = strings.sidebar.source_label(source);
      let message = strings
        .status
        .infra
        .stream_audio_unavailable(label, &e.to_string());
      set_error(app, message).await;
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

/// The silent frames that the AAC encoder puts in front of a track. The file does not name them.
const AAC_LEAD_IN: usize = 1600;

/// A track with its decoder, ready for the output.
pub(crate) struct ReadyTrack {
  pub file: NamedTempFile,
  complete: Completion,
  pub quality: Option<String>,
  pub stream: PreparedStream,
}

/// Open the track's stream and build its decoder, whose first read waits for
/// the prefetch.
pub(crate) async fn prepare_track(
  provider: &Provider,
  uri: &str,
  quality: u8,
) -> Result<ReadyTrack> {
  let track = provider.open(uri, quality).await?;
  let cancellation = track.reader.cancellation_token();
  let (mime, length) = (track.mime, track.length);
  let lead_in = track.fragments.map(|_| AAC_LEAD_IN);
  let reader = QuickOpen::new(track.reader, track.fragments.unwrap_or(length), length);
  let stream = tokio::task::spawn_blocking(move || {
    let stream = LocalPlayer::prepare_stream(reader, Some(mime), Some(length))?;
    Ok(match lead_in {
      Some(frames) => stream.without_lead_in(frames),
      None => stream,
    })
  })
  .await
  .context("decoder task")?
  .map_err(|e: anyhow::Error| stream_cause(&track.failure, e))?;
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
  spawn_resolve(app, session, session.index);
  let app = Arc::clone(app);
  let provider = Arc::clone(&session.provider);
  let fetch_id = session.fetch_id;
  let task = tokio::spawn(async move {
    // The user can have a newer login than the one that the session started with.
    let renewed = Provider::new(&app, provider.source()).await;
    let provider = renewed.map_or(provider, Arc::new);
    if let Some(s) = app.lock().await.progressive_playback.as_mut() {
      if s.fetch_id == fetch_id {
        s.provider = Arc::clone(&provider);
      }
    }
    match prepare_track(&provider, &uri, quality).await {
      Ok(track) => commit_fetch(&app, fetch_id, track).await,
      Err(e) => fail_fetch(&app, fetch_id, &provider, e).await,
    }
  });
  session.fetch = Some(task.abort_handle());
}

/// Look the track at `index` up in the catalogue when it is a placeholder (a URI
/// started from outside the track table, as an MCP or AI DJ `play_now` sends,
/// #716), so the playbar and the OS media controls show its title instead of
/// the URI. Runs on its own task: neither the pump nor the stream waits for
/// it. The answer lands only while that row of that list is still a
/// placeholder; a failed lookup keeps it and never stops playback.
fn spawn_resolve(app: &Arc<Mutex<App>>, session: &ProgressivePlayback, index: usize) {
  let Some(uri) = placeholder_uri(&session.tracks, index) else {
    return;
  };
  let app = Arc::clone(app);
  let provider = Arc::clone(&session.provider);
  let list = session.list;
  tokio::spawn(async move {
    let track = match provider.track_info(&uri).await {
      Ok(track) => track,
      Err(e) => {
        log::info!("[progressive] no catalogue entry for {uri}: {e:#}");
        return;
      }
    };
    if let Some(s) = app.lock().await.list_session(list) {
      apply_resolved(&mut s.tracks, index, &uri, track);
    }
  });
}

/// The tracks in a row that are stepped over before playback stops.
const MAX_FAILURES: u8 = 5;

/// A failed fetch: report the error, if the session still waits for this fetch.
/// A track that nobody can play is stepped over; after any other failure the
/// session waits for Play. Under the native queue the session stays for the
/// queue's resume, which fetches again.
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
  let is_unavailable = provider.is_unavailable(&err);
  provider.report(&mut guard, err);
  let Some(s) = guard.progressive_playback.as_mut() else {
    return;
  };
  if !is_unavailable {
    s.wait_for_play();
    return;
  }
  if s.failures < MAX_FAILURES || s.backward {
    s.failures += 1;
    s.wait_for_rows();
    if let Some(start) = &mut s.resume_at {
      start.position_ms = 0;
    }
    go_on(app, &mut guard);
    return;
  }
  guard.end_progressive_session();
}

/// Start the row after one that is over, for a session that waits for it (see
/// [`ProgressivePlayback::wants_row`]). At the end of the list, the radio goes on
/// or the session ends.
fn go_on(app: &Arc<Mutex<App>>, guard: &mut App) {
  if guard.queue_owns_playback() {
    return;
  }
  let repeat = guard.decoded_repeat;
  #[cfg(feature = "youtube-music")]
  let autoplay = guard.user_config.behavior.streaming_autoplay
    && !guard.stops_after_youtube_music_song()
    && !guard.following_youtube_music_host();
  let Some(s) = guard.progressive_playback.as_mut().filter(|s| s.wants_row) else {
    return;
  };
  let has_played = s.failures == 0;
  let step = |s: &ProgressivePlayback, forward| {
    let next = s.next_row(repeat, forward);
    next.filter(|&next| next != s.index || has_played)
  };
  let mut next = None;
  if s.backward && s.failures <= MAX_FAILURES {
    next = step(s, false);
  }
  if next.is_none() {
    // The way back to the row that played has its own limit.
    if std::mem::take(&mut s.backward) {
      s.failures = 0;
    }
    next = step(s, true);
  }
  if let Some(next) = next {
    let start = s.resume_at.take();
    begin_index(app, guard, next, start);
    return;
  }
  if s.growing {
    return;
  }
  #[cfg(feature = "youtube-music")]
  if autoplay && matches!(s.ahead, Ahead::Idle) && s.wants_radio(s.repeat_now(repeat)) {
    list::spawn_radio(app, s);
    return;
  }
  guard.end_progressive_session();
}

/// Play the prepared stream and finalize the session. The stage runs off the
/// `App` lock, because its clear waits for the audio thread, and the runner
/// takes this lock on every frame. The track sounds only after the session is
/// checked again, so a skip or a queue takeover in between leaves it silent.
async fn commit_fetch(app: &Arc<Mutex<App>>, fetch_id: u64, track: ReadyTrack) {
  let claimed = {
    let mut guard = app.lock().await;
    let volume = guard.runtime_state.volume_percent;
    // The native queue owns the sink: the session stays for its resume.
    let is_ours = !guard.queue_owns_playback();
    let session = guard.progressive_playback.as_mut();
    session
      .filter(|s| is_ours && s.fetch_id == fetch_id)
      .map(|s| {
        let position_ms = s.resume_at.map_or(0, |start| start.position_ms);
        let stage = s.player.begin_stage();
        (Arc::clone(&s.player), stage, position_ms, volume)
      })
  };
  let Some((player, stage, position_ms, volume)) = claimed else {
    return;
  };
  let prepared = track.stream;
  let staged = tokio::task::spawn_blocking(move || {
    player.stage_prepared_at(stage, prepared)?;
    player.set_volume(volume);
    if position_ms > 0 {
      // It waits for that part of the download.
      let _ = player.seek(Duration::from_millis(position_ms));
    }
    Ok::<(), anyhow::Error>(())
  })
  .await;
  let staged = staged.map_err(anyhow::Error::from).flatten();
  let mut guard = app.lock().await;
  let session = guard.progressive_playback.as_mut();
  let Some(s) = session.filter(|s| s.fetch_id == fetch_id) else {
    return;
  };
  s.fetch = None;
  s.tempfile = Some(track.file);
  s.complete = track.complete;
  s.quality = track.quality;
  if let Err(e) = staged {
    log::warn!("[progressive] stage: {e:#}");
    // The device went under the stage, and the dropped stream left the file
    // partial: the replay fetches it again, with the same start. The advance
    // latch stays on until it plays.
    s.resume_at.get_or_insert_default();
    guard.dispatch_decoded_followup(IoEvent::ReplayCurrentTrack);
    return;
  }
  let start = s.resume_at.take().unwrap_or_default();
  // The user can seek while the track is staged.
  if start.position_ms != position_ms {
    s.seek(start.position_ms);
  }
  if !start.paused {
    s.player.resume();
  }
  s.advancing = false;
  s.failures = 0;
  s.backward = false;
  announce(&mut guard);
}

/// Name the track that starts.
fn announce(app: &mut App) {
  let session = app.progressive_playback.as_ref();
  if let Some(name) = session.and_then(|s| Some(s.current()?.name.clone())) {
    app.set_status_message(format!("\u{266a} {name}"), 4);
  }
}

/// Sync messages already run on the serial pump. Apply pause and position to
/// this player only, including while its first bytes are still on the way.
#[cfg(feature = "youtube-music")]
pub(crate) async fn follow_host(app: &Arc<Mutex<App>>, uri: String, point: ResumePoint) {
  let mut guard = app.lock().await;
  if !guard.following_youtube_music_host() || guard.party_yields_to_local_playback() {
    return;
  }
  if let Some(session) = guard.progressive_playback.as_mut() {
    session.take_started();
    if session.current().and_then(|row| row.uri.as_ref()) == Some(&uri) {
      // Only an explicit retry can restart an unavailable track, never a heartbeat.
      if !session.has_failed() {
        let here = session.restore_point();
        if here.position_ms.abs_diff(point.position_ms) > 3000 {
          session.seek(point.position_ms);
        }
        if here.paused != point.paused {
          session.set_paused(point.paused);
        }
      }
      return;
    }
  }

  let start = guard.note_requested_start();
  let tracks = tracks_for_uris(&guard, &[uri]);
  drop(guard);
  let is_wanted = |app: &App| {
    app.following_youtube_music_host()
      && app.requested_start_is_current(start)
      && !app.queue_owns_playback()
  };
  let source = Source::YouTubeMusic;
  start_tracks(app, source, tracks, 0, Some(point), None, is_wanted).await;
}

fn tracks_for_uris(app: &App, uris: &[String]) -> SharedTracks {
  let search = app
    .search_results()
    .tracks
    .as_ref()
    .map(|p| p.items.as_slice());
  snapshot_tracks(&app.track_table.tracks, search, uris).into()
}

/// [`start_tracks`] for the addresses of tracks.
async fn start_queue(app: &Arc<Mutex<App>>, uris: &[String], start_idx: usize) {
  let Some(source) = uris.first().and_then(|uri| source_of(uri)) else {
    return;
  };
  let tracks = tracks_for_uris(&*app.lock().await, uris);
  start_tracks(app, source, tracks, start_idx, None, None, |_| true).await;
}

/// Begin playing a list of tracks of one source, taking over the session and starting
/// at `start_idx` (clamped into range). `resume` is applied when the first
/// track plays (session restore), so it is in place before the fetch starts.
/// `context` is the URI of the list. `is_wanted` says if no other start came
/// since; it is asked before the sink changes hands and before the session is
/// published. Returns the number of the new list.
pub(crate) async fn start_tracks(
  app: &Arc<Mutex<App>>,
  source: Source,
  tracks: SharedTracks,
  start_idx: usize,
  resume: Option<ResumePoint>,
  context: Option<String>,
  is_wanted: impl Fn(&App) -> bool,
) -> Option<u64> {
  let list = publish(app, source, tracks, start_idx, resume, context, &is_wanted).await;
  if list.is_none() {
    let mut guard = app.lock().await;
    if is_wanted(&guard) {
      guard.end_suspended_session();
    }
  }
  list
}

async fn publish(
  app: &Arc<Mutex<App>>,
  source: Source,
  tracks: SharedTracks,
  start_idx: usize,
  resume: Option<ResumePoint>,
  context: Option<String>,
  is_wanted: impl Fn(&App) -> bool,
) -> Option<u64> {
  if tracks.is_empty() {
    let strings = crate::infra::app_strings(app).await;
    let label = strings.sidebar.source_label(source);
    set_error(app, strings.status.infra.stream_no_tracks(label)).await;
    return None;
  }
  let index = start_idx.min(tracks.len() - 1);
  let provider = Provider::new(app, source).await?;
  let Some(uri) = playable_uri(&provider, tracks.get(index)) else {
    report_invalid_uri(&mut *app.lock().await, source);
    return None;
  };

  // Only one backend owns the device at a time.
  {
    let mut guard = app.lock().await;
    if !is_wanted(&guard) {
      return None;
    }
    guard.claim_decoded_sink(source);
  }
  release_other_backends(app, source).await;
  let player = acquire_player(app, source).await?;

  // Publish the session now, marked advancing, so the playbar and the skip
  // keys see it during the download; `commit_fetch` finalizes it.
  let mut guard = app.lock().await;
  if !is_wanted(&guard) {
    return None;
  }
  let quality = provider.quality(&guard.user_config.behavior);
  let mut state = ProgressivePlayback::new(player, provider, tracks, index);
  state.resume_at = resume;
  state.context = context;
  // Honor the player-global decoded shuffle for the freshly built queue.
  if guard.decoded_shuffle {
    state.set_shuffle(true);
  }
  spawn_fetch(app, &mut state, uri, quality);
  let list = state.list;
  // Dropping a previous session aborts its download.
  guard.progressive_playback = Some(state);
  Some(list)
}

/// Move the queue index in `direction` and play the new track. `automatic` is
/// the end of a track, which a track change or a device replay supersedes.
/// Returns `true` if this session exists (so the event is consumed).
async fn skip(app: &Arc<Mutex<App>>, direction: Direction, automatic: bool) -> bool {
  let mut guard = app.lock().await;
  let mode = guard.decoded_repeat;
  let Some(s) = guard.progressive_playback.as_mut() else {
    return false;
  };
  if automatic && !std::mem::take(&mut s.auto_next_pending) {
    return true;
  }
  s.take_started();
  let forward = matches!(direction, Direction::Next);
  let mut target = s.next_row(mode, forward);
  if target.is_none() && forward && !automatic && s.growing {
    // Wait for the row that the list did not bring yet.
    target = Some(s.tracks.len());
  }
  match target {
    Some(target) => {
      s.backward = !forward;
      // Only a natural end carries the driver's paused start. A manual skip
      // must not inherit the previous track's restore point.
      let resume = s.resume_at.take().filter(|_| automatic);
      begin_index(app, &mut guard, target, resume);
    }
    // No stage started, so the next tick decides again. A manual skip leaves
    // the guard alone: the empty sink can belong to a stage in flight.
    None if automatic => s.advancing = false,
    None => {}
  }
  true
}

/// Replay the current track (repeat-one) from its retained tempfile, with no
/// second download when the file is whole. Returns `true` if this session exists.
async fn replay_current(app: &Arc<Mutex<App>>) -> bool {
  let (player, path, resume, fetch_id) = {
    let mut guard = app.lock().await;
    let Some(s) = guard.progressive_playback.as_mut() else {
      return false;
    };
    s.auto_next_pending = false;
    s.advancing = true;
    s.ahead = Ahead::Idle;
    // Still downloading: the commit applies `resume_at`, clears `advancing`
    // and starts playback. A track that did not open waits for Play.
    if s.tempfile.is_none() {
      return true;
    }
    let finished = s.finished_file().map(std::path::Path::to_path_buf);
    let resume = s.resume_at.take().unwrap_or(ResumePoint {
      position_ms: 0,
      paused: s.player.is_paused(),
    });
    match finished {
      Some(path) => (Arc::clone(&s.player), path, resume, s.fetch_id),
      // A partial file (a dropped reader cancelled its download): fetch again.
      None => {
        let index = s.index;
        begin_index(app, &mut guard, index, Some(resume));
        return true;
      }
    }
  };
  let is_played = replay_file(player, path, Some(resume)).await;
  let mut guard = app.lock().await;
  let session = guard.progressive_playback.as_mut();
  // Another track or list can start during the replay.
  let Some(s) = session.filter(|s| s.fetch_id == fetch_id) else {
    return true;
  };
  if is_played {
    s.advancing = false;
  } else if let Some(source) = guard.end_progressive_session() {
    let strings = guard.strings();
    let message = strings
      .status
      .infra
      .stream_replay_failed(strings.sidebar.source_label(source));
    guard.set_error_status_message(message, 6);
  }
  true
}

/// Play the queued track at `target` in the published session: the index moves
/// at once and the download runs off the pump. `guard` is the lock that picked
/// `target`, so a list that grows cannot move the row in between. A `target`
/// after the last row is one that the list did not bring yet. A bad URI ends the
/// session.
pub(crate) fn begin_index(
  app: &Arc<Mutex<App>>,
  guard: &mut App,
  target: usize,
  resume: Option<ResumePoint>,
) {
  let Some(s) = guard.progressive_playback.as_mut() else {
    return; // session torn down between dispatch and here
  };
  // Cancel a superseded download; the file, format, and restore point of the
  // previous track go with it, so the session never describes two tracks.
  if let Some(fetch) = s.fetch.take() {
    fetch.abort();
  }
  s.fetch_id = next_fetch_id();
  s.ahead = Ahead::Idle;
  s.auto_next_pending = false;
  if target >= s.tracks.len() {
    s.wait_for_rows();
    s.suspended = false;
    s.resume_at = resume;
    Arc::clone(&s.player).stop_detached();
    go_on(app, guard);
    return;
  }
  let Some(uri) = playable_uri(&s.provider, s.tracks.get(target)) else {
    if let Some(source) = guard.end_progressive_session() {
      report_invalid_uri(guard, source);
    }
    return;
  };
  s.tempfile = None;
  s.quality = None;
  s.resume_at = resume;
  s.index = target;
  s.advancing = true;
  s.wants_row = false;
  s.suspended = false;
  let quality = s.provider.quality(&guard.user_config.behavior);
  spawn_fetch(app, s, uri, quality);
}

impl App {
  /// The session of the start with this number, while no other start replaced it.
  pub(crate) fn list_session(&mut self, list: u64) -> Option<&mut ProgressivePlayback> {
    let session = self.progressive_playback.as_mut();
    session.filter(|session| session.list == list)
  }

  /// End the session, releasing the output device and the tempfile. The player
  /// stops off the `App` lock. Returns the source that played.
  pub(crate) fn end_progressive_session(&mut self) -> Option<Source> {
    let session = self.progressive_playback.take()?;
    self.release_decoded_sink_claim();
    let source = session.provider.source();
    Arc::clone(&session.player).stop_detached_holding(session);
    Some(source)
  }

  /// End a session that the native queue left silent, when the start that took
  /// the queue's place failed. Its player can already be in use by a later start.
  fn end_suspended_session(&mut self) {
    let session = self.progressive_playback.as_ref();
    if !self.queue_owns_playback() && session.is_some_and(|s| s.suspended) {
      self.progressive_playback = None;
      self.release_decoded_sink_claim();
    }
  }
}

#[cfg(all(test, feature = "youtube-music"))]
mod session_tests {
  use super::testing::play_index;
  use super::*;
  use anyhow::anyhow;

  #[tokio::test]
  async fn a_track_change_or_the_end_of_the_list_takes_the_automatic_advance_back() {
    let test = testing::session_app(&["a", "b", "c"]).await;
    let app = &test.mock.app;
    let reserve = async |index| {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.index = index;
      session.advancing = true;
      session.auto_next_pending = true;
    };
    let state = async || {
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      (session.index, session.advancing, session.auto_next_pending)
    };

    reserve(0).await;
    assert!(route_event(app, &IoEvent::NextTrack).await);
    assert!(route_event(app, &IoEvent::AdvanceRemoteContext).await);
    assert_eq!(state().await, (1, true, false), "one press skips one track");

    reserve(2).await;
    assert!(route_event(app, &IoEvent::AdvanceRemoteContext).await);
    assert_eq!(state().await, (2, false, false), "the next tick decides");

    // The empty sink belongs to a stage in flight.
    reserve(2).await;
    app
      .lock()
      .await
      .progressive_playback
      .as_mut()
      .unwrap()
      .auto_next_pending = false;
    assert!(route_event(app, &IoEvent::NextTrack).await);
    assert_eq!(state().await, (2, true, false));
  }

  #[tokio::test]
  async fn a_track_that_nobody_can_play_is_stepped_over() {
    let list = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let test = testing::session_app_with(&list, testing::only_good_plays).await;
    test.play_out();
    let app = &test.mock.app;
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.tracks[3] = testing::track("good");
    }
    assert!(route_event(app, &IoEvent::NextTrack).await);
    testing::wait_for(app, |app| {
      let session = app.progressive_playback.as_ref().unwrap();
      session.index == 3 && session.failures == 2
    })
    .await;

    // The good one gets no answer; a skip goes on to tracks that all fail, and
    // the sixth failure in a row stops the playback.
    assert!(route_event(app, &IoEvent::NextTrack).await);
    testing::wait_for(app, |app| app.progressive_playback.is_none()).await;
    let asked = test.mock.requests();
    let asked = asked.iter().filter(|(endpoint, _)| endpoint == "player");
    let ids: std::collections::BTreeSet<_> = asked
      .map(|(_, body)| body["videoId"].as_str().unwrap().to_string())
      .collect();
    let expected = ["b", "c", "e", "f", "g", "good", "h"];
    assert_eq!(ids.iter().collect::<Vec<_>>(), expected);
  }

  #[tokio::test]
  async fn a_paused_start_stays_paused_when_its_track_is_gone() {
    let test = testing::session_app_with(&["a", "gone", "good"], testing::only_good_plays).await;
    let app = &test.mock.app;
    let start = ResumePoint {
      position_ms: 90_000,
      paused: true,
    };
    play_index(app, 1, Some(start)).await;
    testing::wait_for(app, |app| {
      app.progressive_playback.as_ref().unwrap().index == 2
    })
    .await;
    let guard = app.lock().await;
    let start = guard.progressive_playback.as_ref().unwrap().restore_point();
    assert_eq!((start.position_ms, start.paused), (0, true));
  }

  #[tokio::test]
  async fn a_list_that_repeats_goes_on_after_an_unavailable_last_track() {
    let test = testing::session_app_with(&["good", "gone"], testing::only_good_plays).await;
    let app = &test.mock.app;
    app.lock().await.decoded_repeat = RepeatMode::Context;
    play_index(app, 1, None).await;
    testing::wait_for(app, |app| {
      app.progressive_playback.as_ref().unwrap().index == 0
    })
    .await;
  }

  #[tokio::test]
  async fn a_pause_during_a_load_decides_how_the_track_starts() {
    let test = testing::session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    test.play_out();
    assert!(route_event(app, &IoEvent::NextTrack).await);
    let mut guard = app.lock().await;
    let is_paused = |app: &App| app.progressive_playback.as_ref().unwrap().is_paused();
    assert!(!is_paused(&guard));
    guard.toggle_playback();
    assert!(is_paused(&guard));
    guard.toggle_playback();
    assert!(!is_paused(&guard));
    drop(guard);
    assert!(route_event(app, &IoEvent::PausePlayback).await);
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert!(session.resume_at.unwrap().paused);
  }

  #[tokio::test]
  async fn a_track_that_loads_is_saved_and_suspended_at_its_own_start() {
    let test = testing::session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    test.play_out();
    testing::wait_for(app, |app| {
      let session = app.progressive_playback.as_ref().unwrap();
      session.player.position() > Duration::from_millis(100)
    })
    .await;
    play_index(app, 1, None).await;
    let mut guard = app.lock().await;
    let saved = guard.current_persisted_session().unwrap().playback;
    let Some(PersistedPlayback::YouTubeMusic {
      index, position_ms, ..
    }) = saved
    else {
      panic!("no session was saved");
    };
    assert_eq!((index, position_ms), (1, 0));
    guard.suspend_active_decoded_context_mid_track();
    assert!(matches!(
      guard.queue_suspended,
      Some(crate::core::queue::SuspendedContext::Progressive {
        resume_index: Some(1),
        resume_position_ms: 0,
      })
    ));
  }

  fn player_requests(test: &testing::SessionTest) -> usize {
    let asked = test.mock.requests();
    asked.iter().filter(|(name, _)| name == "player").count()
  }

  #[tokio::test]
  async fn a_skip_with_no_network_keeps_the_session_and_silences_the_sink() {
    let test = testing::session_app_with(&["a", "b", "c"], testing::is_down).await;
    let app = &test.mock.app;
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.context = Some("ytmusic:playlist:PLtest".to_string());
    }
    assert!(route_event(app, &IoEvent::NextTrack).await);
    assert_eq!(testing::wait_for_failure(app).await, (1, 0, true));
    let mut guard = app.lock().await;
    assert!(guard.status_message_is_error());
    assert_eq!(testing::names(&mut guard), ["a", "b", "c"]);
    let Some(PersistedPlayback::YouTubeMusic {
      index,
      position_ms,
      paused,
      context,
      ..
    }) = guard.current_persisted_playback()
    else {
      panic!("no session was saved");
    };
    assert_eq!((index, position_ms, paused), (1, 0, true));
    assert_eq!(context.as_deref(), Some("ytmusic:playlist:PLtest"));
    let player = Arc::clone(&guard.progressive_playback.as_ref().unwrap().player);
    drop(guard);
    assert!(player.is_paused() && !player.is_finished());
    // The stop waits for the mixer; a paused track does not end by itself.
    tokio::time::sleep(Duration::from_millis(50)).await;
    test.play_out();
    testing::wait_for(app, |_| player.is_finished()).await;

    let asked = player_requests(&test);
    assert!(route_event(app, &IoEvent::StartPlayback(None, None, None)).await);
    assert_eq!(testing::wait_for_failure(app).await, (1, 0, true));
    assert!(player_requests(&test) > asked);
  }

  #[tokio::test]
  async fn play_opens_the_failed_track_again_at_its_restore_point() {
    let test = testing::session_app_with(&["old"], testing::is_down).await;
    let app = &test.mock.app;
    test.play_out();
    let tracks = ["a", "b", "c"].map(testing::track).to_vec().into();
    let restore = ResumePoint {
      position_ms: 90_000,
      paused: false,
    };
    let source = Source::YouTubeMusic;
    start_tracks(app, source, tracks, 1, Some(restore), None, |_| true)
      .await
      .unwrap();
    assert_eq!(testing::wait_for_failure(app).await, (1, 90_000, true));
    let asked = player_requests(&test);

    app.lock().await.toggle_playback();
    let events = || {
      let is_playback = |event: &IoEvent| !matches!(event, IoEvent::GetLyrics(..));
      test.mock.events.try_iter().find(is_playback)
    };
    let Some(play @ IoEvent::StartPlayback(None, None, None)) = events() else {
      panic!("the toggle asked for no start");
    };
    assert!(route_event(app, &play).await);
    {
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert!(session.fetch.is_some() && !session.is_paused());
      assert_eq!(session.restore_point().position_ms, 90_000);
    }

    // The network is still away.
    assert_eq!(testing::wait_for_failure(app).await, (1, 90_000, true));
    let again = player_requests(&test);
    assert!(again > asked);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(player_requests(&test), again, "it asked by itself");
  }

  #[tokio::test]
  async fn a_failed_track_keeps_its_start_until_play() {
    let test = testing::failed_session().await;
    let app = &test.mock.app;
    let failed = (1, 90_000, true);
    for event in [
      IoEvent::PausePlayback,
      IoEvent::ReplayCurrentTrack,
      IoEvent::PrepareNextTrack,
    ] {
      assert!(route_event(app, &event).await);
      assert_eq!(testing::wait_for_failure(app).await, failed);
    }

    // The native queue takes the sink and gives it back.
    let mut guard = app.lock().await;
    guard.suspend_active_decoded_context_mid_track();
    let Some(crate::core::queue::SuspendedContext::Progressive {
      resume_index: Some(1),
      resume_position_ms: 90_000,
    }) = guard.queue_suspended.take()
    else {
      panic!("the queue does not know where to go on");
    };
    drop(guard);
    let start = ResumePoint {
      position_ms: 90_000,
      paused: false,
    };
    play_index(app, 1, Some(start)).await;
    assert_eq!(testing::wait_for_failure(app).await, failed);
  }

  #[tokio::test]
  async fn next_and_previous_leave_a_failed_track() {
    let test = testing::session_app_with(&["a", "b", "c"], testing::is_down).await;
    let app = &test.mock.app;
    test.play_out();
    play_index(app, 1, None).await;
    testing::wait_for_failure(app).await;
    {
      let mut guard = app.lock().await;
      guard.song_progress_ms = 60_000;
      guard.previous_track();
    }
    let previous = test.mock.events.try_iter().next();
    assert!(matches!(previous, Some(IoEvent::PreviousTrack)));
    for (event, row) in [(IoEvent::PreviousTrack, 0), (IoEvent::NextTrack, 1)] {
      assert!(route_event(app, &event).await);
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert_eq!((session.index, session.is_paused()), (row, false));
      drop(guard);
      assert_eq!(testing::wait_for_failure(app).await, (row, 0, true));
    }
  }

  fn long_track() -> ReadyTrack {
    ReadyTrack {
      file: NamedTempFile::new().unwrap(),
      complete: Arc::new(true.into()),
      quality: None,
      stream: testing::tone(0.25, 44_100 * 120),
    }
  }

  #[tokio::test]
  async fn a_seek_during_a_load_moves_the_start_of_the_track() {
    let test = testing::session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    play_index(app, 1, None).await;
    let fetch_id = {
      let guard = app.lock().await;
      guard.progressive_playback.as_ref().unwrap().fetch_id
    };
    assert!(route_event(app, &IoEvent::Seek(30_000)).await);
    let target = {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert!(session.player.position() < Duration::from_secs(30));
      assert_eq!(session.restore_point().position_ms, 30_000);
      guard.seek_forwards();
      30_000 + guard.user_config.behavior.seek_milliseconds
    };
    let is_target = |event: IoEvent| matches!(event, IoEvent::Seek(ms) if ms == target);
    assert!(test.mock.events.try_iter().any(is_target));

    // The stage waits for the mixer, and a seek during that wait counts too.
    let commit = tokio::spawn({
      let app = Arc::clone(app);
      async move { commit_fetch(&app, fetch_id, long_track()).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(route_event(app, &IoEvent::Seek(60_000)).await);
    test.play_on();
    commit.await.unwrap();
    for _ in 0..20 {
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert!(!session.advancing && !session.is_paused());
      let position = session.player.position();
      assert!(position >= Duration::from_secs(60), "{position:?}");
      drop(guard);
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  }

  #[tokio::test]
  async fn a_seek_moves_the_start_of_a_failed_track_but_not_of_the_next_row() {
    let test = testing::failed_session().await;
    let app = &test.mock.app;
    assert!(route_event(app, &IoEvent::Seek(5_000)).await);
    assert_eq!(testing::wait_for_failure(app).await, (1, 5_000, true));

    let start = |app: &App| app.progressive_playback.as_ref().unwrap().restore_point();
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.resume_at = None;
      session.wait_for_rows();
    }
    assert!(route_event(app, &IoEvent::Seek(5_000)).await);
    assert_eq!(start(&*app.lock().await).position_ms, 0);
  }

  #[tokio::test]
  async fn previous_goes_past_an_unavailable_track() {
    let dead_rows = |count| [vec!["gone"; count], vec!["good"]].concat();
    for (list, row) in [
      (vec!["good", "gone", "b"], 0),
      (dead_rows(2), 2),
      (dead_rows(5), 5),
      (dead_rows(8), 8),
    ] {
      let test = testing::session_app_with(&list, testing::only_good_plays).await;
      let app = &test.mock.app;
      app
        .lock()
        .await
        .progressive_playback
        .as_mut()
        .unwrap()
        .index = list.len() - 1;
      assert!(route_event(app, &IoEvent::PreviousTrack).await);
      testing::wait_for(app, |app| {
        app.progressive_playback.as_ref().unwrap().index == row
      })
      .await;
      tokio::time::sleep(Duration::from_millis(100)).await;
      let guard = app.lock().await;
      assert_eq!(guard.progressive_playback.as_ref().unwrap().index, row);
    }
  }

  #[tokio::test]
  async fn a_list_does_not_repeat_before_it_is_complete() {
    let test = testing::session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    let row = |app: &App| app.progressive_playback.as_ref().unwrap().index;
    {
      let mut guard = app.lock().await;
      guard.decoded_repeat = RepeatMode::Context;
      guard.progressive_playback.as_mut().unwrap().growing = true;
    }
    assert!(route_event(app, &IoEvent::PreviousTrack).await);
    assert_eq!(row(&*app.lock().await), 0);
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.index = 1;
      session.tracks[1].duration_ms = 1_000;
      on_tick(&mut guard);
    }
    let is_ahead = |event: IoEvent| matches!(event, IoEvent::PrepareNextTrack);
    assert!(!test.mock.events.try_iter().any(is_ahead));
    assert!(route_event(app, &IoEvent::NextTrack).await);
    assert_eq!(row(&*app.lock().await), 1);

    test.play_out();
    testing::wait_for(app, |app| {
      on_tick(app);
      app.progressive_playback.as_ref().unwrap().wants_row
    })
    .await;
    let mut guard = app.lock().await;
    guard.progressive_playback.as_mut().unwrap().growing = false;
    go_on(app, &mut guard);
    assert_eq!(row(&guard), 0);
  }

  #[tokio::test]
  async fn a_failure_in_the_first_bytes_keeps_the_session() {
    let test = testing::session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    test.play_out();
    play_index(app, 1, None).await;
    let (fetch_id, provider) = {
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      (session.fetch_id, Arc::clone(&session.provider))
    };
    let failure = crate::infra::audio::progressive::Failure::default();
    failure
      .set("the connection was closed".to_string())
      .unwrap();
    let error = stream_cause(&failure, anyhow!("format not recognized"));
    fail_fetch(app, fetch_id, &provider, error).await;
    assert_eq!(testing::wait_for_failure(app).await, (1, 0, true));
  }

  #[tokio::test]
  async fn a_failed_track_plays_with_the_login_of_now_and_so_does_the_next_one() {
    let test = testing::failed_session().await;
    let app = &test.mock.app;
    let later = testing::session_app(&[]).await;
    let service = Arc::clone(&later.mock.service);
    app.lock().await.set_youtube_music(service);
    assert!(route_event(app, &IoEvent::StartPlayback(None, None, None)).await);
    testing::wait_for(app, |_| player_requests(&later) == 1).await;

    let fetch_id = {
      let guard = app.lock().await;
      guard.progressive_playback.as_ref().unwrap().fetch_id
    };
    let track = ReadyTrack {
      file: NamedTempFile::new().unwrap(),
      complete: Arc::new(true.into()),
      quality: None,
      stream: testing::tone(0.25, 44_100 * 120),
    };
    commit_fetch(app, fetch_id, track).await;
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      assert!(!session.advancing && !session.is_paused());
      assert!(session.player.position() >= Duration::from_secs(90));
      session.ahead = Ahead::Asked;
    }
    assert!(route_event(app, &IoEvent::PrepareNextTrack).await);
    testing::wait_for(app, |_| player_requests(&later) == 2).await;
  }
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
