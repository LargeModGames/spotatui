//! Subsonic browse/search/playback routing.
//!
//! The seam that keeps the Spotify [`Network`](crate::infra::network)
//! Spotify-only: [`route_subsonic_event`] is called from the runtime IoEvent
//! pump *after* the local-files dispatch and *before* `handle_network_event`.
//! When an event targets the Subsonic source (a browse/search request, or a
//! `subsonic:` playback URI) it is handled here and consumed; otherwise it falls
//! through to the normal Spotify dispatch.
//!
//! Unlike the local-files source, Subsonic's [`MediaSource`]/[`Searcher`] methods
//! are genuinely async (reqwest REST calls), so they are awaited directly rather
//! than run on the blocking pool.
//!
//! ## Decoupling & device ownership
//!
//! Subsonic playback owns a single piece of state, [`App::subsonic_playback`],
//! and never writes Spotify/librespot fields — the playbar reads progress/pause
//! live from the player. Only one backend holds the audio device at a time:
//! starting Subsonic pauses or parks librespot **and** tears down any local session; the
//! reciprocal teardown lives in the local and network start paths.
//!
//! ## Streaming
//!
//! Each track is downloaded from `stream.view` to a tempfile (off the `App`
//! lock), then played from disk through the shared [`LocalPlayer`]. The download
//! window is much longer than a local decode, so the `advancing` guard is
//! load-bearing, and a download failure tears the session down rather than
//! skipping past (avoids cascading the whole queue when the network is down).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use super::{track_id_from_uri, SubsonicPlaybackState, SubsonicSource};
use crate::core::app::{App, TrackTableContext};
use crate::core::source::{MediaSource, Searcher, Source};
use crate::infra::audio::LocalPlayer;
use crate::infra::network::IoEvent;
use crate::infra::queue::{
  advance_index, apply_resolved, placeholder_uri, replay_file, snapshot_tracks,
};

/// Environment variable that overrides the configured Subsonic password. Prefer
/// it over the plaintext config field so the secret is never written to disk.
const PASSWORD_ENV: &str = "SPOTATUI_SUBSONIC_PASSWORD";

/// Whether a URI is owned by the Subsonic source.
fn is_subsonic_uri(uri: &str) -> bool {
  uri.starts_with("subsonic:")
}

/// Skip direction within the subsonic queue.
#[derive(Clone, Copy)]
enum Direction {
  Next,
  Prev,
}

/// Intercept events that target the Subsonic source.
///
/// Returns `true` if the event was handled (and must **not** be forwarded to the
/// Spotify network), `false` to let the normal dispatch run.
pub async fn route_subsonic_event(app: &Arc<Mutex<App>>, event: &IoEvent) -> bool {
  match event {
    IoEvent::GetSubsonicPlaylists => {
      load_subsonic_playlists(app).await;
      true
    }
    IoEvent::GetSubsonicTracks(uri, epoch) => {
      load_subsonic_tracks(app, uri, *epoch).await;
      true
    }
    IoEvent::GetSubsonicSearchResults(query, source_rev) => {
      run_subsonic_search(app, query, *source_rev).await;
      true
    }
    // Start a playlist of subsonic tracks: queue all and start at the offset.
    IoEvent::StartPlayback(None, Some(uris), offset)
      if uris.first().is_some_and(|u| is_subsonic_uri(u)) =>
    {
      start_subsonic_queue(app, uris, offset.unwrap_or(0)).await;
      true
    }
    // A single subsonic track with no surrounding playlist: a one-track queue.
    IoEvent::StartPlayback(Some(uri), _, _) if is_subsonic_uri(uri) => {
      start_subsonic_queue(app, std::slice::from_ref(uri), 0).await;
      true
    }
    // Bare "resume current" — ours only while subsonic owns the session.
    IoEvent::StartPlayback(None, None, None) => match player(app).await {
      Some(p) => {
        p.resume();
        true
      }
      None => false,
    },
    // Any other start is a local/Spotify play: relinquish the device, then let
    // the normal dispatch run.
    IoEvent::StartPlayback(..) => {
      teardown_subsonic(app).await;
      false
    }
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request) => {
      // A dead replay (expired, or its request cancelled or superseded in
      // flight) must not stop the Subsonic session; the network handler
      // applies the same rule.
      if app.lock().await.retire_expired_replay(request) {
        return true;
      }
      teardown_subsonic(app).await;
      false
    }
    IoEvent::PausePlayback => match player(app).await {
      Some(p) => {
        p.pause();
        true
      }
      None => false,
    },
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
    IoEvent::NextTrack => skip(app, Direction::Next, false).await,
    IoEvent::AdvanceRemoteContext => skip(app, Direction::Next, true).await,
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => skip(app, Direction::Prev, false).await,
    // Repeat-one auto-advance: replay the current track (dispatched by the runner
    // tick only while Subsonic owns the session).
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
// Browse + search
// ---------------------------------------------------------------------------

/// Build a [`SubsonicSource`] from the saved server config, with the password
/// taken from the `SPOTATUI_SUBSONIC_PASSWORD` env var when set. Returns `None`
/// (after surfacing a status message) when no server URL is configured.
pub(crate) async fn build_source(app: &Arc<Mutex<App>>) -> Option<SubsonicSource> {
  match build_sync_source(app).await {
    Ok(source) => Some(source),
    Err(_) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_no_server
          .to_string(),
      )
      .await;
      None
    }
  }
}

