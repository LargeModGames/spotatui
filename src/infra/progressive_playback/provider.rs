//! What differs between the sources that share the progressive session.

use std::sync::Arc;

use anyhow::{anyhow, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::core::user_config::BehaviorConfig;
use crate::infra::audio::progressive::{Completion, Failure, TrackReader};
#[cfg(feature = "qobuz")]
use crate::infra::qobuz::{self, QobuzSource};
#[cfg(feature = "youtube-music")]
use crate::infra::ytmusic;

pub enum Provider {
  #[cfg(feature = "qobuz")]
  Qobuz(QobuzSource),
  #[cfg(feature = "youtube-music")]
  YouTubeMusic(::ytmusic::YtMusic),
}

/// A track whose bytes arrive in `file`.
pub struct OpenTrack {
  pub file: NamedTempFile,
  pub reader: TrackReader,
  pub failure: Failure,
  pub complete: Completion,
  pub mime: &'static str,
  pub length: u64,
  /// Where the first fragment of a fragmented MP4 file starts.
  pub fragments: Option<u64>,
  /// The delivered format, for example `FLAC 24/96`.
  pub quality: Option<String>,
}

/// The source that plays `uri` through the progressive session.
pub fn source_of(uri: &str) -> Option<Source> {
  #[cfg(feature = "qobuz")]
  if uri.starts_with("qobuz:") {
    return Some(Source::Qobuz);
  }
  #[cfg(feature = "youtube-music")]
  if uri.starts_with(ytmusic::SCHEME) {
    return Some(Source::YouTubeMusic);
  }
  let _ = uri;
  None
}

impl Provider {
  /// The provider for a track of `source`; it reports a missing login itself.
  pub async fn new(app: &Arc<Mutex<App>>, source: Source) -> Option<Self> {
    match source {
      #[cfg(feature = "qobuz")]
      Source::Qobuz => qobuz::dispatch::build_playback_source(app)
        .await
        .map(Self::Qobuz),
      #[cfg(feature = "youtube-music")]
      Source::YouTubeMusic => ytmusic::service(app)
        .await
        .map(|service| Self::YouTubeMusic(service.client().clone())),
      _ => {
        let _ = app;
        None
      }
    }
  }

  pub fn source(&self) -> Source {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => Source::Qobuz,
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(_) => Source::YouTubeMusic,
    }
  }

  /// The client of YouTube Music, when this is the provider.
  #[cfg(feature = "youtube-music")]
  pub fn youtube_music(&self) -> Option<&::ytmusic::YtMusic> {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => None,
      Self::YouTubeMusic(client) => Some(client),
    }
  }

  pub fn owns(&self, uri: &str) -> bool {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => qobuz::track_id_from_uri(uri).is_ok(),
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(_) => ytmusic::video_id(uri).is_some(),
    }
  }

  /// The quality from the settings, in the form that [`Self::open`] takes.
  pub fn quality(&self, behavior: &BehaviorConfig) -> u8 {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => behavior.qobuz_quality,
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(_) => {
        let _ = behavior;
        0
      }
    }
  }

  pub async fn open(&self, uri: &str, quality: u8) -> Result<OpenTrack> {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(source) => source.open_track(uri, quality).await,
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(client) => {
        let _ = quality;
        ytmusic::stream::open_track(client, uri).await
      }
    }
  }

  /// The catalogue entry of a track that was started from a bare URI.
  pub async fn track_info(&self, uri: &str) -> Result<TrackInfo> {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(source) => source.track_info(qobuz::track_id_from_uri(uri)?).await,
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(client) => ytmusic::track_info(client, uri).await,
    }
  }

  /// Whether the track itself is the problem, and the next one can play.
  pub fn is_unavailable(&self, error: &anyhow::Error) -> bool {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => {
        let _ = error;
        false
      }
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(_) => matches!(
        error.downcast_ref(),
        Some(::ytmusic::Error::Unplayable { .. } | ::ytmusic::Error::NotFound)
      ),
    }
  }

  /// Shows why a track did not play.
  pub fn report(&self, app: &mut App, error: anyhow::Error) {
    match self {
      #[cfg(feature = "qobuz")]
      Self::Qobuz(_) => qobuz::dispatch::report_stream_error(app, error),
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusic(_) => ytmusic::report_error(app, &error),
    }
  }
}

/// The error behind a failed read, when there is one: the reader and the
/// decoder only see a stream that ended early.
pub fn stream_cause(failure: &Failure, err: anyhow::Error) -> anyhow::Error {
  match failure.get() {
    Some(cause) => anyhow!("{cause}"),
    None => err,
  }
}
