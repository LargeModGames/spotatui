//! Qobuz browse/search/login/playback routing.
//!
//! The seam that keeps the Spotify [`Network`](crate::infra::network)
//! Spotify-only: [`route_qobuz_event`] is called from the runtime IoEvent pump
//! after the Subsonic dispatch and before Radio. An event that targets the
//! Qobuz source (a browse, search, or login request, or a `qobuz:` playback
//! URI) is handled here and consumed; anything else falls through.
//!
//! ## Playback
//!
//! Qobuz playback owns [`App::qobuz_playback`] and never writes Spotify or
//! librespot fields. A track plays while it downloads (`stream::progressive`):
//! the session is published at once (marked `advancing`, like the native queue
//! slot) and a detached task fetches segment 0, opens the stream, and builds
//! the decoder, which waits for the first bytes. The pump keeps serving every
//! other event, and a skip during that window supersedes it through
//! `fetch_id`; the superseded stream is dropped, which cancels its download.
//!
//! Failures are status messages (never `handle_error`): the CLI never reaches
//! this router, so no exit signal is lost. A 401 clears the in-memory token so
//! the next browse re-runs the browser login. A failure before the first bytes
//! tears the session down instead of skipping (a skip would walk the queue at
//! tick speed); a failure after that ends the track early.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use super::auth::{self, QobuzBundleCache};
use super::stream::progressive;
use super::{
  track_id_from_uri, NoFullStream, QobuzPlaybackState, QobuzSource, ResumePoint, StreamQuality,
  Unauthorized,
};
use crate::core::app::{App, TrackTableContext};
use crate::core::source::{MediaSource, Searcher, Source};
use crate::core::state::PersistedRuntimeState;
use crate::infra::audio::{LocalPlayer, PreparedStream};
use crate::infra::network::IoEvent;
use crate::infra::queue::{
  advance_index, apply_resolved, placeholder_uri, replay_file, snapshot_tracks,
};

/// Whether a URI is owned by the Qobuz source.
pub fn is_qobuz_uri(uri: &str) -> bool {
  uri.starts_with("qobuz:")
}

/// Skip direction within the queue.
#[derive(Clone, Copy)]
enum Direction {
  Next,
  Prev,
}

/// Intercept events that target the Qobuz source.
///
/// Returns `true` if the event was handled (and must **not** be forwarded to
/// the Spotify network), `false` to let the normal dispatch run.
pub async fn route_qobuz_event(app: &Arc<Mutex<App>>, event: &IoEvent) -> bool {
  match event {
    IoEvent::GetQobuzPlaylists => {
      load_qobuz_playlists(app).await;
      true
    }
    IoEvent::GetQobuzTracks(uri, epoch) => {
      load_qobuz_tracks(app, uri, *epoch).await;
      true
    }
    IoEvent::GetQobuzSearchResults(query, source_rev) => {
      run_qobuz_search(app, query, *source_rev).await;
      true
    }
    IoEvent::QobuzLogin(search_rev) => {
      begin_login(app, *search_rev).await;
      true
    }
    // Start a list of Qobuz tracks: queue all and start at the offset.
    IoEvent::StartPlayback(None, Some(uris), offset)
      if uris.first().is_some_and(|u| is_qobuz_uri(u)) =>
    {
      start_qobuz_queue(app, uris, offset.unwrap_or(0), None).await;
      true
    }
    // A single Qobuz track with no surrounding list: a one-track queue.
    IoEvent::StartPlayback(Some(uri), _, _) if is_qobuz_uri(uri) => {
      start_qobuz_queue(app, std::slice::from_ref(uri), 0, None).await;
      true
    }
    // Bare "resume current": ours only while Qobuz owns the session.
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
      teardown_qobuz(app).await;
      false
    }
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request) => {
      // A dead replay (expired, or its request cancelled or superseded in
      // flight) must not stop the Qobuz session; the network handler applies
      // the same rule.
      if app.lock().await.retire_expired_replay(request) {
        return true;
      }
      teardown_qobuz(app).await;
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
    IoEvent::NextTrack => skip(app, Direction::Next, false).await,
    IoEvent::AdvanceRemoteContext => skip(app, Direction::Next, true).await,
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => skip(app, Direction::Prev, false).await,
    IoEvent::ReplayCurrentTrack => replay_current(app).await,
    IoEvent::Repeat(state) => app.lock().await.set_decoded_repeat_from_state(*state),
    _ => false,
  }
}

// ---------------------------------------------------------------------------
// Constants, token, source
// ---------------------------------------------------------------------------

/// The bundle cache saved in `state.yml`, when the app has a state path.
async fn cached_bundle(app: &Arc<Mutex<App>>) -> Option<QobuzBundleCache> {
  let path = app.lock().await.state_path.clone()?;
  crate::core::state::load(&path).ok()?.qobuz_bundle_cache
}

/// The bundle constants; a fresh scrape is saved into `state.yml`. The first
/// call of a process runs the login-page GET (and, on a new bundle version, the
/// 9 MB bundle GET) inline on the serial pump; accepted for v1.
async fn constants(app: &Arc<Mutex<App>>) -> Result<QobuzBundleCache> {
  let http = super::shared_qobuz_client();
  if auth::constants_resolved() {
    return auth::resolve_constants(&http, None).await;
  }
  let cached = cached_bundle(app).await;
  let resolved = auth::resolve_constants(&http, cached.as_ref()).await?;
  if cached.as_ref() != Some(&resolved) && resolved.bundle_version != "env" {
    app
      .lock()
      .await
      .schedule_state_save(PersistedRuntimeState::qobuz_bundle_cache(resolved.clone()));
  }
  Ok(resolved)
}

