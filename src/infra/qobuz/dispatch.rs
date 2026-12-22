//! Qobuz browse/search/login routing.
//!
//! The seam that keeps the Spotify [`Network`](crate::infra::network)
//! Spotify-only: [`route_qobuz_event`] is called from the runtime IoEvent pump
//! after the Subsonic dispatch. A browse, search, or login request is handled
//! here and consumed; anything else falls through. The playback of a `qobuz:`
//! URI is in `crate::infra::progressive_playback`.
//!
//! Failures are status messages (never `handle_error`): the CLI never reaches
//! this router, so no exit signal is lost. A 401 clears the in-memory token so
//! the next browse re-runs the browser login.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::sync::Mutex;

use super::auth::{self, QobuzBundleCache};
use super::{NoFullStream, QobuzSource, Unauthorized};
use crate::core::app::{App, TrackTableContext};
use crate::core::source::{MediaSource, Searcher, Source};
use crate::core::state::PersistedRuntimeState;
use crate::infra::network::IoEvent;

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

/// [`constants`], or the saved ones when Qobuz does not answer: the call that
/// needs them reports the lost network itself.
async fn constants_or_saved(
  app: &Arc<Mutex<App>>,
  resolved: Result<QobuzBundleCache>,
) -> Result<QobuzBundleCache> {
  let Err(e) = resolved else {
    return resolved;
  };
  log::warn!("[qobuz] web player constants: {e:#}");
  cached_bundle(app).await.ok_or(e)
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
  match constants_or_saved(app, constants(app).await).await {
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
/// Report a track that did not play.
pub(crate) fn report_stream_error(app: &mut App, err: anyhow::Error) {
  report_locked(app, QobuzStep::Stream, err);
}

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

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::user_config::UserConfig;
  use anyhow::anyhow;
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
  async fn the_saved_constants_do_when_qobuz_does_not_answer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let mut app = App::default();
    app.state_path = Some(path.clone());
    let app = Arc::new(Mutex::new(app));
    let offline = || Err(anyhow!("login page request"));
    assert!(constants_or_saved(&app, offline()).await.is_err());

    let saved = QobuzBundleCache {
      bundle_version: "1.0.0".to_string(),
      app_id: "1".to_string(),
      app_secret: "s".to_string(),
      oauth_key: "k".to_string(),
    };
    let state = PersistedRuntimeState::qobuz_bundle_cache(saved.clone());
    crate::core::state::save(&path, &state).unwrap();
    assert_eq!(constants_or_saved(&app, offline()).await.unwrap(), saved);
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