/// A source for the playlist sync, with the unconfigured case left to the caller.
pub(crate) async fn build_sync_source(app: &Arc<Mutex<App>>) -> Result<SubsonicSource> {
  let (url, username, config_password) = {
    let guard = app.lock().await;
    let behavior = &guard.user_config.behavior;
    (
      behavior.subsonic_url.clone(),
      behavior.subsonic_username.clone(),
      behavior.subsonic_password.clone(),
    )
  };

  let Some(url) = url else {
    return Err(crate::core::playlist_sync::SyncReason::SubsonicNotConfigured.into());
  };

  // Env override takes precedence over the plaintext config field.
  let password = std::env::var(PASSWORD_ENV)
    .ok()
    .or(config_password)
    .unwrap_or_default();

  Ok(SubsonicSource::new(
    url,
    username.unwrap_or_default(),
    password,
  ))
}

/// Fetch the user's server playlists into `app.subsonic_playlists()`.
async fn load_subsonic_playlists(app: &Arc<Mutex<App>>) {
  let Some(source) = build_source(app).await else {
    return;
  };
  match source.playlists().await {
    Ok(playlists) => {
      let mut app = app.lock().await;
      *app.subsonic_playlists_mut() = playlists;
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_playlists_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Fetch a playlist's tracks into the shared track table, tagged
/// [`TrackTableContext::SubsonicPlaylist`] so selecting a row plays it.
async fn load_subsonic_tracks(app: &Arc<Mutex<App>>, playlist_uri: &str, epoch: u64) {
  if !app.lock().await.is_current_source_track_table_load(epoch) {
    return;
  }
  let source = match build_sync_source(app).await {
    Ok(source) => source,
    Err(_) => {
      let mut app = app.lock().await;
      if app.is_current_source_track_table_load(epoch) {
        let message = app.strings().status.infra.subsonic_no_server;
        app.set_error_status_message(message, 6);
      }
      return;
    }
  };
  let result = source.tracks(playlist_uri).await;
  let mut app = app.lock().await;
  if !app.is_current_source_track_table_load(epoch) {
    return;
  }
  match result {
    Ok(tracks) => {
      app.set_source_track_table(playlist_uri, tracks, TrackTableContext::SubsonicPlaylist);
    }
    Err(e) => {
      let message = app
        .strings()
        .status
        .infra
        .subsonic_playlist_failed(&e.to_string());
      app.set_error_status_message(message, 6);
    }
  }
}

async fn build_search_source(app: &Arc<Mutex<App>>, source_rev: u64) -> Option<SubsonicSource> {
  match build_sync_source(app).await {
    Ok(source) => {
      if app.lock().await.source_revision() != source_rev {
        return None;
      }
      Some(source)
    }
    Err(_) => {
      let mut guard = app.lock().await;
      if guard.source_revision() == source_rev {
        let message = guard.strings().status.infra.subsonic_no_server.to_string();
        guard.set_status_message(message, 6);
      }
      None
    }
  }
}

/// Run a catalog search and populate `app.search_results`.
///
/// M2 populates **only** the songs block: album/artist search-result Enter
/// dispatches rspotify-bound `GetAlbum`/`GetArtist` events that fail for Subsonic
/// ids, so those blocks are left `None` to avoid dead rows. Album/artist
/// drill-down is a tracked follow-up.
async fn run_subsonic_search(app: &Arc<Mutex<App>>, query: &str, source_rev: u64) {
  if app.lock().await.source_revision() != source_rev {
    return;
  }
  let Some(source) = build_search_source(app, source_rev).await else {
    return;
  };
  match source.search(query).await {
    Ok(results) => {
      app
        .lock()
        .await
        .show_source_search_tracks_if_current(source_rev, query, results.tracks);
    }
    Err(e) => {
      let mut guard = app.lock().await;
      if guard.source_revision() == source_rev {
        let message = guard
          .strings()
          .status
          .infra
          .subsonic_search_failed(&e.to_string());
        guard.set_status_message(message, 6);
      }
    }
  }
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

/// The live subsonic player, if a subsonic session is active.
async fn player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  app
    .lock()
    .await
    .subsonic_playback
    .as_ref()
    .map(|s| Arc::clone(&s.player))
}

/// Release the other backends so only subsonic holds the output device.
async fn release_other_backends(app: &Arc<Mutex<App>>) {
  // Take the sink from native Spotify so no rebuild resumes it under this
  // source.
  #[cfg(feature = "streaming")]
  app.lock().await.release_native_for_decoded();
  // The other decoded sources never see this subsonic: start (the pump's
  // `!handled_subsonic` short-circuit), so their sessions are torn down here.
  let players = app
    .lock()
    .await
    .take_decoded_sessions_except(Some(Source::Subsonic));
  for player in players {
    player.stop_detached();
  }
}

/// Reuse the live subsonic player, or open a fresh output device for one. A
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
          .subsonic_audio_unavailable(&e.to_string()),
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

/// Download a track's audio into a fresh tempfile. Must be awaited **without**
/// holding the `App` lock (it can take seconds).
async fn download_track(source: &SubsonicSource, track_id: &str) -> Result<NamedTempFile> {
  let tmp = NamedTempFile::new().context("creating temp file for Subsonic stream")?;
  source.download_track(track_id, tmp.path()).await?;
  Ok(tmp)
}

/// Download the track at `uri` into a tempfile, for the native queue engine's
/// off-pump fetch (playing is the queue's job — it re-checks that the queue
/// slot is still current before touching the shared player).
pub(crate) async fn download_for_queue(
  source: &SubsonicSource,
  uri: &str,
) -> Result<NamedTempFile> {
  let track_id = track_id_from_uri(uri)?.to_string();
  download_track(source, &track_id).await
}

/// Begin playing a queue of subsonic tracks, taking over the session and
/// starting at `start_idx` (clamped into range).
async fn start_subsonic_queue(app: &Arc<Mutex<App>>, uris: &[String], start_idx: usize) {
  start_subsonic_queue_with_player(app, uris, start_idx, acquire_player(app)).await;
}

async fn start_subsonic_queue_with_player(
  app: &Arc<Mutex<App>>,
  uris: &[String],
  start_idx: usize,
  player: impl std::future::Future<Output = Option<Arc<LocalPlayer>>>,
) {
  // Snapshot the track metadata under one short lock, from whichever browse view
  // the request came from (track table for browse, search results for search).
  let tracks = {
    let guard = app.lock().await;
    let search = guard
      .search_results()
      .tracks
      .as_ref()
      .map(|p| p.items.as_slice());
    snapshot_tracks(&guard.track_table.tracks, search, uris)
  };
  if tracks.is_empty() {
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .subsonic_no_tracks
        .to_string(),
    )
    .await;
    return;
  }
  let index = start_idx.min(tracks.len() - 1);

  let track_id = match tracks[index].uri.as_deref().map(track_id_from_uri) {
    Some(Ok(id)) => id.to_string(),
    _ => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_uri_invalid
          .to_string(),
      )
      .await;
      return;
    }
  };

  let Some(source) = build_source(app).await else {
    return;
  };
  let source = Arc::new(source);

  // Only one backend owns the device at a time.
  let _start = app
    .lock()
    .await
    .claim_decoded_start(Source::Subsonic, Some((index, tracks.len())));
  release_other_backends(app).await;

  let Some(player) = player.await else {
    return;
  };

  // Download off the lock, then decode on the blocking pool.
  let tmp = match download_track(&source, &track_id).await {
    Ok(t) => t,
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_download_failed(&e.to_string()),
      )
      .await;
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

      let display = tracks[index].name.clone();
      let mut guard = app.lock().await;
      // Publish the session exactly once, now that the source is decoding.
      let mut state = SubsonicPlaybackState {
        player,
        source,
        tracks,
        index,
        advancing: false,
        auto_next_pending: false,
        tempfile: tmp,
        shuffle_backup: None,
        resume_at: None,
      };
      // Honor the player-global decoded shuffle for the freshly-built queue.
      if guard.decoded_shuffle {
        state.set_shuffle(true);
      }
      spawn_resolve(app, &state);
      guard.subsonic_playback = Some(state);
      guard.set_status_message(format!("\u{266a} {display}"), 4);
    }
    Ok(Err(e)) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_play_failed(&e.to_string()),
      )
      .await
    }
    Err(e) => {
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_task_failed(&e.to_string()),
      )
      .await
    }
  }
}

