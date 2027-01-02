//! Native queue playback routing.
//!
//! [`route_queue_event`] is wired **first** in the runtime IoEvent pump (before
//! the per-source dispatchers). It owns [`IoEvent::AdvanceNativeQueue`],
//! [`IoEvent::SkipToNativeQueue`] and the transport controls for the queue slot's
//! player. It relinquishes the slot when the user starts unrelated playback.
//!
//! Compiled unconditionally; the decoded-playback bodies are gated per source
//! feature. In a slim build the engine reduces to "skip every item with a
//! `not available in this build` status" — correct, and enough for the pump to
//! stay one shape across builds.

use std::sync::Arc;

use tokio::sync::{Mutex, MutexGuard};

use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::queue::QueueItemSource;
use crate::core::queue::{queue_item_source, source_available, source_label};
#[cfg(feature = "audio-decode-queue")]
use crate::core::source::Source;
use crate::infra::network::IoEvent;
use crate::infra::queue::QueueEnd;

// The decoded queue slot exists only for the sources that own a finite track
// list; internet radio enables `audio-decode` but is never queueable.
#[cfg(feature = "audio-decode-queue")]
use crate::infra::audio::LocalPlayer;
#[cfg(feature = "audio-decode-queue")]
use std::time::Duration;

/// Intercept queue-owned events before the per-source dispatchers.
///
/// Returns `true` when the event was consumed and must **not** be forwarded,
/// `false` to let the normal dispatch run. [`IoEvent::StartPlayback`] variants
/// return `false` (the per-source teardowns/starts still run) but first clear
/// the queue slot so a new play cleanly takes over.
pub async fn route_queue_event(app: &Arc<Mutex<App>>, event: &IoEvent) -> bool {
  let mut guard = app.lock().await;
  #[cfg(feature = "audio-decode-queue")]
  let targets_current_slot = match event {
    IoEvent::SkipDecodedQueueTrack(id, output_epoch) => {
      Some(guard.queue_skip_origin() == Some(*id) && guard.queue_output_epoch() == *output_epoch)
    }
    IoEvent::AdvanceDecodedQueueTrack(id) => Some(guard.queue_now_decoded_fetch_id() == Some(*id)),
    #[cfg(feature = "queue-download")]
    IoEvent::AdvanceNativeQueueAfterFetchFailure(id) => {
      Some(guard.queue_now_decoded_fetch_id() == Some(*id))
    }
    _ => None,
  };
  #[cfg(feature = "audio-decode-queue")]
  if let Some(targets_current_slot) = targets_current_slot {
    // Keep the slot check and the first dequeue under the same lock.
    if targets_current_slot && !guard.apple_music_owns_playback() {
      let skip_origin = if let IoEvent::SkipDecodedQueueTrack(origin, _) = event {
        guard.request_queue_successor_playback(Some(*origin));
        Some(*origin)
      } else {
        None
      };
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      if matches!(
        event,
        IoEvent::AdvanceDecodedQueueTrack(_) | IoEvent::SkipDecodedQueueTrack(..)
      ) {
        guard.begin_decoded_start();
      }
      advance_native_queue(app, guard, skip_origin).await;
    }
    return true;
  }
  #[cfg(feature = "streaming")]
  if let IoEvent::AdvanceAfterSpotifyTrack(slot_epoch) = event {
    // A Next pressed before the song ended can already have replaced it.
    if *slot_epoch == guard.queue_slot_epoch() && !guard.apple_music_owns_playback() {
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      guard.begin_decoded_start();
      advance_native_queue(app, guard, None).await;
    }
    return true;
  }
  // Music owns playback: the queue slot was cleared by the claim, and an
  // advance must not start a second player under it.
  if guard.apple_music_owns_playback() {
    if matches!(
      event,
      IoEvent::AdvanceNativeQueue | IoEvent::SkipToNativeQueue(_) | IoEvent::FinishNativeQueue
    ) {
      let message = guard.strings().status.infra.music_queue_unsupported;
      guard.set_status_message(message, 4);
      return true;
    }
    return false;
  }
  if matches!(
    event,
    IoEvent::AdvanceNativeQueue | IoEvent::SkipToNativeQueue(_)
  ) {
    if matches!(event, IoEvent::SkipToNativeQueue(epoch) if *epoch != guard.queue_output_epoch()) {
      return true;
    }
    // Only a manual Next carries an earlier skip's origin into its successor.
    let skip_origin = match event {
      #[cfg(feature = "queue")]
      IoEvent::SkipToNativeQueue(_) => {
        let origin = guard.queue_skip_origin();
        guard.request_queue_successor_playback(origin);
        origin
      }
      _ => None,
    };
    advance_native_queue(app, guard, skip_origin).await;
    return true;
  }
  drop(guard);

  // The slot is done, with the rest of the queue left where it is: the driver's
  // tick sends this when the slot's device died and would not reopen.
  if let IoEvent::FinishNativeQueue = event {
    resume_or_finish(app, QueueEnd::DeviceLost).await;
    return true;
  }

  #[cfg(feature = "streaming")]
  if let IoEvent::ReplayPublishedSpotifyQueueSlot = event {
    if replay_published_spotify_slot(app).await {
      log::info!("replayed published Spotify queue slot after native recovery");
    }
    return true;
  }

  // Repeat has no meaning for the queue slot, which plays an explicit list over
  // a suspended context. Consume it so a plugin's request never cycles repeat
  // on the user's real Spotify device with nothing on screen to show for it;
  // the keyboard and MPRIS paths already refuse (#376).
  if let IoEvent::Repeat(_) = event {
    let mut guard = app.lock().await;
    if guard.queue_owns_playback() {
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.queue_repeat_unsupported, 2)
      };
      return true;
    }
  }

  // Shuffle likewise. The keyboard and the Action path refuse inside
  // `App::shuffle`, but the deferred streaming startup and the MPRIS fallback
  // dispatch this straight at the pump, where it would reach spirc over the
  // suspended context.
  if let IoEvent::Shuffle(_) = event {
    let mut guard = app.lock().await;
    if guard.queue_owns_playback() {
      {
        let strings = guard.strings();
        guard.set_status_message(strings.status.infra.queue_shuffle_unsupported, 2)
      };
      return true;
    }
  }

  // Transport for the queue slot's own player (Pause / Seek / Volume / Next /
  // bare-resume). Only meaningful when a decoded queued track owns the sink;
  // compiles out entirely without a queueable decoded source.
  #[cfg(feature = "audio-decode-queue")]
  if let Some(handled) = route_queue_transport(app, event).await {
    return handled;
  }
  #[cfg(feature = "streaming")]
  if let Some(handled) = route_spotify_queue_transport(app, event).await {
    return handled;
  }

  // A replay is the press it replays: a live explicit replay relinquishes the
  // queue slot exactly like a `StartPlayback`, so a slot published before it
  // cannot reload the queued track over the playlist. A dead replay leaves the
  // slot playing; the source routers apply the same rule.
  #[cfg(feature = "streaming")]
  if let IoEvent::ReplayStartPlayback(request) = event {
    if request.context_uri.is_some() || request.uris.is_some() {
      if app.lock().await.retire_expired_replay(request) {
        return true;
      }
      clear_queue_playback(app).await;
      return false;
    }
  }

  // An explicit new-playback start relinquishes the queue slot (keeping the
  // queued items) so the per-source teardowns/starts run against a clean state.
  if matches!(
    event,
    IoEvent::StartPlayback(Some(_), _, _) | IoEvent::StartPlayback(_, Some(_), _)
  ) {
    clear_queue_playback(app).await;
  }
  false
}

/// Transport controls for the queue slot's player, when a decoded queued track
/// owns the sink. Returns `Some(true)` when consumed, `None` when this event is
/// not a queue-slot transport control (so the caller falls through).
#[cfg(feature = "audio-decode-queue")]
async fn route_queue_transport(app: &Arc<Mutex<App>>, event: &IoEvent) -> Option<bool> {
  let mut guard = app.lock().await;
  let player = guard.queue_now_decoded_player().map(Arc::clone)?;
  match event {
    IoEvent::PausePlayback => {
      guard.set_queue_slot_playing(false);
      Some(true)
    }
    // Bare "resume current" while the queue owns playback resumes the queue slot.
    IoEvent::StartPlayback(None, None, None) => {
      guard.set_queue_slot_playing(true);
      Some(true)
    }
    // A replay of a bare resume is the same press: it resumes the slot too.
    // A dead replay leaves the slot as it is, like the Spotify arm below.
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request)
      if request.context_uri.is_none() && request.uris.is_none() && request.offset.is_none() =>
    {
      if guard.retire_expired_replay(request) {
        return Some(true);
      }
      guard.set_queue_slot_playing(true);
      // The press is delivered; a lingering request would block native
      // restore and startup behavior and re-dispatch on the next rebuild.
      guard.pending_start_playback = None;
      Some(true)
    }
    IoEvent::Seek(position_ms) => {
      drop(guard);
      player.seek_detached(Duration::from_millis(*position_ms as u64));
      Some(true)
    }
    IoEvent::ChangeVolume(volume) => {
      player.set_volume(*volume);
      guard.runtime_state.volume_percent = *volume;
      guard.schedule_state_save(crate::core::state::PersistedRuntimeState::volume_percent(
        *volume,
      ));
      Some(true)
    }
    // Skip the queued track: advance to the next queued item (or resume). A
    // skip while paused plays the next item, like the Spotify slot.
    IoEvent::NextTrack => {
      drop(player);
      let skip_origin = guard.queue_skip_origin();
      guard.request_queue_successor_playback(skip_origin);
      advance_native_queue(app, guard, skip_origin).await;
      Some(true)
    }
    // A forward-only queue has no "previous"; restart the current queued track.
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => {
      drop(guard);
      player.seek_detached(Duration::ZERO);
      Some(true)
    }
    _ => None,
  }
}

/// Transport controls for a queued Spotify track playing through librespot.
#[cfg(feature = "streaming")]
async fn route_spotify_queue_transport(app: &Arc<Mutex<App>>, event: &IoEvent) -> Option<bool> {
  let mut guard = app.lock().await;
  if !guard.queue_now_is_spotify() {
    return None;
  }
  match event {
    IoEvent::PausePlayback => {
      guard.set_queue_slot_playing(false);
      Some(true)
    }
    IoEvent::StartPlayback(None, None, None) => {
      if !guard.refuse_resume_after_unavailable_halt() {
        guard.set_queue_slot_playing(true);
      }
      Some(true)
    }
    // A replay of a bare resume is the same press: it resumes the slot too.
    // A dead replay (expired, cancelled or superseded in flight) leaves the
    // slot as it is, exactly like the explicit-replay arm below.
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request)
      if request.context_uri.is_none() && request.uris.is_none() && request.offset.is_none() =>
    {
      if guard.retire_expired_replay(request) {
        return Some(true);
      }
      let resumed = guard.streaming_player.is_some();
      guard.set_queue_slot_playing(true);
      // With a player the press is delivered; clear it so it cannot re-dispatch
      // or block native restore. Without one, the request is the only thing
      // that starts the slot after the parked rebuild, so it stays parked.
      if resumed {
        guard.pending_start_playback = None;
      }
      Some(true)
    }
    // A skip while paused plays the next item, decoded or not.
    IoEvent::NextTrack => {
      guard.queue_slot_desired_playing = true;
      let skip_origin = guard.queue_skip_origin();
      advance_native_queue(app, guard, skip_origin).await;
      Some(true)
    }
    IoEvent::PreviousTrack | IoEvent::ForcePreviousTrack => {
      if let Some(player) = &guard.streaming_player {
        player.seek(0);
      }
      guard.record_native_seek(0);
      Some(true)
    }
    _ => None,
  }
}

/// Drop the queue slot (stopping its player) and forget any suspended context,
/// but keep the queued items. Called when the user starts an unrelated playback.
pub(crate) async fn clear_queue_playback(app: &Arc<Mutex<App>>) {
  #[cfg(feature = "audio-decode-queue")]
  {
    let player = {
      let mut guard = app.lock().await;
      guard.queue_suspended = None;
      // The slot's desired play state belongs to the episode that just ended.
      guard.queue_slot_desired_playing = true;
      guard.take_queue_now_decoded_player()
    };
    if let Some(player) = player {
      player.stop();
    }
  }
  #[cfg(all(feature = "streaming", not(feature = "audio-decode-queue")))]
  {
    let mut guard = app.lock().await;
    guard.queue_suspended = None;
    guard.queue_now = None;
    guard.bump_queue_slot_epoch();
  }
  // No queueable source at all (includes a radio-only build): there is no queue
  // slot to clear, and `queue_suspended` is only ever set by a source that can
  // be suspended *under* the queue.
  #[cfg(not(feature = "queue"))]
  {
    let _ = app;
  }
}

// ---------------------------------------------------------------------------
// Advance
// ---------------------------------------------------------------------------

/// Pop the head of the native queue and play it, skipping unplayable items with
/// a status message (bounded by the queue length — never unbounded recursion).
/// When the queue drains, resume the suspended context (or finish).
async fn advance_native_queue<'a>(
  app: &'a Arc<Mutex<App>>,
  mut guard: MutexGuard<'a, App>,
  skip_origin: Option<u64>,
) {
  while let Some(track) = guard.pop_native_queue() {
    drop(guard);
    if try_play_queued(app, &track, skip_origin).await {
      return; // now playing this track
    }
    guard = app.lock().await;
  }
  drop(guard);
  resume_or_finish(app, QueueEnd::Drained).await;
}

/// Try to play one queued track. Returns `true` if it is now playing, `false`
/// if it was skipped (feature off, no URI, download/decode error) — the caller
/// then advances to the next item.
async fn try_play_queued(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  skip_origin: Option<u64>,
) -> bool {
  #[cfg(not(feature = "queue"))]
  let _ = skip_origin;
  let Some(uri) = track.uri.clone() else {
    set_status(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .queue_no_uri
        .to_string(),
    )
    .await;
    return false;
  };
  let source = queue_item_source(&uri);
  let strings = crate::infra::app_strings(app).await;
  let source_name = match source {
    QueueItemSource::LocalFile => strings.status.infra.queue_local_source,
    _ => source_label(source),
  };
  if !source_available(source) {
    set_status(
      app,
      strings
        .status
        .infra
        .source_playback_unavailable(source_name),
    )
    .await;
    return false;
  }
  match source {
    #[cfg(feature = "local-files")]
    QueueItemSource::LocalFile => play_queued_local(app, track, &uri, skip_origin).await,
    #[cfg(feature = "subsonic")]
    QueueItemSource::Subsonic => play_queued_subsonic(app, track, &uri, skip_origin).await,
    #[cfg(feature = "progressive-playback")]
    QueueItemSource::Qobuz | QueueItemSource::YouTubeMusic => {
      play_queued_progressive(app, track, &uri, skip_origin).await
    }
    #[cfg(feature = "youtube")]
    QueueItemSource::YouTube => play_queued_youtube(app, track, &uri, skip_origin).await,
    #[cfg(feature = "streaming")]
    QueueItemSource::Spotify => play_queued_spotify(app, track, &uri, skip_origin, false).await,
    // `add_track_to_native_queue` refuses these; a hand-edited session file
    // is the only other way in.
    QueueItemSource::AppleMusic => {
      set_status(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .music_queue_unsupported
          .to_string(),
      )
      .await;
      false
    }
    // Reached only when a source is `source_available` but its play arm is
    // cfg'd out — impossible (the check above *is* the cfg gate), but the match
    // must be exhaustive across builds.
    #[allow(unreachable_patterns)]
    _ => {
      set_status(
        app,
        strings
          .status
          .infra
          .source_playback_unavailable(source_name),
      )
      .await;
      false
    }
  }
}

// ---------------------------------------------------------------------------
// Per-source queue playback
// ---------------------------------------------------------------------------

