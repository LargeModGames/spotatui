//! Cross-source playlist sync: opening a client per endpoint and running the
//! engine's plan against it. Compiled unconditionally; the Spotify arm is always
//! present and the others follow their source's feature, so a slim build
//! reduces to Spotify-to-Spotify links.

mod run;
mod spotify;
#[cfg(feature = "youtube")]
mod youtube;
#[cfg(feature = "youtube-music")]
mod ytmusic;

use std::sync::Arc;

use anyhow::{anyhow, Result};
use tokio::sync::Mutex;

use crate::core::app::{App, LockLibrary};
use crate::core::auth::SpotifyLogin;
use crate::core::playlist_sync::{Endpoint, SyncReason, SyncReport, SyncTrack};
use crate::core::source::Source;
use crate::infra::network::IoEvent;

/// Candidates asked of a mirror's catalog for one master track.
#[cfg(any(feature = "qobuz", feature = "subsonic"))]
const CANDIDATE_LIMIT: u32 = 10;

/// Everything a run needs from boot in order to open clients.
pub struct SyncContext {
  spotify: Option<SpotifyLogin>,
  app: Arc<Mutex<App>>,
}

impl SyncContext {
  /// The boot pieces a run opens its clients from.
  pub fn new(spotify: Option<SpotifyLogin>, app: Arc<Mutex<App>>) -> Self {
    SyncContext { spotify, app }
  }

  /// The `App` handle the run writes its status messages through.
  pub(crate) fn app(&self) -> &Arc<Mutex<App>> {
    &self.app
  }
}

/// One playlist as a source reports it: the tracks a sync can move, and the
/// items it never can, such as a local file or an episode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlaylistRead {
  pub tracks: Vec<SyncTrack>,
  pub not_syncable: Vec<SyncTrack>,
  /// Entries that no longer tell their track, such as a deleted video. The key
  /// is the entry's own.
  pub lost: Vec<SyncTrack>,
}

impl PlaylistRead {
  /// The keys of the syncable tracks, in playlist order.
  pub(crate) fn keys(&self) -> Vec<String> {
    self.tracks.iter().map(|track| track.key.clone()).collect()
  }

  /// Whether both reads list the same entries in the same order.
  fn same_entries(&self, other: &Self) -> bool {
    let same = |one: &[SyncTrack], two: &[SyncTrack]| {
      let keys = one.iter().map(|track| &track.key);
      keys.eq(two.iter().map(|track| &track.key))
    };
    same(&self.tracks, &other.tracks)
      && same(&self.not_syncable, &other.not_syncable)
      && same(&self.lost, &other.lost)
  }
}

impl From<Vec<SyncTrack>> for PlaylistRead {
  /// A source with nothing unsyncable; the other lists stay empty.
  fn from(tracks: Vec<SyncTrack>) -> Self {
    PlaylistRead {
      tracks,
      ..Default::default()
    }
  }
}

/// One playlist endpoint a run reads and writes, in [`SyncTrack`] terms.
pub(crate) trait SyncClient {
  /// The URI of this user's own playlist with this name or URI, if one exists.
  async fn find_playlist(&self, wanted: &str) -> Result<Option<String>>;

  /// A new, empty, private playlist named `name`; returns its URI on this source.
  async fn create_playlist(&self, name: &str) -> Result<String>;

  /// Every track of `playlist_uri`, split into what can sync and what cannot.
  async fn read_playlist(&self, playlist_uri: &str) -> Result<PlaylistRead>;

  /// The track on this source that is `target`, searched and picked here. The two
  /// lengths can differ by `tolerance_ms`.
  async fn resolve(&self, target: &SyncTrack, tolerance_ms: u64) -> Result<Option<SyncTrack>>;

  /// Append `tracks` to `playlist_uri`, in the order given. Answers the keys
  /// that the source refused; every other track is on the playlist.
  async fn add(&self, playlist_uri: &str, tracks: &[SyncTrack]) -> Result<Vec<String>>;

  /// Remove the last occurrence of each key from `playlist_uri`; Spotify can only
  /// remove every one.
  async fn remove(&self, playlist_uri: &str, keys: &[String]) -> Result<()>;
}

/// Opens one client per endpoint; the production implementor is [`SyncContext`].
pub(crate) trait SyncClients {
  type Client: SyncClient;

  /// A client for `endpoint`, or why this build or this session cannot open one.
  async fn open(&self, endpoint: &Endpoint) -> Result<Self::Client>;
}

impl SyncClients for SyncContext {
  type Client = SourceClient;

  async fn open(&self, endpoint: &Endpoint) -> Result<SourceClient> {
    for_source(endpoint, self).await
  }
}