/// What to do when no token is available.
#[derive(Clone, Copy)]
enum WhenLoggedOut {
  /// Browse paths start the browser login.
  Login,
  /// A track listing can prompt for login while it still owns the table.
  LoginForTracks(u64),
  /// A search can prompt for login only while its source revision is still current.
  LoginForSearch(u64),
  /// Playback paths only show the login message.
  Message,
}

impl WhenLoggedOut {
  fn is_current(self, app: &App) -> bool {
    match self {
      Self::LoginForTracks(epoch) => app.is_current_source_track_table_load(epoch),
      Self::LoginForSearch(source_rev) => app.source_revision() == source_rev,
      Self::Login | Self::Message => true,
    }
  }

  fn search_revision(self) -> Option<u64> {
    match self {
      Self::LoginForSearch(source_rev) => Some(source_rev),
      Self::Login | Self::LoginForTracks(_) | Self::Message => None,
    }
  }
}

/// Build a [`QobuzSource`] from the in-memory token, or `None` after handling
/// the logged-out case as `when_logged_out` says.
async fn build_source(
  app: &Arc<Mutex<App>>,
  when_logged_out: WhenLoggedOut,
) -> Option<QobuzSource> {
  let Some(token) = auth::current_token() else {
    match when_logged_out {
      WhenLoggedOut::Login
      | WhenLoggedOut::LoginForTracks(_)
      | WhenLoggedOut::LoginForSearch(_) => {
        let mut app = app.lock().await;
        if when_logged_out.is_current(&app) {
          app.dispatch(IoEvent::QobuzLogin(when_logged_out.search_revision()));
        }
      }
      WhenLoggedOut::Message => {
        set_error(
          app,
          crate::infra::app_strings(app)
            .await
            .status
            .infra
            .qobuz_login_expired
            .to_string(),
        )
        .await
      }
    }
    return None;
  };
  match constants(app).await {
    Ok(c) => Some(QobuzSource::new(c.app_id, c.app_secret, token)),
    Err(e) => {
      let mut app = app.lock().await;
      if when_logged_out.is_current(&app) {
        report_locked(&mut app, QobuzStep::Constants, e);
      }
      None
    }
  }
}

/// A source for a playback path (the native queue lane); shows the login
/// message and returns `None` when logged out.
pub(crate) async fn build_playback_source(app: &Arc<Mutex<App>>) -> Option<QobuzSource> {
  build_source(app, WhenLoggedOut::Message).await
}

/// A source for the playlist sync; the caller reports the logged-out case itself.
pub(crate) async fn build_sync_source(app: &Arc<Mutex<App>>) -> Result<QobuzSource> {
  let token = sync_token(auth::current_token())?;
  let constants = constants(app).await.context("Qobuz web player constants")?;
  Ok(QobuzSource::new(
    constants.app_id,
    constants.app_secret,
    token,
  ))
}

fn sync_token(token: Option<String>) -> Result<String> {
  token.ok_or_else(|| crate::core::playlist_sync::SyncReason::QobuzNotLoggedIn.into())
}

/// Report a failed call as one status message; a 401 also clears the token.
#[derive(Clone, Copy)]
enum QobuzStep {
  Constants,
  Login,
  Library,
  Tracks,
  Search,
  Stream,
}
impl QobuzStep {
  fn label(self, strings: &crate::core::i18n::status_infra::InfraStatusStrings) -> &'static str {
    match self {
      Self::Constants => strings.qobuz_step_constants,
      Self::Login => strings.qobuz_step_login,
      Self::Library => strings.qobuz_step_library,
      Self::Tracks => strings.qobuz_step_tracks,
      Self::Search => strings.qobuz_step_search,
      Self::Stream => strings.qobuz_step_stream,
    }
  }
}
impl std::fmt::Display for QobuzStep {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.label(&crate::core::i18n::status_infra::EN))
  }
}

async fn report(app: &Arc<Mutex<App>>, step: QobuzStep, err: anyhow::Error) {
  let mut guard = app.lock().await;
  report_locked(&mut guard, step, err);
}

fn report_locked(app: &mut App, step: QobuzStep, err: anyhow::Error) {
  if err.downcast_ref::<Unauthorized>().is_some() {
    auth::set_token(None);
    let strings = app.strings();
    app.set_error_status_message(strings.status.infra.qobuz_login_expired, 8);
  } else if err.downcast_ref::<NoFullStream>().is_some() {
    let strings = app.strings();
    app.set_error_status_message(strings.status.infra.qobuz_no_full_stream, 8);
  } else {
    log::warn!("[qobuz] {step}: {err:#}");
    let strings = app.strings();
    app.set_error_status_message(
      strings
        .status
        .infra
        .qobuz_operation_failed(step.label(&strings.status.infra), &format!("{err:#}")),
      6,
    );
  }
}

/// Deliberate divergence from `handle_error`: a status message, no error route.
async fn set_error(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_error_status_message(message, 6);
}

// ---------------------------------------------------------------------------
// Login
// ---------------------------------------------------------------------------

static LOGIN_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

fn is_search_login_current(app: &App, search_rev: Option<u64>) -> bool {
  search_rev.is_none_or(|rev| app.source_revision() == rev)
}

async fn report_login_error_if_current(
  app: &Arc<Mutex<App>>,
  search_rev: Option<u64>,
  step: QobuzStep,
  err: anyhow::Error,
) {
  let mut guard = app.lock().await;
  if is_search_login_current(&guard, search_rev) {
    report_locked(&mut guard, step, err);
  }
}

