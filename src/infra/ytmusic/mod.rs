//! YouTube Music: the account and the catalog through the `ytmusic` crate, and
//! its audio through the shared progressive player.

pub mod map;
pub mod stream;

use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use tokio::sync::Mutex;
use ytmusic::YtMusic;

use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
pub use map::video_id;

pub const SCHEME: &str = "ytmusic:";

/// The one client of the process: playback, the catalog and the account share its pace.
pub async fn client(app: &Arc<Mutex<App>>) -> Option<YtMusic> {
  static CLIENT: OnceLock<YtMusic> = OnceLock::new();
  if let Some(client) = CLIENT.get() {
    return Some(client.clone());
  }
  match YtMusic::new() {
    Ok(client) => Some(CLIENT.get_or_init(|| client).clone()),
    Err(e) => {
      report_stream_error(&mut *app.lock().await, e.into());
      None
    }
  }
}

/// The catalogue entry of the track at `uri`.
pub async fn track_info(client: &YtMusic, uri: &str) -> Result<TrackInfo> {
  let id = video_id(uri).context("not a YouTube Music track")?;
  let tracks = client.tracks(&[id]).await?;
  tracks
    .first()
    .and_then(map::track)
    .context("no such track on YouTube Music")
}

/// Shows why a track did not play.
pub fn report_stream_error(app: &mut App, error: anyhow::Error) {
  log::warn!("[ytmusic] stream: {error:#}");
  let message = app
    .strings()
    .status
    .infra
    .ytmusic_failed(&format!("{error:#}"));
  app.set_error_status_message(message, 8);
}