/// The one client type a run uses; the optional arms follow their source's feature.
pub(crate) enum SourceClient {
  Spotify(Box<spotify::SpotifyClient>),
  #[cfg(feature = "qobuz")]
  Qobuz(crate::infra::qobuz::QobuzSource),
  #[cfg(feature = "subsonic")]
  Subsonic(crate::infra::subsonic::SubsonicSource),
  #[cfg(feature = "youtube")]
  YouTube(youtube::YouTubeSyncClient),
  #[cfg(feature = "youtube-music")]
  YouTubeMusic(ytmusic::YouTubeMusicClient),
}

impl SyncClient for SourceClient {
  async fn find_playlist(&self, wanted: &str) -> Result<Option<String>> {
    match self {
      SourceClient::Spotify(client) => client.find_playlist(wanted).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => Ok(listed_playlist(
        &crate::core::source::MediaSource::playlists(source).await?,
        "qobuz:playlist:",
        wanted,
      )),
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => Ok(listed_playlist(
        &crate::core::source::MediaSource::playlists(source).await?,
        "subsonic:playlist:",
        wanted,
      )),
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.find_playlist(wanted).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.find_playlist(wanted).await,
    }
  }

  async fn create_playlist(&self, name: &str) -> Result<String> {
    match self {
      SourceClient::Spotify(client) => client.create_playlist(name).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => Ok(format!(
        "qobuz:playlist:{}",
        source.create_playlist(name).await?
      )),
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => Ok(format!(
        "subsonic:playlist:{}",
        source.create_playlist(name).await?
      )),
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.create_playlist(name).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.create_playlist(name).await,
    }
  }

  async fn read_playlist(&self, playlist_uri: &str) -> Result<PlaylistRead> {
    match self {
      SourceClient::Spotify(client) => client.read_playlist(playlist_uri).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => Ok(source.sync_playlist_tracks(playlist_uri).await?.into()),
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => Ok(source.sync_playlist_tracks(playlist_uri).await?.into()),
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.read_playlist(playlist_uri).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.read_playlist(playlist_uri).await,
    }
  }

  async fn resolve(&self, target: &SyncTrack, tolerance_ms: u64) -> Result<Option<SyncTrack>> {
    match self {
      SourceClient::Spotify(client) => client.resolve(target, tolerance_ms).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => {
        let found = source
          .sync_search(&catalog_query(target), CANDIDATE_LIMIT)
          .await?;
        Ok(
          crate::core::playlist_sync::pick_candidate_within(target, &found, tolerance_ms)
            .map(|index| found[index].clone()),
        )
      }
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => {
        let found = source
          .sync_search(&catalog_query(target), CANDIDATE_LIMIT)
          .await?;
        Ok(
          crate::core::playlist_sync::pick_candidate_within(target, &found, tolerance_ms)
            .map(|index| found[index].clone()),
        )
      }
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.resolve(target, tolerance_ms).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.resolve(target, tolerance_ms).await,
    }
  }

  async fn add(&self, playlist_uri: &str, tracks: &[SyncTrack]) -> Result<Vec<String>> {
    match self {
      SourceClient::Spotify(client) => client.add(playlist_uri, tracks).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => {
        crate::core::source::PlaylistWriter::add_tracks(source, playlist_uri, &keys_of(tracks))
          .await?;
        Ok(Vec::new())
      }
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => {
        crate::core::source::PlaylistWriter::add_tracks(source, playlist_uri, &keys_of(tracks))
          .await?;
        Ok(Vec::new())
      }
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.add(playlist_uri, tracks).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.add(playlist_uri, tracks).await,
    }
  }

  async fn remove(&self, playlist_uri: &str, keys: &[String]) -> Result<()> {
    match self {
      SourceClient::Spotify(client) => client.remove(playlist_uri, keys).await,
      #[cfg(feature = "qobuz")]
      SourceClient::Qobuz(source) => {
        crate::core::source::PlaylistWriter::remove_tracks(source, playlist_uri, keys).await
      }
      #[cfg(feature = "subsonic")]
      SourceClient::Subsonic(source) => {
        crate::core::source::PlaylistWriter::remove_tracks(source, playlist_uri, keys).await
      }
      #[cfg(feature = "youtube")]
      SourceClient::YouTube(client) => client.remove(playlist_uri, keys).await,
      #[cfg(feature = "youtube-music")]
      SourceClient::YouTubeMusic(client) => client.remove(playlist_uri, keys).await,
    }
  }
}

/// Whether `wanted` is the URI of a playlist, or its name, trimmed and ignoring case.
pub(crate) fn is_wanted(wanted: &str, uri: &str, name: &str) -> bool {
  wanted == uri || wanted.trim().eq_ignore_ascii_case(name.trim())
}

