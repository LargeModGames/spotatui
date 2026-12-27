//! YouTube search/playback routing.
//!
//! [`route_youtube_event`] is called from the runtime IoEvent pump *after* the
//! local/Subsonic/radio dispatches and *before* `handle_network_event`. When an
//! event targets the YouTube source (a search request, or a `youtube:` playback
//! URI) it is handled here and consumed; otherwise it falls through to the
//! normal Spotify dispatch.
//!
//! ## Decoupling & device ownership
//!
//! YouTube playback owns a single piece of state, [`App::youtube_playback`],
//! and never writes Spotify/librespot fields — the playbar reads progress/pause
//! live from the player. Only one backend holds the audio device at a time:
//! starting YouTube pauses or parks librespot **and** tears down any local/Subsonic/
//! radio session; the reciprocal teardowns live in those sources' start paths.
//!
//! ## Streaming
//!
//! Each video's audio is downloaded by `yt-dlp` to a tempfile (off the `App`
//! lock — this is the slowest download window of any source), then played from
//! disk through the shared [`LocalPlayer`]. Like Subsonic, a download failure
//! tears the session down rather than skipping past, so a broken extractor or
//! dead network can't cascade error toasts across the whole queue.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use super::{
  is_youtube_uri, next_fetch_id, uri_for_video_id, video_id_from_uri, YouTubePlaybackState,
  YouTubeSource,
};
use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::infra::audio::LocalPlayer;
use crate::infra::network::IoEvent;
use crate::infra::queue::{
  advance_index, apply_resolved, replay_file, snapshot_tracks, ResumePoint,
};

/// Skip direction within the YouTube queue.
#[derive(Clone, Copy)]
enum Direction {
  Next,
  Prev,
}

/// Intercept events that target the YouTube source.
///
/// Returns `true` if the event was handled (and must **not** be forwarded to
/// the Spotify network), `false` to let the normal dispatch run.
pub async fn route_youtube_event(app: &Arc<Mutex<App>>, event: &IoEvent) -> bool {
  match event {
    IoEvent::GetYouTubeSearchResults(query, source_rev, generation) => {
      let task_app = Arc::clone(app);
      let (query, source_rev, generation) = (query.clone(), *source_rev, *generation);
      track_youtube_search(app, generation, source_rev, async move {
        run_youtube_search(&task_app, &query, source_rev, generation).await;
      })
      .await;
      true
    }
    IoEvent::GetYouTubePlaylists => {
      load_playlists(app).await;
      true
    }
    IoEvent::GetYouTubeTracks(uri, epoch) => {
      load_playlist_tracks(app, uri, *epoch).await;
      true
    }
    IoEvent::CreateYouTubePlaylist(name) => {
      create_playlist(app, name).await;
      true
    }
    IoEvent::DeleteYouTubePlaylist(uri) => {
      delete_playlist(app, uri).await;
      true
    }
    IoEvent::AddTrackToYouTubePlaylist(playlist_ref, video_ref) => {
      add_track_to_playlist(app, playlist_ref, video_ref).await;
      true
    }
    IoEvent::RemoveTrackFromYouTubePlaylist(playlist_ref, video_ref) => {
      remove_track_from_playlist(app, playlist_ref, video_ref).await;
      true
    }
    // Start a queue of youtube videos: queue all and start at the offset.
    IoEvent::StartPlayback(None, Some(uris), offset)
      if uris.first().is_some_and(|u| is_youtube_uri(u)) =>
    {
      start_youtube_queue(app, uris, offset.unwrap_or(0)).await;
      true
    }
    // A single youtube video with no surrounding list: a one-track queue.
    IoEvent::StartPlayback(Some(uri), _, _) if is_youtube_uri(uri) => {
      start_youtube_queue(app, std::slice::from_ref(uri), 0).await;
      true
    }
    // Bare "resume current" — ours only while YouTube owns the session.
    IoEvent::StartPlayback(None, None, None) => set_paused(app, false).await,
    // Any other start is a local/Subsonic/radio/Spotify play: relinquish the
    // device, then let the normal dispatch run.
    IoEvent::StartPlayback(..) => {
      teardown_youtube(app).await;
      false
    }
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request) => {
      // A dead replay (expired, or its request cancelled or superseded in
      // flight) must not stop the YouTube session; the network handler applies
      // the same rule.
      if app.lock().await.retire_expired_replay(request) {
        return true;
      }
      teardown_youtube(app).await;
      false
    }
    IoEvent::PausePlayback => set_paused(app, true).await,
    IoEvent::Seek(position_ms) => match player(app).await {
      Some(p) => {
        let _ = p.seek(Duration::from_millis(*position_ms as u64));
        true
      }
      None => false,
    },
    IoEvent::ChangeVolume(volume) => match player(app).await {
      Some(p) => {
        p.set_volume(*volume);
        let mut app = app.lock().await;
        app.runtime_state.volume_percent = *volume;
        app.schedule_state_save(crate::core::state::PersistedRuntimeState::volume_percent(
          *volume,
        ));
        true
      }
      None => false,
    },
    IoEvent::NextTrack => skip(app, Direction::Next).await,
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => skip(app, Direction::Prev).await,
    // Repeat-one auto-advance: replay the current video (dispatched by the runner
    // tick only while YouTube owns the session).
    IoEvent::ReplayCurrentTrack => replay_current(app).await,
    // Explicit repeat-mode set (e.g. a plugin's `set_repeat`): store it as the
    // decoded repeat mode while a queueable decoded source owns playback (the
    // method's ownership gate excludes a context suspended under the native
    // queue), so it never reaches the Spotify context.
    IoEvent::Repeat(state) => app.lock().await.set_decoded_repeat_from_state(*state),
    _ => false,
  }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Build a [`YouTubeSource`] from the user config (`behavior.ytdlp_path`
/// override, else `yt-dlp` on `$PATH`). Unlike Subsonic there is nothing that
/// can be "unconfigured" — a missing binary surfaces as an actionable error
/// from the first search instead.
pub(crate) async fn build_source(app: &Arc<Mutex<App>>) -> YouTubeSource {
  let ytdlp_path = app.lock().await.user_config.behavior.ytdlp_path.clone();
  YouTubeSource::new(ytdlp_path)
}

/// Run the newest search on its own task, so a slow search never holds up
/// the pump. A search that is no longer the newest does not start.
async fn track_youtube_search<F>(
  app: &Arc<Mutex<App>>,
  generation: u64,
  source_rev: u64,
  search: F,
) -> Option<tokio::task::JoinHandle<()>>
where
  F: std::future::Future<Output = ()> + Send + 'static,
{
  let mut guard = app.lock().await;
  if !guard.is_newest_youtube_search(generation, source_rev) {
    return None;
  }
  let task = tokio::spawn(search);
  guard.replace_youtube_search(task.abort_handle());
  Some(task)
}

/// Run a YouTube search and populate `app.search_results`: the songs first,
/// then the videos. Enter dispatches the `youtube:` URIs back through this module.
async fn run_youtube_search(app: &Arc<Mutex<App>>, query: &str, source_rev: u64, generation: u64) {
  if !app
    .lock()
    .await
    .is_newest_youtube_search(generation, source_rev)
  {
    return;
  }
  let source = build_source(app).await;
  let songs = source.search_tracks_with_origin(query);
  if run_youtube_search_with(app, source_rev, generation, query, songs).await {
    let videos = source.search_video_rows(query);
    run_youtube_video_search_with(app, source_rev, generation, query, videos).await;
  }
}

/// Publish the song rows. True when the video rows must come next: the songs
/// were published and YouTube Music gave them, not the yt-dlp fallback.
async fn run_youtube_search_with<F>(
  app: &Arc<Mutex<App>>,
  source_rev: u64,
  generation: u64,
  query: &str,
  search: F,
) -> bool
where
  F: std::future::Future<Output = Result<(Vec<TrackInfo>, bool)>>,
{
  match search.await {
    Ok((tracks, from_music)) => {
      let mut guard = app.lock().await;
      guard.is_newest_youtube_search(generation, source_rev)
        && guard.show_source_search_tracks_if_current(source_rev, query, tracks)
        && from_music
    }
    Err(e) => {
      let mut guard = app.lock().await;
      if guard.is_newest_youtube_search(generation, source_rev) {
        let message = {
          let strings = &guard.strings().status.infra;
          strings.youtube_search_failed(&super::error_detail(strings, &e))
        };
        guard.set_status_message(message, 6);
      }
      false
    }
  }
}

/// Publish the video rows next to the songs. A failure keeps the songs.
async fn run_youtube_video_search_with<F>(
  app: &Arc<Mutex<App>>,
  source_rev: u64,
  generation: u64,
  query: &str,
  search: F,
) where
  F: std::future::Future<Output = Result<Vec<TrackInfo>>>,
{
  match search.await {
    Ok(videos) => {
      let mut guard = app.lock().await;
      if guard.is_newest_youtube_search(generation, source_rev) {
        guard.show_source_search_videos_if_current(source_rev, query, videos);
      }
    }
    Err(error) => log::info!("YouTube Music video search failed: {error:#}"),
  }
}

// ---------------------------------------------------------------------------
// Local playlists (youtube_playlists.yml)
// ---------------------------------------------------------------------------

/// Run a load→mutate→save transaction against the playlists file on the
/// blocking pool (never on the async executor, and never under the `App`
/// lock). Returns whatever the mutation returns.
async fn with_playlists_file<T, F>(mutate: F) -> Result<T>
where
  T: Send + 'static,
  F: FnOnce(&mut super::playlists::PlaylistsFile) -> Result<T> + Send + 'static,
{
  tokio::task::spawn_blocking(move || {
    let path = super::playlists::default_playlists_path()?;
    let mut file = super::playlists::load(&path)?;
    let out = mutate(&mut file)?;
    super::playlists::save(&path, &file)?;
    Ok(out)
  })
  .await
  .context("YouTube playlists task failed")?
}

/// Read-only load of the playlists file on the blocking pool.
async fn read_playlists_file() -> Result<super::playlists::PlaylistsFile> {
  tokio::task::spawn_blocking(|| {
    let path = super::playlists::default_playlists_path()?;
    super::playlists::load(&path)
  })
  .await
  .context("YouTube playlists task failed")?
}

/// Refresh the sidebar list in `App` from an already-loaded file.
async fn publish_playlists(app: &Arc<Mutex<App>>, file: &super::playlists::PlaylistsFile) {
  let infos: Vec<_> = file
    .playlists
    .iter()
    .map(super::playlists::playlist_to_info)
    .collect();
  *app.lock().await.youtube_playlists_mut() = infos;
}

/// Load `youtube_playlists.yml` into the sidebar.
async fn load_playlists(app: &Arc<Mutex<App>>) {
  match read_playlists_file().await {
    Ok(file) => publish_playlists(app, &file).await,
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_playlists_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Open a playlist's saved tracks in the shared track table.
async fn load_playlist_tracks(app: &Arc<Mutex<App>>, uri: &str, epoch: u64) {
  if !app.lock().await.is_current_source_track_table_load(epoch) {
    return;
  }
  let result = read_playlists_file().await.map(|file| {
    super::playlists::find_playlist(&file, uri).map(|playlist| {
      playlist
        .tracks
        .iter()
        .map(super::playlists::stored_to_track_info)
        .collect()
    })
  });
  let mut app = app.lock().await;
  if !app.is_current_source_track_table_load(epoch) {
    return;
  }
  let strings = app.strings();
  let message = match result {
    Ok(Some(rows)) => {
      app.set_source_track_table(
        uri,
        rows,
        crate::core::app::TrackTableContext::YouTubePlaylist,
      );
      app.youtube_open_playlist = Some(uri.to_string());
      return;
    }
    Ok(None) => strings.status.infra.youtube_playlist_missing.to_string(),
    Err(e) => strings
      .status
      .infra
      .youtube_playlists_failed(&e.to_string()),
  };
  app.set_error_status_message(message, 6);
}

/// Create a playlist and refresh the sidebar.
async fn create_playlist(app: &Arc<Mutex<App>>, name: &str) {
  let name_owned = name.to_string();
  let result = with_playlists_file(move |file| {
    super::playlists::create_playlist(file, &name_owned)?;
    Ok(file.clone())
  })
  .await;
  match result {
    Ok(file) => {
      publish_playlists(app, &file).await;
      let mut guard = app.lock().await;
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.youtube_created(name.trim()), 4)
      };
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_create_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Delete a playlist and refresh the sidebar.
async fn delete_playlist(app: &Arc<Mutex<App>>, uri: &str) {
  let uri_owned = uri.to_string();
  let result = with_playlists_file(move |file| {
    let deleted = super::playlists::delete_playlist(file, &uri_owned)?;
    Ok((deleted.name, file.clone()))
  })
  .await;
  match result {
    Ok((name, file)) => {
      publish_playlists(app, &file).await;
      let mut guard = app.lock().await;
      // The deleted playlist may be open in the track table; drop the marker so
      // the remove-track flow can't edit a ghost.
      if guard.youtube_open_playlist.as_deref() == Some(uri) {
        guard.youtube_open_playlist = None;
      }
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.youtube_deleted(&name), 4)
      };
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_delete_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Find a video's browse row by bare id or `youtube:` URI, in the search
/// results or the track table (whichever view the add originated from).
fn find_video_row(app: &App, video_ref: &str) -> Option<TrackInfo> {
  let uri = super::uri_for_video_id(video_ref);
  let matches = |t: &&TrackInfo| {
    t.id.as_deref() == Some(video_ref)
      || t.uri.as_deref() == Some(video_ref)
      || t.uri.as_deref() == Some(uri.as_str())
  };
  app
    .search_playable_rows()
    .find(matches)
    .or_else(|| app.track_table.tracks.iter().find(matches))
    .cloned()
}

/// Add a video to a playlist, resolving its metadata from the browse views.
async fn add_track_to_playlist(app: &Arc<Mutex<App>>, playlist_ref: &str, video_ref: &str) {
  let row = {
    let guard = app.lock().await;
    find_video_row(&guard, video_ref)
  };
  let Some(row) = row else {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .youtube_metadata_missing
        .to_string(),
    )
    .await;
    return;
  };
  let stored = match super::playlists::track_info_to_stored(&row) {
    Ok(s) => s,
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_add_failed(&e.to_string()),
      )
      .await;
      return;
    }
  };

  let playlist_owned = playlist_ref.to_string();
  let result = with_playlists_file(move |file| {
    let added = super::playlists::add_track(file, &playlist_owned, stored)?;
    let name = super::playlists::find_playlist(file, &playlist_owned)
      .map(|p| p.name.clone())
      .unwrap_or_default();
    Ok((added, name, file.clone()))
  })
  .await;

  match result {
    Ok((added, playlist_name, file)) => {
      publish_playlists(app, &file).await;
      let msg = if added {
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_added(&row.name, &playlist_name)
      } else {
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_already_added(&row.name, &playlist_name)
      };
      app.lock().await.set_status_message(msg, 4);
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_add_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Remove a video from a playlist; refreshes the open track table when it
/// shows that playlist.
async fn remove_track_from_playlist(app: &Arc<Mutex<App>>, playlist_ref: &str, video_ref: &str) {
  // The remove dialog passes the bare video id; normalize from a URI too.
  let video_id = super::video_id_from_uri(video_ref)
    .map(str::to_owned)
    .unwrap_or_else(|_| video_ref.to_string());

  let playlist_owned = playlist_ref.to_string();
  let result = with_playlists_file(move |file| {
    let removed = super::playlists::remove_track(file, &playlist_owned, &video_id)?;
    let remaining: Vec<_> = super::playlists::find_playlist(file, &playlist_owned)
      .map(|p| {
        p.tracks
          .iter()
          .map(super::playlists::stored_to_track_info)
          .collect()
      })
      .unwrap_or_default();
    Ok((removed.title, remaining, file.clone()))
  })
  .await;

  match result {
    Ok((title, remaining, file)) => {
      publish_playlists(app, &file).await;
      let mut guard = app.lock().await;
      // Keep the open track table in sync with the file.
      if guard.youtube_open_playlist.as_deref() == Some(playlist_ref) {
        guard.track_table.tracks = remaining;
        guard.clamp_track_table_cursor();
      }
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.youtube_removed(&title), 4)
      };
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_remove_failed(&e.to_string()),
      )
      .await
    }
  }
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

/// The live YouTube player, if a YouTube session is active.
async fn player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  app
    .lock()
    .await
    .youtube_playback
    .as_ref()
    .map(|s| Arc::clone(&s.player))
}

/// Pause or resume the session, see [`YouTubePlaybackState::set_paused`].
async fn set_paused(app: &Arc<Mutex<App>>, paused: bool) -> bool {
  let mut guard = app.lock().await;
  let Some(s) = guard.youtube_playback.as_mut() else {
    return false;
  };
  s.set_paused(paused);
  true
}

/// Release the other backends so only YouTube holds the output device.
async fn release_other_backends(app: &Arc<Mutex<App>>) {
  // Take the sink from native Spotify so no rebuild resumes it under this
  // source.
  #[cfg(feature = "streaming")]
  app.lock().await.release_native_for_decoded();
  let players = app
    .lock()
    .await
    .take_decoded_sessions_except(Some(Source::YouTube));
  for player in players {
    player.stop_detached();
  }
}

/// Reuse the live YouTube player, or open a fresh output device for one. A
/// freshly opened player is **not** published to `App` here — the caller
/// publishes the session only on a successful first play.
async fn acquire_player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  if let Some(p) = player(app).await {
    return Some(p);
  }
  match tokio::task::spawn_blocking(LocalPlayer::new).await {
    Ok(Ok(p)) => Some(Arc::new(p)),
    Ok(Err(e)) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_audio_unavailable(&e.to_string()),
      )
      .await;
      None
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .audio_init_failed(&e.to_string()),
      )
      .await;
      None
    }
  }
}

