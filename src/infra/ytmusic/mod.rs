//! YouTube Music: the account and the catalog through the `ytmusic` crate, and
//! its audio through the shared progressive player.

pub mod account;
mod catalog;
mod credentials;
pub mod dispatch;
mod edits;
mod library;
mod lyrics;
pub mod map;
mod pages;
mod podcasts;
pub mod radio;
pub mod report;
mod service;
mod songs;
pub mod stream;
#[cfg(test)]
pub(crate) mod test_answers;
#[cfg(test)]
pub(crate) mod testing;

use anyhow::{Context, Result};
use ytmusic::YtMusic;

use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
#[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
pub use edits::set_like;
pub use library::show_recent_playlist;
pub use lyrics::lyrics;
pub use map::video_id;
pub(crate) use pages::PageTokens;
pub use radio::more;
#[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
pub use service::note_likes;
pub use service::{service, Request, Service};
pub use songs::{is_list, playlist_tracks, Songs};

pub const SCHEME: &str = "ytmusic:";

/// The catalogue entry of the track at `uri`.
pub async fn track_info(client: &YtMusic, uri: &str) -> Result<TrackInfo> {
  let id = video_id(uri).context("not a YouTube Music track")?;
  let tracks = client.tracks(&[id]).await?;
  map::requested_track(&tracks, uri).context("no such track on YouTube Music")
}

/// Whether the session ended or the request needs one.
fn needs_sign_in(error: &anyhow::Error) -> bool {
  error
    .downcast_ref::<ytmusic::Error>()
    .is_some_and(ytmusic::Error::needs_sign_in)
}

/// Shows a failed request as one status message.
pub fn report_error(app: &mut App, error: &anyhow::Error) {
  log::warn!("[ytmusic] {error:#}");
  let strings = &app.strings().status.infra;
  let message = match error.downcast_ref::<ytmusic::Error>() {
    Some(ytmusic::Error::SignInRequired) => strings.ytmusic_needs_sign_in.to_string(),
    _ => strings.ytmusic_failed(&format!("{error:#}")),
  };
  app.set_error_status_message(message, 8);
}
