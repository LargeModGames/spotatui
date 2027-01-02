//! The Spotify session: a librespot session with no player, connected on first
//! use from the cached login.

use super::credentials::{
  clear_cached_streaming_credentials, get_default_cache_path, streaming_proxy_from_env,
};
use super::player::Observer;
use anyhow::Result;
use librespot_core::{
  authentication::Credentials, cache::Cache, config::SessionConfig, session::Session,
};
use log::{info, warn};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OnceCell};

/// Generous: each lookup behind a dead first nameserver waits the resolver's
/// 5 s timeout, and the connect makes several of them. Stays below the 40 s
/// `SPOTIFY_REQUEST_DEADLINE` in `infra/network/requests.rs`, which drops a
/// connect that a routed call started.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(35);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(30);
/// The account type arrives in a packet right after the login.
const PRODUCT_INFO_WAIT: Duration = Duration::from_secs(3);
/// A client token normally arrives in well under a second.
const TOKEN_WARMUP_WAIT: Duration = Duration::from_secs(10);

pub struct SpotifySession {
  session: Session,
  api_ready: OnceCell<()>,
  client_token: Mutex<Option<tokio::task::JoinHandle<()>>>,
  observer: OnceCell<Arc<Observer>>,
  profile: Mutex<Option<(Instant, Value)>>,
  pub(super) collections: super::library::Collections,
  pub(super) rootlist: Mutex<Option<Arc<super::playlists::Rootlist>>>,
  /// Profile names of playlist owners, by username.
  pub(super) owner_names: Mutex<HashMap<String, String>>,
}

impl SpotifySession {
  fn new(session: Session, client_token: Option<tokio::task::JoinHandle<()>>) -> Self {
    Self {
      session,
      api_ready: OnceCell::new(),
      client_token: Mutex::new(client_token),
      observer: OnceCell::new(),
      profile: Mutex::new(None),
      collections: Default::default(),
      rootlist: Mutex::new(None),
      owner_names: Mutex::new(HashMap::new()),
    }
  }

  #[cfg(test)]
  pub(super) fn disconnected_for_test() -> Self {
    let session = Self::new(Session::new(SessionConfig::default(), None), None);
    session.api_ready.set(()).unwrap();
    session
  }

  pub fn session(&self) -> &Session {
    &self.session
  }

  /// Connect and the sidebar start together. Librespot caches a completed
  /// login5 or client-token request but does not share one that is still in
  /// flight, so the first login5 waits for the token request of the connect.
  /// Leave token storage and subsequent refreshes to librespot.
  pub(super) async fn prepare_api(&self) -> Result<(), librespot_core::Error> {
    self
      .api_ready
      .get_or_try_init(|| async {
        wait_for_warmup(&self.client_token).await;
        self.session.login5().auth_token().await.map(drop)
      })
      .await
      .copied()
  }

  /// The connect-state observer, registered on first use.
  pub async fn observer(&self) -> Result<Arc<Observer>> {
    self
      .observer
      .get_or_try_init(|| Observer::start(&self.session))
      .await
      .cloned()
  }

  #[cfg(test)]
  pub(super) fn install_test_observer(&self, observer: Arc<Observer>) {
    assert!(self.observer.set(observer).is_ok());
  }

  /// The sidebar and the account header request the same profile at launch.
  pub(super) async fn user_profile(&self, username: &str) -> Option<Value> {
    let own = if username == self.username() {
      let profile = self.profile.lock().await;
      if let Some((at, value)) = profile.as_ref() {
        if at.elapsed() < Duration::from_secs(30) {
          return Some(value.clone());
        }
      }
      Some(profile)
    } else {
      None
    };
    let bytes = self
      .session
      .spclient()
      .get_user_profile(username, Some(0), Some(0))
      .await
      .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    if let Some(mut profile) = own {
      *profile = Some((Instant::now(), value.clone()));
    }
    Some(value)
  }

  pub fn username(&self) -> String {
    self.session.username()
  }

  pub fn country(&self) -> String {
    self.session.country()
  }
}