/// Move the subsonic queue index in `direction` and play the new track. Returns
/// `true` if subsonic owns the session (so the event is consumed).
async fn skip(app: &Arc<Mutex<App>>, direction: Direction, automatic: bool) -> bool {
  let target = {
    let mut guard = app.lock().await;
    // Repeat-all wraps at the ends; Off/Repeat-one clamp.
    let mode = guard.decoded_repeat;
    let Some(s) = guard.subsonic_playback.as_mut() else {
      return false; // not ours
    };
    if automatic && (!std::mem::take(&mut s.auto_next_pending) || s.resume_at.is_some()) {
      return true; // Superseded by a track change or device replay.
    }
    let forward = matches!(direction, Direction::Next);
    let Some(target) = advance_index(s.index, s.tracks.len(), mode, forward) else {
      if automatic {
        s.advancing = false; // No stage started; let the next tick reconsider.
      }
      return true;
    };
    s.auto_next_pending = false;
    s.advancing = true;
    target
  };

  play_index(app, target).await;
  true
}

/// Replay the current Subsonic track (repeat-one auto-advance) via
/// [`replay_file`]. Re-decodes the **already-downloaded tempfile** — no second
/// network fetch — and on failure tears the session down (rather than leaving
/// an empty sink that would re-fire replay every tick). Returns `true` if
/// Subsonic owns the session.
async fn replay_current(app: &Arc<Mutex<App>>) -> bool {
  let (player, path, resume) = {
    let mut guard = app.lock().await;
    let Some(s) = guard.subsonic_playback.as_mut() else {
      return false; // not ours
    };
    s.auto_next_pending = false;
    s.advancing = true;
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
    if let Some(s) = app.lock().await.subsonic_playback.as_mut() {
      s.advancing = false;
    }
  } else {
    teardown_subsonic(app).await;
    set_error(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .subsonic_replay_failed
        .to_string(),
    )
    .await;
  }
  true
}

