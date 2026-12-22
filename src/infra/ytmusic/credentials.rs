//! The private file with the YouTube Music session. Its content never reaches a log.

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use ytmusic::auth::Session;
use ytmusic::YtMusic;

#[derive(Default, Serialize, Deserialize)]
pub struct Stored {
  #[serde(default)]
  pub session: Option<Session>,
  /// The anonymous id of this installation. It keeps the home page stable without a sign-in.
  #[serde(default)]
  pub visitor_id: Option<String>,
  /// Rises with each sign-in, sign-out and channel switch, in any spotatui process.
  #[serde(default)]
  pub account: u64,
}

/// The session file as one process uses it. A subcommand can change the account
/// in it while another spotatui runs.
pub struct SessionFile {
  path: PathBuf,
  /// The [`Stored::account`] that this process uses.
  account: AtomicU64,
}

impl SessionFile {
  pub fn open(path: PathBuf) -> (Self, Stored) {
    let stored = read(&path);
    let account = AtomicU64::new(stored.account);
    (Self { path, account }, stored)
  }

  /// Stores the account that the user chose in this process.
  pub fn store_account(&self, client: &YtMusic) -> Result<()> {
    let _lock = self.lock()?;
    // A plain count starts again after the file was removed.
    let now = chrono::Utc::now().timestamp_micros() as u64;
    let account = now.max(read(&self.path).account + 1);
    self.write(client, account)?;
    self.account.store(account, Ordering::SeqCst);
    Ok(())
  }

  /// Stores a sign-out. A file that cannot be written is removed.
  pub fn store_sign_out(&self, client: &YtMusic) -> Result<()> {
    let Err(e) = self.store_account(client) else {
      return Ok(());
    };
    log::warn!("[ytmusic] removing the session file, because it cannot be written: {e:#}");
    match std::fs::remove_file(crate::core::auth::resolve_file_target(&self.path)?) {
      Err(e) if e.kind() != ErrorKind::NotFound => {
        Err(e).with_context(|| self.path.display().to_string())
      }
      _ => Ok(()),
    }
  }

  /// Stores the new cookies of the account. It never ends a sign-in, and it
  /// leaves the file alone after another process changed the account.
  pub fn store_cookies(&self, client: &YtMusic) -> Result<()> {
    let _lock = self.lock()?;
    let account = self.account.load(Ordering::SeqCst);
    let stored = read(&self.path);
    if stored.account != account || (stored.session.is_some() && !client.is_signed_in()) {
      return Ok(());
    }
    self.write(client, account)
  }

  fn write(&self, client: &YtMusic, account: u64) -> Result<()> {
    let stored = Stored {
      session: client.session(),
      visitor_id: client.visitor_id(),
      account,
    };
    write(&self.path, &stored)
  }

  /// Held from the read to the write of the file.
  fn lock(&self) -> Result<File> {
    if let Some(dir) = self.path.parent() {
      crate::core::paths::ensure_private_dir(dir)?;
    }
    let file = OpenOptions::new()
      .write(true)
      .create(true)
      .truncate(false)
      .open(self.path.with_extension("lock"))
      .context("opening the lock of the session file")?;
    if let Err(e) = file.lock() {
      log::warn!("[ytmusic] writing the session file without its lock: {e}");
    }
    Ok(file)
  }
}

/// An absent or damaged file is a guest.
pub fn read(path: &Path) -> Stored {
  let Ok(text) = std::fs::read_to_string(path) else {
    return Stored::default();
  };
  // The parser quotes the text in its error, so the error stays out of the log.
  let Ok(mut stored) = serde_yaml::from_str::<Stored>(&text) else {
    log::warn!("[ytmusic] the session file is damaged, sign in again");
    return Stored::default();
  };
  stored.session = stored
    .session
    .filter(|session| session.is_supported() && session.is_signed_in());
  stored
}

fn write(path: &Path, stored: &Stored) -> Result<()> {
  if let Some(dir) = path.parent() {
    crate::core::paths::ensure_private_dir(dir)?;
  }
  let yaml = serde_yaml::to_string(stored)
    .ok()
    .context("the session has no text form")?;
  crate::core::auth::write_private_file_atomic(path, yaml.as_bytes())
    .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn session() -> Session {
    Session::from_cookie_header("SAPISID=invented; LOGIN_INFO=invented").unwrap()
  }

  #[test]
  fn a_stored_session_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private").join("ytmusic_credentials.yml");
    let stored = Stored {
      session: Some(session()),
      visitor_id: Some("visitor".to_string()),
      account: 3,
    };
    write(&path, &stored).unwrap();
    let read = read(&path);
    assert!(read.session.is_some_and(|session| session.is_signed_in()));
    assert_eq!(read.visitor_id.as_deref(), Some("visitor"));
  }

  fn client(session: Option<Session>) -> YtMusic {
    YtMusic::builder().session(session).build().unwrap()
  }

  #[test]
  fn new_cookies_do_not_undo_the_account_change_of_another_process() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ytmusic_credentials.yml");
    let stored = || read(&path).session;
    let new_cookies = |name: &str| client(Some(session().with_user_agent(name)));

    let (running, _) = SessionFile::open(path.clone());
    running.store_account(&client(Some(session()))).unwrap();
    running.store_cookies(&new_cookies("running")).unwrap();
    assert!(stored() == new_cookies("running").session());

    let (command, _) = SessionFile::open(path.clone());
    command.store_account(&client(None)).unwrap();
    running.store_cookies(&new_cookies("running")).unwrap();
    assert!(stored().is_none(), "the sign-out stays");

    command.store_account(&new_cookies("other")).unwrap();
    running.store_cookies(&new_cookies("running")).unwrap();
    assert!(stored() == new_cookies("other").session());

    running.store_account(&new_cookies("running")).unwrap();
    command.store_cookies(&new_cookies("other")).unwrap();
    assert!(stored() == new_cookies("running").session());
  }

  #[test]
  fn new_cookies_do_not_replace_a_sign_in_after_the_file_was_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ytmusic_credentials.yml");
    let other = client(Some(session().with_user_agent("other")));

    let (running, _) = SessionFile::open(path.clone());
    running.store_account(&client(Some(session()))).unwrap();
    std::fs::remove_file(&path).unwrap();

    let (command, _) = SessionFile::open(path.clone());
    command.store_account(&other).unwrap();
    running.store_cookies(&client(Some(session()))).unwrap();
    assert!(read(&path).session == other.session());
  }

  #[test]
  fn a_session_that_the_server_refused_stays_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (file, _) = SessionFile::open(dir.path().join("ytmusic_credentials.yml"));
    file.store_account(&client(Some(session()))).unwrap();
    file.store_cookies(&client(None)).unwrap();
    assert!(read(&file.path).session.is_some());
  }

  #[test]
  fn an_absent_or_damaged_file_is_a_guest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ytmusic_credentials.yml");
    assert!(read(&path).session.is_none());
    std::fs::write(&path, "session: [broken").unwrap();
    assert!(read(&path).session.is_none());
  }

  #[cfg(unix)]
  #[test]
  fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ytmusic_credentials.yml");
    write(&path, &Stored::default()).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
  }
}
