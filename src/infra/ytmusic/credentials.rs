//! The private file with the YouTube Music session. Its content never reaches a log.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use ytmusic::auth::Session;

#[derive(Default, Serialize, Deserialize)]
pub struct Stored {
  #[serde(default)]
  pub session: Option<Session>,
  /// The anonymous id of this installation. It keeps the home page stable without a sign-in.
  #[serde(default)]
  pub visitor_id: Option<String>,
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

pub fn write(path: &Path, stored: &Stored) -> Result<()> {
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
    };
    write(&path, &stored).unwrap();
    let read = read(&path);
    assert!(read.session.is_some_and(|session| session.is_signed_in()));
    assert_eq!(read.visitor_id.as_deref(), Some("visitor"));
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