/// The first listed playlist under `prefix` with this name or URI, as a URI.
#[cfg(any(feature = "qobuz", feature = "subsonic"))]
fn listed_playlist(
  listing: &[crate::core::plugin_api::PlaylistInfo],
  prefix: &str,
  wanted: &str,
) -> Option<String> {
  listing
    .iter()
    .find(|playlist| {
      playlist.uri.starts_with(prefix) && is_wanted(wanted, &playlist.uri, &playlist.name)
    })
    .map(|playlist| playlist.uri.clone())
}

/// The query a catalog search uses for one master track.
#[cfg(any(
  feature = "qobuz",
  feature = "subsonic",
  feature = "youtube",
  feature = "youtube-music"
))]
fn catalog_query(target: &SyncTrack) -> String {
  let title = crate::core::playlist_sync::strip_title_suffix(&target.title);
  song_query(target, &title)
}

#[cfg(any(
  feature = "qobuz",
  feature = "subsonic",
  feature = "youtube",
  feature = "youtube-music"
))]
fn song_query(target: &SyncTrack, title: &str) -> String {
  format!("{} {title}", target.artist).trim().to_string()
}

/// The source-native ids of `tracks`, which is what both playlist writers take.
#[cfg(any(feature = "qobuz", feature = "subsonic"))]
fn keys_of(tracks: &[SyncTrack]) -> Vec<String> {
  tracks.iter().map(|track| track.key.clone()).collect()
}

/// The Cargo feature this build is missing to sync `source`, if any.
pub(crate) fn missing_sync_feature(source: Source) -> Option<&'static str> {
  match source {
    Source::Qobuz => (!cfg!(feature = "qobuz")).then_some("qobuz"),
    Source::Subsonic => (!cfg!(feature = "subsonic")).then_some("subsonic"),
    Source::YouTube => (!cfg!(feature = "youtube")).then_some("youtube"),
    Source::YouTubeMusic => (!cfg!(feature = "youtube-music")).then_some("youtube-music"),
    Source::Spotify | Source::Local | Source::Radio | Source::AppleMusic => None,
  }
}

/// A client for one endpoint, or why it cannot be opened now.
pub(crate) async fn for_source(endpoint: &Endpoint, ctx: &SyncContext) -> Result<SourceClient> {
  match endpoint.source {
    Source::Spotify => ctx
      .spotify
      .map(|_| SourceClient::Spotify(Box::new(spotify::SpotifyClient)))
      .ok_or_else(|| anyhow!(SyncReason::SpotifyNotConnected)),
    #[cfg(feature = "qobuz")]
    Source::Qobuz => Ok(SourceClient::Qobuz(
      crate::infra::qobuz::dispatch::build_sync_source(&ctx.app).await?,
    )),
    #[cfg(feature = "subsonic")]
    Source::Subsonic => Ok(SourceClient::Subsonic(
      crate::infra::subsonic::dispatch::build_sync_source(&ctx.app).await?,
    )),
    #[cfg(feature = "youtube")]
    Source::YouTube => Ok(SourceClient::YouTube(youtube::YouTubeSyncClient::new(
      crate::infra::youtube::dispatch::build_source(&ctx.app).await,
      crate::infra::youtube::playlists::default_playlists_path()?,
      Arc::clone(&ctx.app),
    ))),
    #[cfg(feature = "youtube-music")]
    Source::YouTubeMusic => {
      let client = ytmusic::YouTubeMusicClient::open(&ctx.app).await?;
      Ok(SourceClient::YouTubeMusic(client))
    }
    other => Err(anyhow!(match missing_sync_feature(other) {
      Some(feature) => SyncReason::SourceNotCompiled {
        source: other,
        feature
      },
      None => SyncReason::UnsupportedSource(other),
    })),
  }
}

/// One whole run, including the in-flight guard, the status message and the
/// `App` bookkeeping.
fn status_summary(report: &SyncReport, strings: &crate::core::i18n::Strings) -> String {
  let strings = &strings.status.infra;
  if let Some(error) = &report.error {
    return strings.sync_failed(error);
  }
  if report.links.is_empty() {
    return strings.sync_no_links.to_string();
  }
  strings.sync_summary(
    if report.dry_run {
      strings.sync_dry_run
    } else {
      ""
    },
    report.added(),
    report.removed(),
    report.unmatched(),
  )
}