/// Why there is no session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
  NoLogin,
  NotPremium,
  /// The connect failed; it is tried again after 30 s.
  Offline,
  /// The connect did not finish within `CONNECT_TIMEOUT`, usually a slow
  /// resolver or network; tried again after 30 s like `Offline`.
  TimedOut,
}

impl Unavailable {
  pub fn message(self) -> &'static str {
    match self {
      Self::NoLogin => "Not logged in to Spotify",
      Self::NotPremium => "Spotify Premium is required",
      Self::Offline => "Could not connect to Spotify",
      Self::TimedOut => "Connecting to Spotify timed out; check your network and DNS settings",
    }
  }
}

#[derive(Default)]
struct Slot {
  current: Option<Arc<SpotifySession>>,
  /// When the last connect failed, and why; the reason answers every call
  /// in the retry gap.
  last_failure: Option<(Instant, Unavailable)>,
  not_premium: bool,
}

/// The connect outlived `CONNECT_TIMEOUT`.
#[derive(Debug)]
struct ConnectTimedOut;

impl std::fmt::Display for ConnectTimedOut {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "timed out after {}s", CONNECT_TIMEOUT.as_secs())
  }
}

impl std::error::Error for ConnectTimedOut {}

enum Connected {
  Session(Arc<SpotifySession>),
  NoLogin,
  NotPremium,
}

fn slot() -> &'static Mutex<Slot> {
  static SLOT: OnceLock<Mutex<Slot>> = OnceLock::new();
  SLOT.get_or_init(|| Mutex::new(Slot::default()))
}

/// Never start or wait for a login from a UI tick. A replacement session has
/// its own observer, so pushes from the previous one stop here.
pub(crate) fn current_observer() -> Option<Arc<Observer>> {
  #[cfg(test)]
  if let Some(session) = super::paging_tests::session() {
    return session.observer.get().cloned();
  }
  let slot = slot().try_lock().ok()?;
  slot.current.as_ref()?.observer.get().cloned()
}

/// The live session, connected from the cached login when there is none yet.
pub async fn current() -> Result<Arc<SpotifySession>, Unavailable> {
  #[cfg(test)]
  if let Some(session) = super::paging_tests::session() {
    return Ok(session);
  }
  if !allowed() {
    return Err(Unavailable::NoLogin);
  }
  let mut slot = slot().lock().await;
  if let Some(session) = &slot.current {
    if !session.session.is_invalid() {
      return Ok(session.clone());
    }
    info!("Spotify session ended; reconnecting");
    slot.current = None;
  }
  if slot.not_premium {
    return Err(Unavailable::NotPremium);
  }
  if let Some((at, reason)) = slot.last_failure {
    if !may_connect(Some(at), Instant::now()) {
      return Err(reason);
    }
  }
  drop_refused_login(install(&mut slot, connect(None).await))
}

/// Connects with the credentials of a fresh login; librespot caches reusable
/// ones on success.
pub async fn log_in(credentials: Credentials) -> Result<(), Unavailable> {
  let mut slot = slot().lock().await;
  *slot = Slot::default();
  drop_refused_login(install(&mut slot, connect(Some(credentials)).await)).map(|_| ())
}

/// A non-Premium login is not kept, so the next launch offers the login again.
fn drop_refused_login(
  result: Result<Arc<SpotifySession>, Unavailable>,
) -> Result<Arc<SpotifySession>, Unavailable> {
  if matches!(result, Err(Unavailable::NotPremium)) {
    clear_cached_streaming_credentials(&get_default_cache_path());
  }
  result
}

/// Logs out: drops the session and the cached login.
pub async fn forget() {
  *slot().lock().await = Slot::default();
  clear_cached_streaming_credentials(&get_default_cache_path());
}

