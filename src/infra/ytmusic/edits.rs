//! The changes of the library. They run one after the other.

use anyhow::Result;

use super::service::Request;

pub async fn toggle_like(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn save_album(_request: &Request, _uri: &str, _save: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn follow_artists(_request: &Request, _uris: &[String], _follow: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn save_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Delete an own playlist, or take another one out of the library.
pub async fn remove_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn add_to_playlist(_request: &Request, _playlist: &str, _track: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Remove the row at `position`, and no other row of the same track.
pub async fn remove_from_playlist(
  _request: &Request,
  _playlist: &str,
  _track: &str,
  _position: usize,
) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn create_playlist(_request: &Request, _name: &str, _tracks: &[String]) -> Result<()> {
  anyhow::bail!("not supported yet")
}