fn finish_login_error(app: &mut App, search_rev: Option<u64>, err: &anyhow::Error) {
  if is_search_login_current(app, search_rev) {
    let message = app
      .strings()
      .status
      .infra
      .qobuz_login_failed(&format!("{err:#}"));
    app.set_error_status_message(message, 8);
  }
}

fn finish_login_success(
  app: &mut App,
  search_rev: Option<u64>,
  io_tx: Option<&std::sync::mpsc::Sender<IoEvent>>,
) {
  if is_search_login_current(app, search_rev) {
    let message = app.strings().status.infra.qobuz_logged_in;
    app.set_status_message(message, 4);
  }
  if search_rev.is_none() || app.active_source == Source::Qobuz {
    if let Some(tx) = io_tx {
      let _ = tx.send(IoEvent::GetQobuzPlaylists);
    }
  }
}

/// Start the in-TUI browser login on a detached task so the pump keeps running.
async fn begin_login(app: &Arc<Mutex<App>>, search_rev: Option<u64>) {
  {
    let mut guard = app.lock().await;
    if !is_search_login_current(&guard, search_rev) {
      return;
    }
    if LOGIN_IN_PROGRESS.swap(true, Ordering::SeqCst) {
      let message = guard.strings().status.infra.qobuz_login_busy.to_string();
      guard.set_status_message(message, 6);
      return;
    }
  }
  let constants = match constants(app).await {
    Ok(c) => c,
    Err(e) => {
      LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
      report_login_error_if_current(app, search_rev, QobuzStep::Constants, e).await;
      return;
    }
  };
  let attempt = match auth::LoginAttempt::bind(constants).await {
    Ok(a) => a,
    Err(e) => {
      LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
      report_login_error_if_current(app, search_rev, QobuzStep::Login, e).await;
      return;
    }
  };
  let url = attempt.url();
  let io_tx = {
    let mut guard = app.lock().await;
    if !is_search_login_current(&guard, search_rev) {
      LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
      return;
    }
    if let Err(e) = open::that_detached(&url) {
      log::warn!("[qobuz] failed to open browser automatically: {e}");
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.qobuz_login_url(&url), 30)
      };
    } else {
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.qobuz_browser_login, 12)
      };
    }
    guard.io_tx_clone()
  };
  let app = Arc::clone(app);
  tokio::spawn(async move {
    match attempt.wait().await {
      Ok(credentials) => {
        if let Err(e) = auth::save_login(&credentials) {
          log::warn!("[qobuz] cannot save credentials: {e:#}");
        }
        let mut guard = app.lock().await;
        finish_login_success(&mut guard, search_rev, io_tx.as_ref());
      }
      Err(e) => {
        log::warn!("[qobuz] login failed: {e:#}");
        let mut guard = app.lock().await;
        finish_login_error(&mut guard, search_rev, &e);
      }
    }
    LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
  });
}

// ---------------------------------------------------------------------------
// Browse + search
// ---------------------------------------------------------------------------

/// Fetch the sidebar rows (favorites, playlists, albums) into `app.qobuz_playlists()`.
async fn load_qobuz_playlists(app: &Arc<Mutex<App>>) {
  let Some(source) = build_source(app, WhenLoggedOut::Login).await else {
    return;
  };
  match source.playlists().await {
    Ok(playlists) => *app.lock().await.qobuz_playlists_mut() = playlists,
    Err(e) => report(app, QobuzStep::Library, e).await,
  }
}

/// Fetch a listing's tracks into the shared track table, tagged
/// [`TrackTableContext::QobuzPlaylist`] so selecting a row plays it.
async fn load_qobuz_tracks(app: &Arc<Mutex<App>>, playlist_uri: &str, epoch: u64) {
  if !app.lock().await.is_current_source_track_table_load(epoch) {
    return;
  }
  let Some(source) = build_source(app, WhenLoggedOut::LoginForTracks(epoch)).await else {
    return;
  };
  if !app.lock().await.is_current_source_track_table_load(epoch) {
    return;
  }
  let result = source.tracks(playlist_uri).await;
  let mut app = app.lock().await;
  finish_qobuz_tracks(&mut app, playlist_uri, epoch, source.token(), result);
}

fn report_unauthorized_locked(app: &mut App, step: QobuzStep, still_logged_in: bool) {
  let strings = &app.strings().status.infra;
  let message = if still_logged_in {
    strings.qobuz_operation_failed(step.label(strings), "HTTP 401")
  } else {
    strings.qobuz_login_expired.to_string()
  };
  app.set_error_status_message(message, 8);
}

/// Apply a finished listing under the App lock. A stale 401 still forgets the
/// token it was sent with, so the list opened since then logs in again instead
/// of failing on the same token.
fn finish_qobuz_tracks(
  app: &mut App,
  playlist_uri: &str,
  epoch: u64,
  sent_token: &str,
  result: Result<Vec<crate::core::plugin_api::TrackInfo>>,
) {
  let unauthorized = result.as_ref().is_err_and(|err| err.is::<Unauthorized>());
  let still_logged_in = unauthorized && auth::forget_token(sent_token);
  if !app.is_current_source_track_table_load(epoch) {
    return;
  }
  match result {
    Ok(tracks) => {
      app.set_source_track_table(playlist_uri, tracks, TrackTableContext::QobuzPlaylist);
    }
    Err(_) if unauthorized => {
      report_unauthorized_locked(app, QobuzStep::Tracks, still_logged_in);
    }
    Err(e) => report_locked(app, QobuzStep::Tracks, e),
  }
}