fn install(
  slot: &mut Slot,
  connected: Result<Connected>,
) -> Result<Arc<SpotifySession>, Unavailable> {
  match connected {
    Ok(Connected::Session(session)) => {
      slot.current = Some(session.clone());
      slot.last_failure = None;
      Ok(session)
    }
    Ok(Connected::NoLogin) => Err(Unavailable::NoLogin),
    Ok(Connected::NotPremium) => {
      slot.not_premium = true;
      Err(Unavailable::NotPremium)
    }
    Err(e) => {
      warn!("Spotify session failed to connect: {e:#}");
      let reason = if e.is::<ConnectTimedOut>() {
        Unavailable::TimedOut
      } else {
        Unavailable::Offline
      };
      slot.last_failure = Some((Instant::now(), reason));
      Err(reason)
    }
  }
}

/// Unit tests never reach Spotify; the ignored live tests opt in.
#[cfg(test)]
pub(super) static ALLOW_IN_TESTS: std::sync::atomic::AtomicBool =
  std::sync::atomic::AtomicBool::new(false);

fn allowed() -> bool {
  #[cfg(test)]
  return ALLOW_IN_TESTS.load(std::sync::atomic::Ordering::Relaxed);
  #[cfg(not(test))]
  true
}

/// Keeps the handle until the task ends or the wait times out, so a cancelled
/// waiter leaves it to the next one and a stalled request holds no login.
async fn wait_for_warmup(slot: &Mutex<Option<tokio::task::JoinHandle<()>>>) {
  let mut slot = slot.lock().await;
  if let Some(warmup) = slot.as_mut() {
    let _ = tokio::time::timeout(TOKEN_WARMUP_WAIT, warmup).await;
    *slot = None;
  }
}

fn may_connect(last_failure: Option<Instant>, now: Instant) -> bool {
  last_failure.is_none_or(|at| now.duration_since(at) >= RETRY_AFTER_FAILURE)
}

/// Connects with `credentials`, or with the cached login when `None`.
async fn connect(credentials: Option<Credentials>) -> Result<Connected> {
  let cache_path = get_default_cache_path();
  if let Some(path) = cache_path.as_ref() {
    crate::core::paths::ensure_private_dir(path)?;
  }
  let cache = Cache::new(cache_path, None, None, None)?;
  let Some(credentials) = credentials.or_else(|| cache.credentials()) else {
    return Ok(Connected::NoLogin);
  };
  let config = SessionConfig {
    proxy: streaming_proxy_from_env(),
    ..Default::default()
  };
  let session = Session::new(config, Some(cache));
  // The client token needs only the device configuration. Librespot caches
  // it for the first request, and login never waits for it.
  let token_session = session.clone();
  let client_token = tokio::spawn(async move {
    let _ = token_session.spclient().client_token().await;
  });
  tokio::time::timeout(CONNECT_TIMEOUT, session.connect(credentials, true))
    .await
    .map_err(|_| anyhow::Error::new(ConnectTimedOut))??;

  let account_type = wait_for_account_type(&session).await;
  if !account_is_premium(account_type.as_deref()) {
    warn!(
      "Spotify session refused: the account is not Premium ({})",
      account_type.as_deref().unwrap_or("unknown")
    );
    session.shutdown();
    return Ok(Connected::NotPremium);
  }
  info!("Spotify session connected ({})", session.country());
  Ok(Connected::Session(Arc::new(SpotifySession::new(
    session,
    Some(client_token),
  ))))
}

async fn wait_for_account_type(session: &Session) -> Option<String> {
  // The newly spawned packet reader often has the answer on its first turn.
  // Back off to the normal interval when the packet takes longer.
  let started = tokio::time::Instant::now();
  tokio::task::yield_now().await;
  let mut interval = Duration::from_millis(5);
  while session.get_user_attribute("type").is_none() && started.elapsed() < PRODUCT_INFO_WAIT {
    tokio::time::sleep(interval).await;
    interval = (interval * 2).min(Duration::from_millis(50));
  }
  session.get_user_attribute("type")
}

fn account_is_premium(account_type: Option<&str>) -> bool {
  account_type == Some("premium")
}

#[cfg(test)]
mod tests {
  use super::*;
  use anyhow::anyhow;

