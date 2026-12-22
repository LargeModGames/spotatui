//! The YouTube Music sign-in: the browser window, the channels and the end of a session.

use std::sync::{Arc, Mutex as SyncMutex};

use anyhow::{Context, Result};
use tokio::sync::{oneshot, Mutex};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use ytmusic::auth::browser::{Browser, SignIn};
use ytmusic::auth::{Identity, Session};

use super::credentials;
use super::service::Request;
use crate::core::app::{App, UserInfo, YouTubeMusicAccount, YouTubeMusicChannel};
use crate::core::source::Source;

/// The id of the signed-in account in `user`, and the owner of its playlists.
pub const OWNER: &str = "ytmusic:me";

/// Time for a password, a second factor and a channel choice.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Time for the browser to close at the end of the process.
const STOP_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The way to close the open sign-in window.
#[derive(Default)]
pub struct SignInSlot {
  stop: SyncMutex<Option<oneshot::Sender<()>>>,
  /// Held until the browser and its profile are gone: all sign-ins share the profile.
  turn: Mutex<()>,
}

impl SignInSlot {
  /// `None` when a window is open already.
  fn open(&self) -> Option<oneshot::Receiver<()>> {
    let mut slot = self.lock();
    if slot.as_ref().is_some_and(|sender| !sender.is_closed()) {
      return None;
    }
    let (sender, receiver) = oneshot::channel();
    *slot = Some(sender);
    Some(receiver)
  }

  fn cancel(&self) {
    if let Some(sender) = self.lock().take() {
      let _ = sender.send(());
    }
  }

  /// Ends the sign-in whose receiver is dropped. `false` when it was cancelled.
  fn finish(&self) -> bool {
    self.lock().take_if(|sender| sender.is_closed()).is_some()
  }

  fn lock(&self) -> std::sync::MutexGuard<'_, Option<oneshot::Sender<()>>> {
    self
      .stop
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }
}

/// Whether a sign-in is stored. It makes no call.
pub fn is_signed_in() -> bool {
  crate::core::paths::ytmusic_credentials_path()
    .is_some_and(|path| credentials::read(&path).session.is_some())
}

/// Shows the stored sign-in before the first frame. It makes no call.
pub fn restore(app: &mut App) {
  if is_signed_in() {
    let mut account = app.youtube_music_account().clone();
    account.signed_in = true;
    app.set_youtube_music_account(account);
  }
}

/// Opens the sign-in page in a separate browser window and takes over the session.
pub async fn sign_in(request: &Request) -> Result<()> {
  #[cfg(not(test))]
  let window = |cancelled| browser_session(&request.app, cancelled);
  // No test opens a browser.
  #[cfg(test)]
  let window = |_| async { Ok(Some(super::testing::session())) };
  sign_in_through(request, window).await
}

/// `signing_in` of the account is what the user wants now: it falls with the key
/// press, before the cancel arrives here.
async fn sign_in_through<Window>(
  request: &Request,
  open_window: impl FnOnce(oneshot::Receiver<()>) -> Window,
) -> Result<()>
where
  Window: std::future::Future<Output = Result<Option<Session>>>,
{
  let slot = &request.service.sign_in;
  let Some(mut cancelled) = slot.open() else {
    let mut app = request.app.lock().await;
    let message = app.strings().status.infra.ytmusic_sign_in_busy;
    app.set_status_message(message, 6);
    return Ok(());
  };
  let turn = slot.turn.lock().await;
  let wanted = request.app.lock().await.youtube_music_account().signing_in;
  let result = if wanted && cancelled.try_recv().is_err() {
    open_window(cancelled).await
  } else {
    drop(cancelled);
    Ok(None)
  };
  drop(turn);
  let _account_turn = request.service.turn().await;
  let mut app = request.app.lock().await;
  let mut account = app.youtube_music_account().clone();
  let finished = slot.finish();
  if !finished && account.signing_in {
    // The next sign-in waits for its turn and shows its own state.
    if let Err(e) = result {
      log::warn!("[ytmusic] cancelled sign-in: {e:#}");
    }
    return Ok(());
  }
  let wanted = std::mem::take(&mut account.signing_in);
  app.set_youtube_music_account(account);
  match result {
    Ok(Some(session)) if wanted => {
      let request = Request::new(&request.app, &request.service);
      drop(app);
      let result = switch_to(&request, session).await;
      // A sign-out in the meantime has shown its own message.
      if let Some(e) = result.err().filter(|_| request.is_current()) {
        show_sign_in_error(&mut *request.app.lock().await, &e);
      }
    }
    Ok(_) => {
      let message = app.strings().status.infra.ytmusic_sign_in_cancelled;
      app.set_status_message(message, 6);
    }
    Err(e) => show_sign_in_error(&mut app, &e),
  }
  Ok(())
}