/// Apply a finished search under the App lock. A stale 401 still forgets the
/// token it was sent with, so the next Qobuz search logs in again instead of
/// failing on the same expired token, without suppressing a replacement token.
fn finish_qobuz_search(
  app: &mut App,
  source_rev: u64,
  query: &str,
  sent_token: &str,
  result: Result<Vec<crate::core::plugin_api::TrackInfo>>,
) {
  let unauthorized = result.as_ref().is_err_and(|err| err.is::<Unauthorized>());
  let still_logged_in = unauthorized && auth::forget_token(sent_token);
  if app.source_revision() != source_rev {
    return;
  }
  match result {
    Ok(tracks) => {
      app.show_source_search_tracks(query, tracks);
    }
    Err(_) if unauthorized => {
      report_unauthorized_locked(app, QobuzStep::Search, still_logged_in);
    }
    Err(e) => report_locked(app, QobuzStep::Search, e),
  }
}

/// Run a catalog search and populate the songs block of `app.search_results`.
async fn run_qobuz_search(app: &Arc<Mutex<App>>, query: &str, source_rev: u64) {
  if app.lock().await.source_revision() != source_rev {
    return;
  }
  let Some(source) = build_source(app, WhenLoggedOut::LoginForSearch(source_rev)).await else {
    return;
  };
  if app.lock().await.source_revision() != source_rev {
    return;
  }
  let result = source.search(query).await.map(|results| results.tracks);
  let mut guard = app.lock().await;
  finish_qobuz_search(&mut guard, source_rev, query, source.token(), result);
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

/// The live Qobuz player, if a Qobuz session is active.
async fn player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  app
    .lock()
    .await
    .qobuz_playback
    .as_ref()
    .map(|s| Arc::clone(&s.player))
}

/// Release every other backend so only Qobuz holds the output device.
async fn release_other_backends(app: &Arc<Mutex<App>>) {
  // Take the sink from native Spotify so no rebuild resumes it under this
  // source.
  #[cfg(feature = "streaming")]
  app.lock().await.release_native_for_decoded();
  // The other decoded sources never see this `qobuz:` start (the pump
  // short-circuits), so their sessions are torn down here.
  let players = app
    .lock()
    .await
    .take_decoded_sessions_except(Some(Source::Qobuz));
  for player in players {
    player.stop_detached();
  }
}

/// Reuse the live Qobuz player, or open a fresh output device for one. A
/// freshly opened player is **not** published to `App` here.
async fn acquire_player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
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
          .qobuz_audio_unavailable(&e.to_string()),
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
/// format label. Reads the progressive stream to its end, so its per-segment
/// retries apply here too.
pub(crate) async fn download_for_queue(
  source: &QobuzSource,
  uri: &str,
  quality: u8,
) -> Result<(NamedTempFile, String)> {
  let track_id = track_id_from_uri(uri)?;
  let tmp = NamedTempFile::new().context("creating temp file for Qobuz stream")?;
  let (init, stream) = source.begin_stream(track_id, quality).await?;
  let failure = stream.failure();
  let mut reader = progressive::open(stream, &tmp).await?;
  let _cancel_on_abort = reader.cancellation_token().drop_guard();
  tokio::task::spawn_blocking(move || std::io::copy(&mut reader, &mut std::io::sink()))
    .await
    .context("download task")?
    .context("downloading the Qobuz stream")
    .map_err(|e| stream_cause(&failure, e))?;
  Ok((tmp, init.quality().label()))
}

/// The segment error behind a failed read, when there is one: the reader and
/// the decoder only see a stream that ended early.
fn stream_cause(failure: &progressive::Failure, err: anyhow::Error) -> anyhow::Error {
  match failure.get() {
    Some(cause) => anyhow!("{cause}"),
    None => err,
  }
}

/// Open the track's stream into a fresh tempfile and build its decoder, whose
/// first read waits for the prefetch.
async fn prepare_track(
  source: &QobuzSource,
  track_id: &str,
  quality: u8,
) -> Result<(
  NamedTempFile,
  progressive::Completion,
  StreamQuality,
  PreparedStream,
)> {
  let tmp = NamedTempFile::new().context("creating temp file for Qobuz stream")?;
  let (init, stream) = source.begin_stream(track_id, quality).await?;
  let delivered = init.quality();
  let total = init.total_bytes();
  let failure = stream.failure();
  let complete = stream.completion();
  let reader = progressive::open(stream, &tmp).await?;
  let cancellation = reader.cancellation_token();
  let mime = if delivered.flac {
    "audio/flac"
  } else {
    "audio/mpeg"
  };
  let prepared = tokio::task::spawn_blocking(move || {
    LocalPlayer::prepare_stream(reader, Some(mime), Some(total))
  })
  .await
  .context("decoder task")?
  .map_err(|e| stream_cause(&failure, e))?;
  Ok((
    tmp,
    complete,
    delivered,
    prepared.with_cancel(move || cancellation.cancel()),
  ))
}

