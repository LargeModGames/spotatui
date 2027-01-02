//! The sign-in window: a browser that is installed here, with a profile of its own.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{oneshot, Mutex};
use ytmusic::auth::browser::{Browser, SignIn};
use ytmusic::auth::Session;

use crate::core::app::App;

/// Time for a password, a second factor and a channel choice.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// `None` when the user stopped the sign-in in the app.
#[cfg_attr(test, allow(dead_code))]
pub(super) async fn browser_session(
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

/// Removes the browser profile that a crash left behind. It can hold a live Google login.
pub async fn remove_leftover_profile() {
  let folder = crate::core::paths::ytmusic_sign_in_dir().filter(|folder| folder.exists());
  let Some(folder) = folder else { return };
  if let Err(e) = remove_leftover_in(&folder).await {
    log::warn!("[ytmusic] cannot remove an old sign-in profile: {e:#}");
  }
}

async fn remove_leftover_in(folder: &Path) -> Result<()> {
  let lock = profile_lock(folder)?;
  // Another spotatui can have its sign-in open.
  if lock.try_lock().is_ok() {
    ytmusic::auth::browser::remove_leftover_profile(folder).await?;
  }
  Ok(())
}

/// The file that a sign-in locks as long as its browser profile in `folder` lives.
fn profile_lock(folder: &Path) -> Result<std::fs::File> {
  crate::core::paths::open_lock_file(&folder.join("lock"))
    .context("opening the lock of the sign-in")
}

#[cfg(test)]
mod tests {
  use super::*;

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
}
