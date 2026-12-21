//! The radio of a song, an artist or a playlist.

use anyhow::{Context, Result};
use ytmusic::{WatchTarget, YtMusic};

use super::map;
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

/// The radio of the song at `after`, without the song itself.
pub async fn more(client: &YtMusic, after: &str) -> Result<Vec<TrackInfo>> {
  let id = map::video_id(after).context("not a YouTube Music track")?;
  let radio = client.watch(&WatchTarget::song_radio(&id)).await?;
  let mut tracks = map::tracks(&radio.tracks.items);
  tracks.retain(|track| track.uri.as_deref() != Some(after) && track.is_playable);
  Ok(tracks)
}