pub fn cancel_sign_in(request: &Request) {
  request.service.sign_in.cancel();
}

/// Stops an open sign-in before the process ends, and waits until its browser profile is gone.
pub async fn stop_sign_in(app: &Arc<Mutex<App>>) {
  let service = {
    let mut app = app.lock().await;
    let mut account = app.youtube_music_account().clone();
    account.signing_in = false;
    app.set_youtube_music_account(account);
    app.youtube_music()
  };
  let Some(service) = service else { return };
  service.sign_in.cancel();
  if tokio::time::timeout(STOP_LIMIT, service.sign_in.turn.lock())
    .await
    .is_err()
  {
    log::warn!("[ytmusic] the sign-in window did not close in time");
  }
}

/// Removes the browser profile that a crash left behind. It can hold a live Google login.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn remove_leftover_profile() {
  let folder = crate::core::paths::ytmusic_sign_in_dir().filter(|folder| folder.exists());
  let Some(folder) = folder else { return };
  if let Err(e) = remove_leftover_in(&folder).await {
    log::warn!("[ytmusic] cannot remove an old sign-in profile: {e:#}");
  }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn remove_leftover_in(folder: &std::path::Path) -> Result<()> {
  let lock = profile_lock(folder)?;
  // Another spotatui can have its sign-in open.
  if lock.try_lock().is_ok() {
    ytmusic::auth::browser::remove_leftover_profile(folder).await?;
  }
  Ok(())
}

/// The file that a sign-in locks as long as its browser profile in `folder` lives.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn profile_lock(folder: &std::path::Path) -> Result<std::fs::File> {
  std::fs::OpenOptions::new()
    .write(true)
    .create(true)
    .truncate(false)
    .open(folder.join("lock"))
    .context("opening the lock of the sign-in")
}

/// A phone has no browser that gives its cookies: its app calls [`sign_in_with_cookies`].
#[cfg(any(target_os = "android", target_os = "ios"))]
async fn browser_session(
  app: &Arc<Mutex<App>>,
  _cancelled: oneshot::Receiver<()>,
) -> Result<Option<Session>> {
  anyhow::bail!(app.lock().await.strings().status.infra.ytmusic_no_browser)
}

/// `None` when the user stopped the sign-in in the app.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg_attr(test, allow(dead_code))]
async fn browser_session(
  app: &Arc<Mutex<App>>,
  cancelled: oneshot::Receiver<()>,
) -> Result<Option<Session>> {
  let browser = Browser::installed().into_iter().next();
  let folder = crate::core::paths::ytmusic_sign_in_dir().context("no state directory")?;
  let Some(browser) = browser else {
    let message = app.lock().await.strings().status.infra.ytmusic_no_browser;
    anyhow::bail!(message);
  };
  crate::core::paths::ensure_private_dir(&folder)?;
  let lock = profile_lock(&folder)?;
  match lock.try_lock() {
    Ok(()) => {}
    Err(std::fs::TryLockError::WouldBlock) => {
      anyhow::bail!(app.lock().await.strings().status.infra.ytmusic_sign_in_busy)
    }
    Err(e) => log::warn!("[ytmusic] the sign-in runs without its lock: {e}"),
  }
  let mut window: SignIn = browser.sign_in(&folder).await?;
  {
    let mut app = app.lock().await;
    let message = app
      .strings()
      .status
      .infra
      .ytmusic_sign_in_open(browser.name());
    app.set_status_message(message, 30);
  }
  let done = tokio::select! {
    result = tokio::time::timeout(SIGN_IN_TIMEOUT, window.wait()) => result.is_ok(),
    _ = cancelled => false,
  };
  if !done {
    window.cancel().await?;
    return Ok(None);
  }
  Ok(Some(window.finish().await?))
}

