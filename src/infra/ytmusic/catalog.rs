//! The catalog: search, albums, artists, the home page and the browse pages. It works with no sign-in.

use anyhow::Result;

use super::service::Request;

pub async fn search(_request: &Request, _query: &str, _source_rev: u64) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// The songs that the dialog for a new playlist offers.
pub async fn search_songs_for_playlist(_request: &Request, _query: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn open_album(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn open_album_of_track(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn open_artist(_request: &Request, _uri: &str, _name: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// The home page as the shelves of Discover.
pub async fn home(_request: &Request) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Charts, new releases, moods and genres as the browse tiles.
pub async fn categories(_request: &Request) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// One browse page, for the open with the number `generation`.
pub async fn page(_request: &Request, _uri: &str, _generation: u64) -> Result<()> {
  anyhow::bail!("not supported yet")
}