/// Download a video's audio into a fresh tempfile, with the metadata yt-dlp
/// printed for it when it could be read. Must be awaited **without** holding
/// the `App` lock (this is the slowest download of any source).
async fn download_audio(
  source: &YouTubeSource,
  video_id: &str,
) -> Result<(NamedTempFile, Option<TrackInfo>)> {
  let tmp = NamedTempFile::with_suffix(".m4a").context("creating temp file for YouTube audio")?;
  let resolved = source.download_audio(video_id, tmp.path()).await?;
  Ok((tmp, resolved))
}

fn download_error_message(
  strings: &crate::core::i18n::status_infra::InfraStatusStrings,
  error: &anyhow::Error,
) -> String {
  if matches!(error.downcast_ref(), Some(super::YtdlpError::LiveStream)) {
    return strings.youtube_no_live.to_string();
  }
  strings.youtube_download_failed(&super::error_detail(strings, error))
}

/// Download the audio for `uri` into a tempfile, for the native queue engine's
/// off-pump fetch (playing is the queue's job — it re-checks that the queue
/// slot is still current before touching the shared player).
pub(crate) async fn download_for_queue(
  source: &YouTubeSource,
  uri: &str,
) -> Result<(NamedTempFile, Option<TrackInfo>)> {
  download_audio(source, video_id_from_uri(uri)?).await
}

/// Decode-failure hint: without ffmpeg on `$PATH`, yt-dlp leaves the download
/// as a fragmented DASH container some decoders reject.
async fn decode_hint(app: &Arc<Mutex<App>>, e: impl std::fmt::Display) -> String {
  crate::infra::app_strings(app)
    .await
    .status
    .infra
    .youtube_decode_failed(&e.to_string())
}

/// Begin playing a queue of YouTube videos, taking over the session and
/// starting at `start_idx` (clamped into range).
async fn start_youtube_queue(app: &Arc<Mutex<App>>, uris: &[String], start_idx: usize) {
  // Snapshot the track metadata under one short lock, from whichever browse
  // view the request came from.
  let mut tracks = {
    let guard = app.lock().await;
    let search: Vec<TrackInfo> = guard.search_playable_rows().cloned().collect();
    snapshot_tracks(&guard.track_table.tracks, Some(&search), uris)
  };
  if tracks.is_empty() {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .youtube_no_tracks
        .to_string(),
    )
    .await;
    return;
  }
  let index = start_idx.min(tracks.len() - 1);

  // Refuse known live streams up front. A row with unknown duration can
  // still be playable, and the downloader checks the resolved video's status.
  if !tracks[index].is_playable {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .youtube_no_live
        .to_string(),
    )
    .await;
    return;
  }

  let video_id = match tracks[index].uri.as_deref().map(video_id_from_uri) {
    Some(Ok(id)) => id.to_string(),
    _ => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_uri_invalid
          .to_string(),
      )
      .await;
      return;
    }
  };

  let source = Arc::new(build_source(app).await);

  // Only one backend owns the device at a time.
  let cancelled = {
    let mut guard = app.lock().await;
    guard.claim_decoded_sink(Source::YouTube);
    // A track change of the previous session must not stage over this start.
    guard
      .youtube_playback
      .as_mut()
      .and_then(|s| s.cancel_fetch())
  };
  release_other_backends(app).await;

  let Some(player) = acquire_player(app).await else {
    return;
  };

  // yt-dlp can take a while; let the user know something is happening.
  {
    let mut guard = app.lock().await;
    {
      let strings = guard.strings();
      guard.set_status_message(strings.status.infra.fetching(&tracks[index].name), 30)
    };
  }

  // Download off the lock, then decode on the blocking pool.
  let (tmp, resolved) = match download_audio(&source, &video_id).await {
    Ok(t) => t,
    Err(e) => {
      set_error(
        app,
        download_error_message(&crate::infra::app_strings(app).await.status.infra, &e),
      )
      .await;
      if let Some(row) = cancelled {
        resume_after_failed_start(app, row).await;
      }
      return;
    }
  };
  let path = tmp.path().to_path_buf();
  let decode_player = Arc::clone(&player);
  let result = tokio::task::spawn_blocking(move || decode_player.play_file(&path)).await;

  match result {
    Ok(Ok(())) => {
      let volume = app.lock().await.runtime_state.volume_percent;
      player.set_volume(volume);

      if let Some(track) = resolved {
        apply_resolved(&mut tracks, index, &uri_for_video_id(&video_id), track);
      }
      let display = tracks[index].name.clone();
      let mut guard = app.lock().await;
      // Publish the session exactly once, now that the source is decoding.
      let mut state = YouTubePlaybackState {
        player,
        source,
        tracks,
        index,
        advancing: false,
        tempfile: tmp,
        shuffle_backup: None,
        resume_at: None,
        fetch_id: next_fetch_id(),
        fetch: None,
        pending_index: None,
        staging: None,
        replay_waits: false,
      };
      // Honor the player-global decoded shuffle for the freshly-built queue.
      if guard.decoded_shuffle {
        state.set_shuffle(true);
      }
      guard.youtube_playback = Some(state);
      guard.set_status_message(format!("\u{266a} {display}"), 4);
      return;
    }
    Ok(Err(e)) => set_error(app, decode_hint(app, e).await).await,
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_task_failed(&e.to_string()),
      )
      .await
    }
  }
  if let Some(row) = cancelled {
    resume_after_failed_start(app, row).await;
  }
}

/// A failed start keeps the previous session: start the track change it
/// cancelled again, with that change's restore point. Its stage can already
/// have cleared the sink.
async fn resume_after_failed_start(app: &Arc<Mutex<App>>, row: usize) {
  let resume = {
    let mut guard = app.lock().await;
    let Some(s) = guard.youtube_playback.as_mut() else {
      return;
    };
    s.resume_at.take()
  };
  play_index(app, row, resume).await;
}

/// Move the YouTube queue index in `direction` and play the new track. Returns
/// `true` if YouTube owns the session (so the event is consumed).
async fn skip(app: &Arc<Mutex<App>>, direction: Direction) -> bool {
  let target = {
    let mut guard = app.lock().await;
    // A press queued before a native queue suspend: the queue holds the sink.
    if guard.youtube_playback.is_some() && guard.queue_suspended.is_some() {
      return true;
    }
    // Repeat-all wraps at the ends; Off/Repeat-one clamp.
    let mode = guard.decoded_repeat;
    let Some(s) = guard.youtube_playback.as_mut() else {
      return false; // not ours
    };
    let forward = matches!(direction, Direction::Next);
    // A press during a download moves on from the row it downloads.
    let from = s.pending_index.unwrap_or(s.index);
    let target = advance_index(from, s.tracks.len(), mode, forward);
    match target {
      // Guard the window before `play_index` from a spurious auto-advance.
      Some(_) => s.advancing = true,
      // Queue boundary: clear a latch the tick set, so it does not wedge
      // auto-advance off. A change in flight keeps it until its own commit.
      None if s.file_is_current() => s.advancing = false,
      None => {}
    }
    target
  };

  if let Some(idx) = target {
    play_index(app, idx, None).await;
  }
  true
}