/// What the locked snapshot in [`play_index`] decided to do.
enum Plan {
  Play(Arc<LocalPlayer>, Arc<SubsonicSource>, String),
  OutOfRange,
  BadUri,
}

/// Play the queued track at `target`, reusing the published session. Used by
/// Next/Previous and the runner tick's auto-advance.
///
/// A download failure tears the session down (deliberate divergence from the
/// local source's skip-past): on a network outage, walking the whole queue at
/// tick speed would spray error toasts, so one failure ends playback instead.
pub(crate) async fn play_index(app: &Arc<Mutex<App>>, target: usize) {
  let plan = {
    let mut guard = app.lock().await;
    if let Some(s) = guard.subsonic_playback.as_mut() {
      s.auto_next_pending = false;
    }
    match guard.subsonic_playback.as_ref() {
      None => return, // session torn down between dispatch and here
      Some(s) => match s.tracks.get(target) {
        None => Plan::OutOfRange,
        Some(track) => match track.uri.as_deref().map(track_id_from_uri) {
          Some(Ok(id)) => Plan::Play(Arc::clone(&s.player), Arc::clone(&s.source), id.to_string()),
          _ => Plan::BadUri,
        },
      },
    }
  };

  let (player, source, track_id) = match plan {
    Plan::Play(p, s, id) => (p, s, id),
    Plan::OutOfRange => {
      if let Some(s) = app.lock().await.subsonic_playback.as_mut() {
        s.advancing = false;
      }
      return;
    }
    Plan::BadUri => {
      teardown_subsonic(app).await;
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_uri_invalid
          .to_string(),
      )
      .await;
      return;
    }
  };

  let tmp = match download_track(&source, &track_id).await {
    Ok(t) => t,
    Err(e) => {
      teardown_subsonic(app).await;
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_download_failed(&e.to_string()),
      )
      .await;
      return;
    }
  };
  let path = tmp.path().to_path_buf();
  // Taken after the download: a device recovery during it leaves the pause
  // to apply here.
  let resume = {
    let mut guard = app.lock().await;
    guard
      .subsonic_playback
      .as_mut()
      .and_then(|s| s.resume_at.take())
  };
  let decode_player = Arc::clone(&player);
  let result = tokio::task::spawn_blocking(move || {
    crate::infra::queue::restage(&decode_player, &path, resume)
  })
  .await;

  match result {
    Ok(Ok(())) => commit_index(app, target, tmp).await,
    Ok(Err(e)) => {
      teardown_subsonic(app).await;
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_play_failed(&e.to_string()),
      )
      .await;
    }
    Err(e) => {
      teardown_subsonic(app).await;
      set_error(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .subsonic_task_failed(&e.to_string()),
      )
      .await;
    }
  }
}

/// Commit `target` as the live index, clear the auto-advance guard, and swap in
/// the new track's tempfile (dropping the previous one). Ordering is safe: the
/// blocking `play_file` already cleared the old source from the sink, so rodio
/// no longer holds the old file by the time it is dropped here.
async fn commit_index(app: &Arc<Mutex<App>>, target: usize, tmp: NamedTempFile) {
  let mut guard = app.lock().await;
  let display = if let Some(s) = guard.subsonic_playback.as_mut() {
    s.index = target;
    s.advancing = false;
    s.tempfile = tmp;
    spawn_resolve(app, s);
    s.tracks.get(target).map(|t| t.name.clone())
  } else {
    None
  };
  if let Some(display) = display {
    guard.set_status_message(format!("\u{266a} {display}"), 4);
  }
}