  #[tokio::test]
  async fn the_account_header_reuses_the_signed_in_playlist_owners_profile() {
    let session = SpotifySession::disconnected_for_test();
    let profile = serde_json::json!({"name":"Ada","followers_count": 5});
    *session.profile.lock().await = Some((Instant::now(), profile.clone()));
    assert_eq!(
      session.user_profile(&session.username()).await,
      Some(profile)
    );
  }

  #[tokio::test]
  async fn a_cancelled_login_leaves_the_token_warmup_to_the_next_one() {
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let slot = Mutex::new(Some(tokio::spawn(async move {
      let _ = finished.await;
    })));
    let first = tokio::time::timeout(Duration::from_millis(10), wait_for_warmup(&slot)).await;
    assert!(first.is_err());
    assert!(slot.lock().await.is_some());
    finish.send(()).unwrap();
    wait_for_warmup(&slot).await;
    assert!(slot.lock().await.is_none());
    wait_for_warmup(&slot).await;
  }

  #[tokio::test(start_paused = true)]
  async fn a_stalled_token_warmup_holds_the_login_for_a_bounded_time() {
    let slot = Mutex::new(Some(tokio::spawn(std::future::pending::<()>())));
    let started = tokio::time::Instant::now();
    wait_for_warmup(&slot).await;
    assert_eq!(started.elapsed(), TOKEN_WARMUP_WAIT);
    assert!(slot.lock().await.is_none());
  }

  #[tokio::test(start_paused = true)]
  async fn an_early_product_packet_does_not_cost_a_full_poll_interval() {
    let session = SpotifySession::disconnected_for_test();
    let started = tokio::time::Instant::now();
    let (kind, _) = tokio::join!(wait_for_account_type(session.session()), async {
      tokio::time::sleep(Duration::from_millis(1)).await;
      session.session().set_user_attribute("type", "premium");
    });
    assert_eq!(kind.as_deref(), Some("premium"));
    assert!(started.elapsed() < Duration::from_millis(50));
  }

  #[test]
  fn a_recent_failure_blocks_a_new_connect() {
    let now = Instant::now();
    assert!(may_connect(None, now));
    assert!(!may_connect(Some(now), now + Duration::from_secs(5)));
    assert!(may_connect(Some(now), now + RETRY_AFTER_FAILURE));
  }

  #[test]
  fn only_a_premium_account_gets_a_session() {
    assert!(account_is_premium(Some("premium")));
    assert!(!account_is_premium(Some("free")));
    assert!(!account_is_premium(Some("open")));
    assert!(!account_is_premium(None));
  }

  #[test]
  fn a_failed_connect_starts_the_retry_gap() {
    let mut slot = Slot::default();
    assert_eq!(
      install(&mut slot, Err(anyhow!("network down"))).err(),
      Some(Unavailable::Offline)
    );
    assert!(matches!(slot.last_failure, Some((_, Unavailable::Offline))));
    assert!(slot.current.is_none());
  }

  #[test]
  fn a_connect_timeout_is_reported_as_timed_out() {
    let mut slot = Slot::default();
    assert_eq!(
      install(&mut slot, Err(anyhow::Error::new(ConnectTimedOut))).err(),
      Some(Unavailable::TimedOut)
    );
    assert!(matches!(
      slot.last_failure,
      Some((_, Unavailable::TimedOut))
    ));
    assert!(Unavailable::TimedOut.message().contains("timed out"));
  }

  #[test]
  fn a_non_premium_account_is_remembered() {
    let mut slot = Slot::default();
    assert_eq!(
      install(&mut slot, Ok(Connected::NotPremium)).err(),
      Some(Unavailable::NotPremium)
    );
    assert!(slot.not_premium);
    assert_eq!(
      install(&mut slot, Ok(Connected::NoLogin)).err(),
      Some(Unavailable::NoLogin)
    );
  }

  #[test]
  fn every_reason_has_a_message() {
    for reason in [
      Unavailable::NoLogin,
      Unavailable::NotPremium,
      Unavailable::Offline,
      Unavailable::TimedOut,
    ] {
      assert!(!reason.message().is_empty());
    }
  }
}