#[cfg(feature = "local-files")]
async fn play_queued_local(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  uri: &str,
  skip_origin: Option<u64>,
) -> bool {
  release_librespot(app, Source::Local).await;
  let Some(player) = acquire_queue_player(app).await else {
    return false;
  };
  let fetch_id = publish_pending_decoded(app, &player, track, skip_origin).await;
  match crate::infra::local::dispatch::stage_single_file(&player, uri).await {
    Ok(_info) => {
      apply_volume(app, &player).await;
      finish_local_queue_stage(app, fetch_id).await;
      true
    }
    Err(e) => {
      let mut guard = app.lock().await;
      let strings = guard.strings();
      guard.set_status_message(
        strings
          .status
          .infra
          .queue_play_failed(track.display_name(strings), &e.to_string()),
        4,
      );
      false
    }
  }
}

#[cfg(feature = "subsonic")]
async fn play_queued_subsonic(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  uri: &str,
  skip_origin: Option<u64>,
) -> bool {
  release_librespot(app, Source::Subsonic).await;
  let Some(source) = crate::infra::subsonic::dispatch::build_source(app).await else {
    return false; // build_source surfaced its own status
  };
  let Some(player) = acquire_queue_player(app).await else {
    return false;
  };
  let fetch_id = publish_pending_decoded(app, &player, track, skip_origin).await;
  // Fetch off the IoEvent pump: awaiting the download here would freeze every
  // other event (skips included, for every source) for its whole duration.
  let app_for_spawn = Arc::clone(app);
  let uri = uri.to_string();
  let name = track.name.clone();
  let handle = tokio::spawn(async move {
    let result = crate::infra::subsonic::dispatch::download_for_queue(&source, &uri)
      .await
      .map(Fetched::from);
    finish_decoded_fetch(&app_for_spawn, fetch_id, result, &name).await;
  });

  attach_abort_handle(app, fetch_id, handle.abort_handle()).await;
  true
}

#[cfg(feature = "progressive-playback")]
async fn play_queued_progressive(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  uri: &str,
  skip_origin: Option<u64>,
) -> bool {
  use crate::infra::progressive_playback::{prepare_track, source_of, Provider};
  let Some(source) = source_of(uri) else {
    return false;
  };
  release_librespot(app, source).await;
  let Some(provider) = Provider::new(app, source).await else {
    return false; // the provider surfaced its own status
  };
  let Some(player) = acquire_queue_player(app).await else {
    return false;
  };
  let fetch_id = publish_pending_decoded(app, &player, track, skip_origin).await;
  let quality = provider.quality(&app.lock().await.user_config.behavior);
  // Open the stream off the IoEvent pump: the track plays while it downloads.
  let app_for_spawn = Arc::clone(app);
  let uri = uri.to_string();
  let name = track.name.clone();
  let handle = tokio::spawn(async move {
    let result = prepare_track(&provider, &uri, quality)
      .await
      .map(|track| Fetched {
        file: track.file,
        quality: track.quality,
        stream: Some(track.stream),
      });
    finish_decoded_fetch(&app_for_spawn, fetch_id, result, &name).await;
  });

  attach_abort_handle(app, fetch_id, handle.abort_handle()).await;
  true
}

#[cfg(feature = "youtube")]
async fn play_queued_youtube(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  uri: &str,
  skip_origin: Option<u64>,
) -> bool {
  release_librespot(app, Source::YouTube).await;
  let Some(player) = acquire_queue_player(app).await else {
    return false;
  };
  let fetch_id = publish_pending_decoded(app, &player, track, skip_origin).await;
  {
    let mut guard = app.lock().await;
    {
      let strings = guard.strings();
      guard.set_status_message(strings.status.infra.fetching(&track.name), 30)
    };
  }
  let source = crate::infra::youtube::dispatch::build_source(app).await;
  // Fetch off the IoEvent pump: awaiting yt-dlp here would freeze every other
  // event (skips included, for every source) for its whole duration.
  let app_for_spawn = Arc::clone(app);
  let uri = uri.to_string();
  let name = track.name.clone();
  let handle = tokio::spawn(async move {
    let result = crate::infra::youtube::dispatch::download_for_queue(&source, &uri)
      .await
      .map(Fetched::from);
    finish_decoded_fetch(&app_for_spawn, fetch_id, result, &name).await;
  });

  attach_abort_handle(app, fetch_id, handle.abort_handle()).await;
  true
}

/// Play a queued Spotify track through the native streaming player via a direct
/// `player.load` (no Spirc context), publishing a Spotify queue slot. With a
/// parked backend the slot is published and the rebuild replays it; with no
/// player at all the item is skipped like any other unplayable one. Any decoded
/// audio is silenced first so librespot doesn't play over it. A `replay` loads
/// the published slot again, at the position a startup restore still waits for.
#[cfg(feature = "streaming")]
async fn play_queued_spotify(
  app: &Arc<Mutex<App>>,
  track: &TrackInfo,
  uri: &str,
  skip_origin: Option<u64>,
  replay: bool,
) -> bool {
  let playable = {
    let guard = app.lock().await;
    guard.native_backend_parked()
      || guard
        .streaming_player
        .as_ref()
        .is_some_and(|p| p.is_available())
  };
  if !playable {
    set_status(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .queue_skip_disconnected(&track.name),
    )
    .await;
    return false;
  };
  // Silence any decoded audio so two players never share the sink. A decoded
  // queue slot is stopped and dropped; a suspended decoded context (which keeps
  // its player for resume) is paused — resume reloads its sink either way.
  // Both lookups only ever see the queueable sources (radio is torn down at
  // suspension rather than kept for reuse), so this compiles out without them.
  // An outgoing Spotify slot stays until the new one replaces it below. In an
  // empty slot, the end or a refusal of its song would advance the queue again.
  #[cfg(feature = "audio-decode-queue")]
  {
    let player = {
      let mut guard = app.lock().await;
      if guard.queue_now_is_spotify() {
        None
      } else {
        guard.take_queue_now_decoded_player()
      }
    };
    if let Some(p) = player {
      p.stop();
    }
    if let Some(p) = suspended_context_player(app).await {
      p.pause();
    }
  }
  // Publish the slot and load its track under one lock, so librespot events are
  // classified correctly: the stray-playback guard sees a Spotify slot and lets
  // this track start, a Spirc self-advance racing the load is caught by the
  // reload guard, and an event of the load before this one cannot pass as the slot's.
  let (playing, loaded) = {
    let mut guard = app.lock().await;
    // An automatic successor inherits the queue's pause even across players.
    let playing = guard.queue_slot_desired_playing;
    let position = if replay {
      guard.replay_spotify_queue_slot(track.clone())
    } else {
      guard.start_spotify_queue_slot(track.clone(), 0, playing);
      0
    };
    guard.set_queue_skip_origin(skip_origin);
    let Some(player) = guard.streaming_player.clone().filter(|p| p.is_available()) else {
      // A parked start would replay before the slot, and its start clears it.
      guard.pending_start_playback = None;
      guard.reacquire_parked_backend_for_queue_slot();
      return true;
    };
    player.activate();
    let loaded = player.load_uri_at(uri, playing, position);
    if loaded.is_err() {
      // Unpublish so the failed slot can't shadow the next item (or the resume).
      guard.drop_failed_spotify_slot();
    }
    (playing, loaded)
  };
  if let Err(e) = loaded {
    set_status(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .queue_play_failed(&track.name, &e.to_string()),
    )
    .await;
    return false;
  }
  if playing {
    let mut guard = app.lock().await;
    // Re-arm the intent the release cleared, so a stall inside this load
    // still escalates to a rebuild.
    guard.set_native_playback_intent(true);
    {
      let strings = guard.strings();
      guard.set_status_message(strings.status.infra.queue_playing(&track.name), 4)
    };
    preload_next_queued_spotify(&guard);
  }
  true
}

/// Replay the currently-published Spotify queue slot on the streaming player.
/// Used after a full native recovery: the slot's direct load may have been
/// discarded with the replaced player, and for a queue playing over an idle
/// app there is no snapshot-driven restore to ever start it again. Honors the
/// slot's desired-playing state so a user's pause survives the rebuild.
#[cfg(feature = "streaming")]
pub async fn replay_published_spotify_slot(app: &Arc<Mutex<App>>) -> bool {
  use crate::infra::queue::QueueNowPlaying;
  let slot = {
    let guard = app.lock().await;
    match guard.queue_now.as_ref() {
      Some(QueueNowPlaying::Spotify { track }) => track.uri.clone().map(|uri| {
        (
          track.clone(),
          uri,
          guard.queue_slot_desired_playing,
          guard.queue_slot_load_position(),
          guard.queue_skip_origin(),
        )
      }),
      _ => None,
    }
  };
  let Some((track, uri, desired_playing, position, skip_origin)) = slot else {
    return false;
  };
  if desired_playing {
    return play_queued_spotify(app, &track, &uri, skip_origin, true).await;
  }
  // The slot was paused when the backend was replaced: reload it without
  // starting playback so resume works against a loaded track.
  let loaded = {
    let mut guard = app.lock().await;
    let Some(player) = guard.streaming_player.clone().filter(|p| p.is_available()) else {
      return false;
    };
    player.activate();
    let loaded = player.load_uri_at(&uri, false, position);
    if loaded.is_ok() {
      guard.native_is_playing = Some(false);
    } else {
      guard.requeue_restored_song();
    }
    loaded
  };
  if let Err(e) = loaded {
    set_status(
      app,
      crate::infra::app_strings(app)
        .await
        .status
        .infra
        .queue_restore_failed(&track.name, &e.to_string()),
    )
    .await;
    return false;
  }
  true
}

/// Warm the *next* queued Spotify track's audio while the current queue slot
/// plays. A queued Spotify track is a cold direct `player.load` (metadata +
/// audio key + CDN handshake), which reads as a small skip delay that Spirc's
/// own in-context skipping doesn't have — Spirc preloads. This levels that:
/// called when a Spotify queue slot starts playing, under the `App` borrow the
/// caller already holds. A decoded slot never warms the next track: that is
/// librespot traffic while another source plays.
#[cfg(feature = "streaming")]
pub(crate) fn preload_next_queued_spotify(app: &App) {
  let Some(uri) = app.native_queue().first().and_then(|t| t.uri.clone()) else {
    return;
  };
  if queue_item_source(&uri) != QueueItemSource::Spotify {
    return;
  }
  if let Some(player) = app.streaming_player.as_ref().filter(|p| p.is_connected()) {
    player.preload_uri(&uri);
  }
}

/// Publish the queue slot for `track` *before* its (possibly multi-second)
/// download or decode, marked `advancing` so the runner tick doesn't read the
/// still-empty sink as end-of-track. From this instant `queue_owns_playback()`
/// is true, so the transport paths (skip, pause, playbar) see the queued track
/// as current during the fetch. Without this, a skip in the silent download
/// window fell through to the "context playing with items waiting" branch,
/// which re-suspended the context and dispatched a second advance — dropping
/// one queued item on the floor. Returns the slot's fetch stamp, which a
/// background fetch passes back to [`finish_decoded_fetch`].
#[cfg(feature = "audio-decode-queue")]
async fn publish_pending_decoded(
  app: &Arc<Mutex<App>>,
  player: &Arc<LocalPlayer>,
  track: &TrackInfo,
  skip_origin: Option<u64>,
) -> u64 {
  use crate::infra::queue::{DecodedQueuePlayback, QueueNowPlaying};
  let fetch_id = App::next_queue_fetch_id();
  let mut guard = app.lock().await;
  guard.queue_now = Some(QueueNowPlaying::Decoded(DecodedQueuePlayback {
    player: Arc::clone(player),
    track: track.clone(),
    advancing: true,
    fetch_id,
    #[cfg(feature = "queue-download")]
    tempfile: None,
    #[cfg(feature = "queue-download")]
    abort_handle: None,
    quality: None,
  }));
  #[cfg(feature = "streaming")]
  guard.bump_queue_slot_epoch();
  guard.set_queue_skip_origin(skip_origin);
  fetch_id
}

/// Says why a queued item could not be fetched. A Qobuz track the account
/// may not stream in full gets the subscription message as an error, so the
/// advance that follows does not replace it with the next item's status. A
/// yt-dlp failure is an error for the same reason: it carries the
/// `SPOTATUI_YTDLP_ARGS` hint the user needs to act on.
#[cfg(feature = "queue-download")]
fn report_fetch_failure(app: &mut App, track_name: &str, err: &anyhow::Error) {
  let strings = app.strings();
  #[cfg(feature = "qobuz")]
  if err
    .downcast_ref::<crate::infra::qobuz::NoFullStream>()
    .is_some()
  {
    app.set_error_status_message(strings.status.infra.qobuz_no_full_stream, 8);
    return;
  }
  #[cfg(feature = "youtube")]
  if let Some(detail) = crate::infra::youtube::ytdlp_error_detail(&strings.status.infra, err) {
    app.set_error_status_message(
      strings.status.infra.queue_play_failed(track_name, &detail),
      8,
    );
    return;
  }
  app.set_status_message(
    strings
      .status
      .infra
      .queue_play_failed(track_name, &err.to_string()),
    4,
  );
}

/// A queued track that is ready for the sink.
#[cfg(feature = "queue-download")]
struct Fetched {
  file: tempfile::NamedTempFile,
  /// The delivered format, when the source reports one.
  quality: Option<String>,
  /// The decoder of a file that still fills; a whole file is decoded from its path.
  #[cfg(feature = "progressive-playback")]
  stream: Option<crate::infra::audio::PreparedStream>,
}

#[cfg(any(feature = "subsonic", feature = "youtube"))]
impl From<tempfile::NamedTempFile> for Fetched {
  fn from(file: tempfile::NamedTempFile) -> Self {
    Self {
      file,
      quality: None,
      #[cfg(feature = "progressive-playback")]
      stream: None,
    }
  }
}

/// Complete a background queue fetch: if the slot still carries `fetch_id`,
/// stage the track and finalize the slot (with the delivered format
/// label, when the source reports one); otherwise (skipped, torn down, or
/// replaced meanwhile) drop the result silently. On a download or decode
/// failure, the pump advances only if this fetch still owns the slot when it
/// handles the event. The stage runs off the `App` lock (its clear waits on the audio
/// thread, and the runner takes the lock on every frame); the slot is
/// re-checked before the finalize, and a stage that a later owner of the sink
/// superseded appends nothing.
#[cfg(feature = "queue-download")]
async fn finish_decoded_fetch(
  app: &Arc<Mutex<App>>,
  fetch_id: u64,
  result: anyhow::Result<Fetched>,
  track_name: &str,
) {
  use crate::infra::queue::QueueNowPlaying;
  let mut guard = app.lock().await;
  let player = match guard.queue_now.as_ref() {
    Some(QueueNowPlaying::Decoded(d)) if d.fetch_id == fetch_id => Arc::clone(&d.player),
    _ => return, // superseded — the tempfile drops here
  };
  let fetched = match result {
    Ok(fetched) => fetched,
    Err(e) => {
      report_fetch_failure(&mut guard, track_name, &e);
      guard.dispatch(IoEvent::AdvanceNativeQueueAfterFetchFailure(fetch_id));
      return;
    }
  };
  let path = fetched.file.path().to_path_buf();
  let decode_player = Arc::clone(&player);
  // Reserved while the slot is ours: a later owner of the sink supersedes it.
  let stage = player.begin_stage();
  drop(guard);
  #[cfg(feature = "progressive-playback")]
  let stream = fetched.stream;
  let stage_track = move || {
    #[cfg(feature = "progressive-playback")]
    if let Some(stream) = stream {
      return decode_player.stage_prepared_at(stage, stream);
    }
    decode_player.stage_file_at(stage, &path)
  };
  let staged = tokio::task::spawn_blocking(stage_track)
    .await
    .map(|r| r.map_err(|e| e.to_string()))
    .unwrap_or_else(|e| Err(e.to_string()));
  let mut guard = app.lock().await;
  if !matches!(
    guard.queue_now.as_ref(),
    Some(QueueNowPlaying::Decoded(d)) if d.fetch_id == fetch_id
  ) {
    return;
  }
  if let Err(e) = staged {
    {
      let strings = guard.strings();
      guard.set_status_message(
        strings
          .status
          .infra
          .queue_play_failed(track_name, &e.to_string()),
        4,
      )
    };
    guard.dispatch(IoEvent::AdvanceNativeQueueAfterFetchFailure(fetch_id));
    return;
  }
  player.set_volume(guard.runtime_state.volume_percent);
  // A user pause, or a device removal, holds the next item paused.
  if guard.queue_slot_desired_playing {
    player.resume();
  }
  if let Some(QueueNowPlaying::Decoded(d)) = guard.queue_now.as_mut() {
    d.tempfile = Some(fetched.file);
    d.quality = fetched.quality;
    d.advancing = false;
  }
  {
    let strings = guard.strings();
    guard.set_status_message(strings.status.infra.queue_playing(track_name), 4)
  };
}