/// Look the current song up with `getSong` when it is a placeholder (a URI
/// started from outside the track table, as an MCP or AI DJ `play_now` sends,
/// #716), so the playbar and the OS media controls show its title instead of
/// the URI. Called once the song is current, and runs on its own task so the
/// pump never waits for it. The answer lands only while that row is still the
/// current one; a failed lookup keeps the placeholder and never stops playback.
fn spawn_resolve(app: &Arc<Mutex<App>>, session: &SubsonicPlaybackState) {
  let Some(uri) = placeholder_uri(&session.tracks, session.index) else {
    return;
  };
  let Ok(track_id) = track_id_from_uri(&uri).map(str::to_string) else {
    return;
  };
  let app = Arc::clone(app);
  let source = Arc::clone(&session.source);
  tokio::spawn(async move {
    let track = match source.song_info(&track_id).await {
      Ok(track) => track,
      Err(e) => {
        log::info!("subsonic: no getSong metadata for {uri}: {e:#}");
        return;
      }
    };
    let mut guard = app.lock().await;
    // A new session (another server, or a fresh start) builds a new source:
    // the same URI there is a different track, so drop this result.
    if let Some(s) = guard
      .subsonic_playback
      .as_mut()
      .filter(|s| Arc::ptr_eq(&s.source, &source))
    {
      let index = s.index;
      apply_resolved(&mut s.tracks, index, &uri, track);
    }
  });
}

/// End the subsonic session, releasing the output device and cleaning up the
/// current tempfile.
async fn teardown_subsonic(app: &Arc<Mutex<App>>) {
  // Take under the lock, stop off it: a sink clear waits for the audio thread.
  let session = app.lock().await.subsonic_playback.take();
  if let Some(s) = session {
    // Dropping `s` drops the tempfile (cleanup) and, if it held the last
    // reference, the keepalive thread exits and the device is released.
    Arc::clone(&s.player).stop_detached_holding(s);
  }
}