/// Replay the current YouTube video (repeat-one auto-advance) via
/// [`replay_file`]. Re-decodes the **already-downloaded tempfile** — no second
/// `yt-dlp` fetch — and on failure tears the session down (rather than leaving
/// an empty sink that would re-fire replay every tick). Returns `true` if
/// YouTube owns the session.
async fn replay_current(app: &Arc<Mutex<App>>) -> bool {
  let (player, path, resume) = {
    let mut guard = app.lock().await;
    // A replay queued before a native queue suspend: the queue holds the sink,
    // and its resume brings its own restore point.
    if guard.queue_suspended.is_some() {
      if let Some(s) = guard.youtube_playback.as_mut() {
        s.resume_at = None;
        s.replay_waits = false;
        return true;
      }
    }
    let Some(s) = guard.youtube_playback.as_mut() else {
      return false; // not ours
    };
    s.advancing = true;
    // A track change still downloads: its stage applies `resume_at`, or its
    // commit hands the restore point back to a replay. `tempfile` is the
    // previous track.
    if !s.file_is_current() {
      s.replay_waits = true;
      return true;
    }
    (
      Arc::clone(&s.player),
      s.tempfile.path().to_path_buf(),
      s.resume_at
        .take()
        .or(Some(crate::infra::queue::ResumePoint {
          position_ms: 0,
          paused: s.player.is_paused(),
        })),
    )
  };
  if replay_file(player, path, resume).await {
    if let Some(s) = app.lock().await.youtube_playback.as_mut() {
      s.advancing = false;
    }
  } else {
    teardown_youtube(app).await;
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .youtube_replay_failed
        .to_string(),
    )
    .await;
  }
  true
}

/// What the locked snapshot in [`play_index`] decided to do.
enum Plan {
  Play(String, String),
  BadUri,
  /// The target row is marked as a live or upcoming stream.
  Live,
}

/// Play the queued track at `target` in the published session. The download
/// runs off the pump and `index` moves to `target` when its file is staged, so
/// `index` and the player always describe the same track. A press during the
/// download moves on from `target`, and a newer change aborts this one. Used
/// by Next/Previous, the tick's auto-advance, and the native queue's resume,
/// which passes how the track starts as `resume`.
///
/// A download failure tears the session down (same rationale as Subsonic): on
/// a network outage or a broken extractor, walking the whole queue at tick
/// speed would spray error toasts, so one failure ends playback instead.
pub(crate) async fn play_index(app: &Arc<Mutex<App>>, target: usize, resume: Option<ResumePoint>) {
  let mut guard = app.lock().await;
  // A press queued before a native queue suspend: the queue holds the sink.
  if guard.queue_suspended.is_some() {
    return;
  }
  let Some(s) = guard.youtube_playback.as_mut() else {
    return; // session torn down between dispatch and here
  };
  let Some(track) = s.tracks.get(target) else {
    // A change in flight keeps the latch until its own commit.
    if s.file_is_current() {
      s.advancing = false;
    }
    return;
  };
  let plan = if !track.is_playable {
    Plan::Live
  } else {
    match track.uri.as_deref().map(video_id_from_uri) {
      Some(Ok(id)) => Plan::Play(id.to_string(), track.name.clone()),
      _ => Plan::BadUri,
    }
  };
  let (video_id, name) = match plan {
    Plan::Play(id, name) => (id, name),
    Plan::BadUri => {
      drop(guard);
      end_with_error(app, |infra| infra.youtube_uri_invalid.to_string()).await;
      return;
    }
    Plan::Live => {
      // Same semantics as a download failure: end the session rather than
      // leave an empty sink + unmoved index, which would make auto-advance
      // re-dispatch onto the same livestream row every tick.
      drop(guard);
      end_with_error(app, |infra| infra.youtube_no_live.to_string()).await;
      return;
    }
  };

  // Cancel a superseded download. The previous file stays until the new one
  // is staged, because it still plays.
  if let Some(fetch) = s.fetch.take() {
    fetch.abort();
  }
  // A restore point left for the previous change, or the pause of a stage in
  // flight, carries only its pause. A change always has one: it says how the
  // new track starts.
  s.resume_at = Some(resume.unwrap_or_else(|| {
    s.resume_at
      .take()
      .or(s.staging)
      .map(|point| ResumePoint {
        position_ms: 0,
        ..point
      })
      .unwrap_or_default()
  }));
  s.pending_index = Some(target);
  s.advancing = true;
  s.fetch_id = next_fetch_id();
  let fetch_id = s.fetch_id;
  let source = Arc::clone(&s.source);
  let task_app = Arc::clone(app);
  let task = tokio::spawn(async move {
    let downloaded = download_audio(&source, &video_id).await;
    finish_fetch(&task_app, fetch_id, &video_id, downloaded).await;
  });
  s.fetch = Some(task.abort_handle());
  let message = guard.strings().status.infra.fetching(&name);
  guard.set_status_message(message, 30);
}

/// A downloaded track and the stage it holds on the player.
struct StagedTrack {
  fetch_id: u64,
  player: Arc<LocalPlayer>,
  stage: u64,
  row: usize,
  uri: String,
  tmp: NamedTempFile,
  resolved: Option<TrackInfo>,
}

/// Claim a finished download while the session still waits for it, then stage
/// it paused. From the claim on, a newer change no longer aborts this task: it
/// supersedes the stage through the player's stage generation, and a cancel
/// does the same. A stale download is dropped with its file.
async fn finish_fetch(
  app: &Arc<Mutex<App>>,
  fetch_id: u64,
  video_id: &str,
  downloaded: Result<(NamedTempFile, Option<TrackInfo>)>,
) {
  let (tmp, resolved) = match downloaded {
    Ok(downloaded) => downloaded,
    Err(e) => {
      let message = download_error_message(&crate::infra::app_strings(app).await.status.infra, &e);
      fail_fetch(app, fetch_id, message).await;
      return;
    }
  };
  let (player, resume, track) = {
    let mut guard = app.lock().await;
    if guard.queue_owns_playback() {
      return;
    }
    let Some(s) = guard
      .youtube_playback
      .as_mut()
      .filter(|s| s.fetch_id == fetch_id)
    else {
      return; // a newer change, a cancel or a teardown replaced this download
    };
    // How the track starts stays readable until the commit, and a press
    // during the stage changes it.
    let resume = s.resume_at.take().unwrap_or_default();
    s.staging = Some(resume);
    s.replay_waits = false;
    s.fetch = None;
    let track = StagedTrack {
      fetch_id,
      player: Arc::clone(&s.player),
      stage: s.player.begin_stage(),
      row: s.pending_index.unwrap_or(s.index),
      uri: uri_for_video_id(video_id),
      tmp,
      resolved,
    };
    (Arc::clone(&s.player), resume, track)
  };

  let (stage, path) = (track.stage, track.tmp.path().to_path_buf());
  let staged = tokio::task::spawn_blocking(move || {
    player.stage_file_at(stage, &path)?;
    if resume.position_ms > 0 && player.stage_is_current(stage) {
      let _ = player.seek(Duration::from_millis(resume.position_ms));
    }
    Ok::<(), anyhow::Error>(())
  })
  .await;
  match staged {
    Ok(Ok(())) => {
      commit_index(app, track, true).await;
    }
    Ok(Err(e)) => {
      if !commit_index(app, track, false).await {
        let message = decode_hint(app, e).await;
        fail_fetch(app, fetch_id, message).await;
      }
    }
    Err(e) => {
      if !commit_index(app, track, false).await {
        let message = crate::infra::app_strings(app)
          .await
          .status
          .infra
          .youtube_task_failed(&e.to_string());
        fail_fetch(app, fetch_id, message).await;
      }
    }
  }
}

/// A failed download: tear the session down only if it still waits for this
/// download, and report the error. Under the native queue the session stays
/// for the queue's resume, which downloads again.
async fn fail_fetch(app: &Arc<Mutex<App>>, fetch_id: u64, message: String) {
  let mut guard = app.lock().await;
  if guard
    .youtube_playback
    .as_ref()
    .is_none_or(|s| s.fetch_id != fetch_id)
  {
    return;
  }
  if guard.queue_owns_playback() {
    log::warn!("[youtube] {message}");
    return;
  }
  let mut session = guard.youtube_playback.take();
  // This task can be the fetch, and it ends here: the session drop must not abort it.
  if let Some(s) = session.as_mut() {
    s.fetch = None;
  }
  guard.set_error_status_message(message, 6);
  drop(guard);
  if let Some(s) = session {
    Arc::clone(&s.player).stop_detached_holding(s);
  }
}

/// The row that holds `uri`: `hint` while it still does (a shuffle moves rows).
fn row_of(tracks: &[TrackInfo], hint: usize, uri: &str) -> usize {
  if tracks.get(hint).and_then(|t| t.uri.as_deref()) == Some(uri) {
    return hint;
  }
  tracks
    .iter()
    .position(|t| t.uri.as_deref() == Some(uri))
    .unwrap_or(hint)
}

/// Commit a staged download: `index` moves to its row and `tempfile` to its
/// file, then the track plays unless it starts paused. The previous file is
/// dropped here, which is safe: the stage already cleared it from the sink.
/// A stage that a newer change superseded before its claim is committed while
/// the session waits for that change, because its track is the one in the
/// sink. `resolved` replaces the row while it is the URI's placeholder (#716),
/// and otherwise only fills a missing duration.
///
/// Returns `false` when nothing was committed: a stale or cancelled stage, or
/// one that failed with no device recovery to replay it.
async fn commit_index(app: &Arc<Mutex<App>>, track: StagedTrack, staged: bool) -> bool {
  let mut guard = app.lock().await;
  let Some(s) = guard.youtube_playback.as_mut() else {
    return false;
  };
  let current = s.fetch_id == track.fetch_id;
  // A device recovery during the stage reopened the sink and left a restore point.
  let recovered = current && s.resume_at.is_some();
  // No later stage, cancel or session took this player's sink.
  let in_sink = Arc::ptr_eq(&s.player, &track.player) && s.player.stage_is_current(track.stage);
  // The staging point is this stage's while it holds the sink or the session
  // waits for it: it ends here.
  let staging = if in_sink || current {
    s.staging.take()
  } else {
    None
  };
  let committed = current || (staged && in_sink && !s.file_is_current());
  if !committed || !(staged || recovered) {
    return false;
  }
  let row = if current {
    s.pending_index.unwrap_or(track.row)
  } else {
    row_of(&s.tracks, track.row, &track.uri)
  };
  s.index = row;
  s.tempfile = track.tmp;
  if let Some(resolved) = track.resolved {
    apply_resolved(&mut s.tracks, row, &track.uri, resolved);
  }
  let play = in_sink && !staging.is_some_and(|point| point.paused);
  if !current {
    // The newer change keeps the latch; this track plays until it stages.
    if play {
      s.player.resume();
    }
    return true;
  }
  s.pending_index = None;
  if recovered {
    // The recovery's replay restages this file on the new sink. A replay that
    // already ran found the change in flight and waits for this commit.
    if std::mem::take(&mut s.replay_waits) {
      guard.dispatch_decoded_followup(IoEvent::ReplayCurrentTrack);
    }
    return true;
  }
  if play {
    s.player.resume();
  }
  s.advancing = false;
  let display = s.tracks.get(row).map(|t| t.name.clone());
  if let Some(display) = display {
    guard.set_status_message(format!("\u{266a} {display}"), 4);
  }
  true
}

/// Tear the session down and report `message`, picked from the localized strings.
async fn end_with_error(
  app: &Arc<Mutex<App>>,
  message: impl FnOnce(&crate::core::i18n::status_infra::InfraStatusStrings) -> String,
) {
  teardown_youtube(app).await;
  let message = message(&crate::infra::app_strings(app).await.status.infra);
  set_error(app, message).await;
}

/// End the YouTube session, releasing the output device and cleaning up the
/// current tempfile.
pub async fn teardown_youtube(app: &Arc<Mutex<App>>) {
  // Take under the lock, stop off it: a sink clear waits for the audio thread.
  let session = app.lock().await.youtube_playback.take();
  if let Some(s) = session {
    // Dropping `s` drops the tempfile (cleanup) and, if it held the last
    // reference, the keepalive thread exits and the device is released.
    Arc::clone(&s.player).stop_detached_holding(s);
  }
}