/// Signs in with the text of the `Cookie` header that a web view of a phone app
/// sends to music.youtube.com. No error holds a part of it. [`cancel_sign_in`]
/// ends it with an error until the server accepted the session.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub async fn sign_in_with_cookies(
  app: &Arc<Mutex<App>>,
  cookies: &str,
  user_agent: Option<String>,
) -> Result<()> {
  let mut session = Session::from_cookie_header(cookies)?;
  if let Some(user_agent) = user_agent {
    session = session.with_user_agent(user_agent);
  }
  let service = super::service(app)
    .await
    .context("YouTube Music did not start")?;
  let stopped = service
    .sign_in
    .open()
    .context("a sign-in is already open")?;
  let _turn = service.turn().await;
  let request = Request::new(app, &service);
  let (request, account) = take_over(&request, session, stopped).await?;
  // The page of the phone closes now, and the channels can take a while.
  tokio::spawn(async move { load_account(&request, &account).await });
  Ok(())
}

/// Uses `session` after the server accepted it, and stores it. The caller has the turn.
async fn switch_to(request: &Request, session: Session) -> Result<()> {
  let (request, account) = take_over(request, session, std::future::pending::<()>()).await?;
  load_account(&request, &account).await;
  Ok(())
}

/// Asks the server whose `session` this is, and starts an empty library for it.
/// The client and the file keep their old session when the server refuses, or when
/// `stopped` or an account change after `request` comes first.
async fn take_over(
  request: &Request,
  session: Session,
  stopped: impl std::future::Future,
) -> Result<(Request, ytmusic::Account)> {
  let trial = request.client().guest();
  trial.set_session(Some(session));
  let account = tokio::select! {
    biased;
    _ = stopped => anyhow::bail!("the sign-in was stopped"),
    account = trial.account() => account?,
  };
  let service = &request.service;
  let mut app = request.app.lock().await;
  if !request.is_current() {
    anyhow::bail!("the account changed in the meantime");
  }
  service.client().set_session(trial.session());
  service.new_account();
  let request = Request::new(&request.app, service);
  app.clear_youtube_music_library();
  let mut state = app.youtube_music_account().clone();
  state.signed_in = true;
  app.set_youtube_music_account(state);
  let message = app.strings().status.infra.ytmusic_signed_in(&account.name);
  app.set_status_message(message, 6);
  drop(app);
  service.store_session().await;
  Ok((request, account))
}

async fn load_account(request: &Request, account: &ytmusic::Account) {
  show_user(request, account).await;
  load_channels(request).await;
  reload(&request.app).await;
}

pub async fn sign_out(request: &Request) -> Result<()> {
  request.service.sign_in.cancel();
  forget_session(request).await;
  let stored = request.service.store_sign_out().await;
  #[cfg(not(any(target_os = "android", target_os = "ios")))]
  remove_leftover_profile().await;
  let mut app = request.app.lock().await;
  let strings = &app.strings().status.infra;
  match stored {
    Ok(()) => {
      let message = strings.ytmusic_signed_out;
      app.set_status_message(message, 6);
    }
    Err(e) => {
      log::warn!("[ytmusic] sign-out: {e:#}");
      let message = strings.ytmusic_sign_out_failed(&format!("{e:#}"));
      app.set_error_status_message(message, 10);
    }
  }
  Ok(())
}