async fn set_error(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_status_message(message, 6);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::plugin_api::TrackInfo;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::{channel, Receiver};
  use std::time::SystemTime;
  use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
  use tokio::net::TcpListener;
  use tokio::sync::oneshot;

  const PLAYLIST_URI: &str = "subsonic:playlist:1";
  const PLAYLIST_RESPONSE: &str = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlist":{"id":"1","name":"Slow playlist","entry":[{"id":"7","title":"Subsonic song"}]}}}"#;
  const ERROR_RESPONSE: &str = r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":70,"message":"Playlist not found"}}}"#;

  #[cfg(feature = "dj-core")]
  #[tokio::test]
  async fn skip_track_after_a_failed_first_subsonic_download_needs_a_waiting_item() {
    use crate::infra::dj::tools::{execute_app_only, DjToolCall};

    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.user_config.behavior.subsonic_url = Some("invalid URL".into());
    let app = Arc::new(Mutex::new(app));
    let uris = ["subsonic:track:1".into(), "subsonic:track:2".into()];
    start_subsonic_queue_with_player(&app, &uris, 0, async {
      Some(Arc::new(LocalPlayer::without_audio_device()))
    })
    .await;
    {
      let guard = app.lock().await;
      assert!(guard
        .status_message()
        .unwrap()
        .starts_with("Cannot download Subsonic track"));
      assert!(guard.subsonic_playback.is_none());
      assert!(guard.decoded_sink_claimed());
      assert!(!guard.native_should_drive());
    }

    let skip = || execute_app_only(&app, &DjToolCall::SkipTrack, None);
    let outcome = skip().await.unwrap();
    assert!(outcome.is_error, "{}", outcome.text);
    assert_eq!(outcome.text, "Nothing is playing");
    assert!(rx.try_recv().is_err());

    app
      .lock()
      .await
      .native_queue
      .push(crate::core::test_helpers::queued_track(
        "subsonic:track:3",
        "Next",
      ));
    assert!(!skip().await.unwrap().is_error);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SkipToNativeQueue(_))));
  }

  async fn pending_playlist(
    payload: &'static str,
  ) -> (
    Arc<Mutex<App>>,
    Receiver<IoEvent>,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
  ) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (requested_tx, requested) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.user_config.behavior.subsonic_url =
      Some(format!("http://{}", listener.local_addr().unwrap()));
    app.user_config.behavior.subsonic_username = Some("test".into());
    app.user_config.behavior.subsonic_password = Some("test".into());
    app.open_source_playlist_tracks(PLAYLIST_URI.into());
    let server = tokio::spawn(async move {
      let (mut stream, _) = listener.accept().await.unwrap();
      let mut reader = BufReader::new(&mut stream);
      let mut line = String::new();
      reader.read_line(&mut line).await.unwrap();
      assert!(line.starts_with("GET /rest/getPlaylist.view?"));
      loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" || line.is_empty() {
          break;
        }
      }
      let _ = requested_tx.send(());
      released.await.unwrap();
      stream
        .write_all(
          format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
            payload.len()
          )
          .as_bytes(),
        )
        .await
        .unwrap();
    });
    (Arc::new(Mutex::new(app)), rx, requested, release, server)
  }

  fn liked_rows() -> Vec<TrackInfo> {
    vec![TrackInfo::from(&crate::core::test_helpers::full_track(
      "0000000000000000000001",
      "Liked song",
    ))]
  }

  async fn begin_playlist_load(
    app: &Arc<Mutex<App>>,
    event: IoEvent,
    requested: oneshot::Receiver<()>,
  ) -> tokio::task::JoinHandle<bool> {
    let app = Arc::clone(app);
    let load = tokio::spawn(async move { route_subsonic_event(&app, &event).await });
    tokio::time::timeout(Duration::from_secs(5), requested)
      .await
      .expect("waiting for the playlist request")
      .unwrap();
    load
  }

  #[tokio::test]
  async fn a_queued_subsonic_playlist_cannot_fill_a_reopened_track_table() {
    let (app, rx, mut requested, release, server) = pending_playlist(PLAYLIST_RESPONSE).await;
    let older_open = rx.try_recv().unwrap();
    app
      .lock()
      .await
      .open_source_playlist_tracks(PLAYLIST_URI.into());
    release.send(()).unwrap();

    assert!(route_subsonic_event(&app, &older_open).await);
    assert!(app.lock().await.track_table.tracks.is_empty());
    assert!(matches!(
      requested.try_recv(),
      Err(oneshot::error::TryRecvError::Empty)
    ));

    assert!(route_subsonic_event(&app, &rx.try_recv().unwrap()).await);
    server.await.unwrap();
    assert_eq!(app.lock().await.track_table.tracks.len(), 1);
  }

  #[tokio::test]
  async fn a_late_subsonic_playlist_cannot_replace_another_track_table() {
    let (app, rx, requested, release, server) = pending_playlist(PLAYLIST_RESPONSE).await;
    let load = begin_playlist_load(&app, rx.try_recv().unwrap(), requested).await;
    app
      .lock()
      .await
      .set_track_table(liked_rows(), TrackTableContext::SavedTracks);
    release.send(()).unwrap();

    assert!(load.await.unwrap());
    server.await.unwrap();

    let app = app.lock().await;
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SavedTracks)
    );
    assert_eq!(app.track_table.tracks, liked_rows());
  }

  #[tokio::test]
  async fn a_late_subsonic_playlist_leaves_an_album_open_in_place() {
    use crate::core::action::{Action, OpenTarget};

    let (app, rx, requested, release, server) = pending_playlist(PLAYLIST_RESPONSE).await;
    let load = begin_playlist_load(&app, rx.try_recv().unwrap(), requested).await;
    app.lock().await.apply(Action::Open(OpenTarget::Album {
      id: "4aawyAB9vmqN3uQ7FjRGTy".into(),
      from_search: true,
    }));
    release.send(()).unwrap();

    assert!(load.await.unwrap());
    server.await.unwrap();

    let app = app.lock().await;
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::AlbumSearch)
    );
    assert!(app.track_table.tracks.is_empty());
  }

  #[tokio::test]
  async fn a_late_subsonic_playlist_cannot_fill_a_reopened_track_table() {
    let (app, rx, requested, release, server) = pending_playlist(PLAYLIST_RESPONSE).await;
    let load = begin_playlist_load(&app, rx.try_recv().unwrap(), requested).await;
    {
      let mut app = app.lock().await;
      app.open_source_playlist_tracks("subsonic:playlist:2".into());
      app.open_source_playlist_tracks(PLAYLIST_URI.into());
    }
    release.send(()).unwrap();

    assert!(load.await.unwrap());
    server.await.unwrap();

    assert!(app.lock().await.track_table.tracks.is_empty());
  }

  #[tokio::test]
  async fn a_late_subsonic_playlist_error_leaves_the_current_status_in_place() {
    let (app, rx, requested, release, server) = pending_playlist(ERROR_RESPONSE).await;
    let load = begin_playlist_load(&app, rx.try_recv().unwrap(), requested).await;
    {
      let mut app = app.lock().await;
      app.open_source_playlist_tracks("subsonic:playlist:2".into());
      app.set_status_message("Current status", 6);
    }
    release.send(()).unwrap();

    assert!(load.await.unwrap());
    server.await.unwrap();
    assert_eq!(app.lock().await.status_message(), Some("Current status"));
  }

  #[tokio::test]
  async fn a_current_subsonic_playlist_error_is_reported_as_an_error() {
    let (app, rx, _requested, release, server) = pending_playlist(ERROR_RESPONSE).await;
    let event = rx.try_recv().unwrap();
    release.send(()).unwrap();

    assert!(route_subsonic_event(&app, &event).await);
    server.await.unwrap();

    let app = app.lock().await;
    assert!(app.status_message().is_some());
    assert!(app.status_message_is_error());
  }

  #[tokio::test]
  async fn a_current_subsonic_playlist_populates_its_track_table() {
    let (app, rx, _requested, release, server) = pending_playlist(PLAYLIST_RESPONSE).await;
    let event = rx.try_recv().unwrap();
    release.send(()).unwrap();

    assert!(route_subsonic_event(&app, &event).await);
    server.await.unwrap();

    let app = app.lock().await;
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SubsonicPlaylist)
    );
    assert_eq!(app.track_table.tracks.len(), 1);
    assert_eq!(
      app.track_table.tracks[0].uri.as_deref(),
      Some("subsonic:track:7")
    );
  }

  #[tokio::test]
  async fn subsonic_boundary_releases_only_the_auto_advance_guard() {
    let tempfile = NamedTempFile::new().unwrap();
    let player = Arc::new(LocalPlayer::without_audio_device());
    let mut state = App::default();
    state.subsonic_playback = Some(SubsonicPlaybackState {
      player: Arc::clone(&player),
      source: Arc::new(SubsonicSource {
        base_url: String::new(),
        username: String::new(),
        password: String::new(),
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        request_timeout: Duration::from_secs(1),
      }),
      tracks: snapshot_tracks(&[], None, &["subsonic:track:1".to_string()]),
      index: 0,
      advancing: true,
      auto_next_pending: false,
      tempfile,
      shuffle_backup: None,
      // The driver reopened the sink and enqueued ReplayCurrentTrack.
      resume_at: Some(crate::infra::queue::ResumePoint {
        position_ms: 250,
        paused: true,
      }),
    });
    let app = Arc::new(Mutex::new(state));
    assert!(player.is_finished());

    assert!(route_subsonic_event(&app, &IoEvent::NextTrack).await);

    let guard = app.lock().await;
    let playback = guard.subsonic_playback.as_ref().unwrap();
    assert_eq!(
      crate::infra::queue::advance_decision(
        player.is_finished(),
        playback.advancing,
        false,
        0,
        guard.decoded_repeat,
      ),
      crate::infra::queue::Decision::None,
      "the empty sink belongs to a scheduled device replay",
    );
    drop(guard);
    // A queued auto event that has lost its reservation must leave the stage alone.
    assert!(route_subsonic_event(&app, &IoEvent::AdvanceRemoteContext).await);
    assert!(
      app
        .lock()
        .await
        .subsonic_playback
        .as_ref()
        .unwrap()
        .advancing
    );

    // Device recovery can also take over after the tick has made its reservation.
    app
      .lock()
      .await
      .subsonic_playback
      .as_mut()
      .unwrap()
      .auto_next_pending = true;
    assert!(route_subsonic_event(&app, &IoEvent::AdvanceRemoteContext).await);
    assert!(
      app
        .lock()
        .await
        .subsonic_playback
        .as_ref()
        .unwrap()
        .advancing
    );

    // Repeat All queued a wrap, but Repeat One is selected before delivery.
    {
      let mut guard = app.lock().await;
      guard.decoded_repeat = crate::infra::queue::RepeatMode::Track;
      let playback = guard.subsonic_playback.as_mut().unwrap();
      playback.resume_at = None;
      playback.auto_next_pending = true;
    }
    assert!(route_subsonic_event(&app, &IoEvent::AdvanceRemoteContext).await);
    let guard = app.lock().await;
    let playback = guard.subsonic_playback.as_ref().unwrap();
    assert!(!playback.auto_next_pending);
    assert_eq!(
      crate::infra::queue::advance_decision(
        player.is_finished(),
        playback.advancing,
        false,
        0,
        guard.decoded_repeat,
      ),
      crate::infra::queue::Decision::RepeatTrack,
    );
  }

  /// End-to-end dispatch test: drive `route_subsonic_event` exactly as the
  /// runtime pump does — browse, play, advance the queue, and tear down on a
  /// foreign start. Exercises the dispatch glue/state machine the direct-client
  /// smoke tests bypass. Ignored (needs network **and** an audio device); run:
  /// `cargo test --features subsonic -- --ignored live_dispatch`
  #[tokio::test]
  #[ignore = "hits the live demo server AND requires an audio output device"]
  async fn live_dispatch_browse_play_and_advance() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.user_config.behavior.subsonic_url = Some("https://demo.navidrome.org".to_string());
    app.user_config.behavior.subsonic_username = Some("demo".to_string());
    app.user_config.behavior.subsonic_password = Some("demo".to_string());
    let app = Arc::new(Mutex::new(app));

    // Browse playlists, then a playlist's tracks into the shared table.
    assert!(route_subsonic_event(&app, &IoEvent::GetSubsonicPlaylists).await);
    let playlist_uri = app
      .lock()
      .await
      .subsonic_playlists()
      .first()
      .expect("demo has playlists")
      .uri
      .clone();
    app.lock().await.open_source_playlist_tracks(playlist_uri);
    assert!(route_subsonic_event(&app, &rx.try_recv().unwrap()).await);
    let uris: Vec<String> = app
      .lock()
      .await
      .track_table
      .tracks
      .iter()
      .filter_map(|t| t.uri.clone())
      .collect();
    assert!(
      uris.len() >= 2,
      "need a multi-track playlist to test advance"
    );

    // Start the queue at index 0 — downloads + plays the first track.
    assert!(
      route_subsonic_event(&app, &IoEvent::StartPlayback(None, Some(uris), Some(0))).await,
      "subsonic StartPlayback must be consumed"
    );
    {
      let guard = app.lock().await;
      let s = guard.subsonic_playback.as_ref().expect("session published");
      assert_eq!(s.index, 0);
      assert!(!s.player.is_paused(), "should be playing");
    }

    // Advance — downloads + plays the next track, moving the index.
    assert!(route_subsonic_event(&app, &IoEvent::NextTrack).await);
    {
      let guard = app.lock().await;
      let s = guard
        .subsonic_playback
        .as_ref()
        .expect("session still active");
      assert_eq!(s.index, 1, "Next should advance the queue index");
    }

    // A foreign (Spotify) start tears the session down and falls through.
    assert!(
      !route_subsonic_event(
        &app,
        &IoEvent::StartPlayback(Some("spotify:track:x".to_string()), None, None)
      )
      .await,
      "a non-subsonic start must fall through to the network"
    );
    assert!(
      app.lock().await.subsonic_playback.is_none(),
      "a foreign start must tear down the subsonic session (device handoff)"
    );
  }

  /// Regression for the search->play path: search, then play a result **without**
  /// browsing it into the track table first, so the metadata can only come from
  /// the search results. Before the `snapshot_tracks` fix this published no
  /// session ("No Subsonic tracks to play").
  #[tokio::test]
  #[ignore = "hits the live demo server AND requires an audio output device"]
  async fn live_dispatch_search_to_play() {
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.user_config.behavior.subsonic_url = Some("https://demo.navidrome.org".to_string());
    app.user_config.behavior.subsonic_username = Some("demo".to_string());
    app.user_config.behavior.subsonic_password = Some("demo".to_string());
    let app = Arc::new(Mutex::new(app));

    let source_rev = app.lock().await.source_revision();
    assert!(
      route_subsonic_event(
        &app,
        &IoEvent::GetSubsonicSearchResults("love".to_string(), source_rev)
      )
      .await
    );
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
    assert!(!uris.is_empty(), "search should return tracks");
    // Track table is empty (never browsed) — metadata must resolve from search.
    assert!(app.lock().await.track_table.tracks.is_empty());

    assert!(route_subsonic_event(&app, &IoEvent::StartPlayback(None, Some(uris), Some(0))).await);
    let guard = app.lock().await;
    let s = guard
      .subsonic_playback
      .as_ref()
      .expect("search->play must publish a session");
    assert!(
      s.current().is_some_and(|t| !t.name.is_empty()),
      "metadata must resolve from the search results"
    );
  }

  #[tokio::test]
  async fn stale_subsonic_search_skips_missing_server_message() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _rx) = channel();
    let mut state = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    state.state_path = Some(dir.path().join("state.yml"));
    state.set_active_source(Source::Subsonic);
    let stale_rev = state.source_revision();
    state.set_active_source(Source::Spotify);
    let status_before = state.status_message().map(str::to_string);
    let app = Arc::new(Mutex::new(state));

    assert!(build_search_source(&app, stale_rev).await.is_none());
    let guard = app.lock().await;
    assert_eq!(guard.status_message(), status_before.as_deref());
    assert_ne!(
      guard.status_message(),
      Some(guard.strings().status.infra.subsonic_no_server)
    );
  }
}

#[cfg(test)]
mod sync_error_localization_tests {
  use super::*;
  #[tokio::test]
  async fn an_unconfigured_sync_source_is_structured_and_keeps_the_english_diagnostic() {
    use crate::core::playlist_sync::SyncReason;
    let mut state = App::default();
    state.user_config.behavior.subsonic_url = None;
    let app = Arc::new(Mutex::new(state));
    let error = match build_sync_source(&app).await {
      Err(error) => error,
      Ok(_) => panic!("missing URL accepted"),
    };
    assert_eq!(
      error.to_string(),
      "No Subsonic server configured (set behavior.subsonic_url)"
    );
    let reason = SyncReason::from_error(&error);
    assert_eq!(reason, SyncReason::SubsonicNotConfigured);
    for strings in [
      &crate::core::i18n::EN,
      &crate::core::i18n::ZH_HANS,
      &crate::core::i18n::ZH_HANT,
    ] {
      assert_eq!(
        reason.render(strings),
        strings.status.infra.sync_subsonic_not_configured
      );
    }
  }
}
