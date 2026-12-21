//! The YouTube Music sign-in: the browser window, the channels and the end of a session.

use std::sync::{Arc, Mutex as SyncMutex};

use anyhow::{Context, Result};
use tokio::sync::{oneshot, Mutex};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use ytmusic::auth::browser::{Browser, SignIn};
use ytmusic::auth::{Identity, Session};

use super::credentials;
use super::service::{Request, Service};
use crate::core::app::{App, UserInfo, YouTubeMusicAccount, YouTubeMusicChannel};
use crate::core::source::Source;

/// The id of the signed-in account in `user`, and the owner of its playlists.
pub const OWNER: &str = "ytmusic:me";

/// Time for a password, a second factor and a channel choice.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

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
  sign_in_through(request, |cancelled| {
    browser_session(&request.app, cancelled)
  })
  .await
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
  let _turn = slot.turn.lock().await;
  let wanted = request.app.lock().await.youtube_music_account().signing_in;
  let result = if wanted && cancelled.try_recv().is_err() {
    open_window(cancelled).await
  } else {
    drop(cancelled);
    Ok(None)
  };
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
      drop(app);
      if let Err(e) = adopt(&request.app, &request.service, session).await {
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
  let account = try_session(&service, session, stopped).await?;
  let request = take_over(app, &service, &account).await;
  // The page of the phone closes now, and the channels can take a while.
  tokio::spawn(async move { load_account(&request, &account).await });
  Ok(())
}

/// Uses `session` after the server accepted it, and stores it.
pub async fn adopt(app: &Arc<Mutex<App>>, service: &Arc<Service>, session: Session) -> Result<()> {
  let _turn = service.turn().await;
  switch_to(app, service, session).await
}

/// The work of [`adopt`], for a caller that has the turn.
async fn switch_to(app: &Arc<Mutex<App>>, service: &Arc<Service>, session: Session) -> Result<()> {
  let account = try_session(service, session, std::future::pending::<()>()).await?;
  let request = take_over(app, service, &account).await;
  load_account(&request, &account).await;
  Ok(())
}

/// Asks the server whose `session` this is. The client keeps its old session
/// when the server refuses, or when `stopped` comes first.
async fn try_session(
  service: &Service,
  session: Session,
  stopped: impl std::future::Future,
) -> Result<ytmusic::Account> {
  let previous = service.client().session();
  service.client().set_session(Some(session));
  let account = tokio::select! {
    account = service.client().account() => account.map_err(anyhow::Error::from),
    _ = stopped => Err(anyhow::anyhow!("the sign-in was stopped")),
  };
  if account.is_err() {
    service.client().set_session(previous);
  }
  account
}

/// Stores the accepted session and starts an empty library for it. It makes no call.
async fn take_over(
  app: &Arc<Mutex<App>>,
  service: &Arc<Service>,
  account: &ytmusic::Account,
) -> Request {
  service.new_account();
  service.store_session().await;
  let request = Request::new(app, service);
  let mut app = app.lock().await;
  app.clear_youtube_music_library();
  let mut state = app.youtube_music_account().clone();
  state.signed_in = true;
  app.set_youtube_music_account(state);
  let message = app.strings().status.infra.ytmusic_signed_in(&account.name);
  app.set_status_message(message, 6);
  request
}

async fn load_account(request: &Request, account: &ytmusic::Account) {
  show_user(request, account).await;
  load_channels(request).await;
  reload(&request.app).await;
}

pub async fn sign_out(request: &Request) -> Result<()> {
  request.service.sign_in.cancel();
  forget_session(request).await;
  request.service.store_session().await;
  let mut app = request.app.lock().await;
  let message = app.strings().status.infra.ytmusic_signed_out;
  app.set_status_message(message, 6);
  Ok(())
}

/// Acts for another channel of the same sign-in. `None` is the login itself.
pub async fn use_channel(request: &Request, id: Option<String>) -> Result<()> {
  // A running change can still get new cookies.
  let _turn = request.service.turn().await;
  let session = request.client().session().context("no session")?;
  let identity = Identity {
    auth_user: session.identity().auth_user,
    page_id: id,
  };
  if *session.identity() == identity {
    return Ok(());
  }
  switch_to(
    &request.app,
    &request.service,
    session.with_identity(identity),
  )
  .await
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

async fn forget_session(request: &Request) {
  request.client().set_session(None);
  request.service.new_account();
  let mut app = request.app.lock().await;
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
    adopt(&mock.app, &mock.service, session()).await.unwrap();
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
      cancel_sign_in(&mock.request());
    };
    let (result, ()) = tokio::join!(sign_in, stop);
    assert!(result.expect("the stop ends the call").is_err());
    assert!(!mock.service.client().is_signed_in());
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
    assert!(adopt(&mock.app, &mock.service, other).await.is_err());
    assert!(mock.service.client().session() == Some(session()));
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