/// Acts for another channel of the same sign-in. `None` is the login itself.
pub async fn use_channel(request: &Request, id: Option<String>) -> Result<()> {
  // A running change can still get new cookies.
  let _turn = request.service.turn().await;
  let request = Request::new(&request.app, &request.service);
  let session = request.client().session().context("no session")?;
  let identity = Identity {
    auth_user: session.identity().auth_user,
    page_id: id,
  };
  if *session.identity() == identity {
    return Ok(());
  }
  switch_to(&request, session.with_identity(identity)).await
}

/// The account of the library: its name, and its channels for the switch.
pub async fn user(request: &Request) -> Result<()> {
  if !request.client().is_signed_in() {
    return Ok(());
  }
  let account = request.client().account().await?;
  show_user(request, &account).await;
  load_channels(request).await;
  Ok(())
}

async fn show_user(request: &Request, account: &ytmusic::Account) {
  if let Some(mut app) = request.library().await {
    *app.user_mut() = Some(UserInfo {
      id: OWNER.to_string(),
      display_name: Some(account.name.clone()),
      country: None,
    });
  }
}

async fn load_channels(request: &Request) {
  let choices = match request.client().accounts().await {
    Ok(choices) => choices,
    Err(e) => {
      log::warn!("[ytmusic] channels: {e}");
      return;
    }
  };
  let current = request.client().session().map(|s| s.identity().clone());
  let channels = choices
    .into_iter()
    .map(|choice| YouTubeMusicChannel {
      selected: current.as_ref() == Some(&choice.identity),
      id: choice.identity.page_id,
      name: choice.account.name,
      handle: choice.account.handle,
      image_url: super::map::cover(&choice.account.photo),
    })
    .collect();
  if let Some(mut app) = request.library().await {
    let mut state = app.youtube_music_account().clone();
    state.channels = channels;
    app.set_youtube_music_account(state);
  }
}

/// The server refused the session. One more call decides, because a single
/// refused change does not prove a sign-out. The file stays for the next start.
pub async fn check_session(request: &Request) {
  // A running sign-in replaces the session that this request used.
  let _turn = request.service.turn().await;
  if !request.is_current() || !request.client().is_signed_in() {
    return;
  }
  match request.client().account().await {
    Err(e) if e.needs_sign_in() => {
      forget_session(request).await;
      let mut app = request.app.lock().await;
      let message = app.strings().status.infra.ytmusic_session_ended;
      app.set_error_status_message(message, 10);
    }
    _ => {}
  }
}

/// It holds the app from the first step on, so that no sign-in ends in between.
async fn forget_session(request: &Request) {
  let mut app = request.app.lock().await;
  request.client().set_session(None);
  request.service.new_account();
  app.clear_youtube_music_library();
  let signing_in = app.youtube_music_account().signing_in;
  app.set_youtube_music_account(YouTubeMusicAccount {
    signing_in,
    ..Default::default()
  });
}

/// Loads what the sidebar and the home page of the shown library need.
async fn reload(app: &Arc<Mutex<App>>) {
  let mut app = app.lock().await;
  if app.active_source == Source::YouTubeMusic {
    app.load_source_sidebar(Source::YouTubeMusic);
  }
}