async fn set_error(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_error_status_message(message, 6);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::pagination::Paged;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  #[test]
  fn a_download_rejected_as_live_uses_the_same_message_as_a_known_live_row() {
    let error = super::super::YtdlpError::LiveStream.into();
    for strings in [
      &crate::core::i18n::EN,
      &crate::core::i18n::ZH_HANS,
      &crate::core::i18n::ZH_HANT,
    ] {
      let strings = &strings.status.infra;
      assert_eq!(
        download_error_message(strings, &error),
        strings.youtube_no_live
      );
    }
  }

  #[test]
  fn a_missing_audio_file_reports_the_download_failure_in_each_language() {
    for strings in [
      &crate::core::i18n::EN,
      &crate::core::i18n::ZH_HANS,
      &crate::core::i18n::ZH_HANT,
    ] {
      let strings = &strings.status.infra;
      let message = download_error_message(strings, &super::super::YtdlpError::NoAudioFile.into());
      assert_eq!(
        message,
        strings.youtube_download_failed(strings.youtube_no_audio_file)
      );
      assert!(message.contains("SPOTATUI_YTDLP_ARGS"));
      let other = anyhow::anyhow!("HTTP Error 403");
      assert_eq!(
        download_error_message(strings, &other),
        strings.youtube_download_failed("HTTP Error 403")
      );
    }
  }

  fn test_app() -> App {
    let (tx, _rx) = channel();
    App::new(tx, UserConfig::new(), Some(SystemTime::now()))
  }

  fn video(uri: &str, name: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(uri.to_string()),
      name: name.to_string(),
      artists: vec!["Channel".to_string()],
      album: "YouTube".to_string(),
      duration_ms: 1000,
      id: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    }
  }

  fn app_with_youtube_session(row: TrackInfo) -> Arc<Mutex<App>> {
    let tempfile = NamedTempFile::new().unwrap();
    // A path underneath a regular file cannot resolve to a real executable.
    let missing = tempfile
      .path()
      .join("yt-dlp")
      .to_string_lossy()
      .into_owned();
    let mut state = test_app();
    state.user_config.behavior.ytdlp_path = Some(missing.clone());
    state.youtube_playback = Some(YouTubePlaybackState {
      player: Arc::new(LocalPlayer::without_audio_device()),
      source: Arc::new(YouTubeSource::new(Some(missing))),
      tracks: vec![row],
      index: 0,
      advancing: false,
      tempfile,
      shuffle_backup: None,
      resume_at: None,
      fetch_id: next_fetch_id(),
      fetch: None,
      pending_index: None,
      staging: None,
      replay_waits: false,
    });
    Arc::new(Mutex::new(state))
  }

  #[tokio::test]
  async fn a_non_live_video_with_unknown_duration_reaches_the_downloader() {
    let video = serde_json::from_str(
      r#"{"id":"recorded123","title":"Recorded set","duration":null,"live_status":"not_live"}"#,
    )
    .unwrap();
    let row = super::super::video_to_track_info(&video);
    let app = app_with_youtube_session(row.clone());
    let uri = row.uri.clone().unwrap();
    app
      .lock()
      .await
      .set_search_results(crate::core::app::SearchResult {
        tracks: Some(Paged {
          items: vec![row],
          total: 1,
          ..Default::default()
        }),
        ..Default::default()
      });
    assert!(route_youtube_event(&app, &IoEvent::StartPlayback(Some(uri), None, None)).await);
    assert!(app
      .lock()
      .await
      .status_message()
      .is_some_and(|m| m.contains("yt-dlp")));

    play_index(&app, 0, None).await;
    assert!(app
      .lock()
      .await
      .youtube_playback
      .as_ref()
      .is_some_and(|s| { s.pending_index == Some(0) && s.fetch.is_some() }));
  }

  #[tokio::test]
  async fn a_saved_youtube_video_without_duration_reaches_the_downloader() {
    let saved = serde_yaml::from_str("video_id: saved123\ntitle: Saved recording").unwrap();
    let row = super::super::playlists::stored_to_track_info(&saved);
    let app = app_with_youtube_session(row);

    let resume = ResumePoint {
      position_ms: 50,
      paused: true,
    };
    play_index(&app, 0, Some(resume)).await;

    let guard = app.lock().await;
    let session = guard.youtube_playback.as_ref().unwrap();
    assert_eq!(session.pending_index, Some(0));
    assert!(session.fetch.is_some());
    assert_eq!(session.resume_at.unwrap().position_ms, 50);
    assert!(session.resume_at.unwrap().paused);
  }

  /// Search/transport events that are not YouTube's must fall through.
  #[tokio::test]
  async fn foreign_events_fall_through_without_a_session() {
    let app = Arc::new(Mutex::new(test_app()));
    // No YouTube session: transport events are not ours.
    assert!(!route_youtube_event(&app, &IoEvent::PausePlayback).await);
    assert!(!route_youtube_event(&app, &IoEvent::NextTrack).await);
    assert!(!route_youtube_event(&app, &IoEvent::Seek(1000)).await);
    assert!(!route_youtube_event(&app, &IoEvent::StartPlayback(None, None, None)).await);
    // A Spotify start falls through (and there is nothing to tear down).
    assert!(
      !route_youtube_event(
        &app,
        &IoEvent::StartPlayback(Some("spotify:track:x".to_string()), None, None)
      )
      .await
    );
    // Other sources' URIs are not ours either.
    assert!(
      !route_youtube_event(
        &app,
        &IoEvent::StartPlayback(Some("radio:https://x.example/s".to_string()), None, None)
      )
      .await
    );
  }

  /// A youtube: start with no matching browse row (an MCP or AI DJ
  /// `play_now`) is ours and goes on to the download instead of being refused
  /// as a livestream (#716). The fixture supplies an in-memory player and a
  /// yt-dlp path that cannot be executed.
  #[tokio::test]
  async fn an_off_screen_youtube_start_is_not_refused_as_a_livestream() {
    let app = app_with_youtube_session(video("youtube:current", "Current video"));
    assert!(
      route_youtube_event(
        &app,
        &IoEvent::StartPlayback(None, Some(vec!["youtube:abc123".to_string()]), Some(0))
      )
      .await
    );
    let guard = app.lock().await;
    let message = guard.status_message().unwrap_or_default();
    assert!(
      message.contains("yt-dlp"),
      "the start should reach the download, got {message:?}"
    );
  }

  /// A known live or upcoming stream gets a clear message before downloading.
  #[tokio::test]
  async fn known_stream_rows_are_refused_from_search_and_the_queue() {
    for live_status in ["is_live", "is_upcoming"] {
      let video = serde_json::from_value(serde_json::json!({
        "id": "live12345",
        "title": "Lofi Radio",
        "duration": 60,
        "live_status": live_status
      }))
      .unwrap();
      let row = super::super::video_to_track_info(&video);
      let app = app_with_youtube_session(row.clone());
      let uri = row.uri.clone().unwrap();
      app
        .lock()
        .await
        .set_search_results(crate::core::app::SearchResult {
          tracks: Some(Paged {
            items: vec![row],
            total: 1,
            ..Default::default()
          }),
          ..Default::default()
        });
      assert!(route_youtube_event(&app, &IoEvent::StartPlayback(Some(uri), None, None)).await);
      {
        let mut guard = app.lock().await;
        assert_eq!(
          guard.status_message(),
          Some(guard.strings().status.infra.youtube_no_live)
        );
        let session = guard.youtube_playback.as_ref().unwrap();
        assert!(session.fetch.is_none());
        guard.clear_status_message();
      }
      play_index(&app, 0, None).await;
      let guard = app.lock().await;
      assert!(guard.youtube_playback.is_none());
      assert_eq!(
        guard.status_message(),
        Some(guard.strings().status.infra.youtube_no_live)
      );
    }
  }

  /// Full local-playlist lifecycle through the dispatch, exactly as the
  /// runtime pump drives it: create → list → add (metadata resolved from a
  /// fake search view) → open → duplicate-add no-op → remove → delete. No
  /// network, no audio device — the default test path is already isolated.
  #[tokio::test]
  async fn playlist_lifecycle_through_dispatch() {
    let path = super::super::playlists::default_playlists_path().unwrap();

    let (tx, rx) = channel();
    let app = Arc::new(Mutex::new(App::new(tx, UserConfig::new(), None)));

    // Empty file → empty sidebar list.
    assert!(route_youtube_event(&app, &IoEvent::GetYouTubePlaylists).await);
    assert!(app.lock().await.youtube_playlists().is_empty());

    // Create a playlist; the sidebar refreshes.
    assert!(route_youtube_event(&app, &IoEvent::CreateYouTubePlaylist("Focus".to_string())).await);
    let playlist_uri = {
      let guard = app.lock().await;
      assert_eq!(guard.youtube_playlists().len(), 1);
      assert_eq!(guard.youtube_playlists()[0].name, "Focus");
      guard.youtube_playlists()[0].uri.clone()
    };

    // Fake a search view holding the video's metadata, then add it by id —
    // exactly what the picker dialog dispatches.
    {
      let mut guard = app.lock().await;
      // The search row's id field carries the bare video id.
      let mut row = video("youtube:vid1234", "Cool Song");
      row.id = Some("vid1234".to_string());
      guard.set_search_results(crate::core::app::SearchResult {
        tracks: Some(Paged {
          items: vec![row],
          total: 1,
          ..Default::default()
        }),
        ..Default::default()
      });
    }
    assert!(
      route_youtube_event(
        &app,
        &IoEvent::AddTrackToYouTubePlaylist(playlist_uri.clone(), "vid1234".to_string())
      )
      .await
    );
    assert_eq!(
      app.lock().await.youtube_playlists()[0].track_count,
      1,
      "sidebar count must refresh after an add"
    );

    // Adding the same video again is a friendly no-op.
    assert!(
      route_youtube_event(
        &app,
        &IoEvent::AddTrackToYouTubePlaylist(playlist_uri.clone(), "vid1234".to_string())
      )
      .await
    );
    assert_eq!(app.lock().await.youtube_playlists()[0].track_count, 1);

    // Open the playlist into the shared track table.
    app
      .lock()
      .await
      .open_source_playlist_tracks(playlist_uri.clone());
    let older_open = rx.try_recv().unwrap();
    app
      .lock()
      .await
      .open_source_playlist_tracks(playlist_uri.clone());
    assert!(route_youtube_event(&app, &older_open).await);
    assert!(app.lock().await.youtube_open_playlist.is_none());
    assert!(route_youtube_event(&app, &rx.try_recv().unwrap()).await);
    {
      let guard = app.lock().await;
      assert_eq!(guard.track_table.tracks.len(), 1);
      assert_eq!(guard.track_table.tracks[0].name, "Cool Song");
      assert_eq!(
        guard.track_table.tracks[0].uri.as_deref(),
        Some("youtube:vid1234")
      );
      assert_eq!(
        guard.youtube_open_playlist.as_deref(),
        Some(playlist_uri.as_str())
      );
    }

    // Remove the track; the open table refreshes in place.
    assert!(
      route_youtube_event(
        &app,
        &IoEvent::RemoveTrackFromYouTubePlaylist(playlist_uri.clone(), "vid1234".to_string())
      )
      .await
    );
    {
      let guard = app.lock().await;
      assert!(
        guard.track_table.tracks.is_empty(),
        "open table must refresh"
      );
      assert_eq!(guard.youtube_playlists()[0].track_count, 0);
    }

    // Delete the playlist; the sidebar refreshes and the open marker clears.
    assert!(route_youtube_event(&app, &IoEvent::DeleteYouTubePlaylist(playlist_uri)).await);
    {
      let guard = app.lock().await;
      assert!(guard.youtube_playlists().is_empty());
      assert!(guard.youtube_open_playlist.is_none());
    }

    // And the file on disk reflects all of it (empty playlists list).
    let on_disk = super::super::playlists::load(&path).unwrap();
    assert!(on_disk.playlists.is_empty());
  }

  /// End-to-end dispatch test: drive `route_youtube_event` exactly as the
  /// runtime pump does — search, play a result, advance the queue, and tear
  /// down on a foreign start. Ignored (needs yt-dlp, network, AND an audio
  /// output device); run:
  /// `cargo test --features youtube -- --ignored live_dispatch`
  #[tokio::test(flavor = "multi_thread")]
  #[ignore = "requires yt-dlp on PATH, network, AND an audio output device"]
  async fn live_dispatch_search_play_and_advance() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;

    // Search populates the songs block.
    assert!(
      route_youtube_event(
        &app,
        &IoEvent::GetYouTubeSearchResults("daft punk get lucky".to_string(), rev, generation)
      )
      .await
    );
    tokio::time::timeout(Duration::from_secs(60), async {
      while app.lock().await.is_source_search_running() {
        tokio::time::sleep(Duration::from_millis(100)).await;
      }
    })
    .await
    .expect("the search finished");
    let uris: Vec<String> = app
      .lock()
      .await
      .search_results()
      .tracks
      .as_ref()
      .expect("search populated the songs block")
      .items
      .iter()
      .filter_map(|t| t.uri.clone())
      .collect();
    assert!(uris.len() >= 2, "need >=2 results to test advance");

    // Start the queue at index 0 — downloads + plays the first video.
    assert!(
      route_youtube_event(&app, &IoEvent::StartPlayback(None, Some(uris), Some(0))).await,
      "youtube StartPlayback must be consumed"
    );
    {
      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().expect("session published");
      assert_eq!(s.index, 0);
      assert!(!s.player.is_paused(), "should be playing");
    }

    // Pause/resume are ours while the session lives.
    assert!(route_youtube_event(&app, &IoEvent::PausePlayback).await);
    assert!(app
      .lock()
      .await
      .youtube_playback
      .as_ref()
      .is_some_and(|s| s.player.is_paused()));
    assert!(route_youtube_event(&app, &IoEvent::StartPlayback(None, None, None)).await);

    // Advance: the download runs off the pump, and the index moves when the
    // new file is staged.
    assert!(route_youtube_event(&app, &IoEvent::NextTrack).await);
    tokio::time::timeout(Duration::from_secs(60), async {
      while app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .is_some_and(|s| s.advancing)
      {
        tokio::time::sleep(Duration::from_millis(100)).await;
      }
    })
    .await
    .expect("the next video was staged");
    assert!(app
      .lock()
      .await
      .youtube_playback
      .as_ref()
      .is_some_and(|s| s.file_is_current() && s.index == 1));

    // A foreign (Spotify) start tears the session down and falls through.
    assert!(
      !route_youtube_event(
        &app,
        &IoEvent::StartPlayback(Some("spotify:track:x".to_string()), None, None)
      )
      .await,
      "a non-youtube start must fall through to the network"
    );
    assert!(
      app.lock().await.youtube_playback.is_none(),
      "a foreign start must tear down the YouTube session (device handoff)"
    );
  }

  #[tokio::test]
  async fn missing_playlist_tracks_marks_status_as_error() {
    let (tx, rx) = channel();
    let app = Arc::new(Mutex::new(App::new(
      tx,
      UserConfig::new(),
      Some(SystemTime::now()),
    )));
    app
      .lock()
      .await
      .open_source_playlist_tracks("youtube:playlist:missing-test-1204".into());
    let event = rx
      .try_recv()
      .expect("opening a youtube playlist dispatches its load");

    assert!(route_youtube_event(&app, &event).await);

    let app = app.lock().await;
    assert!(app.track_table.tracks.is_empty());
    assert!(app.status_message().is_some());
    assert!(app.status_message_is_error());
  }

  #[tokio::test]
  async fn set_error_marks_status_as_error() {
    let app = Arc::new(Mutex::new(test_app()));
    set_error(&app, "YouTube playlist error".into()).await;
    let app = app.lock().await;
    assert_eq!(app.status_message(), Some("YouTube playlist error"));
    assert!(app.status_message_is_error());
  }

  #[tokio::test]
  async fn stale_youtube_search_is_dropped_after_source_switch() {
    let app = Arc::new(Mutex::new(test_app()));
    let dir = tempfile::tempdir().unwrap();
    {
      let mut guard = app.lock().await;
      guard.state_path = Some(dir.path().join("state.yml"));
      guard.set_active_source(crate::core::source::Source::YouTube);
    }

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
    let (generation, rev) = submit(&app).await;
    let task_app = Arc::clone(&app);
    let task = track_youtube_search(&app, generation, rev, async move {
      run_youtube_search_with(&task_app, rev, generation, "Kygo Firestone", async move {
        let _ = ready_tx.send(());
        let _ = finish_rx.await;
        one_result()
      })
      .await;
    })
    .await
    .expect("the newest search starts");

    ready_rx.await.unwrap();
    app
      .lock()
      .await
      .set_active_source(crate::core::source::Source::Spotify);
    let _ = finish_tx.send(());
    // The switch aborts the search, so the task may end cancelled.
    let _ = task.await;

    let guard = app.lock().await;
    assert_eq!(guard.active_source, crate::core::source::Source::Spotify);
    assert!(guard.search_results().tracks.is_none());
    assert!(guard.search_results().query.is_none());
  }

  #[tokio::test]
  async fn queued_youtube_search_superseded_before_start_is_dropped() {
    let app = Arc::new(Mutex::new(test_app()));
    let dir = tempfile::tempdir().unwrap();
    let (_tx, _rx) = std::sync::mpsc::channel();
    let (generation, stale_rev) = {
      let mut guard = App::new(_tx, crate::core::user_config::UserConfig::new(), None);
      guard.state_path = Some(dir.path().join("state.yml"));
      guard.user_config.behavior.ytdlp_path =
        Some(dir.path().join("missing-yt-dlp").display().to_string());
      guard.set_active_source(Source::YouTube);
      let generation = guard.begin_youtube_search();
      let rev = guard.source_revision();
      guard.set_active_source(Source::Spotify);
      *app.lock().await = guard;
      (generation, rev)
    };

    let event = IoEvent::GetYouTubeSearchResults("Kygo".to_string(), stale_rev, generation);
    assert!(route_youtube_event(&app, &event).await);
    let guard = app.lock().await;
    assert_eq!(guard.active_source, Source::Spotify);
    assert!(
      !guard.is_source_search_running(),
      "a search queued before the source switch must not start"
    );
    assert!(guard.status_message().is_none());
    assert!(guard.search_results().tracks.is_none());
  }

  /// Submit a search the way `Action::SearchActiveSource` does.
  async fn submit(app: &Arc<Mutex<App>>) -> (u64, u64) {
    let mut guard = app.lock().await;
    let generation = guard.begin_youtube_search();
    (generation, guard.source_revision())
  }

  #[tokio::test]
  async fn a_queued_search_older_than_the_newest_submission_never_starts() {
    let app = Arc::new(Mutex::new(test_app()));
    let (older, rev) = submit(&app).await;
    let _newer = submit(&app).await;

    let event = IoEvent::GetYouTubeSearchResults("a".to_string(), rev, older);
    assert!(route_youtube_event(&app, &event).await);
    assert!(!app.lock().await.is_source_search_running());

    let (dropped_tx, mut dropped_rx) = tokio::sync::oneshot::channel();
    let signal = SignalOnDrop(Some(dropped_tx));
    let started = track_youtube_search(&app, older, rev, async move {
      let _signal = signal;
    })
    .await;
    assert!(started.is_none());
    assert!(
      dropped_rx.try_recv().is_ok(),
      "the stale search was dropped unrun"
    );
  }

  #[tokio::test]
  async fn a_spotify_search_supersedes_the_running_youtube_search() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;

    app
      .lock()
      .await
      .apply(crate::core::action::Action::Search("b".into()));

    run_youtube_search_with(&app, rev, generation, "a", async { one_result() }).await;
    assert!(app.lock().await.search_results().tracks.is_none());
  }

  struct SignalOnDrop(Option<tokio::sync::oneshot::Sender<()>>);

  impl Drop for SignalOnDrop {
    fn drop(&mut self) {
      if let Some(tx) = self.0.take() {
        let _ = tx.send(());
      }
    }
  }

  #[tokio::test]
  async fn a_replaced_youtube_search_is_aborted() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    let signal = SignalOnDrop(Some(dropped_tx));
    track_youtube_search(&app, generation, rev, async move {
      let _signal = signal;
      std::future::pending::<()>().await;
    })
    .await
    .expect("the newest search starts");
    assert!(app.lock().await.is_source_search_running());

    track_youtube_search(&app, generation, rev, std::future::pending())
      .await
      .expect("the same search starts again");

    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
      .await
      .expect("the older search was aborted")
      .unwrap();
    assert!(app.lock().await.is_source_search_running());
  }

  fn one_result() -> Result<(Vec<TrackInfo>, bool)> {
    Ok((vec![video("youtube:vid1", "Firestone")], true))
  }

  fn video_titles(app: &App) -> Option<Vec<&str>> {
    let videos = app.search_results().videos.as_ref()?;
    Some(videos.items.iter().map(|v| v.name.as_str()).collect())
  }

  #[tokio::test]
  async fn the_videos_of_a_youtube_search_come_after_its_songs() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;

    assert!(run_youtube_search_with(&app, rev, generation, "a", async { one_result() }).await);
    assert!(app.lock().await.search_results().videos.is_none());
    run_youtube_video_search_with(&app, rev, generation, "a", async {
      Ok(vec![video("youtube:clip1", "Firestone (Official Video)")])
    })
    .await;

    let guard = app.lock().await;
    assert_eq!(
      guard.search_results().tracks.as_ref().unwrap().items.len(),
      1
    );
    assert_eq!(
      video_titles(&guard),
      Some(vec!["Firestone (Official Video)"])
    );
  }

  #[tokio::test]
  async fn a_failed_video_search_keeps_the_songs_without_an_error() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;

    run_youtube_search_with(&app, rev, generation, "a", async { one_result() }).await;
    run_youtube_video_search_with(&app, rev, generation, "a", async {
      Err(anyhow::anyhow!("boom"))
    })
    .await;

    let guard = app.lock().await;
    assert!(guard.search_results().tracks.is_some());
    assert!(guard.search_results().videos.is_none());
    assert!(guard.status_message().is_none());
  }

  #[tokio::test]
  async fn the_yt_dlp_fallback_rows_ask_for_no_video_search() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;

    let fallback = async { Ok((vec![video("youtube:vid1", "Firestone")], false)) };
    assert!(!run_youtube_search_with(&app, rev, generation, "a", fallback).await);
    assert!(app.lock().await.search_results().tracks.is_some());
  }

  #[tokio::test]
  async fn the_videos_of_an_older_search_are_dropped() {
    let app = Arc::new(Mutex::new(test_app()));
    let (older, rev) = submit(&app).await;
    run_youtube_search_with(&app, rev, older, "a", async { one_result() }).await;
    let (newer, _) = submit(&app).await;
    run_youtube_search_with(&app, rev, newer, "b", async { one_result() }).await;

    let stale = async { Ok(vec![video("youtube:clip1", "Stale")]) };
    run_youtube_video_search_with(&app, rev, older, "a", stale).await;
    assert!(app.lock().await.search_results().videos.is_none());

    // The same generation with another query text is also refused.
    let other_query = async { Ok(vec![video("youtube:clip1", "Stale")]) };
    run_youtube_video_search_with(&app, rev, newer, "a", other_query).await;
    assert!(app.lock().await.search_results().videos.is_none());
  }

  #[tokio::test]
  async fn a_started_video_row_keeps_its_searched_metadata() {
    let app = Arc::new(Mutex::new(test_app()));
    let (generation, rev) = submit(&app).await;
    run_youtube_search_with(&app, rev, generation, "a", async { one_result() }).await;
    let mut clip = video("youtube:clip1234567", "Firestone (Official Video)");
    clip.artists = vec!["Kygo".into()];
    clip.duration_ms = 271_000;
    run_youtube_video_search_with(&app, rev, generation, "a", async { Ok(vec![clip]) }).await;

    let guard = app.lock().await;
    let search: Vec<TrackInfo> = guard.search_playable_rows().cloned().collect();
    let rows = snapshot_tracks(&[], Some(&search), &["youtube:clip1234567".to_string()]);
    assert_eq!(rows[0].artists, vec!["Kygo".to_string()]);
    assert_eq!(rows[0].duration_ms, 271_000);
    assert_eq!(
      find_video_row(&guard, "clip1234567").map(|row| row.name),
      Some("Firestone (Official Video)".to_string())
    );
  }

  #[tokio::test]
  async fn only_the_newest_youtube_search_publishes() {
    let app = Arc::new(Mutex::new(test_app()));
    let (older, rev) = submit(&app).await;
    let (newer, _) = submit(&app).await;

    run_youtube_search_with(&app, rev, older, "a", async { one_result() }).await;
    run_youtube_search_with(&app, rev, older, "a", async {
      Err(anyhow::anyhow!("boom"))
    })
    .await;
    {
      let guard = app.lock().await;
      assert!(guard.search_results().tracks.is_none());
      assert!(guard.status_message().is_none());
    }

    run_youtube_search_with(&app, rev, newer, "b", async { one_result() }).await;
    assert!(app.lock().await.search_results().tracks.is_some());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn a_youtube_search_does_not_hold_up_the_pump() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("yt-dlp");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = Arc::new(Mutex::new(test_app()));
    {
      let mut guard = app.lock().await;
      guard.state_path = Some(dir.path().join("state.yml"));
      guard.user_config.behavior.ytdlp_path = Some(script.display().to_string());
      guard.set_active_source(Source::YouTube);
    }
    let (generation, rev) = submit(&app).await;

    let event = IoEvent::GetYouTubeSearchResults("Kygo".to_string(), rev, generation);
    let handled = tokio::time::timeout(Duration::from_secs(5), route_youtube_event(&app, &event))
      .await
      .expect("the router returns while yt-dlp still runs");

    assert!(handled);
    assert!(app.lock().await.is_source_search_running());
    app.lock().await.set_active_source(Source::Spotify);
  }

  #[tokio::test]
  async fn submitting_a_youtube_search_aborts_the_running_one_at_once() {
    let app = Arc::new(Mutex::new(test_app()));
    let dir = tempfile::tempdir().unwrap();
    {
      let mut guard = app.lock().await;
      guard.state_path = Some(dir.path().join("state.yml"));
      guard.set_active_source(Source::YouTube);
    }
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    let signal = SignalOnDrop(Some(dropped_tx));
    let (generation, rev) = submit(&app).await;
    track_youtube_search(&app, generation, rev, async move {
      let _signal = signal;
      std::future::pending::<()>().await;
    })
    .await
    .expect("the newest search starts");

    app
      .lock()
      .await
      .apply(crate::core::action::Action::SearchActiveSource("b".into()));

    assert!(!app.lock().await.is_source_search_running());
    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
      .await
      .expect("the older search was aborted before the pump saw the new one")
      .unwrap();
  }

  #[tokio::test]
  async fn a_source_switch_aborts_the_running_youtube_search() {
    let app = Arc::new(Mutex::new(test_app()));
    let dir = tempfile::tempdir().unwrap();
    {
      let mut guard = app.lock().await;
      guard.state_path = Some(dir.path().join("state.yml"));
      guard.set_active_source(Source::YouTube);
    }
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
    let signal = SignalOnDrop(Some(dropped_tx));
    let (generation, rev) = submit(&app).await;
    track_youtube_search(&app, generation, rev, async move {
      let _signal = signal;
      std::future::pending::<()>().await;
    })
    .await
    .expect("the newest search starts");

    app.lock().await.set_active_source(Source::Spotify);

    assert!(!app.lock().await.is_source_search_running());
    tokio::time::timeout(Duration::from_secs(5), dropped_rx)
      .await
      .expect("the search was aborted")
      .unwrap();
  }

  #[tokio::test]
  async fn a_finished_youtube_search_stops_showing_as_running() {
    let app = Arc::new(Mutex::new(test_app()));
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
    let (generation, rev) = submit(&app).await;
    track_youtube_search(&app, generation, rev, async move {
      let _ = finish_rx.await;
    })
    .await
    .expect("the newest search starts");
    assert!(app.lock().await.is_source_search_running());

    finish_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
      while app.lock().await.is_source_search_running() {
        tokio::task::yield_now().await;
      }
    })
    .await
    .expect("the search stops showing as running once it ends");
  }

  /// Sessions over a device-free player.
  #[cfg(all(feature = "local-files", feature = "internet-radio"))]
  mod session {
    use super::*;

    /// Download stamps above any that `next_fetch_id` hands out in a test run.
    const OLDER: u64 = u64::MAX - 2;
    const CURRENT: u64 = u64::MAX - 1;
    const NEWER: u64 = u64::MAX;

    pub(super) fn session(
      player: Arc<LocalPlayer>,
      tracks: Vec<TrackInfo>,
      index: usize,
    ) -> YouTubePlaybackState {
      YouTubePlaybackState {
        player,
        source: Arc::new(YouTubeSource::new(Some(
          "spotatui-test-missing-yt-dlp".into(),
        ))),
        tracks,
        index,
        advancing: false,
        tempfile: NamedTempFile::new().unwrap(),
        shuffle_backup: None,
        resume_at: None,
        fetch_id: 0,
        fetch: None,
        pending_index: None,
        staging: None,
        replay_waits: false,
      }
    }

    /// Pulls the test output on a thread, as an audio device does, until dropped.
    struct Driven(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for Driven {
      fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
      }
    }

    fn drive(mut output: rodio::mixer::MixerSource) -> Driven {
      let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
      let flag = Arc::clone(&stop);
      std::thread::spawn(move || {
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
          for _ in output.by_ref().take(441) {}
          std::thread::sleep(Duration::from_millis(1));
        }
      });
      Driven(stop)
    }

    fn three_videos() -> Vec<TrackInfo> {
      vec![
        video("youtube:vid1", "One"),
        video("youtube:vid2", "Two"),
        video("youtube:vid3", "Three"),
      ]
    }

    /// `app` with a session at `index` whose change `fetch_id` to `pending` still downloads.
    fn fetching(
      mut app: App,
      index: usize,
      pending: usize,
      fetch_id: u64,
    ) -> (Arc<Mutex<App>>, Arc<LocalPlayer>, Driven) {
      let (player, output) = LocalPlayer::playing_for_test();
      let mut s = session(Arc::clone(&player), three_videos(), index);
      s.advancing = true;
      s.fetch_id = fetch_id;
      s.pending_index = Some(pending);
      s.fetch = Some(tokio::spawn(std::future::pending::<()>()).abort_handle());
      app.youtube_playback = Some(s);
      (Arc::new(Mutex::new(app)), player, drive(output))
    }

    fn fetching_app(
      index: usize,
      pending: usize,
      fetch_id: u64,
    ) -> (Arc<Mutex<App>>, Arc<LocalPlayer>, Driven) {
      fetching(test_app(), index, pending, fetch_id)
    }

    fn app_with_events() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
      let (tx, rx) = channel();
      (App::new(tx, UserConfig::new(), Some(SystemTime::now())), rx)
    }

    fn wav_file() -> NamedTempFile {
      let tmp = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
      crate::infra::audio::write_wav(tmp.path(), 44_100, 4_410);
      tmp
    }

    /// Claims the current download for row `row` (`youtube:vid{row + 1}`) as
    /// `finish_fetch` does: its stage window starts.
    async fn claim(
      app: &Arc<Mutex<App>>,
      fetch_id: u64,
      row: usize,
      tmp: NamedTempFile,
    ) -> StagedTrack {
      let mut guard = app.lock().await;
      let s = guard.youtube_playback.as_mut().unwrap();
      assert_eq!(s.fetch_id, fetch_id, "only a current download is claimed");
      s.staging = Some(s.resume_at.take().unwrap_or_default());
      s.replay_waits = false;
      s.fetch = None;
      StagedTrack {
        fetch_id,
        player: Arc::clone(&s.player),
        stage: s.player.begin_stage(),
        row,
        uri: format!("youtube:vid{}", row + 1),
        tmp,
        resolved: None,
      }
    }

    /// A newer change to `row` during the claimed stage, its download still
    /// running, as `play_index` leaves the session without the spawn.
    async fn newer_change(app: &Arc<Mutex<App>>, row: usize) {
      let mut guard = app.lock().await;
      let s = guard.youtube_playback.as_mut().unwrap();
      s.pending_index = Some(row);
      s.fetch_id = NEWER;
      s.fetch = Some(tokio::spawn(std::future::pending::<()>()).abort_handle());
    }

    async fn set_resume_at(app: &Arc<Mutex<App>>, point: ResumePoint) {
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .resume_at = Some(point);
    }

    fn replay_followups(rx: &std::sync::mpsc::Receiver<IoEvent>) -> usize {
      rx.try_iter()
        .filter(|event| {
          matches!(event, IoEvent::DecodedFollowup(_, inner)
            if matches!(**inner, IoEvent::ReplayCurrentTrack))
        })
        .count()
    }

    #[test]
    fn the_playing_track_is_reported_during_a_track_change() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(player, three_videos(), 0);
      s.advancing = true;
      s.pending_index = Some(1);
      app.youtube_playback = Some(s);

      let snapshot = crate::infra::media_metadata::current_playback_snapshot(&app).unwrap();

      assert!(snapshot.is_playing);
      assert_eq!(snapshot.item_uri.as_deref(), Some("youtube:vid1"));
    }

    #[tokio::test]
    async fn a_track_change_keeps_the_index_until_its_file_is_staged() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      app.youtube_playback = Some(session(player, three_videos(), 0));
      let app = Arc::new(Mutex::new(app));

      play_index(&app, 1, None).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
      assert_eq!(s.pending_index, Some(1));
      assert!(s.advancing);
      assert!(!s.file_is_current());
    }

    #[tokio::test]
    async fn a_newer_track_change_aborts_the_older_download() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      app.youtube_playback = Some(session(player, three_videos(), 0));
      let app = Arc::new(Mutex::new(app));

      play_index(&app, 1, None).await;
      let older = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .and_then(|s| s.fetch.clone())
        .unwrap();
      play_index(&app, 2, None).await;
      tokio::task::yield_now().await;

      assert!(older.is_finished(), "the older download was aborted");
      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(2));
      assert_eq!(s.index, 0);
    }

    #[tokio::test]
    async fn next_during_a_download_moves_on_from_the_row_it_downloads() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);

      assert!(skip(&app, Direction::Next).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(2));
      assert_ne!(s.fetch_id, CURRENT);
    }

    #[tokio::test]
    async fn a_press_queued_before_a_queue_suspend_starts_no_download() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      app.lock().await.queue_suspended = Some(crate::core::queue::SuspendedContext::YouTube {
        resume_index: Some(1),
        resume_position_ms: 0,
      });

      play_index(&app, 2, None).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(1));
      assert_eq!(s.fetch_id, CURRENT);
    }

    #[tokio::test]
    async fn a_restore_point_of_the_previous_track_keeps_only_its_pause() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 5_000,
          paused: true,
        },
      )
      .await;

      play_index(&app, 2, None).await;

      let resume = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at;
      assert!(matches!(
        resume,
        Some(ResumePoint {
          position_ms: 0,
          paused: true
        })
      ));
    }

    #[tokio::test]
    async fn a_stale_download_neither_stages_nor_ends_the_session() {
      let (app, _player, _output) = fetching_app(0, 2, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 5_000,
          paused: true,
        },
      )
      .await;

      finish_fetch(&app, OLDER, "vid2", Ok((wav_file(), None))).await;
      finish_fetch(&app, OLDER, "vid2", Err(anyhow::anyhow!("boom"))).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().expect("the session stays");
      assert_eq!(s.index, 0);
      assert_eq!(s.pending_index, Some(2));
      assert!(s.advancing);
      assert!(
        s.resume_at.is_some(),
        "the restore point waits for the current download"
      );
      assert!(guard.status_message().is_none());
    }

    #[tokio::test]
    async fn a_failed_current_download_ends_the_session_and_stops_its_player() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);

      finish_fetch(&app, CURRENT, "vid2", Err(anyhow::anyhow!("boom"))).await;

      {
        let guard = app.lock().await;
        assert!(guard.youtube_playback.is_none());
        assert!(guard.status_message_is_error());
      }
      tokio::time::timeout(Duration::from_secs(5), async {
        while player.stop_calls() == 0 || !player.is_finished() {
          tokio::time::sleep(Duration::from_millis(10)).await;
        }
      })
      .await
      .expect("the player was stopped");
    }

    #[tokio::test]
    async fn a_download_fills_the_missing_duration_of_a_named_recording() {
      use crate::core::persisted_playback::PersistedPlayback;
      use crate::infra::media_metadata::tracking_playback_snapshot;
      use crate::infra::youtube::{track_from_download_output, video_to_track_info};

      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let flat =
        serde_json::from_str(r#"{"id":"vid2","title":"Set","channel":"Band","duration":null}"#)
          .unwrap();
      app.lock().await.youtube_playback.as_mut().unwrap().tracks[1] = video_to_track_info(&flat);
      let resolved = track_from_download_output(
        r#"{"id":"vid2","title":"Set (video)","duration":249}"#,
        "vid2",
      );
      assert_eq!(resolved.as_ref().unwrap().duration_ms, 249_000);
      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), resolved))).await;

      let guard = app.lock().await;
      let snapshot = tracking_playback_snapshot(&guard).unwrap();
      assert_eq!(snapshot.metadata.title, "Set");
      let Some(PersistedPlayback::YouTube { tracks, index, .. }) =
        guard.current_persisted_playback()
      else {
        panic!("expected a saved YouTube session")
      };
      assert_eq!(index, 1);
      assert_eq!(tracks[index].artists, ["Band"]);
      assert_eq!(
        (snapshot.metadata.duration_ms, tracks[index].duration_ms),
        (249_000, 249_000)
      );
    }

    #[tokio::test]
    async fn the_current_download_is_staged_and_committed() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();

      let mut resolved = video("youtube:vid2", "From the download");
      resolved.duration_ms = 249_000;
      finish_fetch(&app, CURRENT, "vid2", Ok((tmp, Some(resolved)))).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 1);
      assert_eq!(s.tracks[1].duration_ms, 1000);
      assert!(s.file_is_current());
      assert!(!s.advancing);
      assert!(s.fetch.is_none());
      assert_eq!(s.tempfile.path(), path);
      assert!(!player.is_paused());
    }

    #[tokio::test]
    async fn a_pause_during_the_download_pauses_the_playing_track_and_the_new_one() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);

      assert!(set_paused(&app, true).await);
      assert!(player.is_paused());
      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_pause_during_a_queue_resume_download_overrides_its_restore_point() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;

      assert!(set_paused(&app, true).await);
      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_pause_before_next_does_not_keep_the_new_track_paused() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      player.pause();

      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(!player.is_paused());
    }

    /// The suspended player was paused under a queue item; the queue resumes
    /// the context playing.
    async fn queue_resume_download(app: &Arc<Mutex<App>>, player: &LocalPlayer) {
      player.pause();
      set_resume_at(
        app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;
    }

    #[tokio::test]
    async fn pause_during_a_queue_resume_download_keeps_the_new_track_paused() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      queue_resume_download(&app, &player).await;

      app.lock().await.apply(crate::core::action::Action::Pause);
      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_toggle_during_a_queue_resume_download_pauses_the_new_track() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      queue_resume_download(&app, &player).await;

      app.lock().await.toggle_playback();
      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_press_during_the_stage_is_recorded_without_touching_the_sink() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;

      assert!(set_paused(&app, true).await);

      assert!(!player.is_paused(), "the sink holds the half-staged track");
      assert!(app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .is_paused());
      player.stage_file_at(track.stage, &path).unwrap();
      assert!(commit_index(&app, track, true).await);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_toggle_during_the_stage_decides_how_the_new_track_starts() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      player.stage_file_at(track.stage, &path).unwrap();
      assert!(player.is_paused(), "the stage paused the sink");
      {
        let guard = app.lock().await;
        let snapshot = crate::infra::media_metadata::current_playback_snapshot(&guard).unwrap();
        assert!(snapshot.is_playing, "the new track starts playing");
      }

      app.lock().await.toggle_playback();

      assert!(player.is_paused(), "the toggle leaves the half-staged sink");
      {
        let guard = app.lock().await;
        let snapshot = crate::infra::media_metadata::current_playback_snapshot(&guard).unwrap();
        assert!(!snapshot.is_playing);
      }
      assert!(commit_index(&app, track, true).await);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_save_during_the_stage_keeps_how_the_new_track_starts() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 90_000,
          paused: false,
        },
      )
      .await;
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      player.stage_file_at(track.stage, &path).unwrap();

      let saved = app.lock().await.current_persisted_playback();

      assert!(matches!(
        saved,
        Some(
          crate::core::persisted_playback::PersistedPlayback::YouTube {
            index: 1,
            position_ms: 90_000,
            paused: false,
            ..
          }
        )
      ));
    }

    #[tokio::test]
    async fn a_stage_superseded_by_a_newer_change_is_committed_while_that_change_waits() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      app.lock().await.youtube_playback.as_mut().unwrap().tracks[1].duration_ms = 0;
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let mut track = claim(&app, CURRENT, 1, tmp).await;
      track.resolved = Some(video("youtube:vid2", "From the download"));
      newer_change(&app, 2).await;

      assert!(commit_index(&app, track, true).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 1);
      assert_eq!(
        s.tracks[1].duration_ms, 1000,
        "it plays until the newer change is staged"
      );
      assert_eq!(s.tempfile.path(), path);
      assert_eq!(s.pending_index, Some(2));
      assert!(s.advancing, "the newer change keeps the latch");
    }

    #[tokio::test]
    async fn a_stage_a_later_stage_replaced_is_not_committed() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      newer_change(&app, 2).await;
      player.begin_stage();

      assert!(!commit_index(&app, track, true).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
    }

    #[tokio::test]
    async fn a_stage_on_a_replaced_player_is_not_committed() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      newer_change(&app, 2).await;
      let (other, _other_output) = LocalPlayer::playing_for_test();
      while other.begin_stage() < track.stage {}
      app.lock().await.youtube_playback.as_mut().unwrap().player = other;

      assert!(!commit_index(&app, track, true).await);

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 0);
    }

    #[tokio::test]
    async fn a_superseded_stage_finds_its_row_after_a_shuffle() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      newer_change(&app, 2).await;
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .tracks
        .swap(1, 2);

      assert!(commit_index(&app, track, true).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.tracks[s.index].uri.as_deref(), Some("youtube:vid2"));
    }

    #[tokio::test]
    async fn a_stage_after_a_cancel_is_not_committed() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .cancel_fetch();

      assert!(!commit_index(&app, track, true).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
      assert!(s.file_is_current());
    }

    #[tokio::test]
    async fn a_cancel_keeps_a_started_stage_off_the_sink() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let stage = player.begin_stage();
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .cancel_fetch();

      let path = wav_file();
      let staged = player.stage_file_at(stage, path.path());

      assert!(staged.is_err(), "a later stage started");
      assert!(!player.stage_is_current(stage));
    }

    #[tokio::test]
    async fn a_queue_suspend_leaves_a_replay_stage_alone() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      app.youtube_playback = Some(session(Arc::clone(&player), three_videos(), 0));
      let stage = player.begin_stage();

      app.suspend_active_decoded_context_for_skip(crate::infra::queue::SuspendCause::ManualSkip);

      assert!(player.stage_is_current(stage));
    }

    #[tokio::test]
    async fn a_second_skip_before_the_queue_starts_keeps_the_resume_row() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let mut guard = app.lock().await;

      for _ in 0..2 {
        guard
          .suspend_active_decoded_context_for_skip(crate::infra::queue::SuspendCause::ManualSkip);
      }

      assert!(matches!(
        guard.queue_suspended,
        Some(crate::core::queue::SuspendedContext::YouTube {
          resume_index: Some(2),
          ..
        })
      ));
    }

    #[tokio::test]
    async fn a_failed_stage_after_a_device_recovery_commits_the_file_for_the_replay() {
      let (app, rx) = app_with_events();
      let (app, _player, _output) = fetching(app, 0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .replay_waits = true;

      assert!(commit_index(&app, track, false).await);

      {
        let guard = app.lock().await;
        let s = guard.youtube_playback.as_ref().unwrap();
        assert_eq!(s.index, 1);
        assert!(s.file_is_current());
        assert_eq!(s.tempfile.path(), path);
        assert!(s.advancing, "the replay clears the latch");
        assert!(!s.replay_waits);
      }
      assert_eq!(replay_followups(&rx), 1);
    }

    #[tokio::test]
    async fn a_recovery_replay_still_queued_is_not_sent_twice() {
      let (app, rx) = app_with_events();
      let (app, _player, _output) = fetching(app, 0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;

      assert!(commit_index(&app, track, true).await);

      assert_eq!(replay_followups(&rx), 0);
      assert!(
        app
          .lock()
          .await
          .youtube_playback
          .as_ref()
          .unwrap()
          .advancing
      );
    }

    #[tokio::test]
    async fn a_press_after_a_device_recovery_decides_how_the_replay_starts() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let _track = claim(&app, CURRENT, 1, wav_file()).await;
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;

      assert!(set_paused(&app, false).await);

      let resume = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at;
      assert!(matches!(resume, Some(ResumePoint { paused: false, .. })));
    }

    #[tokio::test]
    async fn a_device_recovery_after_a_press_decides_how_the_new_track_starts() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      assert!(set_paused(&app, false).await);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;

      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      assert_eq!(app.lock().await.youtube_playback.as_ref().unwrap().index, 1);
      assert!(player.is_paused());
    }

    #[tokio::test]
    async fn a_failed_stage_with_no_recovery_commits_nothing() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;

      assert!(!commit_index(&app, track, false).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
      assert_eq!(s.pending_index, Some(1));
    }

    #[tokio::test]
    async fn a_superseded_stage_keeps_a_pause_pressed_during_it() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      newer_change(&app, 2).await;

      assert!(set_paused(&app, true).await);
      player.stage_file_at(track.stage, &path).unwrap();
      assert!(commit_index(&app, track, true).await);

      assert!(player.is_paused());
      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert!(s.staging.is_none());
      assert!(matches!(
        s.resume_at,
        Some(ResumePoint { paused: true, .. })
      ));
    }

    #[tokio::test]
    async fn a_newer_change_during_the_stage_carries_its_pause() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let _track = claim(&app, CURRENT, 1, wav_file()).await;
      assert!(set_paused(&app, true).await);

      play_index(&app, 2, None).await;

      // `try_lock` does not yield, so the spawned download cannot end first.
      let guard = app.try_lock().unwrap();
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(2));
      assert!(matches!(
        s.resume_at,
        Some(ResumePoint {
          position_ms: 0,
          paused: true
        })
      ));
    }

    #[tokio::test]
    async fn a_failed_superseded_stage_ends_its_staging_point() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      newer_change(&app, 2).await;

      assert!(!commit_index(&app, track, false).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert!(s.staging.is_none());
      assert_eq!(s.is_paused(), player.is_paused());
    }

    #[tokio::test]
    async fn a_cancel_during_the_stage_keeps_its_restore_point() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 90_000,
          paused: true,
        },
      )
      .await;
      let _track = claim(&app, CURRENT, 1, wav_file()).await;

      let mut guard = app.lock().await;
      let s = guard.youtube_playback.as_mut().unwrap();
      assert_eq!(s.cancel_fetch(), Some(1));

      assert!(matches!(
        s.resume_at,
        Some(ResumePoint {
          position_ms: 90_000,
          paused: true
        })
      ));
    }

    #[tokio::test]
    async fn play_after_a_cancelled_stage_leaves_its_sink_alone() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      player.stage_file_at(track.stage, &path).unwrap();
      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .cancel_fetch();

      app.lock().await.toggle_playback();

      assert!(player.is_paused(), "the cancelled track stays silent");
      let resume = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at;
      assert!(matches!(resume, Some(ResumePoint { paused: false, .. })));
    }

    #[tokio::test]
    async fn a_cancel_before_the_stage_clears_the_sink_silences_it() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let _track = claim(&app, CURRENT, 1, wav_file()).await;
      assert!(!player.is_paused(), "the old track still plays");

      app
        .lock()
        .await
        .youtube_playback
        .as_mut()
        .unwrap()
        .cancel_fetch();

      assert!(player.is_paused());
    }

    #[test]
    fn next_from_a_paused_track_reports_the_new_track_playing() {
      let (player, _output) = LocalPlayer::playing_for_test();
      player.pause();
      let mut app = test_app();
      app.youtube_playback = Some(session(player, three_videos(), 0));
      let app = Arc::new(Mutex::new(app));
      let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

      runtime.block_on(play_index(&app, 1, None));

      let guard = app.try_lock().unwrap();
      assert!(!guard.youtube_playback.as_ref().unwrap().is_paused());
    }

    #[tokio::test]
    async fn a_recovered_commit_after_a_reopen_ends_its_staging_point() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let track = claim(&app, CURRENT, 1, wav_file()).await;
      // A reopen starts a new stage generation, as `LocalPlayer::reopen` does.
      player.begin_stage();
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;

      assert!(commit_index(&app, track, false).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 1);
      assert!(s.staging.is_none());
    }

    #[tokio::test]
    async fn a_queue_suspend_during_the_stage_ends_its_staging_point() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let _track = claim(&app, CURRENT, 1, wav_file()).await;

      app.lock().await.suspend_active_decoded_context_mid_track();

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert!(s.staging.is_none());
      assert!(s.resume_at.is_none());
    }

    #[test]
    fn a_queue_resume_at_another_row_clears_the_skipped_queue_item() {
      let (player, output) = LocalPlayer::playing_for_test();
      let _driven = drive(output);
      let queue_item = wav_file();
      player.play_file(queue_item.path()).unwrap();
      player.pause();
      let mut app = test_app();
      app.youtube_playback = Some(session(Arc::clone(&player), three_videos(), 0));
      let app = Arc::new(Mutex::new(app));
      let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

      runtime.block_on(crate::infra::queue::dispatch::resume_youtube(
        &app,
        Some(1),
        0,
        None,
        false,
      ));

      assert!(player.is_finished(), "a press cannot resume the queue item");
      let guard = app.try_lock().unwrap();
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(1));
      assert!(s.is_paused());
    }

    #[test]
    fn a_queue_resume_at_another_row_supersedes_a_staging_queue_item() {
      let (player, output) = LocalPlayer::playing_for_test();
      let _driven = drive(output);
      let queue_stage = player.begin_stage();
      let mut app = test_app();
      app.youtube_playback = Some(session(Arc::clone(&player), three_videos(), 0));
      let app = Arc::new(Mutex::new(app));
      let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

      runtime.block_on(crate::infra::queue::dispatch::resume_youtube(
        &app,
        Some(1),
        0,
        None,
        false,
      ));

      let queue_item = wav_file();
      assert!(player
        .stage_file_at(queue_stage, queue_item.path())
        .is_err());
      assert!(player.is_finished(), "a press cannot resume the queue item");
    }

    #[tokio::test]
    async fn a_replay_under_a_queue_suspend_drops_the_recovery_point() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(player, three_videos(), 0);
      s.advancing = true;
      s.resume_at = Some(ResumePoint {
        position_ms: 0,
        paused: true,
      });
      app.youtube_playback = Some(s);
      app.queue_suspended = Some(crate::core::queue::SuspendedContext::YouTube {
        resume_index: Some(0),
        resume_position_ms: 0,
      });
      let app = Arc::new(Mutex::new(app));

      assert!(replay_current(&app).await);

      assert!(app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at
        .is_none());
    }

    #[tokio::test]
    async fn a_press_after_a_cancel_decides_how_the_change_restarts() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      assert_eq!(
        app
          .lock()
          .await
          .youtube_playback
          .as_mut()
          .unwrap()
          .cancel_fetch(),
        Some(1)
      );

      app.lock().await.toggle_playback();

      let resume = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at;
      assert!(matches!(resume, Some(ResumePoint { paused: true, .. })));
    }

    #[tokio::test]
    async fn a_toggle_after_a_device_recovery_during_the_stage_resumes() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      let _track = claim(&app, CURRENT, 1, wav_file()).await;
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;

      app.lock().await.toggle_playback();

      let resume = app
        .lock()
        .await
        .youtube_playback
        .as_ref()
        .unwrap()
        .resume_at;
      assert!(matches!(resume, Some(ResumePoint { paused: false, .. })));
    }

    #[tokio::test]
    async fn the_media_keys_read_how_a_staging_track_starts() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      player.stage_file_at(track.stage, &path).unwrap();

      let guard = app.lock().await;
      assert!(player.is_paused(), "the stage paused the sink");
      assert!(!guard.decoded_player_paused(&player));
    }

    #[tokio::test]
    async fn keep_awake_reads_how_a_staging_track_starts() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      let tmp = wav_file();
      let path = tmp.path().to_path_buf();
      let track = claim(&app, CURRENT, 1, tmp).await;
      player.stage_file_at(track.stage, &path).unwrap();

      assert_eq!(app.lock().await.decoded_playing_state(), Some(true));
    }

    #[test]
    fn the_media_keys_read_a_queue_slot_on_the_shared_player() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(Arc::clone(&player), three_videos(), 0);
      // A device recovery wrote a paused restore point for the suspended session.
      s.resume_at = Some(ResumePoint {
        position_ms: 0,
        paused: true,
      });
      app.youtube_playback = Some(s);
      app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Decoded(
        crate::infra::queue::DecodedQueuePlayback {
          player: Arc::clone(&player),
          track: video("youtube:queued", "Queued"),
          advancing: false,
          fetch_id: 0,
          #[cfg(feature = "queue-download")]
          tempfile: None,
          #[cfg(feature = "queue-download")]
          abort_handle: None,
          quality: None,
        },
      ));

      assert!(!app.decoded_player_paused(&player), "the queue item plays");
    }

    #[test]
    fn a_save_before_a_recovery_replay_keeps_its_restore_point() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      player.pause();
      let mut s = session(player, three_videos(), 1);
      s.advancing = true;
      s.resume_at = Some(ResumePoint {
        position_ms: 30_000,
        paused: false,
      });
      app.youtube_playback = Some(s);

      let saved = app.current_persisted_playback();

      assert!(matches!(
        saved,
        Some(
          crate::core::persisted_playback::PersistedPlayback::YouTube {
            index: 1,
            position_ms: 30_000,
            paused: false,
            ..
          }
        )
      ));
    }

    #[tokio::test]
    async fn a_replay_queued_before_a_queue_suspend_keeps_the_latch() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(Arc::clone(&player), three_videos(), 0);
      s.advancing = true;
      app.youtube_playback = Some(s);
      app.queue_suspended = Some(crate::core::queue::SuspendedContext::YouTube {
        resume_index: Some(1),
        resume_position_ms: 0,
      });
      let app = Arc::new(Mutex::new(app));
      let stage = player.begin_stage();

      assert!(replay_current(&app).await);

      assert!(
        app
          .lock()
          .await
          .youtube_playback
          .as_ref()
          .unwrap()
          .advancing
      );
      assert!(player.stage_is_current(stage), "no replay staged");
    }

    #[tokio::test]
    async fn previous_during_a_download_steps_back_from_the_row_it_downloads() {
      let (app, _player, _output) = fetching_app(0, 2, CURRENT);

      assert!(skip(&app, Direction::Prev).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.pending_index, Some(1));
      assert_ne!(s.fetch_id, CURRENT);
    }

    #[test]
    fn previous_during_a_download_does_not_restart_the_playing_track() {
      let (mut app, rx) = app_with_events();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(player, three_videos(), 0);
      s.pending_index = Some(1);
      app.youtube_playback = Some(s);
      app.song_progress_ms = 60_000;

      app.previous_track();

      assert!(matches!(rx.try_recv(), Ok(IoEvent::PreviousTrack)));
    }

    #[tokio::test]
    async fn a_skip_queued_before_a_queue_suspend_keeps_the_latch() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(player, three_videos(), 2);
      s.advancing = true;
      app.youtube_playback = Some(s);
      app.queue_suspended = Some(crate::core::queue::SuspendedContext::YouTube {
        resume_index: None,
        resume_position_ms: 0,
      });
      let app = Arc::new(Mutex::new(app));

      assert!(skip(&app, Direction::Next).await);

      assert!(
        app
          .lock()
          .await
          .youtube_playback
          .as_ref()
          .unwrap()
          .advancing
      );
    }

    #[tokio::test]
    async fn a_replay_during_a_download_waits_for_the_commit() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);

      assert!(replay_current(&app).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().expect("the session stays");
      assert!(s.advancing);
      assert!(s.replay_waits);
      assert!(!s.file_is_current());
    }

    #[tokio::test]
    async fn a_queue_suspend_cancels_the_track_change_and_resumes_after_the_row_it_downloads() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;
      app
        .lock()
        .await
        .suspend_active_decoded_context_for_skip(crate::infra::queue::SuspendCause::ManualSkip);

      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
      assert!(s.file_is_current());
      assert!(s.fetch.is_none());
      assert!(s.resume_at.is_none(), "the queue's resume brings its own");
      assert!(matches!(
        guard.queue_suspended,
        Some(crate::core::queue::SuspendedContext::YouTube {
          resume_index: Some(2),
          resume_position_ms: 0,
        })
      ));
    }

    #[tokio::test]
    async fn a_mid_track_queue_suspend_during_a_download_resumes_the_row_it_downloads() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      app.lock().await.suspend_active_decoded_context_mid_track();

      finish_fetch(&app, CURRENT, "vid2", Ok((wav_file(), None))).await;

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert_eq!(s.index, 0);
      assert!(s.file_is_current());
      assert!(matches!(
        guard.queue_suspended,
        Some(crate::core::queue::SuspendedContext::YouTube {
          resume_index: Some(1),
          resume_position_ms: 0,
        })
      ));
    }

    #[tokio::test]
    async fn a_session_saved_during_a_download_restores_the_row_it_downloads() {
      let (app, player, _output) = fetching_app(0, 1, CURRENT);
      // The suspended context's player was paused; the queue resumes it playing.
      player.pause();
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: false,
        },
      )
      .await;

      let saved = app.lock().await.current_persisted_playback();

      assert!(matches!(
        saved,
        Some(
          crate::core::persisted_playback::PersistedPlayback::YouTube {
            index: 1,
            position_ms: 0,
            paused: false,
            ..
          }
        )
      ));
    }

    #[tokio::test]
    async fn a_failed_start_starts_the_cancelled_change_again() {
      let (app, _player, _output) = fetching_app(0, 1, CURRENT);
      set_resume_at(
        &app,
        ResumePoint {
          position_ms: 0,
          paused: true,
        },
      )
      .await;
      app.lock().await.user_config.behavior.ytdlp_path =
        Some("spotatui-test-missing-yt-dlp".into());

      start_youtube_queue(&app, &["youtube:newvideo01".to_string()], 0).await;

      // `try_lock` does not yield, so the restarted download cannot end first.
      let guard = app.try_lock().unwrap();
      let s = guard
        .youtube_playback
        .as_ref()
        .expect("the old session stays");
      assert_eq!(s.index, 0);
      assert_eq!(s.pending_index, Some(1));
      assert!(s.advancing);
      assert!(s.fetch.is_some());
      assert_ne!(s.fetch_id, CURRENT);
      assert!(matches!(
        s.resume_at,
        Some(ResumePoint { paused: true, .. })
      ));
      assert!(guard.status_message_is_error());
    }

    #[tokio::test]
    async fn next_at_the_last_row_keeps_the_latch_of_a_change_in_flight() {
      let (app, _player, _output) = fetching_app(1, 2, CURRENT);

      assert!(skip(&app, Direction::Next).await);

      let guard = app.lock().await;
      let s = guard.youtube_playback.as_ref().unwrap();
      assert!(s.advancing);
      assert_eq!(s.pending_index, Some(2));
    }

    #[test]
    fn a_shuffle_toggle_during_a_download_keeps_the_row_it_downloads() {
      let (player, _output) = LocalPlayer::playing_for_test();
      let tracks = (0..20)
        .map(|i| video(&format!("youtube:vid{i}"), "Row"))
        .collect();
      let mut s = session(player, tracks, 0);
      s.pending_index = Some(2);
      let pending_uri = |s: &YouTubePlaybackState| s.tracks[s.pending_index.unwrap()].uri.clone();

      // A shuffle can leave the row in place; repeat until it moved.
      let mut moved = false;
      for _ in 0..50 {
        s.set_shuffle(true);
        assert_eq!(pending_uri(&s).as_deref(), Some("youtube:vid2"));
        assert_eq!(s.tracks[s.index].uri.as_deref(), Some("youtube:vid0"));
        moved = s.pending_index != Some(2);
        s.set_shuffle(false);
        assert_eq!(s.pending_index, Some(2));
        assert_eq!(s.index, 0);
        if moved {
          break;
        }
      }
      assert!(moved, "a shuffle moved the pending row");
    }

    #[tokio::test]
    async fn next_at_the_last_row_clears_a_latch_the_tick_set() {
      let mut app = test_app();
      let (player, _output) = LocalPlayer::playing_for_test();
      let mut s = session(player, three_videos(), 2);
      s.advancing = true;
      app.youtube_playback = Some(s);
      let app = Arc::new(Mutex::new(app));

      assert!(skip(&app, Direction::Next).await);

      assert!(
        !app
          .lock()
          .await
          .youtube_playback
          .as_ref()
          .unwrap()
          .advancing
      );
    }
  }
}
