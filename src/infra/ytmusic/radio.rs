//! The radio of a song, an artist or a playlist.

use anyhow::Result;

use super::service::Request;
use crate::core::plugin_api::TrackInfo;

/// Show the radio of `seed` in the track table and play it from `first`.
pub async fn open(
  _request: &Request,
  _seed: Option<&str>,
  _first: Option<TrackInfo>,
) -> Result<()> {
  anyhow::bail!("not supported yet")
}