/// Open the track's stream on a detached task and build its decoder, then
/// play it when the session still waits for this fetch. Called under the
/// `App` lock that stamped `session.fetch_id`, so the abort handle is in
/// place before any skip looks for it: a skip, a new queue, a queue takeover,
/// or a teardown cancels the task, and a decoder build already in progress
/// ends on its own and drops its stream, which cancels that download.
fn spawn_fetch(
  app: &Arc<Mutex<App>>,
  session: &mut QobuzPlaybackState,
  track_id: String,
  quality: u8,
) {
  spawn_resolve(app, session);
  let app = Arc::clone(app);
  let source = Arc::clone(&session.source);
  let fetch_id = session.fetch_id;
  let task = tokio::spawn(async move {
    match prepare_track(&source, &track_id, quality).await {
      Ok((tmp, complete, delivered, prepared)) => {
        commit_fetch(&app, fetch_id, (tmp, complete), delivered, prepared).await
      }
      Err(e) => fail_fetch(&app, fetch_id, QobuzStep::Stream, e).await,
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
fn spawn_resolve(app: &Arc<Mutex<App>>, session: &QobuzPlaybackState) {
  let Some(uri) = placeholder_uri(&session.tracks, session.index) else {
    return;
  };
  let Ok(track_id) = track_id_from_uri(&uri).map(str::to_string) else {
    return;
  };
  let app = Arc::clone(app);
  let source = Arc::clone(&session.source);
  let fetch_id = session.fetch_id;
  tokio::spawn(async move {
    let track = match source.track_info(&track_id).await {
      Ok(track) => track,
      Err(e) => {
        log::info!("[qobuz] no catalogue entry for {uri}: {e:#}");
        return;
      }
    };
    let mut guard = app.lock().await;
    if let Some(s) = guard
      .qobuz_playback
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
async fn fail_fetch(app: &Arc<Mutex<App>>, fetch_id: u64, step: QobuzStep, err: anyhow::Error) {
  let mut guard = app.lock().await;
  if guard
    .qobuz_playback
    .as_ref()
    .is_none_or(|s| s.fetch_id != fetch_id)
  {
    return;
  }
  if guard.queue_owns_playback() {
    log::warn!("[qobuz] {step}: {err:#}");
    return;
  }
  let session = guard.qobuz_playback.take();
  report_locked(&mut guard, step, err);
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
async fn commit_fetch(
  app: &Arc<Mutex<App>>,
  fetch_id: u64,
  (tmp, complete): (NamedTempFile, progressive::Completion),
  quality: StreamQuality,
  prepared: PreparedStream,
) {
  let claimed = {
    let guard = app.lock().await;
    // The native queue owns the sink: the session stays for its resume.
    if guard.queue_owns_playback() {
      return;
    }
    guard
      .qobuz_playback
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
      .qobuz_playback
      .as_mut()
      .filter(|s| s.fetch_id == fetch_id)
    else {
      return;
    };
    s.tempfile = Some(tmp);
    s.complete = complete;
    s.quality = Some(quality);
    s.fetch = None;
    (s.resume_at.take(), volume)
  };
  let paused = was_paused || resume.is_some_and(|r| r.paused);
  let stage_player = Arc::clone(&player);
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
      log::warn!("[qobuz] stage: {e:#}");
      false
    }
    Err(e) => {
      log::warn!("[qobuz] stage task: {e}");
      false
    }
  };
  let mut guard = app.lock().await;
  let Some(s) = guard
    .qobuz_playback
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

/// Begin playing a list of Qobuz tracks, taking over the session and starting
/// at `start_idx` (clamped into range). `resume` is applied when the first
/// track plays (session restore), so it is in place before the fetch starts.
pub(crate) async fn start_qobuz_queue(
  app: &Arc<Mutex<App>>,
  uris: &[String],
  start_idx: usize,
  resume: Option<ResumePoint>,
) {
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
        .qobuz_no_tracks
        .to_string(),
    )
    .await;
    return;
  }
  let index = start_idx.min(tracks.len() - 1);
  let track_id = match tracks[index].uri.as_deref().map(track_id_from_uri) {
    Some(Ok(id)) => id.to_string(),
    _ => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .qobuz_uri_invalid
          .to_string(),
      )
      .await;
      return;
    }
  };
  let Some(source) = build_source(app, WhenLoggedOut::Message).await else {
    return;
  };
  let source = Arc::new(source);

  // Only one backend owns the device at a time.
  let _start = app
    .lock()
    .await
    .claim_decoded_start(Source::Qobuz, Some((index, tracks.len())));
  release_other_backends(app).await;
  let Some(player) = acquire_player(app).await else {
    return;
  };

  // Publish the session now, marked advancing, so the playbar and the skip
  // keys see it during the download; `commit_fetch` finalizes it.
  let mut guard = app.lock().await;
  let quality = guard.user_config.behavior.qobuz_quality;
  let mut state = QobuzPlaybackState {
    player,
    source,
    tracks,
    index,
    advancing: true,
    auto_next_pending: false,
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
  spawn_fetch(app, &mut state, track_id, quality);
  // Dropping a previous session aborts its download.
  guard.qobuz_playback = Some(state);
}

/// Move the queue index in `direction` and play the new track. Returns `true`
/// if Qobuz owns the session (so the event is consumed).
async fn skip(app: &Arc<Mutex<App>>, direction: Direction, automatic: bool) -> bool {
  let target = {
    let mut guard = app.lock().await;
    let mode = guard.decoded_repeat;
    let Some(s) = guard.qobuz_playback.as_mut() else {
      return false;
    };
    if automatic && (!std::mem::take(&mut s.auto_next_pending) || s.resume_at.is_some()) {
      return true; // Superseded by a track change or device replay.
    }
    let forward = matches!(direction, Direction::Next);
    let Some(target) = advance_index(s.index, s.tracks.len(), mode, forward) else {
      if automatic {
        s.advancing = false; // No stage started; let the next tick reconsider.
      }
      return true;
    };
    s.auto_next_pending = false;
    s.advancing = true;
    target
  };
  play_index(app, target, None).await;
  true
}

/// Replay the current track (repeat-one) from its retained tempfile, with no
/// second download when the file is whole. Returns `true` if Qobuz owns the session.
async fn replay_current(app: &Arc<Mutex<App>>) -> bool {
  let (player, path, resume) = {
    let mut guard = app.lock().await;
    let Some(s) = guard.qobuz_playback.as_mut() else {
      return false;
    };
    s.auto_next_pending = false;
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
    if let Some(s) = app.lock().await.qobuz_playback.as_mut() {
      s.advancing = false;
    }
  } else {
    teardown_qobuz(app).await;
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .qobuz_replay_failed
        .to_string(),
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
  let quality = guard.user_config.behavior.qobuz_quality;
  let Some(s) = guard.qobuz_playback.as_mut() else {
    return; // session torn down between dispatch and here
  };
  s.auto_next_pending = false;
  let Some(track) = s.tracks.get(target) else {
    s.advancing = false;
    return;
  };
  let track_id = match track.uri.as_deref().map(track_id_from_uri) {
    Some(Ok(id)) => id.to_string(),
    _ => {
      drop(guard);
      teardown_qobuz(app).await;
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .qobuz_uri_invalid
          .to_string(),
      )
      .await;
      return;
    }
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
  spawn_fetch(app, s, track_id, quality);
}

/// End the Qobuz session, releasing the output device and the tempfile. The
/// player stops off the `App` lock.
async fn teardown_qobuz(app: &Arc<Mutex<App>>) {
  let session = app.lock().await.qobuz_playback.take();
  if let Some(s) = session {
    Arc::clone(&s.player).stop_detached_holding(s);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  static TOKEN_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

  struct SavedToken(Option<String>);

  impl SavedToken {
    fn capture() -> Self {
      Self(auth::current_token())
    }
  }

  impl Drop for SavedToken {
    fn drop(&mut self) {
      auth::set_token(self.0.take());
    }
  }

  struct ResetLoginInProgress;

  impl Drop for ResetLoginInProgress {
    fn drop(&mut self) {
      LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
  }

  #[tokio::test]
  async fn qobuz_boundary_releases_only_the_auto_advance_guard() {
    let tempfile = NamedTempFile::new().unwrap();
    let player = Arc::new(LocalPlayer::without_audio_device());
    let mut state = App::default();
    state.qobuz_playback = Some(QobuzPlaybackState {
      player: Arc::clone(&player),
      source: Arc::new(QobuzSource {
        app_id: String::new(),
        secret: String::new(),
        token: String::new(),
        base: String::new(),
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
      }),
      tracks: snapshot_tracks(&[], None, &["qobuz:track:1".to_string()]),
      index: 0,
      advancing: true,
      auto_next_pending: false,
      // commit_fetch has published the file, but has yet to stage the decoder.
      tempfile: Some(tempfile),
      complete: Default::default(),
      quality: Some(StreamQuality {
        sample_rate: 44_100,
        bits_per_sample: 16,
        flac: true,
      }),
      shuffle_backup: None,
      fetch_id: 1,
      resume_at: None,
      fetch: None,
    });
    let app = Arc::new(Mutex::new(state));
    assert!(player.is_finished());

    assert!(route_qobuz_event(&app, &IoEvent::NextTrack).await);

    let guard = app.lock().await;
    let playback = guard.qobuz_playback.as_ref().unwrap();
    assert_eq!(
      crate::infra::queue::advance_decision(
        player.is_finished(),
        playback.advancing,
        false,
        0,
        guard.decoded_repeat,
      ),
      crate::infra::queue::Decision::None,
      "the empty sink belongs to an in-flight stage",
    );
    drop(guard);
    // A queued auto event that has lost its reservation must leave the stage alone.
    assert!(route_qobuz_event(&app, &IoEvent::AdvanceRemoteContext).await);
    assert!(app.lock().await.qobuz_playback.as_ref().unwrap().advancing);

    // Repeat All queued a wrap, but Repeat One is selected before delivery.
    {
      let mut guard = app.lock().await;
      guard.decoded_repeat = crate::infra::queue::RepeatMode::Track;
      let playback = guard.qobuz_playback.as_mut().unwrap();
      playback.resume_at = None;
      playback.auto_next_pending = true;
    }
    assert!(route_qobuz_event(&app, &IoEvent::AdvanceRemoteContext).await);
    let guard = app.lock().await;
    let playback = guard.qobuz_playback.as_ref().unwrap();
    assert!(!playback.auto_next_pending);
    assert_eq!(
      crate::infra::queue::advance_decision(
        player.is_finished(),
        playback.advancing,
        false,
        0,
        guard.decoded_repeat,
      ),
      crate::infra::queue::Decision::RepeatTrack,
    );
  }

  #[test]
  fn a_segment_failure_replaces_the_decoder_error() {
    let failure = progressive::Failure::default();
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

  #[test]
  fn a_track_without_a_full_stream_names_the_subscription() {
    let mut app = App::default();
    let err = anyhow::Error::new(NoFullStream).context("file url");
    report_locked(&mut app, QobuzStep::Stream, err);
    assert_eq!(
      app.status_message(),
      Some(crate::core::i18n::EN.status.infra.qobuz_no_full_stream)
    );
    assert!(app.status_message_is_error());
  }

  #[test]
  fn a_qobuz_listing_401_only_forgets_the_token_it_sent() {
    use crate::core::user_config::UserConfig;
    let _token_lock = TOKEN_TEST_LOCK.blocking_lock();
    let _saved = SavedToken::capture();
    const SENT: &str = "listing-401-token";
    const NEW: &str = "new-login-token";
    for (stale, replaced) in [(true, false), (true, true), (false, false), (false, true)] {
      let (tx, rx) = std::sync::mpsc::channel();
      let mut app = App::new(tx, UserConfig::new(), None);
      app.open_source_playlist_tracks("qobuz:playlist:1".into());
      let Ok(IoEvent::GetQobuzTracks(_, epoch)) = rx.try_recv() else {
        panic!("expected GetQobuzTracks");
      };
      if stale {
        app.open_source_playlist_tracks("qobuz:playlist:2".into());
      }
      app.set_status_message("Current status", 6);

      auth::set_token(Some(if replaced { NEW } else { SENT }.into()));
      finish_qobuz_tracks(
        &mut app,
        "qobuz:playlist:1",
        epoch,
        SENT,
        Err(Unauthorized.into()),
      );
      let left = auth::current_token();

      assert_eq!(left.as_deref(), replaced.then_some(NEW), "stale={stale}");
      let strings = &crate::core::i18n::EN.status.infra;
      let expected_status = match (stale, replaced) {
        (true, _) => "Current status".to_string(),
        (false, true) => strings.qobuz_operation_failed(strings.qobuz_step_tracks, "HTTP 401"),
        (false, false) => strings.qobuz_login_expired.to_string(),
      };
      assert_eq!(app.status_message(), Some(expected_status.as_str()));
      assert_eq!(app.status_message_is_error(), !stale);
      assert!(app.track_table.tracks.is_empty());
    }
  }

  #[test]
  fn generic_qobuz_track_load_failure_marks_status_as_error() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.open_source_playlist_tracks("qobuz:playlist:1".into());
    let Ok(IoEvent::GetQobuzTracks(_, epoch)) = rx.try_recv() else {
      panic!("expected GetQobuzTracks");
    };

    finish_qobuz_tracks(
      &mut app,
      "qobuz:playlist:1",
      epoch,
      "sent-token",
      Err(anyhow::anyhow!("502 Bad Gateway")),
    );

    assert!(app.track_table.tracks.is_empty());
    assert!(app.status_message().is_some());
    assert!(app.status_message_is_error());
  }

  #[test]
  fn qobuz_login_failure_marks_status_as_error() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    finish_login_error(&mut app, None, &anyhow::anyhow!("timed out"));
    let expected = crate::core::i18n::EN
      .status
      .infra
      .qobuz_login_failed("timed out");
    assert_eq!(app.status_message(), Some(expected.as_str()));
    assert!(app.status_message_is_error());
  }

  #[tokio::test]
  async fn set_error_marks_status_as_error() {
    let (tx, _rx) = channel();
    let app = Arc::new(Mutex::new(App::new(
      tx,
      UserConfig::new(),
      Some(SystemTime::now()),
    )));
    set_error(&app, "Qobuz error".into()).await;
    let app = app.lock().await;
    assert_eq!(app.status_message(), Some("Qobuz error"));
    assert!(app.status_message_is_error());
  }

  #[test]
  fn qobuz_uris_are_recognised_by_scheme() {
    assert!(is_qobuz_uri("qobuz:track:1"));
    assert!(!is_qobuz_uri("subsonic:track:1"));
  }

  /// A dead replay (expired in a rate-limit window, or superseded in flight)
  /// is swallowed here: with a Qobuz session live, this consume is what keeps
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

    assert!(route_qobuz_event(&app, &IoEvent::ReplayStartPlayback(request)).await);
    assert!(app.lock().await.pending_start_playback.is_none());
  }

  /// A live replay takes the session over: the Qobuz teardown runs and the
  /// event falls through to the network handler.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_live_replay_relinquishes_the_qobuz_session() {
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

    assert!(!route_qobuz_event(&app, &IoEvent::ReplayStartPlayback(request)).await);
  }

  #[tokio::test]
  async fn queued_qobuz_search_superseded_before_start_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut inner = App::new(tx, crate::core::user_config::UserConfig::new(), None);
    inner.state_path = Some(dir.path().join("state.yml"));
    inner.set_active_source(Source::Qobuz);
    let stale_rev = inner.source_revision();
    inner.set_active_source(Source::Spotify);
    let app = Arc::new(Mutex::new(inner));

    assert!(
      route_qobuz_event(
        &app,
        &IoEvent::GetQobuzSearchResults("miles".to_string(), stale_rev)
      )
      .await
    );
    let guard = app.lock().await;
    assert_eq!(guard.active_source, Source::Spotify);
    assert!(!guard.status_message_is_error());
    assert!(guard.search_results().tracks.is_none());
  }

  #[tokio::test]
  async fn stale_qobuz_search_setup_does_not_dispatch_login() {
    let _token_lock = TOKEN_TEST_LOCK.lock().await;
    let _saved = SavedToken::capture();
    auth::set_token(None);

    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut inner = App::new(tx, crate::core::user_config::UserConfig::new(), None);
    inner.state_path = Some(dir.path().join("state.yml"));
    inner.set_active_source(Source::Qobuz);
    let stale_rev = inner.source_revision();
    inner.set_active_source(Source::Spotify);
    let app = Arc::new(Mutex::new(inner));

    assert!(build_source(&app, WhenLoggedOut::LoginForSearch(stale_rev))
      .await
      .is_none());
    assert!(
      rx.try_recv().is_err(),
      "stale setup must not queue QobuzLogin"
    );
  }

  #[tokio::test]
  async fn stale_queued_qobuz_search_login_does_not_start_or_publish_busy() {
    let _token_lock = TOKEN_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut inner = App::new(tx, crate::core::user_config::UserConfig::new(), None);
    inner.state_path = Some(dir.path().join("state.yml"));
    inner.set_active_source(Source::Qobuz);
    let stale_rev = inner.source_revision();
    inner.set_active_source(Source::Spotify);
    let app = Arc::new(Mutex::new(inner));

    {
      LOGIN_IN_PROGRESS.store(true, Ordering::SeqCst);
      let _reset = ResetLoginInProgress;
      assert!(route_qobuz_event(&app, &IoEvent::QobuzLogin(Some(stale_rev))).await);
    }
    assert!(!LOGIN_IN_PROGRESS.load(Ordering::SeqCst));
    assert!(app.lock().await.status_message().is_none());

    assert!(route_qobuz_event(&app, &IoEvent::QobuzLogin(Some(stale_rev))).await);
    assert!(!LOGIN_IN_PROGRESS.load(Ordering::SeqCst));
    assert!(app.lock().await.status_message().is_none());
  }

  #[test]
  fn a_qobuz_search_401_only_forgets_the_token_it_sent() {
    use crate::core::user_config::UserConfig;
    let _token_lock = TOKEN_TEST_LOCK.blocking_lock();
    let _saved = SavedToken::capture();
    const SENT: &str = "search-401-token";
    const NEW: &str = "new-login-token";
    for (stale, replaced) in [(true, false), (true, true), (false, false), (false, true)] {
      let (tx, _rx) = std::sync::mpsc::channel();
      let mut app = App::new(tx, UserConfig::new(), None);
      app.set_active_source(Source::Qobuz);
      let source_rev = app.source_revision();
      if stale {
        app.set_active_source(Source::Spotify);
      }
      app.set_status_message("Current status", 6);

      auth::set_token(Some(if replaced { NEW } else { SENT }.into()));
      finish_qobuz_search(
        &mut app,
        source_rev,
        "miles",
        SENT,
        Err(Unauthorized.into()),
      );
      let left = auth::current_token();

      assert_eq!(left.as_deref(), replaced.then_some(NEW), "stale={stale}");
      let strings = &crate::core::i18n::EN.status.infra;
      let expected_status = match (stale, replaced) {
        (true, _) => "Current status".to_string(),
        (false, true) => strings.qobuz_operation_failed(strings.qobuz_step_search, "HTTP 401"),
        (false, false) => strings.qobuz_login_expired.to_string(),
      };
      assert_eq!(app.status_message(), Some(expected_status.as_str()));
      assert_eq!(app.status_message_is_error(), !stale);
    }
  }

  #[test]
  fn stale_search_login_callback_error_does_not_overwrite_status() {
    use crate::core::user_config::UserConfig;
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.set_active_source(Source::Qobuz);
    let stale_rev = app.source_revision();
    app.set_active_source(Source::Spotify);
    app.set_status_message("Current status", 6);

    finish_login_error(&mut app, Some(stale_rev), &anyhow!("timed out"));
    assert_eq!(app.status_message(), Some("Current status"));

    // Explicit login failures (`None`) remain visible regardless of source switches.
    finish_login_error(&mut app, None, &anyhow!("timed out"));
    let expected = crate::core::i18n::EN
      .status
      .infra
      .qobuz_login_failed("timed out");
    assert_eq!(app.status_message(), Some(expected.as_str()));
  }

  #[test]
  fn stale_search_login_callback_success_does_not_overwrite_status_or_fetch_playlists() {
    use crate::core::user_config::UserConfig;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx.clone(), UserConfig::new(), None);
    app.set_active_source(Source::Qobuz);
    let stale_rev = app.source_revision();
    app.set_active_source(Source::Spotify);
    app.set_status_message("Current status", 6);

    finish_login_success(&mut app, Some(stale_rev), Some(&tx));
    assert_eq!(app.status_message(), Some("Current status"));
    assert!(rx.try_recv().is_err());

    // Switching back to Qobuz while sign-in is still in flight still refreshes the sidebar.
    app.set_active_source(Source::Qobuz);
    finish_login_success(&mut app, Some(stale_rev), Some(&tx));
    assert_eq!(app.status_message(), Some("Current status"));
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQobuzPlaylists)));

    // Explicit login completions (`None`) still publish status and fetch playlists.
    app.set_active_source(Source::Spotify);
    finish_login_success(&mut app, None, Some(&tx));
    assert_eq!(
      app.status_message(),
      Some(crate::core::i18n::EN.status.infra.qobuz_logged_in)
    );
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQobuzPlaylists)));
  }
}

#[cfg(test)]
mod sync_error_localization_tests {
  use super::*;
  #[test]
  fn a_missing_sync_login_is_structured_and_keeps_the_english_diagnostic() {
    use crate::core::playlist_sync::SyncReason;
    let error = sync_token(None).unwrap_err();
    assert_eq!(error.to_string(), "Qobuz is not logged in");
    let reason = SyncReason::from_error(&error);
    assert_eq!(reason, SyncReason::QobuzNotLoggedIn);
    for strings in [
      &crate::core::i18n::EN,
      &crate::core::i18n::ZH_HANS,
      &crate::core::i18n::ZH_HANT,
    ] {
      assert_eq!(
        reason.render(strings),
        strings.status.infra.sync_qobuz_not_logged_in
      );
    }
    assert_eq!(sync_token(Some("{token}".into())).unwrap(), "{token}");
  }
}
