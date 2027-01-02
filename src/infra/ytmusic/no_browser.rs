//! A phone has no browser that gives its cookies: its app calls
//! [`sign_in_with_cookies`](super::account::sign_in_with_cookies).

use std::sync::Arc;

use anyhow::{bail, Result};
use tokio::sync::{oneshot, Mutex};
use ytmusic::auth::Session;

use crate::core::app::App;

pub(super) async fn browser_session(
  app: &Arc<Mutex<App>>,
  _cancelled: oneshot::Receiver<()>,
) -> Result<Option<Session>> {
  bail!(app.lock().await.strings().status.infra.ytmusic_no_browser)
}

pub async fn remove_leftover_profile() {}