/// Finalize the local queue slot without changing the ID captured by Next.
#[cfg(feature = "local-files")]
async fn finish_local_queue_stage(app: &Arc<Mutex<App>>, fetch_id: u64) {
  use crate::infra::queue::QueueNowPlaying;
  let mut guard = app.lock().await;
  let playing = guard.queue_slot_desired_playing;
  let strings = guard.strings();
  let Some(QueueNowPlaying::Decoded(slot)) = guard.queue_now.as_mut() else {
    return;
  };
  if slot.fetch_id != fetch_id {
    return;
  }
  if playing {
    slot.player.resume();
  }
  slot.advancing = false;
  let message = strings
    .status
    .infra
    .queue_playing(slot.track.display_name(strings));
  guard.set_status_message(message, 4);
}

/// Acquire an output-device player for the queue slot, in priority order:
/// 1. reuse the queue slot's own player (advancing within the queue);
/// 2. reuse the suspended decoded context's player (device-handoff-free);
/// 3. open a fresh device.
///
/// Callers must [`release_librespot`] *before* acquiring, not just on the
/// fresh-device path: the outgoing queue slot can be a still-playing Spotify
/// track (mid-track skip / Enter-jump), and on the reuse paths nothing else
/// silences it — it would keep playing under the whole download window.
#[cfg(feature = "audio-decode-queue")]
async fn acquire_queue_player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  if let Some(p) = {
    let guard = app.lock().await;
    guard.queue_now_decoded_player().map(Arc::clone)
  } {
    return Some(p);
  }
  if let Some(p) = suspended_context_player(app).await {
    return Some(p);
  }
  match tokio::task::spawn_blocking(LocalPlayer::new).await {
    Ok(Ok(p)) => Some(Arc::new(p)),
    Ok(Err(e)) => {
      set_status(
        app,
        crate::infra::app_strings(app)
          .await
          .status
          .infra
          .queue_audio_unavailable(&e.to_string()),
      )
      .await;
      None
    }
    Err(e) => {
      set_status(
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

/// The player of whichever decoded context (local / Subsonic / YouTube) is
/// currently suspended under the queue, so the queue slot can reuse its output
/// device. Radio is excluded: it is torn down at suspension (a live stream can't
/// share the sink), so the queue opens a fresh player and reconnects on resume.
/// That exclusion is exactly why this is gated on the three queueable sources
/// rather than `audio-decode` — under radio alone every arm below is cfg'd out
/// and the function is unreachable.
#[cfg(feature = "audio-decode-queue")]
async fn suspended_context_player(app: &Arc<Mutex<App>>) -> Option<Arc<LocalPlayer>> {
  let guard = app.lock().await;
  #[cfg(feature = "local-files")]
  if let Some(s) = guard.local_playback.as_ref() {
    return Some(Arc::clone(&s.player));
  }
  #[cfg(feature = "subsonic")]
  if let Some(s) = guard.subsonic_playback.as_ref() {
    return Some(Arc::clone(&s.player));
  }
  #[cfg(feature = "progressive-playback")]
  if let Some(s) = guard.progressive_playback.as_ref() {
    return Some(Arc::clone(&s.player));
  }
  #[cfg(feature = "youtube")]
  if let Some(s) = guard.youtube_playback.as_ref() {
    return Some(Arc::clone(&s.player));
  }
  None
}

#[cfg(feature = "queue-download")]
async fn attach_abort_handle(
  app: &Arc<Mutex<App>>,
  fetch_id: u64,
  abort_handle: tokio::task::AbortHandle,
) {
  let mut guard = app.lock().await;
  if let Some(crate::infra::queue::QueueNowPlaying::Decoded(ref mut d)) = guard.queue_now {
    if d.fetch_id == fetch_id {
      d.abort_handle = Some(crate::infra::queue::DownloadAbortHandle(abort_handle));
      return;
    }
  }
  abort_handle.abort();
}

/// Hand the sink to `source` before a decoded queue item takes over: claim it,
/// drop a Spotify slot that is being skipped mid-play, then pause librespot and
/// its play intent so no rebuild resumes Spotify under the queued track.
#[cfg(feature = "audio-decode-queue")]
async fn release_librespot(app: &Arc<Mutex<App>>, source: Source) {
  let mut guard = app.lock().await;
  guard.claim_decoded_sink(source);
  if guard.queue_now_is_spotify() {
    guard.queue_now = None;
  }
  #[cfg(feature = "streaming")]
  guard.pause_native_playback();
}

#[cfg(feature = "local-files")]
async fn apply_volume(app: &Arc<Mutex<App>>, player: &Arc<LocalPlayer>) {
  let volume = app.lock().await.runtime_state.volume_percent;
  player.set_volume(volume);
}

// ---------------------------------------------------------------------------
// Resume
// ---------------------------------------------------------------------------

/// Queue episode over: resume the suspended context, or finish if nothing was
/// suspended. A `DeviceLost` end resumes nothing. The queue slot's player is
/// stopped only when it is **not** shared with the context being resumed
/// (`Arc::ptr_eq`).
async fn resume_or_finish(app: &Arc<Mutex<App>>, end: QueueEnd) {
  #[cfg(any(feature = "queue", feature = "internet-radio"))]
  use crate::core::queue::SuspendedContext;

  // One lock up to the resume of a progressive session: a page of its list can
  // move the rows between two locks, and `resume_index` is then stale.
  let mut guard = app.lock().await;
  let suspended = guard.queue_suspended.take();
  // The slot's desired play state carries into the resume, then resets: a
  // device removal that paused the slot keeps the context paused, and the
  // next queue episode starts playing.
  #[cfg(feature = "queue")]
  let playing = std::mem::replace(&mut guard.queue_slot_desired_playing, true);
  #[cfg(not(feature = "queue"))]
  #[allow(unused_variables)]
  let playing = true;

  // A drain into a decoded context abandons librespot, whether the Spotify
  // slot was skipped mid-play or already ended at EndOfTrack. Any other drain
  // only silences a slot that is still playing (a mid-play skip with only
  // unplayable items left).
  #[cfg(feature = "streaming")]
  if drain_resumes_decoded(&end, suspended.as_ref()) {
    guard.release_native_for_decoded();
  } else if guard.queue_now_is_spotify() {
    guard.pause_native_playback();
  }

  // Take the queue slot's player so we can decide whether to stop it.
  #[cfg(feature = "audio-decode-queue")]
  let queue_player = guard.take_queue_now_decoded_player();
  #[cfg(all(feature = "streaming", not(feature = "audio-decode-queue")))]
  {
    guard.queue_now = None;
    guard.bump_queue_slot_epoch();
  }

  // The slot gave its device up (see the driver's tick): a decoded context
  // sharing that player cannot restage onto it either. End it with the device
  // error instead of a failed track.
  #[cfg(feature = "audio-decode-queue")]
  if let Some(dead) = queue_player.as_ref().filter(|p| p.device_lost()) {
    if drop_context_sharing(&mut guard, suspended.as_ref(), dead) {
      guard.release_decoded_sink_claim();
      {
        let strings = guard.strings();
        guard.set_error_status_message(strings.status.infra.audio_disconnected, 8)
      };
      // The last drop of a player closes its device, which can take a while.
      drop(guard);
      return;
    }
  }

  // The device is gone, not the queue. A resume would load the context onto
  // the output the OS now calls default, the one the user just left. The
  // driver already reported the device.
  if matches!(end, QueueEnd::DeviceLost) {
    guard.release_decoded_sink_claim();
    drop(guard);
    return;
  }

  #[cfg(feature = "progressive-playback")]
  if let Some(SuspendedContext::Progressive {
    resume_index,
    resume_position_ms,
  }) = suspended
  {
    let resume = super::ResumePoint {
      position_ms: resume_position_ms,
      paused: !playing,
    };
    return resume_progressive(app, guard, resume_index, resume, queue_player).await;
  }
  drop(guard);

  match suspended {
    None => {
      // Nothing was suspended: the queue was playing over an idle app (or a
      // context finished before the queue started). Stop the slot and note it.
      #[cfg(feature = "audio-decode-queue")]
      if let Some(player) = queue_player {
        player.stop();
        {
          let mut guard = app.lock().await;
          let message = guard.strings().status.infra.queue_finished;
          guard.set_status_message(message, 3);
        };
      }
      // No decoded context resumes, so the queue's hold on the sink ends here.
      app.lock().await.release_decoded_sink_claim();
    }
    #[cfg(feature = "local-files")]
    Some(SuspendedContext::Local {
      resume_index,
      resume_position_ms,
    }) => resume_local(app, resume_index, resume_position_ms, queue_player, playing).await,
    #[cfg(feature = "subsonic")]
    Some(SuspendedContext::Subsonic {
      resume_index,
      resume_position_ms,
    }) => resume_subsonic(app, resume_index, resume_position_ms, queue_player, playing).await,
    #[cfg(feature = "youtube")]
    Some(SuspendedContext::YouTube {
      resume_index,
      resume_position_ms,
    }) => resume_youtube(app, resume_index, resume_position_ms, queue_player, playing).await,
    #[cfg(feature = "internet-radio")]
    Some(SuspendedContext::Radio { station }) => {
      // Radio uses its own fresh player, so always stop the queue slot. A
      // radio-only build has no queueable source, hence no slot to stop.
      #[cfg(feature = "audio-decode-queue")]
      if let Some(player) = queue_player {
        player.stop();
      }
      if playing && station.uri.is_some() {
        // Complete the handoff on this pump turn, before later starts can run.
        crate::infra::radio::dispatch::resume_suspended_radio(app, *station).await;
      } else {
        let mut guard = app.lock().await;
        guard.release_decoded_sink_claim();
        // A station cannot resume paused, so it stays off.
        if !playing {
          let message = guard.strings().status.infra.radio_not_resumed;
          guard.set_status_message(message, 8);
        }
      }
    }
    #[cfg(feature = "streaming")]
    Some(SuspendedContext::SpotifyShuffled {
      resume_index,
      generation,
      ..
    }) => {
      // The network handler reloads the session's app-owned track list at the
      // resume index — same order, no refetch, no reshuffle. Stop the decoded
      // queue slot if one exists.
      #[cfg(feature = "audio-decode-queue")]
      if let Some(player) = queue_player {
        player.stop();
      }
      let mut guard = app.lock().await;
      guard.release_decoded_sink_claim();
      guard.dispatch(IoEvent::ResumeNativeShuffleSession(
        resume_index,
        generation,
      ));
      // Lands behind the resume on the serial pump, so the reloaded session
      // pauses instead of playing over a device the user just left.
      if !playing {
        guard.dispatch(IoEvent::PausePlayback);
      }
    }
    #[cfg(feature = "streaming")]
    Some(SuspendedContext::Spotify {
      context_uri,
      resume_track_uri,
    }) => {
      // The network handler re-loads the Spotify context (offset by the resume
      // track) on the native device. Stop the decoded queue slot if one exists.
      #[cfg(feature = "audio-decode-queue")]
      if let Some(player) = queue_player {
        player.stop();
      }
      let mut guard = app.lock().await;
      guard.release_decoded_sink_claim();
      guard.dispatch(IoEvent::ResumeSpotifyContext(context_uri, resume_track_uri));
      if !playing {
        guard.dispatch(IoEvent::PausePlayback);
      }
    }
    // In slim builds `SuspendedContext` is uninhabited, so every arm above is
    // cfg'd out and only `None` is reachable.
    #[allow(unreachable_patterns)]
    _ =>
    {
      #[cfg(feature = "audio-decode-queue")]
      if let Some(player) = queue_player {
        player.stop();
      }
    }
  }
}

/// Whether a queue drain resumes a decoded context, which abandons librespot.
#[cfg(feature = "streaming")]
fn drain_resumes_decoded(
  end: &QueueEnd,
  suspended: Option<&crate::core::queue::SuspendedContext>,
) -> bool {
  use crate::core::queue::SuspendedContext;
  if matches!(end, QueueEnd::DeviceLost) {
    return false;
  }
  match suspended {
    None | Some(SuspendedContext::Spotify { .. } | SuspendedContext::SpotifyShuffled { .. }) => {
      false
    }
    #[cfg(feature = "local-files")]
    Some(SuspendedContext::Local { resume_index, .. }) => resume_index.is_some(),
    #[cfg(feature = "subsonic")]
    Some(SuspendedContext::Subsonic { resume_index, .. }) => resume_index.is_some(),
    #[cfg(feature = "progressive-playback")]
    Some(SuspendedContext::Progressive { resume_index, .. }) => resume_index.is_some(),
    #[cfg(feature = "youtube")]
    Some(SuspendedContext::YouTube { resume_index, .. }) => resume_index.is_some(),
    // A station resumes through its own start, which releases librespot.
    #[cfg(feature = "internet-radio")]
    Some(SuspendedContext::Radio { .. }) => false,
  }
}

/// Drop the suspended decoded context whose player is `dead` (the queue slot
/// shared it), returning whether there was one.
#[cfg(feature = "audio-decode-queue")]
fn drop_context_sharing(
  app: &mut App,
  suspended: Option<&crate::core::queue::SuspendedContext>,
  dead: &Arc<LocalPlayer>,
) -> bool {
  use crate::core::queue::SuspendedContext;
  match suspended {
    #[cfg(feature = "local-files")]
    Some(SuspendedContext::Local { .. }) => app
      .local_playback
      .take_if(|s| Arc::ptr_eq(&s.player, dead))
      .is_some(),
    #[cfg(feature = "subsonic")]
    Some(SuspendedContext::Subsonic { .. }) => app
      .subsonic_playback
      .take_if(|s| Arc::ptr_eq(&s.player, dead))
      .is_some(),
    #[cfg(feature = "progressive-playback")]
    Some(SuspendedContext::Progressive { .. }) => app
      .progressive_playback
      .take_if(|s| Arc::ptr_eq(&s.player, dead))
      .is_some(),
    #[cfg(feature = "youtube")]
    Some(SuspendedContext::YouTube { .. }) => app
      .youtube_playback
      .take_if(|s| Arc::ptr_eq(&s.player, dead))
      .is_some(),
    _ => false,
  }
}

#[cfg(feature = "local-files")]
async fn resume_local(
  app: &Arc<Mutex<App>>,
  resume_index: Option<usize>,
  resume_position_ms: u64,
  queue_player: Option<Arc<LocalPlayer>>,
  playing: bool,
) {
  let Some(index) = resume_index else {
    // Context exhausted: tear it down and stop the queue slot.
    let ended = {
      let mut guard = app.lock().await;
      guard.release_decoded_sink_claim();
      guard.local_playback.take()
    };
    if let Some(local) = ended {
      Arc::clone(&local.player).stop_detached_holding(local);
    }
    if let Some(player) = queue_player {
      player.stop();
    }
    return;
  };
  // Point the context at the resume track and keep it latched until play_index
  // commits. Stop the queue slot only if it is a different player.
  let shared = {
    let mut guard = app.lock().await;
    match guard.local_playback.as_mut() {
      Some(local) => {
        let shared = queue_player
          .as_ref()
          .is_some_and(|qp| Arc::ptr_eq(qp, &local.player));
        local.index = index;
        local.advancing = true;
        // Local has no retained tempfile; play_index re-reads from disk and
        // applies this seek and pause to the restarted track.
        local.resume_at = Some(super::ResumePoint {
          position_ms: resume_position_ms,
          paused: !playing,
        });
        shared
      }
      None => false,
    }
  };
  if !shared {
    if let Some(player) = queue_player {
      player.stop();
    }
  }
  crate::infra::local::dispatch::play_index(app, index).await;
}

#[cfg(feature = "subsonic")]
async fn resume_subsonic(
  app: &Arc<Mutex<App>>,
  resume_index: Option<usize>,
  resume_position_ms: u64,
  queue_player: Option<Arc<LocalPlayer>>,
  playing: bool,
) {
  let Some(index) = resume_index else {
    let ended = {
      let mut guard = app.lock().await;
      guard.release_decoded_sink_claim();
      guard.subsonic_playback.take()
    };
    if let Some(s) = ended {
      Arc::clone(&s.player).stop_detached_holding(s);
    }
    if let Some(player) = queue_player {
      player.stop();
    }
    return;
  };
  let resume = super::ResumePoint {
    position_ms: resume_position_ms,
    paused: !playing,
  };
  // Same track and its tempfile is still loaded (mid-track Enter-jump): replay
  // the retained tempfile and seek, avoiding a re-download. Otherwise re-download
  // the target index through the existing play_index machinery.
  let replay = {
    let mut guard = app.lock().await;
    match guard.subsonic_playback.as_mut() {
      Some(s) if index == s.index => {
        s.auto_next_pending = false;
        s.advancing = true;
        Some((Arc::clone(&s.player), s.tempfile.path().to_path_buf()))
      }
      Some(s) => {
        s.index = index;
        s.auto_next_pending = false;
        s.advancing = true;
        s.resume_at = Some(resume);
        None
      }
      None => None,
    }
  };
  // The queue slot shares the context player (reused at acquire time), so it is
  // never stopped here — the same sink is reloaded on resume.
  let _ = queue_player;
  match replay {
    Some((player, path)) => {
      super::replay_file(player, path, Some(resume)).await;
      // Clear the latch either way: on failure the sink is empty, so leaving
      // `advancing = true` would wedge the runner tick's advance off forever.
      if let Some(s) = app.lock().await.subsonic_playback.as_mut() {
        s.advancing = false;
      }
    }
    None => crate::infra::subsonic::dispatch::play_index(app, index).await,
  }
}

#[cfg(feature = "progressive-playback")]
async fn resume_progressive(
  app: &Arc<Mutex<App>>,
  mut guard: MutexGuard<'_, App>,
  resume_index: Option<usize>,
  resume: super::ResumePoint,
  queue_player: Option<Arc<LocalPlayer>>,
) {
  let Some(index) = resume_index else {
    guard.end_progressive_session();
    drop(guard);
    if let Some(player) = queue_player {
      player.stop();
    }
    return;
  };
  // The queue slot shares the context player, so it is never stopped here.
  let Some(s) = guard.progressive_playback.as_mut() else {
    drop(guard);
    return;
  };
  // Same track with its whole file still on disk: replay it and seek, with no
  // second download. Otherwise open the target again.
  let file = s.finished_file().filter(|_| index == s.index);
  let Some(path) = file.map(std::path::Path::to_path_buf) else {
    crate::infra::progressive_playback::begin_index(app, &mut guard, index, Some(resume));
    return;
  };
  s.auto_next_pending = false;
  s.advancing = true;
  s.suspended = false;
  let (player, fetch_id) = (Arc::clone(&s.player), s.fetch_id);
  drop(guard);
  super::replay_file(player, path, Some(resume)).await;
  // Another track or list can start during the replay.
  if let Some(s) = app.lock().await.progressive_playback.as_mut() {
    if s.fetch_id == fetch_id {
      s.advancing = false;
    }
  }
}

#[cfg(feature = "youtube")]
pub(crate) async fn resume_youtube(
  app: &Arc<Mutex<App>>,
  resume_index: Option<usize>,
  resume_position_ms: u64,
  queue_player: Option<Arc<LocalPlayer>>,
  playing: bool,
) {
  let Some(index) = resume_index else {
    let ended = {
      let mut guard = app.lock().await;
      guard.release_decoded_sink_claim();
      guard.youtube_playback.take()
    };
    if let Some(s) = ended {
      Arc::clone(&s.player).stop_detached_holding(s);
    }
    if let Some(player) = queue_player {
      player.stop();
    }
    return;
  };
  let resume = super::ResumePoint {
    position_ms: resume_position_ms,
    paused: !playing,
  };
  let target = {
    let mut guard = app.lock().await;
    guard.youtube_playback.as_mut().map(|s| {
      s.advancing = true;
      let same_row = index == s.index;
      if same_row {
        // The queue's restore point replaces one a device recovery left.
        s.resume_at = None;
      }
      (
        Arc::clone(&s.player),
        same_row.then(|| s.tempfile.path().to_path_buf()),
      )
    })
  };
  let _ = queue_player;
  match target {
    Some((player, Some(path))) => {
      super::replay_file(player, path, Some(resume)).await;
      // Clear the latch either way: on failure the sink is empty, so leaving
      // `advancing = true` would wedge the runner tick's advance off forever.
      if let Some(s) = app.lock().await.youtube_playback.as_mut() {
        s.advancing = false;
      }
    }
    Some((player, None)) => {
      // The download runs off the pump: a press during it must not resume the
      // queue item that the shared sink still holds, or one still staging.
      player.stop_stages();
      crate::infra::youtube::dispatch::play_index(app, index, Some(resume)).await
    }
    None => crate::infra::youtube::dispatch::play_index(app, index, Some(resume)).await,
  }
}

async fn set_status(app: &Arc<Mutex<App>>, message: String) {
  app.lock().await.set_status_message(message, 4);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::user_config::UserConfig;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  #[cfg(any(
    feature = "streaming",
    feature = "local-files",
    not(all(feature = "qobuz", feature = "subsonic"))
  ))]
  fn track(uri: &str, name: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(uri.to_string()),
      name: name.to_string(),
      artists: vec!["Artist".to_string()],
      album: "Album".to_string(),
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

  #[cfg(feature = "qobuz")]
  #[test]
  fn a_queued_qobuz_track_without_a_full_stream_names_the_subscription() {
    let mut app = App::default();
    let err = anyhow::Error::new(crate::infra::qobuz::NoFullStream).context("file url");
    report_fetch_failure(&mut app, "Song", &err);
    let strings = app.strings();
    assert_eq!(
      app.status_message(),
      Some(strings.status.infra.qobuz_no_full_stream)
    );
    assert!(app.status_message_is_error());
  }

  #[cfg(feature = "queue-download")]
  #[test]
  fn any_other_fetch_failure_names_the_track() {
    let mut app = App::default();
    report_fetch_failure(&mut app, "Song", &anyhow::anyhow!("download failed"));
    let message = app.status_message().unwrap_or_default().to_string();
    assert!(message.contains("Song"), "{message}");
    assert!(!app.status_message_is_error());
  }

  #[cfg(feature = "youtube")]
  #[test]
  fn a_queued_youtube_track_without_audio_uses_the_current_language() {
    use crate::core::i18n::Language;
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      let mut app = App::default();
      app.user_config.behavior.language = language;
      app.refresh_language();
      let error = anyhow::Error::new(crate::infra::youtube::YtdlpError::NoAudioFile);
      report_fetch_failure(&mut app, "Song", &error);
      let strings = &language.strings().status.infra;
      assert_eq!(
        app.status_message(),
        Some(
          strings
            .queue_play_failed("Song", strings.youtube_no_audio_file)
            .as_str()
        )
      );
    }
  }

  #[cfg(feature = "youtube")]
  #[test]
  fn a_queued_youtube_failure_outlasts_the_next_items_status() {
    let mut app = App::default();
    let error = anyhow::Error::new(crate::infra::youtube::YtdlpError::NoAudioFile);
    report_fetch_failure(&mut app, "Song", &error);
    let reported = app.status_message().unwrap_or_default().to_string();
    assert!(app.status_message_is_error());
    // The advance that follows announces the next item.
    app.set_status_message("Fetching Next Song", 4);
    assert_eq!(app.status_message(), Some(reported.as_str()));
  }

  fn test_app() -> Arc<Mutex<App>> {
    test_app_with_rx().0
  }

  fn test_app_with_rx() -> (Arc<Mutex<App>>, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    (
      Arc::new(Mutex::new(App::new(
        tx,
        UserConfig::new(),
        Some(SystemTime::now()),
      ))),
      rx,
    )
  }

  #[cfg(all(
    feature = "queue-download",
    feature = "local-files",
    feature = "internet-radio"
  ))]
  mod pending_loads {
    use super::*;
    use crate::core::action::Action;
    use crate::infra::audio::write_wav;

    #[tokio::test]
    async fn a_paused_download_stays_silent_even_after_selecting_another_item() {
      use std::io::{Seek, SeekFrom, Write};

      for media_pause in [true, false] {
        for select_next in [false, true] {
          let (app, rx) = test_app_with_rx();
          let (player, mut output) = LocalPlayer::playing_for_test();
          output.by_ref().take(88_200).for_each(drop);
          assert!(player.is_finished());
          let id = publish_pending_decoded(&app, &player, &track("youtube:A", "A"), None).await;
          if media_pause {
            assert!(route_queue_event(&app, &IoEvent::PausePlayback).await);
          } else {
            app.lock().await.apply(Action::TogglePlayback);
          }
          assert!(player.is_paused());
          {
            let mut guard = app.lock().await;
            guard.runtime_state.volume_percent = 100;
            guard.push_test_native_queue_track(track("youtube:B", "B"));
            if select_next {
              guard.apply(Action::PlayQueueItem {
                uri: "youtube:B".into(),
                position: 0,
              });
              assert!(matches!(rx.try_recv(), Ok(IoEvent::AdvanceNativeQueue)));
            }
          }

          // Mark A's first sample and finish before the pump handles the selection.
          let mut file = tempfile::NamedTempFile::new().unwrap();
          write_wav(file.path(), 44_100, 44_100);
          file.seek(SeekFrom::Start(44)).unwrap();
          file.write_all(&16_384i16.to_le_bytes()).unwrap();
          finish_decoded_fetch(&app, id, Ok(file.into()), "A").await;
          assert_eq!(output.take(44_100).find(|v| *v != 0.0), None);
          assert_eq!(player.is_finished(), select_next);
          assert_eq!(app.lock().await.queue_slot_desired_playing, select_next);
        }
      }
    }

    #[tokio::test]
    async fn selecting_another_item_during_local_staging_preserves_the_outgoing_pause() {
      let (app, rx) = test_app_with_rx();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path().join("A.wav");
      write_wav(&path, 44_100, 44_100);
      let id = publish_pending_decoded(&app, &player, &track("youtube:X", "X"), None).await;
      {
        let mut guard = app.lock().await;
        guard.claim_decoded_sink(Source::YouTube);
        guard.restore_native_queue(vec![
          track(url::Url::from_file_path(path).unwrap().as_str(), "A"),
          track("youtube:B", "B"),
        ]);
      }
      // A inherits the pause before the pump starts staging the local file.
      assert!(route_queue_event(&app, &IoEvent::PausePlayback).await);
      finish_decoded_fetch(&app, id, Err(anyhow::anyhow!("failed")), "X").await;
      let failure = rx.try_recv().unwrap();
      let mut load = Box::pin(route_queue_event(&app, &failure));
      assert!(futures::poll!(&mut load).is_pending());
      {
        let mut guard = app.lock().await;
        assert_eq!(guard.queue_now_display().as_deref(), Some("A - Artist"));
        assert!(!guard.queue_slot_desired_playing && player.is_paused());
        guard.play_queue_item("youtube:B", 0);
        assert!(matches!(rx.try_recv(), Ok(IoEvent::AdvanceNativeQueue)));
      }
      // Let the audio callback clear the old buffer so staging can finish.
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      assert!(load.await);
      mixer.abort();
      assert!(player.is_paused(), "selecting B started local A");
    }

    async fn assert_skip_during_staging(during_skip: impl FnOnce(&mut App), should_play: bool) {
      use std::future::Future;
      use std::task::{Context, Wake, Waker};

      struct Staged(tokio::sync::Notify);
      impl Wake for Staged {
        fn wake(self: Arc<Self>) {
          self.0.notify_one();
        }
      }

      let (app, rx) = test_app_with_rx();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let id = publish_pending_decoded(&app, &player, &track("youtube:A", "A"), None).await;
      assert!(route_queue_event(&app, &IoEvent::PausePlayback).await);
      let file = tempfile::NamedTempFile::new().unwrap();
      write_wav(file.path(), 44_100, 44_100);
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path().join("B.wav");
      write_wav(&path, 44_100, 44_100);
      let uri = url::Url::from_file_path(path).unwrap();

      // Wait for the blocking stage to wake the fetch without letting it finalize.
      let ready = Arc::new(Staged(tokio::sync::Notify::new()));
      let waker = Waker::from(Arc::clone(&ready));
      let mut fetch = Box::pin(finish_decoded_fetch(&app, id, Ok(file.into()), "A"));
      assert!(fetch
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
      let mut guard = app.lock().await;
      guard.push_test_native_queue_track(track(uri.as_str(), "B"));
      guard.next_track();
      let next = rx.try_recv().unwrap();
      let mut skip = Box::pin(route_queue_event(&app, &next));
      assert!(futures::poll!(&mut skip).is_pending());
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      tokio::time::timeout(Duration::from_secs(5), ready.0.notified())
        .await
        .unwrap();

      // Queue the lock requests in order so we can inspect the player after
      // Next removes B and A finishes, but before the pump publishes B.
      assert!(futures::poll!(&mut fetch).is_pending());
      let mut inspect = Box::pin(app.lock());
      assert!(futures::poll!(&mut inspect).is_pending());
      drop(guard);
      assert!(futures::poll!(&mut skip).is_pending());
      fetch.await;
      {
        let mut guard = inspect.await;
        assert!(guard.native_queue().is_empty());
        assert_eq!(guard.queue_now_display().as_deref(), Some("A - Artist"));
        assert!(player.is_paused(), "Next restarted the paused download");
        assert!(guard.queue_slot_desired_playing);
        guard.next_track();
        assert!(
          matches!(rx.try_recv(), Ok(IoEvent::SkipDecodedQueueTrack(origin, _)) if origin == id)
        );
        during_skip(&mut guard);
      }
      assert!(skip.await);
      mixer.abort();
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("B - Artist"));
      assert_eq!(guard.queue_skip_origin(), Some(id));
      assert_eq!(!player.is_paused(), should_play);
    }

    #[tokio::test]
    async fn next_plays_the_successor_without_resuming_the_paused_download() {
      assert_skip_during_staging(|_| {}, true).await;
    }

    #[tokio::test]
    async fn a_pause_after_next_dequeues_the_successor_keeps_it_paused() {
      assert_skip_during_staging(|app| app.set_queue_slot_playing(false), false).await;
    }

    #[tokio::test]
    async fn output_removal_after_next_dequeues_the_successor_keeps_it_paused() {
      assert_skip_during_staging(App::pause_queue_after_output_removal, false).await;
    }
  }

  #[cfg(all(
    feature = "queue-download",
    feature = "streaming",
    feature = "local-files",
    feature = "internet-radio"
  ))]
  #[tokio::test]
  async fn a_late_queue_fetch_failure_cannot_skip_a_new_fetch_on_the_same_player() {
    let (app, rx) = test_app_with_rx();
    let (player, mut output) = LocalPlayer::playing_for_test();
    for _ in output.by_ref().take(44_102) {}
    let item = track("youtube:failed", "Failed");
    let fetch_id = publish_pending_decoded(&app, &player, &item, None).await;
    {
      let mut guard = app.lock().await;
      guard.seed_native_parked();
      guard.push_test_native_queue_track(track("spotify:track:next", "Next"));
    }
    finish_decoded_fetch(
      &app,
      fetch_id,
      Err(anyhow::anyhow!("download failed")),
      "Failed",
    )
    .await;
    let failure = rx.try_recv().expect("the fetch was current when it failed");
    let new_fetch_id = publish_pending_decoded(&app, &player, &item, None).await;

    assert!(route_queue_event(&app, &failure).await);
    let guard = app.lock().await;
    assert!(
      matches!(guard.queue_now.as_ref(), Some(crate::infra::queue::QueueNowPlaying::Decoded(slot)) if slot.fetch_id == new_fetch_id)
    );
    assert_eq!(guard.native_queue().len(), 1);
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  async fn pending_queue_fetch() -> (Arc<Mutex<App>>, std::sync::mpsc::Receiver<IoEvent>, u64) {
    let (app, rx) = test_app_with_rx();
    {
      let mut guard = app.lock().await;
      // A parked backend publishes the next Spotify slot without opening a
      // device or making a network request.
      guard.seed_native_parked();
      guard.restore_native_queue(vec![
        track("spotify:track:next", "Next"),
        track("spotify:track:following", "Following"),
      ]);
    }
    let player = Arc::new(LocalPlayer::without_audio_device());
    let failed = track("youtube:video:failed", "Failed");
    let fetch_id = publish_pending_decoded(&app, &player, &failed, None).await;
    (app, rx, fetch_id)
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  #[tokio::test]
  async fn an_automatic_spotify_successor_stays_paused_after_output_removal() {
    let (app, _rx, fetch_id) = pending_queue_fetch().await;
    app.lock().await.pause_queue_after_output_removal();

    assert!(route_queue_event(&app, &IoEvent::AdvanceDecodedQueueTrack(fetch_id)).await);

    let guard = app.lock().await;
    assert!(guard.queue_now_is_spotify());
    assert!(!guard.queue_slot_desired_playing);
    assert_eq!(guard.native_is_playing, Some(false));
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  #[tokio::test]
  async fn a_queued_next_from_spotify_cannot_override_a_later_output_removal() {
    use crate::infra::queue::QueueNowPlaying;
    let (app, rx, _) = pending_queue_fetch().await;
    let skip = {
      let mut guard = app.lock().await;
      let ongoing = guard.queue_now.take();
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:previous", "Previous"),
      });
      guard.next_track();
      let skip = rx.try_recv().unwrap();
      assert!(matches!(skip, IoEvent::SkipToNativeQueue(0)));
      guard.queue_now = ongoing;
      guard.pause_queue_after_output_removal();
      skip
    };

    assert!(route_queue_event(&app, &skip).await);

    let guard = app.lock().await;
    assert_eq!(
      guard.queue_now_display().as_deref(),
      Some("Failed - Artist")
    );
    assert_eq!(guard.native_queue().len(), 2);
    assert!(!guard.queue_slot_desired_playing);
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  #[tokio::test]
  async fn a_late_queue_fetch_failure_does_not_skip_the_next_item() {
    let (app, rx, fetch_id) = pending_queue_fetch().await;
    app.lock().await.next_track();
    finish_decoded_fetch(
      &app,
      fetch_id,
      Err(anyhow::anyhow!("download failed")),
      "Failed",
    )
    .await;

    let manual_next = rx.try_recv().expect("manual next must be queued first");
    let failed_fetch = rx.try_recv().expect("the fetch was current when it failed");
    assert!(matches!(manual_next, IoEvent::SkipDecodedQueueTrack(id, _) if id == fetch_id));

    assert!(route_queue_event(&app, &manual_next).await);
    assert!(route_queue_event(&app, &failed_fetch).await);

    let guard = app.lock().await;
    assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
    assert_eq!(guard.native_queue().len(), 1);
    assert!(rx.try_recv().is_err());
  }

  #[cfg(all(unix, feature = "streaming", feature = "youtube"))]
  async fn slow_youtube_queue() -> (
    tempfile::TempDir,
    Arc<Mutex<App>>,
    std::sync::mpsc::Receiver<IoEvent>,
  ) {
    use crate::infra::queue::QueueNowPlaying;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("yt-dlp");
    let started = dir.path().join("yt-dlp.started");
    std::fs::write(&script, "#!/bin/sh\n: > \"$0.started\"\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let (app, rx) = test_app_with_rx();
    let player = Arc::new(LocalPlayer::without_audio_device());
    publish_pending_decoded(&app, &player, &track("youtube:seed", "Seed"), None).await;
    {
      let mut guard = app.lock().await;
      guard.user_config.behavior.ytdlp_path = Some(script.display().to_string());
      guard.restore_native_queue(vec![
        track("youtube:first", "First"),
        track("youtube:second", "Second"),
        track("youtube:third", "Third"),
        track("youtube:fourth", "Fourth"),
        track("youtube:fifth", "Fifth"),
      ]);
    }
    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);
    tokio::time::timeout(Duration::from_secs(5), async {
      while !started.is_file() {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    })
    .await
    .expect("the fake downloader started");

    {
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("First - Artist"));
      assert!(
        matches!(guard.queue_now.as_ref(), Some(QueueNowPlaying::Decoded(slot)) if slot.advancing)
      );
    }
    (dir, app, rx)
  }

  #[cfg(all(unix, feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn three_quick_next_presses_advance_three_slots_during_a_slow_youtube_download() {
    for initial_presses in [3, 2] {
      let (_dir, app, rx) = slow_youtube_queue().await;
      let first_id = {
        let mut guard = app.lock().await;
        for _ in 0..initial_presses {
          guard.next_track();
        }
        guard.queue_now_decoded_fetch_id().unwrap()
      };

      let next = rx.try_recv().expect("the first press queues a skip");
      assert!(route_queue_event(&app, &next).await);
      // An older automatic advance still belongs to the superseded fetch.
      assert!(route_queue_event(&app, &IoEvent::AdvanceDecodedQueueTrack(first_id)).await);
      {
        let mut guard = app.lock().await;
        assert_eq!(
          guard.queue_now_display().as_deref(),
          Some("Second - Artist")
        );
        // In the second run, the third press comes while the successor is
        // downloading, with the second press still waiting for the pump.
        if initial_presses == 2 {
          guard.next_track();
        }
      }
      for expected in ["Third - Artist", "Fourth - Artist"] {
        let next = rx.try_recv().expect("each press queues a skip");
        assert!(route_queue_event(&app, &next).await);
        assert_eq!(
          app.lock().await.queue_now_display().as_deref(),
          Some(expected)
        );
      }
      assert_eq!(app.lock().await.native_queue().len(), 1);
      assert!(rx.try_recv().is_err());
      assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
    }
  }

  #[cfg(all(
    feature = "streaming",
    feature = "local-files",
    feature = "internet-radio"
  ))]
  mod playback_transitions {
    use super::*;
    use crate::infra::audio::write_wav;
    use crate::infra::local::LocalPlaybackState;
    use crate::infra::queue::QueueNowPlaying;

    fn local_playlist(player: &Arc<LocalPlayer>) -> LocalPlaybackState {
      LocalPlaybackState {
        player: Arc::clone(player),
        queue: vec![
          "file:///playlist/playing.wav".into(),
          "file:///playlist/next.wav".into(),
        ],
        index: 0,
        name: "Local playlist track".into(),
        generated_name: None,
        artists: String::new(),
        album: String::new(),
        duration_ms: 1_000,
        advancing: false,
        shuffle_backup: None,
        failed_since_played: Default::default(),
        resume_at: None,
      }
    }

    async fn assert_context_handoff_plays(context: Source, successor: Source) {
      use crate::core::driver::{Driver, TickEnv};
      use std::time::{Duration, Instant};

      let (app, rx) = test_app_with_rx();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      tokio::time::timeout(Duration::from_secs(3), async {
        while !player.is_finished() {
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      })
      .await
      .expect("the in-memory track should drain");
      let dir = tempfile::tempdir().unwrap();
      let next_uri = if successor == Source::Spotify {
        "spotify:track:next".to_string()
      } else {
        let path = dir.path().join("next.wav");
        write_wav(&path, 44_100, 44_100);
        url::Url::from_file_path(path).unwrap().into()
      };
      let advance = {
        let mut guard = app.lock().await;
        guard.user_config.behavior.keepawake_enabled = false;
        guard.seed_native_parked();
        guard.push_test_native_queue_track(track(&next_uri, "Next"));
        if context == Source::Spotify {
          guard.halt_native_after_unavailable("unavailable");
          guard.clear_native_unavailable_halt();
          guard.native_is_playing = Some(true);
          assert!(!guard.queue_slot_desired_playing);
          assert!(guard.handle_native_spotify_track_end());
          // Reuse the test player for a decoded successor without giving the
          // local context ownership when Spotify's end event is handled.
          guard.local_playback = Some(local_playlist(&player));
        } else {
          guard.claim_apple_music();
          let handoff = guard.begin_apple_music_handoff();
          assert!(guard.finish_apple_music_handoff(handoff));
          guard.claim_decoded_sink(Source::Local);
          guard.local_playback = Some(local_playlist(&player));
          assert!(!guard.queue_slot_desired_playing);
          Driver::new(None, None).tick(
            &mut guard,
            Duration::from_millis(100),
            TickEnv {
              now: Instant::now(),
              #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
              viz: None,
              #[cfg(feature = "art-decode")]
              cover_art_full_image_support: false,
              #[cfg(feature = "youtube-video")]
              video: None,
            },
          );
        }
        rx.try_iter()
          .find_map(|event| match event {
            IoEvent::AdvanceAfterSpotifyTrack(_) if context == Source::Spotify => Some(event),
            IoEvent::DecodedFollowup(owner, followup)
              if context == Source::Local && matches!(*followup, IoEvent::AdvanceNativeQueue) =>
            {
              assert!(owner.ptr_eq(&Arc::downgrade(&player)));
              Some(*followup)
            }
            _ => None,
          })
          .expect("the finished context hands off to the queue")
      };

      assert!(route_queue_event(&app, &advance).await);
      mixer.abort();
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
      if successor == Source::Spotify {
        assert_eq!(guard.native_is_playing, Some(true));
      } else {
        assert!(!player.is_paused(), "the next track was staged paused");
      }
    }

    #[tokio::test]
    async fn context_handoff_from_spotify_plays_a_queued_spotify_track() {
      assert_context_handoff_plays(Source::Spotify, Source::Spotify).await;
    }

    #[tokio::test]
    async fn context_handoff_from_spotify_plays_a_queued_local_track() {
      assert_context_handoff_plays(Source::Spotify, Source::Local).await;
    }

    #[tokio::test]
    async fn context_handoff_from_local_plays_a_queued_spotify_track() {
      assert_context_handoff_plays(Source::Local, Source::Spotify).await;
    }

    #[tokio::test]
    async fn context_handoff_from_local_plays_a_queued_local_track() {
      assert_context_handoff_plays(Source::Local, Source::Local).await;
    }

    /// Put a silent track that `source` can play in `dir`, and return its URI.
    async fn playable_item(app: &Arc<Mutex<App>>, dir: &std::path::Path, source: Source) -> String {
      let wav = dir.join("next.wav");
      match source {
        Source::Spotify => "spotify:track:next".into(),
        Source::Local => {
          write_wav(&wav, 44_100, 44_100);
          url::Url::from_file_path(&wav).unwrap().into()
        }
        #[cfg(all(unix, feature = "youtube"))]
        Source::YouTube => {
          use std::os::unix::fs::PermissionsExt;

          write_wav(&wav, 44_100, 44_100);
          let downloader = dir.join("yt-dlp");
          std::fs::write(
            &downloader,
            r#"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = -o ]; then exec cp "${0%/*}/next.wav" "$2"; fi
  shift
done
exit 1
"#,
          )
          .unwrap();
          std::fs::set_permissions(&downloader, std::fs::Permissions::from_mode(0o700)).unwrap();
          app.lock().await.user_config.behavior.ytdlp_path =
            Some(downloader.to_string_lossy().into_owned());
          "youtube:next".into()
        }
        #[cfg(feature = "subsonic")]
        Source::Subsonic => {
          use tokio::io::{AsyncReadExt, AsyncWriteExt};

          write_wav(&wav, 44_100, 44_100);
          let audio = std::fs::read(&wav).unwrap();
          let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
          app.lock().await.user_config.behavior.subsonic_url =
            Some(format!("http://{}", listener.local_addr().unwrap()));
          tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
              request.push(stream.read_u8().await.unwrap());
            }
            let head = format!(
              "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
              audio.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&audio).await.unwrap();
          });
          "subsonic:track:next".into()
        }
        _ => unreachable!(),
      }
    }

    async fn assert_next_item_plays(
      app: &Arc<Mutex<App>>,
      player: &LocalPlayer,
      source: Source,
      uri: &str,
    ) {
      if source == Source::Spotify {
        let guard = app.lock().await;
        assert!(guard.queue_now_is_spotify());
        assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
        assert_eq!(guard.native_is_playing, Some(true), "Spotify loaded paused");
      } else {
        tokio::time::timeout(Duration::from_secs(3), async {
          loop {
            if let Some(QueueNowPlaying::Decoded(slot)) = app.lock().await.queue_now.as_ref() {
              if !slot.advancing {
                assert_eq!(slot.track.uri.as_deref(), Some(uri));
                break;
              }
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
          }
        })
        .await
        .expect("the next decoded item should finish staging");
        assert!(!player.is_paused(), "the next item was staged paused");
      }
    }

    async fn assert_decoded_queue_resume_plays_successor(successor: Source, output_removed: bool) {
      use crate::core::driver::{Driver, TickEnv};
      use std::time::Instant;

      let (app, rx) = test_app_with_rx();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let next_uri = playable_item(&app, dir.path(), successor).await;
      let current = track("file:///music/current.wav", "Current");
      let fetch_id = publish_pending_decoded(&app, &player, &current, None).await;
      {
        let mut guard = app.lock().await;
        let Some(QueueNowPlaying::Decoded(slot)) = guard.queue_now.as_mut() else {
          unreachable!();
        };
        slot.advancing = false;
        guard.user_config.behavior.keepawake_enabled = false;
        guard.seed_native_parked();
        guard.claim_decoded_sink(Source::Local);
        guard.push_test_native_queue_track(track(&next_uri, "Next"));
        if output_removed {
          // The driver's output-removal path has reopened the sink paused.
          player.pause();
          guard.pause_queue_after_output_removal();
        }
      }
      if !output_removed {
        app.lock().await.dispatch(IoEvent::PausePlayback);
        assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      }
      assert!(player.is_paused());
      app.lock().await.toggle_playback();
      assert!(!player.is_paused(), "the current item must resume");

      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      tokio::time::timeout(Duration::from_secs(3), async {
        while !player.is_finished() {
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      })
      .await
      .expect("the in-memory track should drain");
      {
        let mut guard = app.lock().await;
        Driver::new(None, None).tick(
          &mut guard,
          Duration::from_millis(100),
          TickEnv {
            now: Instant::now(),
            #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
            viz: None,
            #[cfg(feature = "art-decode")]
            cover_art_full_image_support: false,
            #[cfg(feature = "youtube-video")]
            video: None,
          },
        );
      }
      let advance = rx
        .try_iter()
        .find_map(|event| match event {
          IoEvent::DecodedFollowup(owner, followup)
            if matches!(*followup, IoEvent::AdvanceDecodedQueueTrack(id) if id == fetch_id) =>
          {
            assert!(owner.ptr_eq(&Arc::downgrade(&player)));
            Some(*followup)
          }
          _ => None,
        })
        .expect("the driver should advance the finished queue slot");
      assert!(route_queue_event(&app, &advance).await);
      assert_next_item_plays(&app, &player, successor, &next_uri).await;
      mixer.abort();
    }

    #[tokio::test]
    async fn queue_resume_after_output_removal_plays_the_next_spotify_track() {
      assert_decoded_queue_resume_plays_successor(Source::Spotify, true).await;
    }

    #[tokio::test]
    async fn queue_resume_after_media_pause_plays_the_next_spotify_track() {
      assert_decoded_queue_resume_plays_successor(Source::Spotify, false).await;
    }

    #[tokio::test]
    async fn queue_resume_after_media_pause_plays_the_next_local_track() {
      assert_decoded_queue_resume_plays_successor(Source::Local, false).await;
    }

    #[cfg(all(unix, feature = "youtube"))]
    #[tokio::test]
    async fn queue_resume_after_media_pause_plays_the_next_youtube_track() {
      assert_decoded_queue_resume_plays_successor(Source::YouTube, false).await;
    }

    async fn assert_enter_plays_a_queue_item_after_space_paused(source: Source) {
      use crate::core::action::Action;

      let (app, rx) = test_app_with_rx();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      let dir = tempfile::tempdir().unwrap();
      let next_uri = playable_item(&app, dir.path(), source).await;
      let current = track("file:///music/current.wav", "Current");
      publish_pending_decoded(&app, &player, &current, None).await;
      {
        let mut guard = app.lock().await;
        let Some(QueueNowPlaying::Decoded(slot)) = guard.queue_now.as_mut() else {
          unreachable!();
        };
        slot.advancing = false;
        guard.seed_native_parked();
        guard.claim_decoded_sink(Source::Local);
        guard.restore_native_queue(vec![
          track("file:///music/skipped.wav", "Skipped"),
          track(&next_uri, "Next"),
        ]);
        guard.apply(Action::TogglePlayback);
        assert!(player.is_paused());
        guard.apply(Action::PlayQueueItem {
          uri: next_uri.clone(),
          position: 1,
        });
      }
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      assert_next_item_plays(&app, &player, source, &next_uri).await;
      mixer.abort();
    }

    #[tokio::test]
    async fn enter_plays_a_local_queue_item_after_space_paused_the_queue() {
      assert_enter_plays_a_queue_item_after_space_paused(Source::Local).await;
    }

    #[cfg(all(unix, feature = "youtube"))]
    #[tokio::test]
    async fn enter_plays_a_youtube_queue_item_after_space_paused_the_queue() {
      assert_enter_plays_a_queue_item_after_space_paused(Source::YouTube).await;
    }

    #[cfg(feature = "subsonic")]
    #[tokio::test]
    async fn enter_plays_a_subsonic_queue_item_after_space_paused_the_queue() {
      assert_enter_plays_a_queue_item_after_space_paused(Source::Subsonic).await;
    }

    // Stopping the decoded player waits for the mixer, which needs its own thread.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enter_plays_a_spotify_queue_item_after_space_paused_the_queue() {
      assert_enter_plays_a_queue_item_after_space_paused(Source::Spotify).await;
    }

    #[tokio::test]
    async fn queue_resume_from_a_media_key_plays_the_next_spotify_track() {
      let (app, rx) = test_app_with_rx();
      {
        let mut guard = app.lock().await;
        guard.seed_native_parked();
        guard.current_playback_context = Some(crate::core::test_helpers::playing_with_art(
          "0000000000000000000001",
          "",
        ));
        guard.queue_now = Some(QueueNowPlaying::Spotify {
          track: track("spotify:track:current", "Current"),
        });
        guard.native_is_playing = Some(true);
        guard.push_test_native_queue_track(track("spotify:track:next", "Next"));
        guard.toggle_playback();
      }
      let pause = rx.try_recv().unwrap();
      assert!(matches!(pause, IoEvent::PausePlayback));
      assert!(route_queue_event(&app, &pause).await);
      {
        let mut guard = app.lock().await;
        assert_eq!(guard.native_is_playing, Some(false));
        guard.resume_native_playback();
        assert_eq!(guard.native_is_playing, Some(true));
        assert!(guard.handle_native_spotify_track_end());
      }
      let advance = rx.try_recv().unwrap();
      assert!(matches!(advance, IoEvent::AdvanceAfterSpotifyTrack(_)));
      assert!(route_queue_event(&app, &advance).await);
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
      assert_eq!(guard.native_is_playing, Some(true), "Spotify loaded paused");
    }

    async fn assert_three_staggered_presses(setup: impl FnOnce(&mut App, &Arc<LocalPlayer>)) {
      let (app, rx) = test_app_with_rx();
      let dir = tempfile::tempdir().unwrap();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      {
        let mut guard = app.lock().await;
        setup(&mut guard, &player);
        let songs = ["First", "Second", "Third", "Fourth"]
          .into_iter()
          .map(|name| {
            let path = dir.path().join(format!("{name}.wav"));
            write_wav(&path, 44_100, 44_100);
            let uri = url::Url::from_file_path(path).unwrap();
            track(uri.as_str(), name)
          })
          .collect();
        guard.restore_native_queue(songs);
        guard.next_track();
        guard.next_track();
        // For a Spotify start, supply the reusable in-memory player after
        // recording both presses from Spotify. No output device is opened.
        guard
          .local_playback
          .get_or_insert_with(|| local_playlist(&player));
      }

      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      {
        let mut guard = app.lock().await;
        assert_eq!(guard.queue_now_display().as_deref(), Some("First - Artist"));
        assert!(
          matches!(guard.queue_now.as_ref(), Some(QueueNowPlaying::Decoded(slot)) if !slot.advancing)
        );
        // The first item has started and the second event is still pending.
        guard.next_track();
      }
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      assert_eq!(
        app.lock().await.queue_now_display().as_deref(),
        Some("Second - Artist")
      );
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      mixer.abort();

      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("Third - Artist"));
      assert_eq!(guard.native_queue().len(), 1);
      assert!(rx.try_recv().is_err());
    }

    async fn a_next_before_output_loss_leaves_the_reopened_queue_paused(next: impl Fn(&mut App)) {
      let (app, rx) = test_app_with_rx();
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path().join("next.wav");
      write_wav(&path, 44_100, 44_100);
      let next_uri = url::Url::from_file_path(path).unwrap();
      let (player, mut output) = LocalPlayer::playing_for_test();
      let mixer = tokio::spawn(async move {
        loop {
          output.by_ref().take(512).for_each(drop);
          tokio::time::sleep(Duration::from_millis(1)).await;
        }
      });
      let current = track("file:///music/current.flac", "Current");
      publish_pending_decoded(&app, &player, &current, None).await;
      let before_loss = {
        let mut guard = app.lock().await;
        guard.push_test_native_queue_track(track(next_uri.as_str(), "Next"));
        next(&mut guard);
        // Simulate the driver pausing on the reopened output.
        player.pause();
        guard.pause_queue_after_output_removal();
        rx.try_recv().unwrap()
      };

      assert!(route_queue_event(&app, &before_loss).await);
      {
        let mut guard = app.lock().await;
        assert!(!guard.queue_slot_desired_playing);
        assert!(player.is_paused());
        assert_eq!(
          guard.queue_now_display().as_deref(),
          Some("Current - Artist")
        );
        next(&mut guard);
      }
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
      mixer.abort();
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
      assert!(guard.queue_slot_desired_playing);
      assert!(!player.is_paused());
    }

    #[tokio::test]
    async fn a_next_pressed_before_output_loss_leaves_the_reopened_queue_paused() {
      a_next_before_output_loss_leaves_the_reopened_queue_paused(App::next_track).await;
    }

    #[tokio::test]
    async fn a_media_next_pressed_before_output_loss_leaves_the_reopened_queue_paused() {
      a_next_before_output_loss_leaves_the_reopened_queue_paused(|app| {
        app.dispatch(IoEvent::NextTrack);
      })
      .await;
    }

    #[tokio::test]
    async fn three_staggered_next_presses_from_a_spotify_queue_slot_play_three_items() {
      assert_three_staggered_presses(|app, _| {
        app.queue_now = Some(QueueNowPlaying::Spotify {
          track: track("spotify:track:queued", "Spotify queue track"),
        });
      })
      .await;
    }

    #[tokio::test]
    #[allow(deprecated)]
    async fn three_staggered_next_presses_from_a_spotify_playlist_play_three_items() {
      assert_three_staggered_presses(|app, _| {
        let mut context = crate::core::test_helpers::playing_with_art(
          "0000000000000000000001",
          "https://example.invalid/art.jpg",
        );
        context.device.id = Some("spotatui".into());
        context.context = Some(rspotify::model::context::Context {
          uri: "spotify:playlist:test".into(),
          href: String::new(),
          external_urls: Default::default(),
          _type: rspotify::model::Type::Playlist,
        });
        app.current_playback_context = Some(context);
        app.native_device_id = Some("spotatui".into());
        app.seed_native_parked();
        assert!(app.native_parked_here());
      })
      .await;
    }

    #[tokio::test]
    async fn three_staggered_next_presses_from_a_local_playlist_play_three_items() {
      assert_three_staggered_presses(|app, player| {
        app.claim_decoded_sink(Source::Local);
        app.local_playback = Some(local_playlist(player));
      })
      .await;
    }
  }

  #[cfg(all(unix, feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn a_media_next_between_two_queue_skips_keeps_all_three_presses() {
    let (_dir, app, rx) = slow_youtube_queue().await;
    {
      let mut guard = app.lock().await;
      guard.next_track();
      guard.dispatch(IoEvent::NextTrack);
      guard.next_track();
    }
    for _ in 0..3 {
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    }
    let current = app.lock().await.queue_now_display();
    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
    assert_eq!(current.as_deref(), Some("Fourth - Artist"));
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  #[tokio::test]
  async fn a_media_next_on_a_spotify_slot_keeps_the_decoded_skip_chain() {
    let (app, rx, _) = pending_queue_fetch().await;
    {
      let mut guard = app.lock().await;
      guard.push_test_native_queue_track(track("spotify:track:third", "Third"));
      guard.next_track();
      guard.dispatch(IoEvent::NextTrack);
      guard.next_track();
    }
    for _ in 0..3 {
      assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    }
    assert_eq!(
      app.lock().await.queue_now_display().as_deref(),
      Some("Third - Artist")
    );
  }

  #[cfg(all(unix, feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn a_natural_advance_ends_a_manual_skip_chain() {
    let (_dir, app, rx) = slow_youtube_queue().await;
    app.lock().await.next_track();
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    {
      let mut guard = app.lock().await;
      let second_id = guard.queue_now_decoded_fetch_id().unwrap();
      guard.dispatch(IoEvent::AdvanceDecodedQueueTrack(second_id));
      guard.next_track();
    }
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert_eq!(
      app.lock().await.queue_now_display().as_deref(),
      Some("Third - Artist")
    );
    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
  }

  #[cfg(all(unix, feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn an_explicit_queue_start_ends_a_manual_skip_chain() {
    let (_dir, app, rx) = slow_youtube_queue().await;
    app.lock().await.next_track();
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    {
      let mut guard = app.lock().await;
      guard.play_queue_item("youtube:fourth", 1);
      guard.next_track();
    }
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    assert_eq!(
      app.lock().await.queue_now_display().as_deref(),
      Some("Fourth - Artist")
    );
    assert_eq!(app.lock().await.native_queue().len(), 1);
    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
  }

  #[cfg(all(feature = "queue-download", feature = "streaming"))]
  #[tokio::test]
  async fn a_current_queue_decode_failure_advances_once() {
    let (app, rx, fetch_id) = pending_queue_fetch().await;
    let empty_file = tempfile::NamedTempFile::new().unwrap();
    finish_decoded_fetch(&app, fetch_id, Ok(empty_file.into()), "Failed").await;

    let failed_fetch = rx
      .try_recv()
      .expect("the decode failure must queue an advance");
    assert!(matches!(
      failed_fetch,
      IoEvent::AdvanceNativeQueueAfterFetchFailure(id) if id == fetch_id
    ));
    assert!(route_queue_event(&app, &failed_fetch).await);
    assert!(route_queue_event(&app, &failed_fetch).await);

    let guard = app.lock().await;
    assert_eq!(guard.queue_now_display().as_deref(), Some("Next - Artist"));
    assert_eq!(guard.native_queue().len(), 1);
    assert!(rx.try_recv().is_err());
  }

  /// A queued item whose source feature is off in this build must be skipped
  /// with an actionable status message — never panic, never stall the queue.
  /// In the slim CI build every alternative source is unavailable, so a
  /// `subsonic:` item exercises exactly that path.
  #[cfg(not(feature = "qobuz"))]
  #[tokio::test]
  async fn advance_skips_unavailable_qobuz_item_without_panicking() {
    let app = test_app();
    app
      .lock()
      .await
      .push_test_native_queue_track(track("qobuz:track:1", "Unplayable"));

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    let guard = app.lock().await;
    assert!(guard.native_queue().is_empty(), "the item is consumed");
    assert!(
      guard
        .status_message()
        .is_some_and(|m| m.contains("Qobuz playback isn't available in this build")),
      "expected an unavailable-source message, got {:?}",
      guard.status_message()
    );
  }

  #[cfg(not(feature = "subsonic"))]
  #[tokio::test]
  async fn advance_skips_unavailable_source_without_panicking() {
    let app = test_app();
    app
      .lock()
      .await
      .push_test_native_queue_track(track("subsonic:track:1", "Unplayable"));

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    let guard = app.lock().await;
    assert!(guard.native_queue().is_empty(), "the item is consumed");
    assert!(
      guard
        .status_message()
        .is_some_and(|m| m.contains("isn't available in this build")),
      "expected an unavailable-source message, got {:?}",
      guard.status_message()
    );
  }

  /// An empty queue with nothing suspended is a no-op advance: it must not
  /// panic and must leave the queue empty.
  #[tokio::test]
  async fn advance_on_empty_queue_is_a_noop() {
    let app = test_app();
    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);
    assert!(app.lock().await.native_queue().is_empty());
  }

  /// A plugin's `set_repeat` while the queue slot owns playback must be
  /// refused, not forwarded to Spotify (#376). Without a slot it falls through.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn repeat_is_refused_while_the_queue_slot_owns_playback() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let repeat = IoEvent::Repeat(rspotify::model::enums::RepeatState::Off);
    assert!(!route_queue_event(&app, &repeat).await);

    app.lock().await.queue_now = Some(QueueNowPlaying::Spotify {
      track: track("spotify:track:queued", "Queued"),
    });
    assert!(route_queue_event(&app, &repeat).await);
    assert_eq!(
      app.lock().await.status_message(),
      Some("Repeat does not apply to this source")
    );
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn next_track_is_consumed_by_spotify_queue_slot() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    app.lock().await.queue_now = Some(QueueNowPlaying::Spotify {
      track: track("spotify:track:queued", "Queued"),
    });

    assert!(route_queue_event(&app, &IoEvent::NextTrack).await);
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn spotify_queue_slot_consumes_transport_controls() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_suspended = Some(SuspendedContext::Spotify {
        context_uri: Some("spotify:playlist:ctx".to_string()),
        resume_track_uri: Some("spotify:track:resume".to_string()),
      });
    }

    assert!(route_queue_event(&app, &IoEvent::PausePlayback).await);
    assert!(route_queue_event(&app, &IoEvent::StartPlayback(None, None, None)).await);

    let guard = app.lock().await;
    assert!(guard.queue_now_is_spotify());
    assert!(guard.queue_suspended.is_some());
    assert_eq!(guard.native_is_playing, Some(true));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn new_playback_clears_spotify_queue_slot() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_suspended = Some(SuspendedContext::Spotify {
        context_uri: Some("spotify:playlist:ctx".to_string()),
        resume_track_uri: Some("spotify:track:resume".to_string()),
      });
    }

    assert!(
      !route_queue_event(
        &app,
        &IoEvent::StartPlayback(Some("spotify:playlist:new".to_string()), None, None)
      )
      .await
    );

    let guard = app.lock().await;
    assert!(!guard.queue_owns_playback());
    assert!(guard.queue_suspended.is_none());
  }

  /// Pause/resume of the Spotify queue slot must persist desired-playing state
  /// that survives a backend teardown, so a recovery replay of the slot honors
  /// a user's pause instead of restarting the track.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn spotify_slot_pause_and_resume_track_desired_playing() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = true;
    }

    assert!(route_queue_event(&app, &IoEvent::PausePlayback).await);
    {
      let guard = app.lock().await;
      assert!(!guard.queue_slot_desired_playing);
      assert_eq!(guard.native_is_playing, Some(false));
    }

    assert!(route_queue_event(&app, &IoEvent::StartPlayback(None, None, None)).await);
    {
      let guard = app.lock().await;
      assert!(guard.queue_slot_desired_playing);
      assert_eq!(guard.native_is_playing, Some(true));
    }
  }

  /// Recovery must replay a playing queue slot through the play path. With no
  /// player installed, that path reports the expected skip instead of silently
  /// treating the slot as paused.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn replay_playing_spotify_slot_uses_play_path() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = true;
    }

    assert!(!replay_published_spotify_slot(&app).await);
    assert!(
      app
        .lock()
        .await
        .status_message()
        .is_some_and(|message| message.contains("Native streaming isn't connected")),
      "a playing slot should take the play path"
    );
  }

  /// A paused queue slot must take the paused-load path. With no player, that
  /// path is a quiet no-op and, importantly, never falls through to play.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn replay_paused_spotify_slot_does_not_use_play_path() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = false;
    }

    assert!(!replay_published_spotify_slot(&app).await);
    assert!(
      app.lock().await.status_message().is_none(),
      "a paused slot must not take the play path"
    );
  }

  /// The recovery event is queue-owned even after an external-device handoff
  /// has cleared the published slot. It must never fall through to the Spotify
  /// Web API handler and accidentally reclaim playback.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn replay_event_is_consumed_after_external_handoff_clears_slot() {
    let app = test_app();
    assert!(
      route_queue_event(&app, &IoEvent::ReplayPublishedSpotifyQueueSlot).await,
      "the queue router must consume replay even when there is no slot left"
    );
  }

  /// A replay is the press it replays: a live one must relinquish the queue
  /// slot exactly like a fresh start, so a slot published before it cannot
  /// reload the queued track over the replayed playlist.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_live_replay_clears_the_spotify_queue_slot() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let request = {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_suspended = Some(SuspendedContext::Spotify {
        context_uri: Some("spotify:playlist:ctx".to_string()),
        resume_track_uri: Some("spotify:track:resume".to_string()),
      });
      guard.park_start_playback(Some("spotify:playlist:new".to_string()), None, None, None);
      guard.pending_start_playback.clone().unwrap()
    };

    assert!(
      !route_queue_event(&app, &IoEvent::ReplayStartPlayback(request)).await,
      "the replay goes on to the network handler"
    );

    let guard = app.lock().await;
    assert!(!guard.queue_owns_playback());
    assert!(guard.queue_suspended.is_none());
  }

  /// A dead replay (expired in a rate-limit window, or superseded in flight)
  /// is swallowed before any router acts on it: the queued track keeps playing.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_dead_replay_leaves_the_spotify_queue_slot_playing() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let request = {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.park_start_playback(Some("spotify:playlist:new".to_string()), None, None, None);
      let mut request = guard.pending_start_playback.clone().unwrap();
      request.pressed_at = std::time::Instant::now()
        - crate::core::app::max_parked_start_age()
        - std::time::Duration::from_secs(5);
      guard.pending_start_playback = Some(request.clone());
      request
    };

    assert!(route_queue_event(&app, &IoEvent::ReplayStartPlayback(request)).await);

    let guard = app.lock().await;
    assert!(guard.queue_now_is_spotify(), "the slot keeps playing");
  }

  /// A replayed bare resume is the same press: on a Spotify queue slot it
  /// resumes the slot instead of falling through to the suspended context.
  /// With no player installed (a parked slot), the request stays parked —
  /// `replay_pending_start_playback` from the rebuild is what then starts it.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_replayed_bare_resume_resumes_the_spotify_queue_slot() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let request = {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = false;
      guard.park_start_playback(None, None, None, None);
      guard.pending_start_playback.clone().unwrap()
    };

    assert!(route_queue_event(&app, &IoEvent::ReplayStartPlayback(request)).await);

    let guard = app.lock().await;
    assert!(guard.queue_slot_desired_playing);
    assert_eq!(guard.native_is_playing, Some(true));
    assert!(
      guard.pending_start_playback.is_some(),
      "without a player, the request waits for the parked rebuild"
    );
  }

  /// A bare replay that died in flight (a rate window held it past its
  /// window, or a pause cancelled the request) is consumed and leaves the
  /// paused slot paused.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn an_expired_bare_replay_leaves_the_spotify_queue_slot_paused() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let request = {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = false;
      guard.park_start_playback(None, None, None, None);
      let mut request = guard.pending_start_playback.clone().unwrap();
      request.pressed_at = std::time::Instant::now()
        - crate::core::app::max_parked_start_age()
        - std::time::Duration::from_secs(5);
      guard.pending_start_playback = Some(request.clone());
      request
    };

    assert!(route_queue_event(&app, &IoEvent::ReplayStartPlayback(request)).await);

    let guard = app.lock().await;
    assert!(!guard.queue_slot_desired_playing, "the slot stays paused");
    assert_eq!(guard.native_is_playing, None);
  }

  #[cfg(all(feature = "internet-radio", feature = "audio-decode-queue"))]
  #[tokio::test]
  async fn a_queue_drain_resumes_radio_before_the_next_explicit_play() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::radio::config_station_to_track_info;

    let (tx, rx) = channel();
    let mut state = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut station =
      config_station_to_track_info("Suspended station", "https://station.invalid/live");
    // Exercise the tune-in's validation without reaching the network or audio device.
    station.uri = Some("invalid-radio-uri".into());
    state.queue_suspended = Some(SuspendedContext::Radio {
      station: Box::new(station.clone()),
    });
    let mut browsed = station.clone();
    browsed.uri = Some("file:///music/browsed.flac".into());
    browsed.name = "Browsed track".into();
    state.set_source_track_table(
      "file:///music/",
      vec![browsed.clone()],
      crate::core::app::TrackTableContext::LocalPlaylist,
    );
    state.claim_decoded_sink(Source::Local);
    let app = Arc::new(Mutex::new(state));
    let player = Arc::new(LocalPlayer::without_audio_device());
    publish_pending_decoded(&app, &player, &browsed, None).await;
    app.lock().await.dispatch(IoEvent::StartPlayback(
      Some("file:///music/new.flac".into()),
      None,
      None,
    ));

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::StartPlayback(Some(_), None, None))
    ));
    assert!(
      rx.try_recv().is_err(),
      "the drain queued a late radio start"
    );
    let guard = app.lock().await;
    assert_eq!(
      guard.status_message(),
      Some(guard.strings().status.infra.radio_uri_invalid)
    );
    assert_eq!(guard.track_table.tracks.as_ref(), &[browsed]);
    assert!(!guard.decoded_sink_claimed());
  }

  #[cfg(all(feature = "internet-radio", feature = "audio-decode-queue"))]
  #[tokio::test]
  async fn draining_a_paused_queue_over_radio_releases_the_decoded_sink_claim() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::radio::config_station_to_track_info;

    let (tx, rx) = channel();
    let app = Arc::new(Mutex::new(App::new(tx, UserConfig::new(), None)));
    let station = config_station_to_track_info("Station", "https://station.invalid/live");
    {
      let mut guard = app.lock().await;
      guard.queue_suspended = Some(SuspendedContext::Radio {
        station: Box::new(station),
      });
      guard.queue_slot_desired_playing = false;
      guard.claim_decoded_sink(Source::YouTube);
    }

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    let guard = app.lock().await;
    assert!(guard.queue_suspended.is_none());
    assert!(guard.radio_playback.is_none());
    assert!(
      !guard.decoded_sink_claimed(),
      "nothing was left to own the sink"
    );
    assert_eq!(
      guard.status_message(),
      Some(guard.strings().status.infra.radio_not_resumed)
    );
    assert!(rx.try_recv().is_err());
  }

  #[cfg(all(feature = "internet-radio", feature = "audio-decode-queue"))]
  #[tokio::test]
  async fn draining_a_queue_over_a_station_without_a_uri_releases_the_sink() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::radio::config_station_to_track_info;

    let (tx, rx) = channel();
    let mut state = App::new(tx, UserConfig::new(), None);
    let mut station = config_station_to_track_info("Station", "https://station.invalid/live");
    station.uri = None;
    state.queue_suspended = Some(SuspendedContext::Radio {
      station: Box::new(station),
    });
    state.claim_decoded_sink(Source::Local);
    let app = Arc::new(Mutex::new(state));

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);
    let guard = app.lock().await;
    assert!(guard.queue_suspended.is_none());
    assert!(guard.radio_playback.is_none());
    assert!(!guard.decoded_sink_claimed());
    assert!(rx.try_recv().is_err());
  }

  #[cfg(all(feature = "internet-radio", feature = "audio-decode-queue"))]
  #[tokio::test]
  async fn next_from_a_paused_queue_restarts_the_suspended_station() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::radio::config_station_to_track_info;

    let (tx, rx) = channel();
    let mut state = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut station = config_station_to_track_info("Station", "https://station.invalid/live");
    station.uri = Some("invalid-radio-uri".into());
    state.queue_suspended = Some(SuspendedContext::Radio {
      station: Box::new(station.clone()),
    });
    state.queue_slot_desired_playing = false;
    let app = Arc::new(Mutex::new(state));
    let player = Arc::new(LocalPlayer::without_audio_device());
    let mut queued = station.clone();
    queued.uri = Some("file:///music/queued.flac".into());
    publish_pending_decoded(&app, &player, &queued, None).await;

    assert!(route_queue_event(&app, &IoEvent::NextTrack).await);

    let guard = app.lock().await;
    assert_eq!(
      guard.status_message(),
      Some(guard.strings().status.infra.radio_uri_invalid)
    );
    assert!(rx.try_recv().is_err());
  }

  /// When the queue drains over a suspended shuffle session, the resume forwards
  /// both the snapshotted index *and* the session generation, so the handler can
  /// preserve the existing shuffle order (reloading it in place at that index)
  /// while rejecting a resume whose session was replaced mid-drain.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn resume_shuffled_forwards_index_and_generation() {
    use crate::core::queue::SuspendedContext;
    let (app, rx) = test_app_with_rx();
    app.lock().await.queue_suspended = Some(SuspendedContext::SpotifyShuffled {
      resume_index: Some(2),
      generation: 7,
      context_uri: None,
      resume_track_uri: None,
    });

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert!(
      matches!(
        rx.try_recv(),
        Ok(IoEvent::ResumeNativeShuffleSession(Some(2), 7))
      ),
      "the drain must forward the resume index and its session generation"
    );
    assert!(app.lock().await.queue_suspended.is_none());
  }

  #[tokio::test]
  async fn a_drained_queue_releases_the_decoded_sink_claim() {
    let app = test_app();
    app
      .lock()
      .await
      .claim_decoded_sink(crate::core::source::Source::Local);

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert!(!app.lock().await.decoded_sink_claimed());
  }

  #[cfg(feature = "local-files")]
  #[tokio::test]
  async fn a_skip_posted_for_an_ended_decoded_queue_stays_with_the_queue() {
    let (tx, rx) = channel();
    let app = Arc::new(Mutex::new(App::new(tx, UserConfig::new(), None)));
    let queued = track("file:///music/queued.flac", "Queued track");
    let player = Arc::new(LocalPlayer::without_audio_device());
    publish_pending_decoded(&app, &player, &queued, None).await;

    app.lock().await.next_track();
    let next = rx.try_recv().unwrap();
    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
    app.lock().await.claim_decoded_sink(Source::Local);

    assert!(route_queue_event(&app, &next).await);
    assert!(app.lock().await.decoded_sink_claimed());
  }

  #[cfg(feature = "local-files")]
  #[tokio::test]
  async fn a_skip_for_a_finished_decoded_track_leaves_its_successor_playing() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, rx) = channel();
    let app = Arc::new(Mutex::new(App::new(tx, UserConfig::new(), None)));
    let player = Arc::new(LocalPlayer::without_audio_device());
    let first = track("file:///music/first.flac", "First");
    let successor = track("file:///music/next.flac", "Successor");
    let first_id = publish_pending_decoded(&app, &player, &first, None).await;
    app.lock().await.next_track();
    let skip = rx.try_recv().unwrap();

    // The natural end ran ahead of the manual skip and published the next slot.
    let successor_id = publish_pending_decoded(&app, &player, &successor, None).await;
    assert!(route_queue_event(&app, &skip).await);
    assert!(
      matches!(app.lock().await.queue_now.as_ref(), Some(QueueNowPlaying::Decoded(slot)) if slot.fetch_id == successor_id)
    );

    // If the manual skip ran first, the old natural-end notification is stale too.
    assert!(route_queue_event(&app, &IoEvent::AdvanceDecodedQueueTrack(first_id)).await);
    assert_eq!(
      app.lock().await.queue_now_decoded_fetch_id(),
      Some(successor_id)
    );
  }

  #[cfg(feature = "local-files")]
  #[tokio::test]
  async fn finishing_local_staging_keeps_the_same_decoded_item_id() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let player = Arc::new(LocalPlayer::without_audio_device());
    let item = track("file:///music/queued.flac", "Queued");
    let id = publish_pending_decoded(&app, &player, &item, None).await;

    finish_local_queue_stage(&app, id).await;

    assert!(
      matches!(app.lock().await.queue_now.as_ref(), Some(QueueNowPlaying::Decoded(slot)) if slot.fetch_id == id)
    );
  }

  #[cfg(all(feature = "local-files", feature = "streaming"))]
  #[tokio::test]
  async fn a_queued_next_on_a_staged_track_cannot_skip_a_later_selection() {
    let (app, rx) = test_app_with_rx();
    let player = Arc::new(LocalPlayer::without_audio_device());
    let a = track("file:///music/a.flac", "A");
    let id = publish_pending_decoded(&app, &player, &a, None).await;
    finish_local_queue_stage(&app, id).await;
    {
      let mut guard = app.lock().await;
      guard.seed_native_parked();
      guard.restore_native_queue(vec![
        track("spotify:track:b", "B"),
        track("spotify:track:c", "C"),
      ]);
      guard.next_track();
      guard.play_queue_item("spotify:track:b", 0);
    }

    let next = rx.try_recv().unwrap();
    let selection = rx.try_recv().unwrap();
    assert!(matches!(next, IoEvent::SkipDecodedQueueTrack(origin, _) if origin == id));
    assert!(matches!(selection, IoEvent::AdvanceNativeQueue));
    assert!(route_queue_event(&app, &next).await);
    assert!(route_queue_event(&app, &selection).await);

    let guard = app.lock().await;
    assert_eq!(guard.queue_now_display().as_deref(), Some("B - Artist"));
    assert_eq!(guard.native_queue(), [track("spotify:track:c", "C")]);
  }

  #[tokio::test]
  async fn device_loss_releases_the_decoded_sink_claim() {
    let app = test_app();
    app
      .lock()
      .await
      .claim_decoded_sink(crate::core::source::Source::Qobuz);

    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);

    assert!(!app.lock().await.active_decoded_source());
  }

  #[cfg(feature = "local-files")]
  #[tokio::test]
  async fn device_loss_of_a_shared_queue_player_releases_the_decoded_sink_claim() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::local::LocalPlaybackState;

    let app = test_app();
    let player = Arc::new(LocalPlayer::with_removed_audio_device_for_test());
    let queued = track("file:///music/queued.flac", "Queued track");
    publish_pending_decoded(&app, &player, &queued, None).await;
    {
      let mut guard = app.lock().await;
      guard.claim_decoded_sink(Source::Local);
      guard.set_error_status_message("Previous failure", 8);
      guard.queue_suspended = Some(SuspendedContext::Local {
        resume_index: Some(0),
        resume_position_ms: 0,
      });
      guard.local_playback = Some(LocalPlaybackState {
        player,
        queue: vec!["file:///music/suspended.flac".into()],
        index: 0,
        name: "Suspended track".into(),
        generated_name: None,
        artists: String::new(),
        album: String::new(),
        duration_ms: 1_000,
        advancing: true,
        shuffle_backup: None,
        failed_since_played: Default::default(),
        resume_at: None,
      });
    }

    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);

    let guard = app.lock().await;
    assert!(guard.queue_now.is_none());
    assert!(guard.local_playback.is_none());
    assert_eq!(
      guard.status_message(),
      Some(guard.strings().status.infra.audio_disconnected)
    );
    assert!(guard.status_message_is_error());
    assert!(
      !guard.decoded_sink_claimed(),
      "the dead queue and context were both dropped"
    );
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn device_loss_stops_instead_of_resuming_the_suspended_spotify_context() {
    use crate::core::queue::SuspendedContext;
    let (app, rx) = test_app_with_rx();
    let suspended = SuspendedContext::Spotify {
      context_uri: Some("spotify:playlist:ctx".to_string()),
      resume_track_uri: Some("spotify:track:resume".to_string()),
    };

    app.lock().await.queue_suspended = Some(suspended.clone());
    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ResumeSpotifyContext(..))
    ));

    app.lock().await.queue_suspended = Some(suspended);
    assert!(route_queue_event(&app, &IoEvent::FinishNativeQueue).await);
    assert!(rx.try_recv().is_err());
    assert!(app.lock().await.queue_suspended.is_none());
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn shuffle_is_refused_while_the_queue_slot_owns_playback() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let shuffle = IoEvent::Shuffle(true);
    assert!(!route_queue_event(&app, &shuffle).await);

    app.lock().await.queue_now = Some(QueueNowPlaying::Spotify {
      track: track("spotify:track:queued", "Queued"),
    });
    assert!(route_queue_event(&app, &shuffle).await);
    assert_eq!(
      app.lock().await.status_message(),
      Some("Shuffle does not apply to this source")
    );
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_drain_into_a_spotify_context_releases_the_decoded_sink_claim() {
    use crate::core::queue::SuspendedContext;
    let (app, rx) = test_app_with_rx();
    {
      let mut guard = app.lock().await;
      guard.claim_decoded_sink(crate::core::source::Source::Local);
      guard.queue_suspended = Some(SuspendedContext::Spotify {
        context_uri: Some("spotify:playlist:ctx".to_string()),
        resume_track_uri: None,
      });
    }

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert!(!app.lock().await.decoded_sink_claimed());
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::ResumeSpotifyContext(..))
    ));
  }

  #[cfg(all(feature = "audio-decode-queue", feature = "streaming"))]
  #[tokio::test]
  async fn a_decoded_queue_item_takes_the_sink_from_a_spotify_slot() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    app.lock().await.queue_now = Some(QueueNowPlaying::Spotify {
      track: track("spotify:track:queued", "Queued"),
    });

    release_librespot(&app, Source::Local).await;

    let guard = app.lock().await;
    assert!(guard.queue_now.is_none());
    assert!(guard.active_decoded_source());
  }

  /// An exhausted shuffle session (`resume_index == None`) still forwards its
  /// generation, so the handler finishes the *right* session and leaves a newer
  /// one running.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn resume_exhausted_shuffled_forwards_none_and_generation() {
    use crate::core::queue::SuspendedContext;
    let (app, rx) = test_app_with_rx();
    app.lock().await.queue_suspended = Some(SuspendedContext::SpotifyShuffled {
      resume_index: None,
      generation: 4,
      context_uri: None,
      resume_track_uri: None,
    });

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert!(
      matches!(
        rx.try_recv(),
        Ok(IoEvent::ResumeNativeShuffleSession(None, 4))
      ),
      "an exhausted session still forwards its generation"
    );
    assert!(app.lock().await.queue_suspended.is_none());
  }

  /// The refusal of a song can arrive before the pump takes the presses that replace it.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_refused_song_does_not_advance_the_queue_after_another_advance() {
    let song = |name: &str| track(&format!("spotify:track:{name}"), name);
    let next_twice = |app: &mut App| {
      app.next_track();
      app.next_track();
    };
    let pick = |app: &mut App| app.play_queue_item("spotify:track:C", 1);
    let new_playlist =
      |app: &mut App| app.dispatch(IoEvent::StartPlayback(Some("new".into()), None, None));
    // The number of events that run before the refusal, and the song that plays in the end.
    let cases: [(&dyn Fn(&mut App), usize, &str, Option<&str>); 6] = [
      (&|_| (), 0, "A", Some("B - Artist")),
      (&App::next_track, 0, "A", Some("B - Artist")),
      (&next_twice, 0, "A", Some("C - Artist")),
      (&next_twice, 1, "B", Some("C - Artist")),
      (&pick, 0, "A", Some("C - Artist")),
      (&new_playlist, 0, "A", None),
    ];
    for (press, runs_first, refused, playing) in cases {
      let (app, rx) = test_app_with_rx();
      {
        let mut guard = app.lock().await;
        guard.seed_native_parked();
        guard.restore_native_queue(vec![song("B"), song("C"), song("D")]);
        guard.start_spotify_queue_slot(song("A"), 0, true);
        press(&mut guard);
      }
      for event in rx.try_iter().take(runs_first).collect::<Vec<_>>() {
        route_queue_event(&app, &event).await;
      }
      let uri = format!("spotify:track:{refused}");
      app.lock().await.skip_unavailable_queue_song(&uri);
      for event in rx.try_iter().collect::<Vec<_>>() {
        route_queue_event(&app, &event).await;
      }
      assert_eq!(app.lock().await.queue_now_display().as_deref(), playing);
    }
  }

  /// The refusal takes the lock that the advance releases between the pop and the next slot.
  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_song_that_is_refused_during_the_advance_cannot_replace_its_successor() {
    for waiting in [vec![track("spotify:track:B", "B")], Vec::new()] {
      let drains = waiting.is_empty();
      let (app, rx) = test_app_with_rx();
      let mut guard = app.lock().await;
      guard.seed_native_parked();
      guard.restore_native_queue(waiting);
      guard.start_spotify_queue_slot(track("spotify:track:A", "A"), 0, true);
      guard.next_track();
      let skip = rx.try_recv().unwrap();
      let mut advance = Box::pin(route_queue_event(&app, &skip));
      let mut refusal = Box::pin(async {
        let mut guard = app.lock().await;
        assert_eq!(guard.queue_now_display().as_deref(), Some("A - Artist"));
        assert!(guard.native_queue().is_empty());
        guard.skip_unavailable_queue_song("spotify:track:A");
      });
      assert!(futures::poll!(&mut advance).is_pending());
      assert!(futures::poll!(&mut refusal).is_pending());
      drop(guard);
      tokio::join!(advance, refusal);

      // What plays now owns the sink. A second drain would take it away.
      let owner = crate::core::source::Source::Local;
      app.lock().await.claim_decoded_sink(owner);
      let late = rx.try_recv().unwrap();
      assert!(matches!(late, IoEvent::AdvanceAfterSpotifyTrack(_)));
      assert!(route_queue_event(&app, &late).await);
      let guard = app.lock().await;
      assert_eq!(guard.queue_now_display().is_none(), drains);
      assert!(guard.decoded_sink_claimed());
    }
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_song_that_ended_before_a_handoff_does_not_take_the_playback_back() {
    let (app, rx) = test_app_with_rx();
    {
      let mut guard = app.lock().await;
      guard.seed_native_parked();
      guard.restore_native_queue(vec![track("spotify:track:B", "B")]);
      guard.start_spotify_queue_slot(track("spotify:track:A", "A"), 0, true);
      assert!(guard.handle_native_spotify_track_end());
      guard.forget_queue_slot_after_handoff();
    }
    assert!(route_queue_event(&app, &rx.try_recv().unwrap()).await);
    let guard = app.lock().await;
    assert!(guard.queue_now.is_none());
    assert_eq!(guard.native_queue().len(), 1);
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_parked_backend_holds_a_queued_spotify_item_for_the_rebuild() {
    let app = test_app();
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    {
      let mut guard = app.lock().await;
      guard.streaming_recovery_tx = Some(recovery_tx);
      guard.seed_native_parked();
      guard.park_start_playback(Some("spotify:playlist:older".to_string()), None, None, None);
    }

    assert!(
      play_queued_spotify(
        &app,
        &track("spotify:track:queued", "Queued"),
        "spotify:track:queued",
        None,
        false
      )
      .await
    );

    let guard = app.lock().await;
    assert!(guard.queue_now_is_spotify());
    assert!(guard.pending_start_playback.is_none());
    assert!(guard.native_backend_pending);
    assert!(recovery_rx
      .try_recv()
      .is_ok_and(|request| request.restore_playback && !request.reacquire));
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_replay_keeps_the_position_of_a_restored_song_and_a_new_song_starts_at_zero() {
    use crate::core::persisted_playback::{SessionQueue, SpotifyQueueResume};
    use crate::core::user_config::StartupBehavior;
    let app = test_app();
    let restored = track("spotify:track:restored", "Restored");
    {
      let mut guard = app.lock().await;
      guard.set_native_account("listener".into());
      guard.restore_session_queue(SessionQueue {
        waiting: Arc::new(vec![restored.clone()]),
        resume: Some(SpotifyQueueResume {
          account: "listener".into(),
          position_ms: 700,
          paused: false,
          context_uri: None,
          resume_track_uri: None,
        }),
        ..Default::default()
      });
      assert!(guard.resume_saved_queue(StartupBehavior::Play, |_, _, _| Ok(())));
      guard.seed_native_parked();
    }

    assert!(replay_published_spotify_slot(&app).await);
    {
      let guard = app.lock().await;
      assert_eq!(guard.queue_slot_load_position(), 700);
      assert_eq!(guard.song_progress_ms, 700);
    }

    let next = track("spotify:track:next", "Next");
    assert!(play_queued_spotify(&app, &next, "spotify:track:next", None, false).await);
    let guard = app.lock().await;
    assert_eq!(guard.queue_slot_load_position(), 0);
    assert_eq!(guard.song_progress_ms, 0);
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn space_on_a_parked_spotify_slot_requests_the_rebuild() {
    use crate::infra::queue::QueueNowPlaying;
    let app = test_app();
    let (recovery_tx, mut recovery_rx) = tokio::sync::mpsc::unbounded_channel();
    {
      let mut guard = app.lock().await;
      guard.streaming_recovery_tx = Some(recovery_tx);
      guard.seed_native_parked();
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_slot_desired_playing = false;
    }

    assert!(route_queue_event(&app, &IoEvent::StartPlayback(None, None, None)).await);

    assert!(app.lock().await.queue_slot_desired_playing);
    assert!(recovery_rx
      .try_recv()
      .is_ok_and(|request| request.restore_playback && !request.reacquire));

    // A song that could not load has nothing to resume.
    app.lock().await.halt_native_after_unavailable("blocked");
    assert!(route_queue_event(&app, &IoEvent::StartPlayback(None, None, None)).await);
    let guard = app.lock().await;
    assert_eq!(guard.native_is_playing, Some(false));
    assert_eq!(guard.status_message(), Some("blocked"));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn only_a_drain_that_resumes_a_decoded_context_abandons_librespot() {
    use crate::core::queue::SuspendedContext;
    let spotify = SuspendedContext::Spotify {
      context_uri: None,
      resume_track_uri: None,
    };
    let shuffled = SuspendedContext::SpotifyShuffled {
      resume_index: Some(0),
      generation: 1,
      context_uri: None,
      resume_track_uri: None,
    };
    assert!(!drain_resumes_decoded(&QueueEnd::Drained, None));
    assert!(!drain_resumes_decoded(&QueueEnd::Drained, Some(&spotify)));
    assert!(!drain_resumes_decoded(&QueueEnd::Drained, Some(&shuffled)));
    #[cfg(feature = "youtube")]
    {
      let resumes = SuspendedContext::YouTube {
        resume_index: Some(0),
        resume_position_ms: 0,
      };
      let exhausted = SuspendedContext::YouTube {
        resume_index: None,
        resume_position_ms: 0,
      };
      assert!(drain_resumes_decoded(&QueueEnd::Drained, Some(&resumes)));
      assert!(!drain_resumes_decoded(&QueueEnd::Drained, Some(&exhausted)));
      assert!(!drain_resumes_decoded(
        &QueueEnd::DeviceLost,
        Some(&resumes)
      ));
    }
  }

  #[cfg(all(feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn a_spotify_slot_skipped_into_a_decoded_context_releases_librespot() {
    use crate::core::app::NativeTrackInfo;
    use crate::core::queue::SuspendedContext;
    use crate::infra::queue::QueueNowPlaying;
    let (app, rx) = test_app_with_rx();
    {
      let mut guard = app.lock().await;
      guard.queue_now = Some(QueueNowPlaying::Spotify {
        track: track("spotify:track:queued", "Queued"),
      });
      guard.queue_suspended = Some(SuspendedContext::YouTube {
        resume_index: Some(0),
        resume_position_ms: 0,
      });
      guard.native_track_info = Some(NativeTrackInfo::default());
    }

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    let guard = app.lock().await;
    assert!(guard.native_track_info.is_none());
    assert!(guard.queue_now.is_none());
    assert!(rx.try_recv().is_err());
  }

  #[cfg(all(feature = "streaming", feature = "youtube"))]
  #[tokio::test]
  async fn a_drain_into_a_decoded_context_pauses_librespot_after_the_slot_ended() {
    use crate::core::queue::SuspendedContext;
    let (app, rx) = test_app_with_rx();
    {
      let mut guard = app.lock().await;
      guard.queue_suspended = Some(SuspendedContext::YouTube {
        resume_index: Some(0),
        resume_position_ms: 0,
      });
      // Stands in for the paused librespot that the drain must release.
      guard.native_is_playing = Some(true);
    }

    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    assert_eq!(app.lock().await.native_is_playing, Some(false));
    assert!(rx.try_recv().is_err());
  }

  /// A live end-to-end queue test: browse a Subsonic playlist, start it, queue a
  /// track from mid-playlist, then advance the native queue. Asserts the
  /// suspended context (index + tempfile) survives the queue playback so it can
  /// resume. Ignored (needs the demo server AND an audio device); run:
  /// `cargo test --features subsonic -- --ignored live_queue`
  #[cfg(feature = "subsonic")]
  #[tokio::test]
  #[ignore = "hits the live demo server AND requires an audio output device"]
  async fn live_queue_suspends_and_preserves_subsonic_context() {
    use crate::infra::subsonic::dispatch::route_subsonic_event;

    let (app, rx) = {
      let (tx, rx) = channel();
      let mut a = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      a.user_config.behavior.subsonic_url = Some("https://demo.navidrome.org".to_string());
      a.user_config.behavior.subsonic_username = Some("demo".to_string());
      a.user_config.behavior.subsonic_password = Some("demo".to_string());
      (Arc::new(Mutex::new(a)), rx)
    };

    assert!(route_subsonic_event(&app, &IoEvent::GetSubsonicPlaylists).await);
    let playlist_uri = app
      .lock()
      .await
      .subsonic_playlists()
      .first()
      .unwrap()
      .uri
      .clone();
    app.lock().await.open_source_playlist_tracks(playlist_uri);
    assert!(route_subsonic_event(&app, &rx.try_recv().unwrap()).await);
    let tracks = app.lock().await.track_table.tracks.clone();
    assert!(tracks.len() >= 3, "need a multi-track playlist");
    let uris: Vec<String> = tracks.iter().filter_map(|t| t.uri.clone()).collect();

    // Start the playlist at index 0.
    assert!(route_subsonic_event(&app, &IoEvent::StartPlayback(None, Some(uris), Some(0))).await);

    // Queue a track from later in the playlist, then advance the native queue
    // (as an end-of-track suspension would).
    {
      let mut guard = app.lock().await;
      guard.push_test_native_queue_track(tracks[2].clone());
      guard.queue_suspended = Some(crate::core::queue::SuspendedContext::Subsonic {
        resume_index: crate::infra::queue::next_index(0, tracks.len()),
        resume_position_ms: 0,
      });
      if let Some(s) = guard.subsonic_playback.as_mut() {
        s.advancing = true;
      }
    }
    assert!(route_queue_event(&app, &IoEvent::AdvanceNativeQueue).await);

    let guard = app.lock().await;
    let s = guard.subsonic_playback.as_ref().expect("context preserved");
    assert_eq!(s.index, 0, "the suspended context index is untouched");
    assert!(
      guard.queue_owns_playback(),
      "the queue slot now owns playback"
    );
  }
}