fn show_sign_in_error(app: &mut App, error: &anyhow::Error) {
  log::warn!("[ytmusic] sign-in: {error:#}");
  let message = app
    .strings()
    .status
    .infra
    .ytmusic_sign_in_failed(&format!("{error:#}"));
  app.set_error_status_message(message, 10);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::{ActiveBlock, DialogContext, RouteId, YouTubeMusicRequest};
  use crate::core::test_helpers::playlist_info;
  use crate::infra::network::IoEvent;
  use crate::infra::ytmusic::dispatch::answer_now;
  use crate::infra::ytmusic::testing::{account_menu, session, Answer, Mock, SILENT};
  use serde_json::{json, Value};
  use std::sync::atomic::{AtomicBool, Ordering};

  const COOKIES: &str = "SAPISID=invented; LOGIN_INFO=invented";
  const LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

  fn channels() -> Value {
    let item = |name: &str, tokens: Value| {
      json!({ "accountItem": {
        "accountName": { "runs": [{ "text": name }] },
        "hasChannel": true,
        "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": tokens } },
      } })
    };
    json!({ "actions": [{ "getMultiPageMenuAction": { "menu": { "multiPageMenuRenderer": {
      "sections": [{ "accountSectionListRenderer": { "contents": [{ "accountItemSectionRenderer": {
        "contents": [
          item("Ann", json!([{ "accountStateToken": {} }])),
          item("Ann Band", json!([{ "pageIdToken": { "pageId": "1001" } }])),
        ]
      } }] } }]
    } } } }] })
  }

  fn service(endpoint: &str, _body: &Value) -> Answer {
    match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      "account/accounts_list" => Ok(channels()),
      _ => Err(400),
    }
  }

  fn status(app: &App) -> &str {
    app.status_message().unwrap_or_default()
  }

  #[tokio::test]
  async fn a_new_session_shows_the_account_and_its_channels() {
    let mock = Mock::guest(service).await;
    switch_to(&mock.request(), session()).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(status(&app), "YouTube Music: signed in as Ann");
    let user = app.user().as_ref().unwrap();
    assert_eq!(
      (user.id.as_str(), user.display_name.as_deref()),
      (OWNER, Some("Ann"))
    );
    let account = app.youtube_music_account();
    assert!(account.signed_in);
    let channels: Vec<_> = account
      .channels
      .iter()
      .map(|c| (c.name.as_str(), c.id.as_deref(), c.selected))
      .collect();
    assert_eq!(
      channels,
      [("Ann", None, true), ("Ann Band", Some("1001"), false)]
    );
  }

  /// Sends one account request as the app does, with its dialog open.
  async fn ask(mock: &Mock, request: YouTubeMusicRequest) {
    let mut app = mock.app.lock().await;
    let dialog = ActiveBlock::Dialog(DialogContext::YouTubeMusicSignIn);
    app.push_navigation_stack(RouteId::Dialog, dialog);
    app.request_youtube_music(request);
  }

  #[tokio::test]
  async fn a_cancel_while_the_browser_closes_drops_the_session() {
    for cancel_arrived in [true, false] {
      let mock = Mock::guest(service).await;
      ask(&mock, YouTubeMusicRequest::SignIn).await;
      let window = |cancelled| async {
        let _open = cancelled;
        ask(&mock, YouTubeMusicRequest::CancelSignIn).await;
        if cancel_arrived {
          cancel_sign_in(&mock.request());
        }
        Ok(Some(session()))
      };
      sign_in_through(&mock.request(), window).await.unwrap();

      assert!(!mock.service.client().is_signed_in(), "{cancel_arrived}");
      assert!(mock.requests().is_empty());
      let app = mock.app.lock().await;
      assert_eq!(*app.youtube_music_account(), Default::default());
      assert_eq!(status(&app), "YouTube Music: the sign-in was stopped");
    }
  }

  #[tokio::test]
  async fn a_sign_in_after_a_cancel_waits_for_the_old_browser_and_keeps_its_dialog() {
    let mock = Mock::guest(service).await;
    ask(&mock, YouTubeMusicRequest::SignIn).await;
    let old_browser = AtomicBool::new(false);
    let (close, closed) = oneshot::channel::<()>();
    let request = mock.request();
    let first = sign_in_through(&request, |cancelled| async {
      old_browser.store(true, Ordering::SeqCst);
      cancelled.await.unwrap();
      closed.await.unwrap();
      old_browser.store(false, Ordering::SeqCst);
      Ok(None)
    });
    let user = async {
      ask(&mock, YouTubeMusicRequest::CancelSignIn).await;
      cancel_sign_in(&mock.request());
      ask(&mock, YouTubeMusicRequest::SignIn).await;
      let request = mock.request();
      let mut second = Box::pin(sign_in_through(&request, |cancelled| async {
        let _open = cancelled;
        assert!(!old_browser.load(Ordering::SeqCst));
        let app = mock.app.lock().await;
        assert!(app.youtube_music_account().signing_in);
        assert_eq!(app.get_current_route().id, RouteId::Dialog);
        assert_eq!(status(&app), "");
        Ok(Some(session()))
      }));
      let wait = tokio::time::timeout(std::time::Duration::from_millis(50), &mut second);
      assert!(wait.await.is_err());
      close.send(()).unwrap();
      second.await
    };
    let (first, second) = tokio::join!(first, user);
    first.unwrap();
    second.unwrap();
    let app = mock.app.lock().await;
    assert!(app.youtube_music_account().signed_in);
    assert_ne!(app.get_current_route().id, RouteId::Dialog);
  }

  #[tokio::test]
  async fn a_sign_in_that_was_cancelled_before_its_turn_opens_no_browser() {
    let mock = Mock::guest(service).await;
    ask(&mock, YouTubeMusicRequest::SignIn).await;
    ask(&mock, YouTubeMusicRequest::CancelSignIn).await;
    let opened = AtomicBool::new(false);
    let window = |_| async {
      opened.store(true, Ordering::SeqCst);
      Ok(None)
    };
    sign_in_through(&mock.request(), window).await.unwrap();
    assert!(!opened.into_inner());
    assert!(!mock.app.lock().await.youtube_music_account().signing_in);
  }

  #[tokio::test]
  async fn the_cookies_of_a_web_view_sign_in_before_the_channels_load() {
    let mock = Mock::guest(|endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      _ => Err(SILENT),
    })
    .await;
    let sign_in = sign_in_with_cookies(&mock.app, COOKIES, Some("WebView/1".to_string()));
    tokio::time::timeout(LIMIT, sign_in).await.unwrap().unwrap();
    let expected = session().with_user_agent("WebView/1");
    assert!(mock.service.client().session() == Some(expected));
    assert!(mock.app.lock().await.youtube_music_account().signed_in);
  }

  #[tokio::test]
  async fn a_web_view_sign_in_that_the_user_stops_leaves_no_session() {
    let mock = Mock::guest(|_, _| Err(SILENT)).await;
    let sign_in = tokio::time::timeout(LIMIT, sign_in_with_cookies(&mock.app, COOKIES, None));
    let stop = async {
      while mock.requests().is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
      }
      assert!(mock.stored_session().await.is_none());
      cancel_sign_in(&mock.request());
    };
    let (result, ()) = tokio::join!(sign_in, stop);
    assert!(result.expect("the stop ends the call").is_err());
    assert!(!mock.service.client().is_signed_in());
    assert!(mock.stored_session().await.is_none());
    assert!(!mock.app.lock().await.youtube_music_account().signed_in);
  }

  #[tokio::test]
  async fn cookies_without_a_sign_in_make_no_call_and_stay_out_of_the_error() {
    let mock = Mock::guest(service).await;
    let result = sign_in_with_cookies(&mock.app, "SID=private-value", None).await;
    let error = format!("{:#}", result.unwrap_err());
    assert!(!error.contains("private-value"), "{error}");
    assert!(mock.requests().is_empty());
    assert!(!mock.app.lock().await.youtube_music_account().signed_in);
  }

  #[tokio::test]
  async fn a_session_that_the_server_refuses_keeps_the_old_one() {
    let mock = Mock::signed_in(|_, _| Err(401)).await;
    let other = session().with_user_agent("other");
    assert!(switch_to(&mock.request(), other).await.is_err());
    assert!(mock.service.client().session() == Some(session()));
    assert!(mock.stored_session().await == Some(session()));
    assert!(mock.app.lock().await.youtube_music_account().signed_in);
  }

  #[tokio::test]
  async fn another_channel_starts_with_an_empty_library() {
    let mock = Mock::signed_in(service).await;
    let old = mock.request();
    *old.library().await.unwrap().all_playlists_mut() =
      vec![playlist_info("ytmusic:playlist:PL1", "Old", OWNER, false)];

    let id = Some("1001".to_string());
    let change = IoEvent::YtMusicAccount(YouTubeMusicRequest::UseChannel { id: id.clone() });
    answer_now(&mock.app, change).await;

    assert!(
      old.library().await.is_none(),
      "a late answer has no library"
    );
    assert_eq!(
      mock.service.client().session().unwrap().identity().page_id,
      id
    );
    let app = mock.app.lock().await;
    assert!(app.all_playlists().is_empty());
    let selected = app
      .youtube_music_account()
      .channels
      .iter()
      .find(|c| c.selected);
    assert_eq!(selected.and_then(|c| c.id.clone()), id);
  }

  #[tokio::test]
  async fn a_sign_out_forgets_the_session_and_the_library() {
    let mock = Mock::signed_in(service).await;
    let sign_out = IoEvent::YtMusicAccount(YouTubeMusicRequest::SignOut);
    answer_now(&mock.app, sign_out).await;
    assert!(!mock.service.client().is_signed_in());
    let app = mock.app.lock().await;
    assert_eq!(*app.youtube_music_account(), Default::default());
    assert!(app.user().is_none());
    assert_eq!(status(&app), "YouTube Music: signed out");
  }

  /// Runs `change` until it asked the server. It has no answer yet.
  async fn until_asked(mock: &Mock, change: &mut (impl std::future::Future + Unpin)) {
    let asked = async {
      while mock.requests().is_empty() {
        tokio::task::yield_now().await;
      }
    };
    tokio::select! {
      biased;
      () = asked => {}
      _ = change => panic!("the change made no call"),
    }
  }

  async fn assert_signed_out(mock: &Mock) {
    assert!(mock.stored_session().await.is_none());
    assert!(!mock.service.client().is_signed_in());
    let app = mock.app.lock().await;
    assert_eq!(*app.youtube_music_account(), Default::default());
    assert_eq!(status(&app), "YouTube Music: signed out");
  }

  #[tokio::test]
  async fn a_sign_out_during_a_channel_switch_wins() {
    for answer in [Err(401), Ok(account_menu("Ann"))] {
      let mock = Mock::signed_in(move |_, _| answer.clone()).await;
      let request = mock.request();
      let mut switch = Box::pin(use_channel(&request, Some("1001".to_string())));
      until_asked(&mock, &mut switch).await;
      sign_out(&mock.request()).await.unwrap();
      let _ = switch.await;
      assert_signed_out(&mock).await;
    }
  }

  #[tokio::test]
  async fn the_end_of_the_app_waits_until_the_window_is_closed() {
    for cancelled_before in [false, true] {
      let mock = Mock::guest(service).await;
      ask(&mock, YouTubeMusicRequest::SignIn).await;
      let closed = AtomicBool::new(false);
      let window = |cancelled: oneshot::Receiver<()>| async {
        if cancelled_before {
          ask(&mock, YouTubeMusicRequest::CancelSignIn).await;
        } else {
          let _ = cancelled.await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        closed.store(true, Ordering::SeqCst);
        Ok(None)
      };
      let request = mock.request();
      let quit = async {
        tokio::task::yield_now().await;
        stop_sign_in(&mock.app).await;
        assert!(closed.load(Ordering::SeqCst), "{cancelled_before}");
      };
      let (result, ()) = tokio::join!(sign_in_through(&request, window), quit);
      result.unwrap();
      assert!(!mock.app.lock().await.youtube_music_account().signing_in);
    }
  }

  #[tokio::test]
  async fn a_leftover_profile_is_removed_only_when_no_sign_in_is_open() {
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("ytmusic-sign-in");
    std::fs::create_dir(&profile).unwrap();
    let open_sign_in = profile_lock(folder.path()).unwrap();
    open_sign_in.lock().unwrap();
    remove_leftover_in(folder.path()).await.unwrap();
    assert!(profile.exists());
    // A forked child can keep the file open for a short time.
    open_sign_in.unlock().unwrap();
    remove_leftover_in(folder.path()).await.unwrap();
    assert!(!profile.exists());
  }

  #[tokio::test]
  async fn a_sign_out_during_a_sign_in_wins() {
    for answer in [Err(401), Ok(account_menu("Ann"))] {
      let mock = Mock::guest(move |_, _| answer.clone()).await;
      ask(&mock, YouTubeMusicRequest::SignIn).await;
      let request = mock.request();
      let window = |_| async { Ok(Some(session())) };
      let mut sign_in = Box::pin(sign_in_through(&request, window));
      until_asked(&mock, &mut sign_in).await;
      ask(&mock, YouTubeMusicRequest::SignOut).await;
      sign_out(&mock.request()).await.unwrap();
      sign_in.await.unwrap();
      assert_signed_out(&mock).await;
    }
  }

  #[tokio::test]
  async fn a_new_session_keeps_the_cookies_that_the_server_rotated() {
    let mock = Mock::guest(|endpoint, _| match endpoint {
      "account/account_menu" => {
        let mut answer = account_menu("Ann");
        answer["setCookie"] = json!("SIDCC=rotated; Domain=.youtube.com; Path=/");
        Ok(answer)
      }
      _ => Err(400),
    })
    .await;
    sign_in_with_cookies(&mock.app, COOKIES, None)
      .await
      .unwrap();
    let live = mock.service.client().session().unwrap();
    assert!(serde_json::to_string(&live).unwrap().contains("rotated"));
    assert!(mock.stored_session().await == Some(live));
  }

  #[tokio::test]
  async fn a_sign_out_removes_a_session_file_that_it_cannot_write() {
    let mock = Mock::signed_in(service).await;
    let lock = mock.session_file.with_extension("lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    assert!(mock.stored_session().await.is_some());
    sign_out(&mock.request()).await.unwrap();
    assert_signed_out(&mock).await;
    assert!(!mock.session_file.exists());
  }

  #[tokio::test]
  async fn a_dead_session_ends_after_a_second_refusal() {
    let mock = Mock::signed_in(|_, _| Err(401)).await;
    answer_now(&mock.app, IoEvent::GetUser).await;
    assert!(!mock.service.client().is_signed_in());
    let app = mock.app.lock().await;
    assert!(!app.youtube_music_account().signed_in);
    assert!(app.status_message_is_error());
    assert_eq!(
      status(&app),
      "YouTube Music: the sign-in ended. Sign in again"
    );
    assert!(!app.is_loading);
  }

  #[tokio::test]
  async fn a_dead_session_does_not_stop_the_sign_in_that_runs() {
    let mock = Mock::signed_in(|_, _| Err(401)).await;
    ask(&mock, YouTubeMusicRequest::SignIn).await;
    check_session(&mock.request()).await;
    let app = mock.app.lock().await;
    assert!(!app.youtube_music_account().signed_in);
    assert!(app.youtube_music_account().signing_in);
  }

  #[tokio::test]
  async fn the_end_of_the_old_session_does_not_drop_a_new_sign_in() {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let mock = Mock::signed_in(move |_, _| match calls.fetch_add(1, Ordering::SeqCst) {
      0 => Ok(account_menu("Ann")),
      _ => Err(401),
    })
    .await;
    ask(&mock, YouTubeMusicRequest::SignIn).await;
    let request = mock.request();
    let window = |_| async { Ok(Some(session().with_user_agent("new"))) };
    let mut sign_in = Box::pin(sign_in_through(&request, window));
    until_asked(&mock, &mut sign_in).await;
    let check = check_session(&request);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(100), check).await;
    sign_in.await.unwrap();
    let new = session().with_user_agent("new");
    assert!(mock.service.client().session() == Some(new));
    assert!(mock.app.lock().await.youtube_music_account().signed_in);
  }

  #[tokio::test]
  async fn one_refused_request_does_not_end_a_live_session() {
    let mock = Mock::signed_in(|endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      _ => Err(401),
    })
    .await;
    check_session(&mock.request()).await;
    assert!(mock.service.client().is_signed_in());
  }
}