pub async fn run_guarded(
  ctx: SyncContext,
  filter: Option<String>,
  dry_run: bool,
  retry_unmatched: bool,
) -> SyncReport {
  log::info!("playlist sync: run requested (filter={filter:?}, dry_run={dry_run})");
  if !ctx.app.lock().await.begin_playlist_sync() {
    {
      let mut app = ctx.app.lock().await;
      let message = app.strings().status.infra.sync_busy;
      app.set_status_message(message, 4);
    };
    return SyncReport {
      error: Some("Playlist sync already running".to_string()),
      dry_run,
      ..Default::default()
    };
  }

  let report = match crate::core::playlist_sync::store::default_path() {
    Ok(path) => {
      run::run_all(
        &ctx,
        ctx.app(),
        &path,
        filter.as_deref(),
        dry_run,
        retry_unmatched,
      )
      .await
    }
    Err(e) => SyncReport {
      error: Some(format!("{e:#}")),
      dry_run,
      ..Default::default()
    },
  };

  if !report.links.is_empty() || report.error.is_some() {
    if report.failed() {
      {
        let mut app = ctx.app.lock().await;
        let message = status_summary(&report, app.strings());
        app.set_error_status_message(message, 10);
      };
    } else {
      {
        let mut app = ctx.app.lock().await;
        let message = status_summary(&report, app.strings());
        app.set_status_message(message, 8);
      };
    }
  }
  ctx.app.lock().await.finish_playlist_sync(report.clone());
  report
}

/// Start a run on a detached task, for the `IoEvent` handler.
pub fn spawn_run(spotify: Option<SpotifyLogin>, app: Arc<Mutex<App>>, retry_unmatched: bool) {
  let ctx = SyncContext::new(spotify, app);
  tokio::spawn(run_guarded(ctx, None, false, retry_unmatched));
}

/// Refresh the sidebar list of `source` after a playlist was created there.
fn refresh_playlists_event(source: Source) -> Option<IoEvent> {
  match source {
    Source::Spotify => Some(IoEvent::GetPlaylists),
    Source::Qobuz => Some(IoEvent::GetQobuzPlaylists),
    Source::Subsonic => Some(IoEvent::GetSubsonicPlaylists),
    Source::YouTubeMusic => Some(IoEvent::YtMusic(Box::new(IoEvent::GetPlaylists))),
    // The YouTube client reloads the sidebar itself after every write.
    Source::YouTube | Source::Local | Source::Radio | Source::AppleMusic => None,
  }
}

/// Create the mirror playlist, record the link, refresh the sidebar and sync that link.
pub async fn link_guarded(ctx: SyncContext, master: Endpoint, mirror: Source) {
  let path = match crate::core::playlist_sync::store::default_path() {
    Ok(path) => path,
    Err(e) => {
      {
        let mut app = ctx.app.lock().await;
        let message = app
          .strings()
          .status
          .infra
          .sync_link_failed(&SyncReason::from_error(&e).render(app.strings()));
        app.set_error_status_message(message, 10);
      };
      return;
    }
  };
  let name = master.name.clone();
  let linked = run::link_mirror(&ctx, ctx.app(), &path, master, mirror).await;
  match linked {
    Ok((id, adopted)) => {
      if adopted {
        {
          let mut app = ctx.app.lock().await;
          let message = app
            .strings()
            .status
            .infra
            .sync_using_playlist(app.strings().sidebar.source_label(mirror), &name);
          app.set_status_message(message, 6);
        }
      } else if let Some(event) = refresh_playlists_event(mirror) {
        ctx.app.lock_library(Source::Spotify).await.dispatch(event);
      }
      run_guarded(ctx, Some(id), false, true).await;
    }
    Err(e) => {
      {
        let mut app = ctx.app.lock().await;
        let message = app
          .strings()
          .status
          .infra
          .sync_link_failed(&SyncReason::from_error(&e).render(app.strings()));
        app.set_error_status_message(message, 10);
      };
    }
  }
}

/// Start [`link_guarded`] on a detached task, for the `IoEvent` handler.
pub fn spawn_link(
  spotify: Option<SpotifyLogin>,
  app: Arc<Mutex<App>>,
  master: Endpoint,
  mirror: Source,
) {
  let ctx = SyncContext::new(spotify, app);
  tokio::spawn(link_guarded(ctx, master, mirror));
}

/// Forget one link on a detached task, for the `IoEvent` handler.
pub fn spawn_remove_link(app: Arc<Mutex<App>>, id: String) {
  tokio::spawn(async move {
    let outcome = match crate::core::playlist_sync::store::default_path() {
      Ok(path) => run::remove_link(&app, &path, &id).await,
      Err(e) => Err(e),
    };
    let mut app = app.lock().await;
    match outcome {
      Ok(()) => {
        let strings = app.strings();
        app.set_status_message(strings.status.infra.sync_removed, 6);
      }
      Err(e) => {
        let strings = app.strings();
        app.set_error_status_message(
          strings.status.infra.sync_remove_failed(&format!("{e:#}")),
          10,
        );
      }
    }
  });
}
