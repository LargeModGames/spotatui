//! The library of the signed-in account: playlists, liked songs, albums, artists and history.

use anyhow::Result;

use super::service::Request;

/// The sidebar playlists: `IoEvent::GetPlaylists`.
pub async fn playlists(_request: &Request) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the open playlist: `IoEvent::GetPlaylistItems`.
pub async fn playlist_page(_request: &Request, _uri: &str, _offset: u32) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// All rows of a playlist that match `query`.
pub async fn search_playlist(_request: &Request, _uri: &str, _query: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// All rows of a playlist in the sort order of the user.
pub async fn sort_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the liked songs.
pub async fn liked_songs(_request: &Request, _offset: Option<u32>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Which of the tracks are liked.
pub async fn check_likes(_request: &Request, _uris: &[String]) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the saved albums.
pub async fn albums(_request: &Request, _offset: Option<u32>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One page of the subscribed artists, after the artist `after`.
pub async fn artists(_request: &Request, _after: Option<String>) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// The listening history. `open` shows its screen.
pub async fn history(_request: &Request, _open: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}
