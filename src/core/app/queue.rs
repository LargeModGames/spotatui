use super::*;

/// Domain-level representation of the playback queue.
/// Replaces `rspotify::model::CurrentUserQueue` in `App` state.
#[derive(Debug, Clone, PartialEq)]
pub struct QueueState {
  pub currently_playing: Option<PlayableInfo>,
  pub queue: Vec<PlayableInfo>,
}

/// The queue as of the most recent display revision. Only the native rows
/// support reordering and removal.
#[cfg(feature = "gui")]
pub(crate) struct QueueView<'a> {
  pub spotify: Option<&'a QueueState>,
  pub native: &'a Arc<Vec<TrackInfo>>,
  pub now: Option<&'a TrackInfo>,
  #[allow(dead_code)]
  pub youtube_music: Option<&'a [TrackInfo]>,
}

/// Reloads of a queue slot that Spirc moved away from, before it is left alone.
#[cfg(feature = "streaming")]
const MAX_RELOADS: u8 = 2;

/// What the Spotify queue slot makes of a native load. A song that is queued twice has the
/// same URI in both loads, and Spotify can play a song under another ID.
#[cfg(feature = "streaming")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotLoad {
  /// The slot's own load.
  Own,
  /// The slot replaced this load.
  Stale,
  /// A newer load, for example of Spirc, or there is no Spotify slot.
  Other,
}

impl App {
  /// The next 20 rows, like the Spotify mirror. A suspended list resumes at
  /// its parked index. An empty slice means that this list has no more rows.
  pub(crate) fn youtube_music_up_next(&self) -> Option<&[TrackInfo]> {
    #[cfg(feature = "youtube-music")]
    if let Some(session) = self.progressive_playback.as_ref() {
      use crate::core::queue::SuspendedContext;
      use crate::infra::queue::SuspendCause;
      if session.provider.source() != Source::YouTubeMusic || self.apple_music_owns_playback() {
        return None;
      }
      let start = match &self.queue_suspended {
        Some(SuspendedContext::Progressive { resume_index, .. }) => *resume_index,
        None if !self.queue_owns_playback() && !session.suspended => {
          session.row_after_queue(self.decoded_repeat, SuspendCause::AutoAdvance)
        }
        _ => return None,
      };
      let remaining = start
        .and_then(|i| session.tracks.get(i..))
        .unwrap_or_default();
      let limit = if self.decoded_repeat == RepeatMode::Track {
        1
      } else {
        20
      };
      return Some(&remaining[..remaining.len().min(limit)]);
    }
    None
  }

  /// Stop After Current Track holds all that comes after a YouTube Music song.
  #[cfg(feature = "audio-decode-queue")]
  pub(crate) fn stops_after_youtube_music_song(&self) -> bool {
    self.user_config.behavior.stop_after_current_track
      && self.playing_youtube_music_item().is_some()
  }

  /// A locally known YouTube Music queue needs no Spotify request.
  pub(crate) fn uses_youtube_music_queue(&self) -> bool {
    self.youtube_music_up_next().is_some()
      || self.playing_youtube_music_item().is_some()
      || (!self.spotify_connected && self.active_source == Source::YouTubeMusic)
  }

  pub(crate) fn spotify_queue(&self) -> Option<&QueueState> {
    self.queue.as_ref()
  }

  /// Compare on receipt instead of keeping a second copy to scan on every tick.
  pub(crate) fn set_spotify_queue(&mut self, queue: Option<QueueState>) {
    if self.queue != queue {
      self.queue = queue;
      self.display_revisions.bump(DisplayDomain::Queue);
    }
  }

  pub(crate) fn native_queue(&self) -> &[TrackInfo] {
    &self.native_queue
  }

  // The application owns this queue. Publish edits as they happen so each
  // display tick can skip comparing an independent copy of every track.
  pub(super) fn native_queue_mut(&mut self) -> &mut Vec<TrackInfo> {
    self.native_queue_mut_from(0)
  }

  /// Edit the rows from `first` on. The saved song is row 0, so later rows leave its restore alone.
  pub(super) fn native_queue_mut_from(&mut self, first: usize) -> &mut Vec<TrackInfo> {
    self.note_native_queue_edit();
    if first == 0 {
      self.cancel_queue_restore();
    }
    Arc::make_mut(&mut self.native_queue)
  }

  /// The plugins see the native rows only together with a YouTube Music list.
  fn note_native_queue_edit(&mut self) {
    self.display_revisions.bump(DisplayDomain::Queue);
    if self.uses_youtube_music_queue() {
      self.plugin_data_generations.bump(PluginDataKind::Queue);
    }
  }

  #[cfg(any(test, feature = "tui", feature = "gui"))]
  pub(crate) fn restore_session_queue(
    &mut self,
    queue: crate::core::persisted_playback::SessionQueue,
  ) {
    self.note_native_queue_edit();
    self.native_queue = queue.waiting;
    self.pending_queue_resume = queue.resume;
  }

  #[cfg(test)]
  pub(crate) fn restore_native_queue(&mut self, queue: Vec<TrackInfo>) {
    self.restore_session_queue(crate::core::persisted_playback::SessionQueue {
      waiting: Arc::new(queue),
      ..Default::default()
    });
  }

  pub(crate) fn cancel_queue_restore(&mut self) {
    self.pending_queue_resume = None;
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn set_native_account(&mut self, account: String) {
    self.native_account = account;
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn queue_restore_pending(&self) -> bool {
    self.pending_queue_resume.is_some()
  }

  /// Startup still looks for the device that plays the saved song. A claim of the idle device
  /// in that time would take the song's place.
  #[cfg(feature = "streaming")]
  pub(crate) fn startup_decides_queue_restore(&self) -> bool {
    self.native_backend_pending && self.queue_restore_pending()
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn start_spotify_queue_slot(
    &mut self,
    track: TrackInfo,
    position: u32,
    playing: bool,
  ) {
    self.queue_now = Some(QueueNowPlaying::Spotify { track });
    self.bump_queue_slot_epoch();
    self.loading_queue_resume = None;
    self.spotify_queue_guard_reloads = 0;
    self.queue_slot_desired_playing = playing;
    self.native_is_playing = Some(playing);
    self.pending_native_seek = None;
    self.last_native_seek = None;
    self.song_progress_ms = u128::from(position);
    self.anchor_native_position(position, false);
  }

  /// Compare the load of a player event with the newest load of the slot. IDs only grow, and
  /// the slot has none while its load waits for a reconnect.
  #[cfg(feature = "streaming")]
  pub(crate) fn slot_load(&self, newest: Option<u64>, load: u64) -> SlotLoad {
    if !self.queue_now_is_spotify() {
      return SlotLoad::Other;
    }
    match newest {
      Some(own) if load == own => SlotLoad::Own,
      Some(own) if load > own => SlotLoad::Other,
      _ => SlotLoad::Stale,
    }
  }

  /// Where a reload of the published slot must start: the position kept for it until
  /// the player confirms the song, else the beginning.
  #[cfg(feature = "streaming")]
  pub(crate) fn queue_slot_load_position(&self) -> u32 {
    self
      .loading_queue_resume
      .as_ref()
      .map_or(0, |resume| resume.position_ms)
  }

  /// Publish the current slot again for a new backend and return its load position.
  #[cfg(feature = "streaming")]
  pub(crate) fn replay_spotify_queue_slot(&mut self, track: TrackInfo) -> u32 {
    let position = self.queue_slot_load_position();
    let resume = self.loading_queue_resume.take();
    self.start_spotify_queue_slot(track, position, self.queue_slot_desired_playing);
    self.loading_queue_resume = resume;
    position
  }

  /// Keep the position of the slot's song before the clock resets, for the saved session and
  /// for the next load of the song: the backend goes, or Spirc plays another song over the slot.
  #[cfg(feature = "streaming")]
  pub(crate) fn hold_queue_slot_position(&mut self) {
    if self.queue_now_is_spotify() {
      self.loading_queue_resume = self.spotify_queue_checkpoint();
    }
  }

  /// Clear a slot that did not load. A song with a kept position goes back to the queue.
  #[cfg(feature = "streaming")]
  pub(crate) fn drop_failed_spotify_slot(&mut self) {
    self.native_is_playing = Some(false);
    if !self.requeue_restored_song() {
      self.queue_now = None;
    }
  }

  /// Return a song that did not load to the queue with the position kept for it. Any other slot stays.
  #[cfg(feature = "streaming")]
  pub(crate) fn requeue_restored_song(&mut self) -> bool {
    use crate::core::queue::SuspendedContext;
    let Some(QueueNowPlaying::Spotify { track }) = &self.queue_now else {
      return false;
    };
    let track = track.clone();
    let Some(resume) = self.loading_queue_resume.take() else {
      return false;
    };
    self.queue_now = None;
    // The record holds a suspended Spotify context, but not a decoded one.
    if let Some(SuspendedContext::Spotify { .. } | SuspendedContext::SpotifyShuffled { .. }) =
      self.queue_suspended
    {
      self.queue_suspended = None;
    }
    self.native_queue_mut().insert(0, track);
    self.pending_queue_resume = Some(resume);
    true
  }

  /// Send startup's own playback requests. Only a user's request discards the saved position.
  #[cfg(feature = "streaming")]
  pub(crate) fn keep_queue_restore(&mut self, send: impl FnOnce(&mut Self)) {
    let resume = self.pending_queue_resume.take();
    send(self);
    self.pending_queue_resume = resume;
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn spotify_queue_uri(&self) -> Option<&str> {
    match self.queue_now.as_ref()? {
      QueueNowPlaying::Spotify { track } => track.uri.as_deref(),
      #[cfg(feature = "audio-decode-queue")]
      QueueNowPlaying::Decoded(_) => None,
    }
  }

  /// Claim only the unedited first row saved as playing. Return true
  /// once a load is attempted, even on failure. Falling through to a
  /// Connect transfer would play the wrong song.
  /// The load sends a player command synchronously. Its events take this
  /// same app lock, so the slot is visible before they can be handled.
  #[cfg(feature = "streaming")]
  pub(crate) fn resume_saved_queue(
    &mut self,
    behavior: crate::core::user_config::StartupBehavior,
    load: impl FnOnce(&str, bool, u32) -> anyhow::Result<()>,
  ) -> bool {
    use crate::core::user_config::StartupBehavior;
    let Some(mut resume) = self.pending_queue_resume.take() else {
      return false;
    };
    if resume.account.is_empty()
      || resume.account != self.native_account
      || !self.native_startup_is_idle()
    {
      return false;
    }
    let Some(track) = self.native_queue.first() else {
      return false;
    };
    let Some(uri) = track
      .uri
      .as_deref()
      .filter(|uri| uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:"))
    else {
      return false;
    };
    let playing = match behavior {
      StartupBehavior::Play => true,
      StartupBehavior::Pause => false,
      StartupBehavior::Continue => !resume.paused,
    };
    let mut position = resume.position_ms;
    if track.duration_ms > 0 {
      position = u64::from(position).min(track.duration_ms - 1) as u32;
    }
    if let Err(error) = load(uri, playing, position) {
      let message = self
        .strings()
        .status
        .infra
        .queue_restore_failed(&track.name, &error.to_string());
      self.pending_queue_resume = Some(resume);
      self.set_error_status_message(message, 6);
      return true;
    }
    let track = self.pop_native_queue().expect("checked queue head");
    self.start_spotify_queue_slot(track, position, playing);
    resume.position_ms = position;
    resume.paused = !playing;
    self.suspend_saved_context(&resume);
    self.loading_queue_resume = Some(resume);
    self.set_native_playback_intent(playing);
    true
  }

  /// A saved queue that starts by hand still returns to its context afterwards.
  #[cfg(feature = "streaming")]
  pub(super) fn keep_saved_context(&mut self) {
    use crate::core::queue::SuspendedContext;
    let Some(resume) = self.pending_queue_resume.take() else {
      return;
    };
    // An idle player suspends as a context with nothing in it.
    let nothing_suspended = matches!(
      self.queue_suspended,
      None
        | Some(SuspendedContext::Spotify {
          context_uri: None,
          resume_track_uri: None,
        })
    );
    if nothing_suspended && resume.account == self.native_account {
      self.suspend_saved_context(&resume);
    }
  }

  #[cfg(feature = "streaming")]
  fn suspend_saved_context(
    &mut self,
    resume: &crate::core::persisted_playback::SpotifyQueueResume,
  ) {
    if resume.context_uri.is_some() || resume.resume_track_uri.is_some() {
      self.queue_suspended = Some(crate::core::queue::SuspendedContext::Spotify {
        context_uri: resume.context_uri.clone(),
        resume_track_uri: resume.resume_track_uri.clone(),
      });
    }
  }

  pub(crate) fn pop_native_queue(&mut self) -> Option<TrackInfo> {
    if self.native_queue.is_empty() {
      return None;
    }
    Some(self.native_queue_mut().remove(0))
  }

  /// Add an item to the Spotify Web API queue of the active device. A YouTube
  /// Music track goes to the queue of spotatui, once its title is known.
  pub(crate) fn add_to_spotify_queue(&mut self, uri: String) {
    if self.apple_music_owns_playback() || uri.starts_with("applemusic:") {
      self.set_status_message(self.strings().status.app.music_cannot_queue, 4);
      return;
    }
    // No device holds a Spotify queue while the native backend is parked.
    if provider_of(&uri) == Source::Spotify && self.native_parked_owns_context() {
      self.refuse_parked_gesture();
    } else {
      self.dispatch(IoEvent::AddItemToQueue(uri));
    }
  }

  /// Add a track to the native cross-source queue.
  ///
  /// Rejects tracks with no URI and radio streams (a live stream is not a finite
  /// track). Spotify tracks on an external Connect device keep today's Web-API
  /// queue behavior (there is no native sink to play them through); everything
  /// else is pushed onto [`Self::native_queue`]. Returns whether the track was
  /// queued locally or the external queue request was dispatched.
  pub fn add_track_to_native_queue(&mut self, track: TrackInfo) -> bool {
    // Music keeps its own queue, which spotatui can't reach.
    if self.apple_music_owns_playback() {
      self.set_status_message(self.strings().status.app.music_cannot_queue, 4);
      return false;
    }
    let Some(uri) = track.uri.clone() else {
      self.set_status_message(self.strings().status.app.queue_no_uri, 3);
      return false;
    };
    if uri.starts_with("radio:") {
      self.set_status_message(self.strings().status.app.radio_cannot_queue, 3);
      return false;
    }
    if uri.starts_with("applemusic:") {
      self.set_status_message(self.strings().status.app.music_cannot_queue, 3);
      return false;
    }
    // A Spotify track controlled on an external device has no native sink to
    // play through, so fall back to the Spotify Web-API queue.
    if matches!(
      crate::core::queue::queue_item_source(&uri),
      crate::core::queue::QueueItemSource::Spotify
    ) && self.spotify_external_device_active()
    {
      return self.try_dispatch(IoEvent::AddItemToQueue(uri));
    }
    // Soloist reports no track end, so nothing would take over after its current track.
    if self.soloist_is_target() {
      self.set_status_message(self.strings().status.infra.soloist_queue_refused, 4);
      return false;
    }
    let name = track.display_name(self.strings()).to_owned();
    self
      .native_queue_mut_from(self.native_queue.len())
      .push(track);
    #[cfg(feature = "ai-dj")]
    self.dj.reset_refill_backoff();
    info!(
      "queued {uri} at position {} of the native queue",
      self.native_queue.len()
    );
    self.set_status_message(self.strings().status.app.queued(&name), 3);
    // Keep the Spotify mirror queue ([`Self::queue`]) current while a native
    // Spotify context is playing: it is the snapshot source for the resume
    // target when this newly-queued item later suspends the context.
    #[cfg(feature = "streaming")]
    if self.is_native_streaming_active_for_playback() && !self.queue_owns_playback() {
      self.dispatch(IoEvent::GetQueue);
    }
    true
  }

  /// The position while its URI still matches, else the first item with that
  /// URI (the queue can hold duplicates).
  fn queue_position_for(&self, uri: &str, position: usize) -> Option<usize> {
    if self
      .native_queue
      .get(position)
      .and_then(|t| t.uri.as_deref())
      == Some(uri)
    {
      return Some(position);
    }
    self
      .native_queue
      .iter()
      .position(|t| t.uri.as_deref() == Some(uri))
  }

  /// Jump to a queued item: drop everything before it and hand the sink to
  /// the queue, suspending a playing context mid-track first.
  pub(crate) fn play_queue_item(&mut self, uri: &str, position: usize) {
    if self.apple_music_owns_playback() || uri.starts_with("applemusic:") {
      self.set_status_message(self.strings().status.app.music_cannot_queue, 4);
      return;
    }
    let Some(skip) = self.queue_position_for(uri, position) else {
      return;
    };
    // Drop the items before the selected one so it becomes the queue head. The
    // advance below still takes the saved context, so do not cancel the restore here.
    if skip > 0 {
      self.native_queue_mut_from(skip).drain(..skip);
    }
    #[cfg(feature = "ai-dj")]
    self.dj.reset_refill_backoff();
    if !self.queue_owns_playback() {
      self.suspend_active_decoded_context_mid_track();
      // No decoded context recorded a suspension: a native-Spotify context may be
      // playing instead — suspend it so the queue hands back to it on drain.
      #[cfg(feature = "streaming")]
      if self.queue_suspended.is_none() {
        self.suspend_native_spotify_context_mid_track();
      }
    }
    #[cfg(feature = "queue")]
    self.request_queue_successor_playback(None);
    self.dispatch(IoEvent::AdvanceNativeQueue);
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn queue_slot_epoch(&self) -> u64 {
    self.queue_slot_epoch
  }

  /// Call this under the lock that publishes or clears the slot.
  #[cfg(feature = "streaming")]
  pub(crate) fn bump_queue_slot_epoch(&mut self) {
    self.queue_slot_epoch += 1;
  }

  /// Remove one native-queue item; a no-op when it is not in the queue.
  pub(crate) fn remove_queue_item(&mut self, uri: &str, position: usize) {
    if let Some(idx) = self.queue_position_for(uri, position) {
      self.native_queue_mut_from(idx).remove(idx);
      #[cfg(feature = "ai-dj")]
      self.dj.reset_refill_backoff();
    }
  }

  /// Move one native-queue item to index `to`; a no-op when out of range.
  pub(crate) fn move_queue_item(&mut self, uri: &str, from: usize, to: usize) {
    let Some(from) = self.queue_position_for(uri, from) else {
      return;
    };
    if from == to || to >= self.native_queue.len() {
      return;
    }
    let queue = self.native_queue_mut_from(from.min(to));
    if from < to {
      queue[from..=to].rotate_left(1);
    } else {
      queue[to..=from].rotate_right(1);
    }
    #[cfg(feature = "ai-dj")]
    self.dj.reset_refill_backoff();
  }

  /// Empty the native queue; the playing slot and a suspended context stay.
  pub(crate) fn clear_native_queue(&mut self) {
    if !self.native_queue.is_empty() {
      self.note_native_queue_edit();
      self.native_queue = Arc::default();
      self.cancel_queue_restore();
    }
    #[cfg(feature = "ai-dj")]
    self.dj.reset_refill_backoff();
  }

  /// Whether the native queue's playback slot currently owns the output (either a
  /// decoded queued track or a native-streamed Spotify one). The single gated
  /// entry point for every queue-ownership check; reduces to `false` in a build
  /// where the slot cannot exist (slim, or one whose only decoded source is
  /// internet radio, which is never queueable).
  pub fn queue_owns_playback(&self) -> bool {
    #[cfg(feature = "queue")]
    {
      self.queue_now.is_some()
    }
    #[cfg(not(feature = "queue"))]
    {
      false
    }
  }

  #[cfg(feature = "audio-decode-queue")]
  pub(crate) fn next_queue_fetch_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static QUEUE_FETCH_SEQ: AtomicU64 = AtomicU64::new(0);
    QUEUE_FETCH_SEQ.fetch_add(1, Ordering::Relaxed)
  }

  /// The outgoing slot still owns the player until its replacement is published.
  /// Its pending load must not resume it using the next item's play request.
  #[cfg(feature = "queue")]
  pub(crate) fn request_queue_successor_playback(&mut self, skip_origin: Option<u64>) {
    #[cfg(feature = "audio-decode-queue")]
    if let Some(QueueNowPlaying::Decoded(slot)) = self.queue_now.as_mut() {
      // A selection also supersedes any Next queued after staging finished.
      if slot.advancing || skip_origin.is_none() {
        slot.fetch_id = Self::next_queue_fetch_id();
      }
    }
    self.set_queue_skip_origin(skip_origin);
    self.queue_slot_desired_playing = true;
  }

  /// The ID shared by a decoded queue item and its automatic advance events.
  #[cfg(feature = "audio-decode-queue")]
  pub(crate) fn queue_now_decoded_fetch_id(&self) -> Option<u64> {
    match self.queue_now.as_ref() {
      Some(QueueNowPlaying::Decoded(slot)) => Some(slot.fetch_id),
      _ => None,
    }
  }

  pub(crate) fn queue_output_epoch(&self) -> u64 {
    #[cfg(feature = "audio-decode-queue")]
    {
      self.queue_output_epoch
    }
    #[cfg(not(feature = "audio-decode-queue"))]
    {
      0
    }
  }

  #[cfg(feature = "audio-decode-queue")]
  pub(crate) fn pause_queue_after_output_removal(&mut self) {
    self.queue_output_epoch = self.queue_output_epoch.wrapping_add(1);
    self.queue_slot_desired_playing = false;
  }

  pub(super) fn queue_skip_event(&self) -> IoEvent {
    let output_epoch = self.queue_output_epoch();
    #[cfg(feature = "audio-decode-queue")]
    if let Some(origin) = self.queue_skip_origin() {
      return IoEvent::SkipDecodedQueueTrack(origin, output_epoch);
    }
    IoEvent::SkipToNativeQueue(output_epoch)
  }

  /// Manual skips can follow a previous manual skip to its successor. Other
  /// advances start a new chain, so a pending skip cannot act on their slot.
  #[cfg(feature = "queue")]
  pub(crate) fn queue_skip_origin(&self) -> Option<u64> {
    #[cfg(feature = "audio-decode-queue")]
    if self.queue_owns_playback() {
      return self
        .manual_queue_skip_origin
        .or_else(|| self.queue_now_decoded_fetch_id());
    }
    None
  }

  /// Publish the skip chain together with its new slot under the same lock.
  #[cfg(feature = "queue")]
  pub(crate) fn set_queue_skip_origin(&mut self, origin: Option<u64>) {
    #[cfg(feature = "audio-decode-queue")]
    {
      self.manual_queue_skip_origin = origin;
    }
    #[cfg(not(feature = "audio-decode-queue"))]
    let _ = origin;
  }

  /// Whether the queue slot is playing a Spotify track via native streaming.
  /// While true, librespot owns the sink and any still-`Some` decoded
  /// `*_playback` struct is a *suspended* context that must stay invisible to
  /// the decoded-ownership predicates (`active_decoded_source`,
  /// `active_decoded_player`, transport routing) — otherwise a space-bar toggle
  /// or media key would resume the suspended player on top of librespot.
  pub(crate) fn queue_now_is_spotify(&self) -> bool {
    #[cfg(feature = "streaming")]
    {
      matches!(
        self.queue_now.as_ref(),
        Some(QueueNowPlaying::Spotify { .. })
      )
    }
    #[cfg(not(feature = "streaming"))]
    {
      false
    }
  }

  /// The play state that the saved session gives the slot, also while a restored song loads.
  #[cfg(feature = "queue")]
  pub(super) fn set_queue_slot_intent(&mut self, playing: bool) {
    self.queue_slot_desired_playing = playing;
    #[cfg(feature = "streaming")]
    if let Some(resume) = &mut self.loading_queue_resume {
      resume.paused = !playing;
    }
  }

  /// Apply a transport request to the current queue slot. Its intent carries
  /// over to automatic successors and native backend recovery.
  #[cfg(feature = "queue")]
  pub(crate) fn set_queue_slot_playing(&mut self, playing: bool) {
    self.set_queue_slot_intent(playing);
    #[cfg(feature = "audio-decode-queue")]
    if let Some(player) = self.queue_now_decoded_player() {
      if playing {
        player.resume();
      } else {
        player.pause();
      }
    }
    #[cfg(feature = "streaming")]
    if self.queue_now_is_spotify() {
      if let Some(player) = &self.streaming_player {
        if playing {
          // A song restored as paused loads without a claim on the Connect device.
          player.activate();
          player.play();
        } else {
          player.pause();
        }
      }
      self.native_is_playing = Some(playing);
      self.set_native_playback_intent(playing);
      if playing {
        // After a failed reacquire, Play can retry the parked queue slot.
        self.reacquire_parked_backend_for_queue_slot();
      }
    }
  }

  /// What a Spotify Connect handoff (or local stop) does to the native queue
  /// today: the published Spotify slot goes, so it cannot ghost-own the
  /// playbar and transport (#437).
  #[cfg(feature = "streaming")]
  pub(crate) fn forget_queue_slot_after_handoff(&mut self) {
    self.bump_queue_slot_epoch();
    if self.queue_now_is_spotify() {
      self.queue_now = None;
      self.spotify_queue_guard_reloads = 0;
      // The queue episode ends with the slot: a context left suspended under it
      // would read as "between two queue items" and re-pause whatever plays next.
      self.queue_suspended = None;
      self.queue_slot_desired_playing = true;
    }
  }

  /// Whether a librespot `Playing` event is stray and must be re-paused: a
  /// decoded owner holds the sink, or a context is suspended under the queue
  /// with no Spotify slot (meant for the window between two queue items).
  #[cfg(feature = "streaming")]
  pub(crate) fn librespot_playing_is_stray(&self) -> bool {
    !self.native_should_drive() || (!self.queue_now_is_spotify() && self.queue_suspended.is_some())
  }

  /// The queue slot's player when it is playing a *decoded* queued track (local /
  /// Subsonic / Qobuz / YouTube / YouTube Music). `None` for a Spotify slot or an empty slot. Gated
  /// on exactly those five sources: they are the decoded ones a queue item can
  /// name, so a build whose only decoded source is internet radio has no
  /// decoded slot to look up.
  #[cfg(feature = "audio-decode-queue")]
  pub fn queue_now_decoded_player(&self) -> Option<&Arc<crate::infra::audio::LocalPlayer>> {
    match self.queue_now.as_ref()? {
      QueueNowPlaying::Decoded(d) => Some(&d.player),
      #[cfg(feature = "streaming")]
      QueueNowPlaying::Spotify { .. } => None,
    }
  }

  /// Take the queue slot, returning its player when it was a decoded track (so
  /// the caller can stop it). Clears [`Self::queue_now`] either way.
  #[cfg(feature = "audio-decode-queue")]
  pub fn take_queue_now_decoded_player(&mut self) -> Option<Arc<crate::infra::audio::LocalPlayer>> {
    self.manual_queue_skip_origin = None;
    #[cfg(feature = "streaming")]
    self.bump_queue_slot_epoch();
    match self.queue_now.take() {
      Some(QueueNowPlaying::Decoded(d)) => Some(d.player),
      _ => None,
    }
  }

  /// The track currently playing through the queue slot, if any. Used by
  /// persistence to prepend it back onto the saved queue so a mid-queue quit
  /// doesn't lose the in-flight track.
  pub(crate) fn queue_now_track(&self) -> Option<&TrackInfo> {
    #[cfg(feature = "queue")]
    {
      match self.queue_now.as_ref()? {
        #[cfg(feature = "audio-decode-queue")]
        QueueNowPlaying::Decoded(d) => Some(&d.track),
        #[cfg(feature = "streaming")]
        QueueNowPlaying::Spotify { track } => Some(track),
      }
    }
    #[cfg(not(feature = "queue"))]
    {
      None
    }
  }

  /// The queue screen's current item from a native slot or a YouTube Music list.
  pub fn queue_now_display(&self) -> Option<String> {
    let track = self
      .queue_now_track()
      .or_else(|| self.playing_youtube_music_item())?;
    Some(format!(
      "{} - {}",
      track.display_name(self.strings()),
      track.artists.join(", ")
    ))
  }

  /// Handle a native-streaming `EndOfTrack` while the native queue is in play.
  ///
  /// Returns `true` when the queue took over (an `AdvanceNativeQueue` was
  /// dispatched, so the caller must **not** fall back to
  /// `EnsurePlaybackContinues`), `false` to let the normal continue-playback path
  /// run. Four cases:
  ///
  /// - **A queued Spotify track just ended** (`queue_now_is_spotify`): clear the
  ///   slot *now* — before the advance is processed — so the Spirc self-advance
  ///   guard can't see the stale slot on the next `TrackChanged` and reissue the
  ///   finished track over the next item's download window. Pause librespot
  ///   (Spirc may already be loading its own next track) and advance the queue.
  /// - **A stray librespot `EndOfTrack` while a decoded queued track owns the
  ///   sink** (`queue_owns_playback` without a Spotify slot): consume it without
  ///   touching the queue — advancing would skip the audible decoded track, and
  ///   `EnsurePlaybackContinues` would resume Spotify over it.
  /// - **A stray librespot `EndOfTrack` while a decoded source owns the sink**:
  ///   consume it the same way, with no queue slot in play.
  /// - **A context track ended with items waiting** (queue idle, non-empty):
  ///   snapshot the Spotify context for resume, `pause()` the streaming player to
  ///   preempt Spirc's own auto-advance, then advance the queue.
  #[cfg(feature = "streaming")]
  pub(crate) fn handle_native_spotify_track_end(&mut self) -> bool {
    if self.queue_now_is_spotify() {
      self.queue_now = None;
      self.spotify_queue_guard_reloads = 0;
      self.pause_native_playback();
      self.song_progress_ms = 0;
      self.dispatch(IoEvent::AdvanceAfterSpotifyTrack(self.queue_slot_epoch));
      return true;
    }
    if self.queue_owns_playback() || !self.native_should_drive() {
      return true;
    }
    if !self.native_queue.is_empty() {
      self.suspend_native_spotify_context_for_queue(crate::infra::queue::SuspendCause::AutoAdvance);
      // Preempt Spirc: after a direct `player.load`, Spirc may try to advance to
      // the next context track on its own. Pausing first stops that before the
      // queue slot takes the sink.
      self.pause_native_playback();
      self.song_progress_ms = 0;
      self.queue_slot_desired_playing = true;
      self.dispatch(IoEvent::AdvanceAfterSpotifyTrack(self.queue_slot_epoch));
      return true;
    }
    false
  }

  /// Spirc has no next track for a queued song, so one that cannot play advances the queue here.
  /// A paused one stays, and play says why it cannot resume.
  #[cfg(feature = "streaming")]
  pub(crate) fn skip_unavailable_queue_song(&mut self, uri: &str) {
    if self.spotify_queue_uri() != Some(uri) {
      return;
    }
    self.loading_queue_resume = None;
    if self.queue_slot_desired_playing {
      self.handle_native_spotify_track_end();
    } else {
      let message = self.strings().status.infra.native_load_blocked;
      self.halt_native_after_unavailable(message);
      self.set_error_status_message(message, 20);
    }
  }

  /// Spirc self-advance guard for the native-Spotify queue slot.
  ///
  /// A queued Spotify track plays via a direct `player.load` (no Spirc context),
  /// so Spirc may try to advance to the next context track on its own when the
  /// queued track ends. Given the load and the base62 id of the track librespot
  /// just switched to, this returns `Some(uri)` to reissue the queued track (Spirc
  /// fought back), or `None` to leave playback alone. Bounded by
  /// [`Self::spotify_queue_guard_reloads`] so a genuinely-gone track can't wedge
  /// a reload loop; the budget resets whenever the queued track is confirmed
  /// playing. See Risk #1 in the plan — the mitigation is pending a live
  /// experiment and cannot be verified without a real Spotify session.
  #[cfg(feature = "streaming")]
  pub(crate) fn spotify_queue_guard_reload_uri(
    &mut self,
    load: SlotLoad,
    playing_base62_id: &str,
  ) -> Option<String> {
    let queued_uri = self.spotify_queue_uri()?.to_owned();
    if load == SlotLoad::Stale {
      return None;
    }
    if load == SlotLoad::Own || base62_id_of(&queued_uri) == playing_base62_id {
      // The queued track is (re)confirmed playing: clear the retry budget.
      self.spotify_queue_guard_reloads = 0;
      return None;
    }
    self.spotify_queue_guard_reloads = (self.spotify_queue_guard_reloads + 1).min(MAX_RELOADS + 1);
    (!self.queue_guard_gave_up()).then_some(queued_uri)
  }

  /// Another song keeps the player although the slot was reloaded, so its reports are the real clock.
  #[cfg(feature = "streaming")]
  pub(crate) fn queue_guard_gave_up(&self) -> bool {
    self.spotify_queue_guard_reloads > MAX_RELOADS
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  #[cfg(feature = "streaming")]
  #[test]
  fn a_new_spotify_slot_drops_only_the_previous_slots_seek() {
    let mut app = App::default();
    let uri = "spotify:track:next";
    app.pending_native_seek = Some(800);
    app.last_native_seek = Some(Instant::now());
    app.start_spotify_queue_slot(queue_track(Some(uri), "Next"), 0, true);
    assert!(!app.native_seek_settling());
    let saved_position = |app: &App| {
      app
        .current_persisted_session()
        .unwrap()
        .queue
        .resume
        .unwrap()
        .position_ms
    };
    assert_eq!(saved_position(&app), 0);
    app.pending_native_seek = Some(500);
    assert_eq!(saved_position(&app), 500);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_blocked_restore_keeps_the_checkpoint_without_rearming_playback() {
    use crate::core::user_config::StartupBehavior;
    let uri = "spotify:track:queued";
    let mut app = App::default();
    app.set_native_account("listener".into());
    app.start_spotify_queue_slot(queue_track(Some(uri), "Queued"), 700, true);
    let mut queue = app.current_persisted_session().unwrap().queue;
    queue.waiting = Arc::new(vec![queue.current.take().unwrap()]);
    let mut next = App::default();
    next.set_native_account("listener".into());
    next.restore_session_queue(queue.clone());
    assert!(next.resume_saved_queue(StartupBehavior::Continue, |_, _, _| Ok(())));
    next.anchor_native_position(0, false);
    next.observe_native_playback_state("spotify:track:old".into(), 0, true);
    assert_eq!(
      next.current_persisted_session().unwrap().queue.resume,
      queue.resume
    );
    next.halt_native_after_unavailable(next.strings().status.infra.native_load_blocked);
    assert_eq!(
      next.current_persisted_session().unwrap().queue.resume,
      queue.resume
    );
    assert!(!next.queue_slot_desired_playing);
    assert!(!next.resume_saved_queue(StartupBehavior::Play, |_, _, _| panic!("blocked")));
    assert!(next.refuse_resume_after_unavailable_halt());
    next.clear_native_unavailable_halt();
    next.observe_native_playback_state(uri.into(), 250, false);
    next.anchor_native_position(250, false);
    let saved = next
      .current_persisted_session()
      .unwrap()
      .queue
      .resume
      .unwrap();
    assert_eq!(saved.position_ms, 250);
    assert!(saved.paused);
  }

  #[cfg(feature = "streaming")]
  fn app_with_a_loading_song(
    behavior: crate::core::user_config::StartupBehavior,
    paused: bool,
  ) -> App {
    let mut app = App::default();
    app.set_native_account("listener".into());
    app.restore_session_queue(crate::core::persisted_playback::SessionQueue {
      waiting: Arc::new(vec![
        queue_track(Some("spotify:track:queued"), "Queued"),
        queue_track(Some("spotify:track:next"), "Next"),
      ]),
      resume: Some(crate::core::persisted_playback::SpotifyQueueResume {
        account: "listener".into(),
        position_ms: 700,
        paused,
        context_uri: Some("spotify:playlist:original".into()),
        resume_track_uri: None,
      }),
      ..Default::default()
    });
    assert!(app.resume_saved_queue(behavior, |_, _, _| Ok(())));
    app
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_failed_reload_returns_only_a_restored_song_to_the_queue() {
    let names = |app: &App| -> Vec<String> {
      let queue = app.native_queue().iter();
      queue.map(|track| track.name.clone()).collect()
    };
    let behavior = crate::core::user_config::StartupBehavior::Continue;
    let mut app = app_with_a_loading_song(behavior, false);
    let before = app.current_persisted_session().unwrap().queue;
    app.drop_failed_spotify_slot();
    assert!(!app.queue_owns_playback());
    assert!(app.queue_suspended.is_none());
    assert_eq!(names(&app), ["Queued", "Next"]);
    let after = app.current_persisted_session().unwrap().queue;
    assert_eq!(after.resume, before.resume);

    let song = app.pop_native_queue().unwrap();
    app.start_spotify_queue_slot(song, 0, true);
    assert!(!app.requeue_restored_song());
    assert!(app.queue_now_is_spotify());
    app.drop_failed_spotify_slot();
    assert!(!app.queue_owns_playback());
    assert_eq!(names(&app), ["Next"]);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn the_saved_state_of_a_loading_song_follows_startup_and_the_user() {
    use crate::core::user_config::StartupBehavior;
    let saved = |app: &App| {
      let resume = app.current_persisted_session().unwrap().queue.resume;
      resume.map(|resume| (resume.position_ms, resume.paused))
    };
    for (behavior, saved_paused, paused) in [
      (StartupBehavior::Pause, false, true),
      (StartupBehavior::Play, true, false),
      (StartupBehavior::Continue, true, true),
    ] {
      let app = app_with_a_loading_song(behavior, saved_paused);
      assert_eq!(saved(&app), Some((700, paused)));
    }
    let mut app = app_with_a_loading_song(StartupBehavior::Continue, false);
    app.set_queue_slot_playing(false);
    assert_eq!(saved(&app), Some((700, true)));
    app.halt_native_after_unavailable(app.strings().status.infra.native_load_blocked);
    assert_eq!(saved(&app), Some((700, true)));
    app.set_queue_slot_playing(true);
    assert_eq!(saved(&app), Some((700, false)));
    app.record_native_seek(300);
    assert_eq!(saved(&app), Some((300, false)));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn startup_requests_keep_the_saved_position_until_the_user_acts() {
    let mut app = App::default();
    app.restore_session_queue(crate::core::persisted_playback::SessionQueue {
      waiting: Arc::new(vec![queue_track(Some("spotify:track:queued"), "Queued")]),
      resume: Some(crate::core::persisted_playback::SpotifyQueueResume {
        account: "listener".into(),
        position_ms: 700,
        paused: false,
        context_uri: None,
        resume_track_uri: None,
      }),
      ..Default::default()
    });
    app.keep_queue_restore(|app| {
      app.dispatch(IoEvent::TransferPlaybackToDevice("native".into(), true));
      app.dispatch(IoEvent::StartPlayback(None, None, None));
    });
    let saved = app.current_persisted_session().unwrap().queue.resume;
    assert_eq!(saved.unwrap().position_ms, 700);
    app.dispatch(IoEvent::StartPlayback(None, None, None));
    assert!(app
      .current_persisted_session()
      .unwrap()
      .queue
      .resume
      .is_none());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_idle_device_waits_for_startup_only_while_startup_runs() {
    let mut app = app_with_a_saved_song();
    app.native_backend_pending = true;
    assert!(app.startup_decides_queue_restore());
    // The device lookup failed. The position stays for the next launch, and the device is free.
    app.native_backend_pending = false;
    assert!(!app.startup_decides_queue_restore());
    assert!(app.queue_restore_pending());
  }

  #[test]
  fn a_launch_that_cannot_resume_the_song_keeps_its_position_until_it_is_used() {
    let queue = crate::core::persisted_playback::SessionQueue {
      waiting: Arc::new(vec![queue_track(Some("spotify:track:queued"), "Queued")]),
      resume: Some(crate::core::persisted_playback::SpotifyQueueResume {
        account: "listener".into(),
        position_ms: 700,
        paused: false,
        context_uri: None,
        resume_track_uri: None,
      }),
      ..Default::default()
    };
    let mut app = App::default();
    app.restore_session_queue(queue.clone());
    assert_eq!(app.current_persisted_session().unwrap().queue, queue);
    app.dispatch(IoEvent::StartPlayback(None, None, None));
    let saved = app.current_persisted_session().unwrap().queue;
    assert_eq!(saved.waiting, queue.waiting);
    assert!(saved.resume.is_none());
  }

  #[test]
  fn a_remote_queue_refresh_publishes_changes_once_including_removal() {
    let mut app = App::default();
    let revision = |app: &App| app.display_revisions().get(DisplayDomain::Queue);
    let initial = revision(&app);
    let queue = QueueState {
      currently_playing: None,
      queue: Vec::new(),
    };
    app.set_spotify_queue(Some(queue.clone()));
    app.note_display_changes();
    assert_eq!(revision(&app), initial + 1);
    app.set_spotify_queue(Some(queue));
    app.note_display_changes();
    assert_eq!(revision(&app), initial + 1);
    app.set_spotify_queue(None);
    app.note_display_changes();
    assert_eq!(revision(&app), initial + 2);
    assert!(app.spotify_queue().is_none());
  }

  #[test]
  fn queue_mutations_publish_once_and_no_ops_do_not_advance_the_revision() {
    let mut app = App::default();
    app.note_display_changes();
    let revision = |app: &App| app.display_revisions().get(DisplayDomain::Queue);
    let start = revision(&app);
    app.restore_native_queue(vec![
      queue_track(Some("spotify:track:a"), "First"),
      queue_track(Some("spotify:track:b"), "Second"),
      queue_track(Some("spotify:track:a"), "Third"),
    ]);
    app.move_queue_item("spotify:track:a", 0, 0);
    app.remove_queue_item("spotify:track:missing", 0);
    app.note_display_changes();
    assert_eq!(revision(&app), start + 1);
    app.move_queue_item("spotify:track:a", 2, 0);
    assert_eq!(app.native_queue()[0].name, "Third");
    app.move_queue_item("spotify:track:a", 0, 2);
    assert_eq!(app.native_queue()[1].name, "Second");
    assert_eq!(app.pop_native_queue().unwrap().name, "First");
    app.remove_queue_item("spotify:track:b", 0);
    assert_eq!(app.native_queue()[0].name, "Third");
    app.clear_native_queue();
    app.clear_native_queue();
    assert!(app.pop_native_queue().is_none());
    app.note_display_changes();
    assert_eq!(revision(&app), start + 6);
  }

  #[test]
  fn add_track_to_native_queue_pushes_normal_track() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.add_track_to_native_queue(queue_track(Some("subsonic:track:1"), "Song"));
    assert_eq!(app.native_queue.len(), 1);
    assert_eq!(app.native_queue[0].name, "Song");
    // No Web-API dispatch for a non-Spotify item.
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn add_track_to_native_queue_rejects_missing_uri() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.add_track_to_native_queue(queue_track(None, "No URI"));
    assert!(app.native_queue.is_empty());
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn add_track_to_native_queue_rejects_radio() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.add_track_to_native_queue(queue_track(Some("radio:https://example.com/live"), "Live"));
    assert!(app.native_queue.is_empty());
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn add_track_to_native_queue_rejects_an_apple_music_track() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.add_track_to_native_queue(queue_track(Some("applemusic:0123456789ABCDEF"), "Song"));
    assert!(app.native_queue.is_empty());
    assert_eq!(
      app.status_message(),
      Some(crate::core::queue::APPLE_MUSIC_QUEUE_UNSUPPORTED)
    );
    // Never handed to the Spotify Web-API queue either.
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn add_track_to_native_queue_spotify_no_context_pushes_natively() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    // No playback context => not external => queue natively (Spotify tracks play
    // via native streaming).
    app.add_track_to_native_queue(queue_track(Some("spotify:track:abc"), "Spotify Song"));
    assert_eq!(app.native_queue.len(), 1);
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn add_track_to_native_queue_spotify_external_device_dispatches_web_api() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    // A Spotify context with no native streaming device reads as external.
    app.current_playback_context = Some(make_external_context());
    app.add_track_to_native_queue(queue_track(Some("spotify:track:abc"), "Spotify Song"));
    // Routed to the Web-API queue; nothing pushed to the native queue.
    assert!(app.native_queue.is_empty());
    match rx.recv().unwrap() {
      IoEvent::AddItemToQueue(uri) => assert_eq!(uri, "spotify:track:abc"),
      _ => panic!("expected AddItemToQueue dispatch"),
    }
  }

  /// The Spirc self-advance guard compares bare ids: the queued track's own
  /// `TrackChanged` (normalized at the event boundary) reads as confirmation,
  /// not as Spirc fighting back. (Comparing against the full URI reissued every
  /// queued track up to the retry budget, restarting it from position 0.)
  #[cfg(feature = "streaming")]
  #[test]
  fn queue_guard_confirms_queued_track_from_normalized_event_id() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    let playing_uri = "spotify:track:queued".to_string();
    assert_eq!(
      app.spotify_queue_guard_reload_uri(SlotLoad::Other, base62_id_of(&playing_uri)),
      None,
      "the queued track's own TrackChanged must not trigger a reload"
    );
  }

  /// When the queued Spotify track ends, the slot must be cleared *before* the
  /// advance is dispatched — a stale slot lets the Spirc self-advance guard
  /// reissue the finished track over the next item's download window (heard as
  /// "the Spotify song keeps playing while the YouTube track downloads").
  #[cfg(feature = "streaming")]
  #[test]
  fn spotify_slot_end_clears_slot_before_advancing() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });
    app.spotify_queue_guard_reloads = 1;

    assert!(app.handle_native_spotify_track_end());

    assert!(!app.queue_owns_playback(), "the ended slot is cleared");
    assert_eq!(app.spotify_queue_guard_reloads, 0);
    assert!(
      app
        .spotify_queue_guard_reload_uri(SlotLoad::Other, "some-other-track-id")
        .is_none(),
      "an empty slot must never reissue the finished track"
    );
    assert!(matches!(
      rx.recv().unwrap(),
      IoEvent::AdvanceAfterSpotifyTrack(0)
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_decoded_owner_survives_a_stray_end_of_track() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .native_queue_mut()
      .push(queue_track(Some("spotify:track:next"), "Next"));
    app.claim_decoded_sink(Source::Qobuz);

    assert!(app.handle_native_spotify_track_end());

    assert!(app.queue_suspended.is_none());
    assert!(rx.try_recv().is_err());
  }

  /// #708: hand playback to a phone while a queued Spotify track plays over a
  /// suspended playlist, then pick spotatui again. The transfer's Playing
  /// event must not be re-paused.
  #[cfg(feature = "streaming")]
  #[test]
  fn playback_handed_back_after_a_handoff_mid_queue_is_not_re_paused() {
    use crate::core::queue::SuspendedContext;
    use crate::infra::queue::QueueNowPlaying;
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_suspended = Some(SuspendedContext::Spotify {
      context_uri: Some("spotify:playlist:ctx".to_string()),
      resume_track_uri: Some("spotify:track:ctx".to_string()),
    });
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });
    assert!(
      !app.librespot_playing_is_stray(),
      "the queued track itself plays"
    );

    app.forget_queue_slot_after_handoff();

    assert!(
      !app.librespot_playing_is_stray(),
      "the transferred track would be re-paused on every Playing event"
    );
  }

  #[cfg(feature = "streaming")]
  fn app_with_native_play_intent() -> App {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.record_native_playback_request(
      None,
      Some(vec!["spotify:track:ctx".to_string()]),
      Some(0),
      true,
      false,
      RepeatState::Off,
    );
    app
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_finished_spotify_queue_slot_clears_the_native_play_intent() {
    use crate::infra::queue::QueueNowPlaying;
    let mut app = app_with_native_play_intent();
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    assert!(app.handle_native_spotify_track_end());

    assert!(
      !app
        .native_playback_recovery
        .as_ref()
        .unwrap()
        .desired_playing
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_context_end_with_items_waiting_clears_the_native_play_intent() {
    let mut app = app_with_native_play_intent();
    app
      .native_queue_mut()
      .push(queue_track(Some("spotify:track:next"), "Next"));

    assert!(app.handle_native_spotify_track_end());

    assert!(app.queue_suspended.is_some());
    assert!(
      !app
        .native_playback_recovery
        .as_ref()
        .unwrap()
        .desired_playing
    );
  }

  /// The Spirc self-advance guard reissues the queued track only when Spirc has
  /// switched away from it, and only within its bounded retry budget.
  #[cfg(feature = "streaming")]
  #[test]
  fn spotify_queue_guard_reissues_only_on_mismatch_and_within_budget() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    // Same track (base62 id): no reissue, budget stays clear.
    assert_eq!(
      app.spotify_queue_guard_reload_uri(SlotLoad::Other, "queued"),
      None
    );
    assert_eq!(app.spotify_queue_guard_reloads, 0);

    // Spirc switched away: reissue our track, up to the cap, then stop.
    assert_eq!(
      app
        .spotify_queue_guard_reload_uri(SlotLoad::Other, "other")
        .as_deref(),
      Some("spotify:track:queued")
    );
    assert_eq!(
      app
        .spotify_queue_guard_reload_uri(SlotLoad::Other, "other")
        .as_deref(),
      Some("spotify:track:queued")
    );
    assert!(!app.queue_guard_gave_up());
    assert_eq!(
      app.spotify_queue_guard_reload_uri(SlotLoad::Other, "other"),
      None
    );
    assert_eq!(
      app.spotify_queue_guard_reload_uri(SlotLoad::Other, "other"),
      None
    );
    assert!(app.queue_guard_gave_up());

    // The queued track being confirmed playing again resets the budget.
    assert_eq!(
      app.spotify_queue_guard_reload_uri(SlotLoad::Other, "queued"),
      None
    );
    assert_eq!(app.spotify_queue_guard_reloads, 0);
  }

  #[cfg(feature = "streaming")]
  fn saved_position(app: &App) -> Option<u32> {
    let resume = app.current_persisted_session().unwrap().queue.resume;
    resume.map(|resume| resume.position_ms)
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_load_belongs_to_the_slot_only_when_the_slot_started_it() {
    let mut app = App::default();
    assert_eq!(app.slot_load(None, 1), SlotLoad::Other);
    app.start_spotify_queue_slot(queue_track(Some("spotify:track:a"), "First"), 0, true);
    assert_eq!(app.slot_load(Some(2), 2), SlotLoad::Own);
    assert_eq!(app.slot_load(Some(2), 1), SlotLoad::Stale);
    assert_eq!(app.slot_load(Some(2), 3), SlotLoad::Other);
    // The slot's load waits for a reconnect, so every report is of an older load.
    assert_eq!(app.slot_load(None, 3), SlotLoad::Stale);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_song_under_another_id_plays_on_and_keeps_its_position() {
    let behavior = crate::core::user_config::StartupBehavior::Continue;
    let mut app = app_with_a_loading_song(behavior, false);
    for _ in 0..4 {
      assert_eq!(
        app.spotify_queue_guard_reload_uri(SlotLoad::Own, "alternative"),
        None
      );
    }
    // librespot reports the play state under the requested ID.
    app.observe_native_playback_state("spotify:track:queued".into(), 700, true);
    app.anchor_native_position(900, false);
    assert!(!app.queue_guard_gave_up());
    assert_eq!(saved_position(&app), Some(900));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_song_that_takes_the_player_over_does_not_give_the_slot_its_position() {
    let behavior = crate::core::user_config::StartupBehavior::Continue;
    let mut restored = app_with_a_loading_song(behavior, false);
    let mut started = App::default();
    started.start_spotify_queue_slot(queue_track(Some("spotify:track:queued"), "Queued"), 0, true);
    started.anchor_native_position(600, false);
    for (app, kept) in [(&mut restored, 700), (&mut started, 600)] {
      while !app.queue_guard_gave_up() {
        app.hold_queue_slot_position();
        app.anchor_native_position(900, false);
        app.spotify_queue_guard_reload_uri(SlotLoad::Other, "other");
        assert_eq!(app.queue_slot_load_position(), kept);
      }
      assert_eq!(saved_position(app), Some(kept));
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_pause_of_the_slot_is_saved_at_the_press() {
    let press: [fn(&mut App); 2] = [
      App::pause_native_playback_from_transport,
      App::toggle_playback,
    ];
    for press in press {
      let (tx, _rx) = channel();
      let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      app.start_spotify_queue_slot(queue_track(Some("spotify:track:a"), "First"), 0, true);
      press(&mut app);
      let resume = app.current_persisted_session().unwrap().queue.resume;
      assert!(resume.unwrap().paused);
    }
  }

  #[cfg(feature = "streaming")]
  fn app_with_a_saved_song() -> App {
    let mut app = App::default();
    app.set_native_account("listener".into());
    app.restore_session_queue(crate::core::persisted_playback::SessionQueue {
      waiting: Arc::new(vec![
        queue_track(Some("spotify:track:queued"), "Queued"),
        queue_track(Some("spotify:track:next"), "Next"),
      ]),
      resume: Some(crate::core::persisted_playback::SpotifyQueueResume {
        account: "listener".into(),
        position_ms: 700,
        paused: false,
        context_uri: Some("spotify:playlist:original".into()),
        resume_track_uri: None,
      }),
      ..Default::default()
    });
    app
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn only_an_edit_of_the_first_row_cancels_the_saved_song() {
    let mut app = app_with_a_saved_song();
    app.add_track_to_native_queue(queue_track(Some("subsonic:track:1"), "Added"));
    app.move_queue_item("subsonic:track:1", 2, 1);
    app.remove_queue_item("subsonic:track:1", 1);
    assert_eq!(app.native_queue().len(), 2);
    assert!(app.queue_restore_pending());
    app.move_queue_item("spotify:track:next", 1, 0);
    assert!(!app.queue_restore_pending());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_saved_song_started_by_hand_keeps_its_playlist() {
    use crate::core::queue::SuspendedContext;
    for (uri, position) in [("spotify:track:queued", 0), ("spotify:track:next", 1)] {
      let mut app = app_with_a_saved_song();
      app.play_queue_item(uri, position);
      assert_eq!(app.pop_native_queue().unwrap().uri.as_deref(), Some(uri));
      assert!(!app.queue_restore_pending());
      assert!(matches!(
        &app.queue_suspended,
        Some(SuspendedContext::Spotify { context_uri: Some(uri), .. }) if uri == "spotify:playlist:original"
      ));
    }

    let suspended = |context: Option<&str>| SuspendedContext::Spotify {
      context_uri: context.map(str::to_owned),
      resume_track_uri: None,
    };
    for (live, expected) in [
      (None, "spotify:playlist:original"),
      (Some("spotify:playlist:live"), "spotify:playlist:live"),
    ] {
      let mut app = app_with_a_saved_song();
      app.queue_suspended = Some(suspended(live));
      app.dispatch(IoEvent::AdvanceNativeQueue);
      assert!(matches!(
        &app.queue_suspended,
        Some(SuspendedContext::Spotify { context_uri: Some(uri), .. }) if uri == expected
      ));
    }

    let mut other = app_with_a_saved_song();
    other.set_native_account("someone else".into());
    other.play_queue_item("spotify:track:queued", 0);
    assert!(other.queue_suspended.is_none());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_unavailable_queued_song_advances_the_queue_only_while_it_plays() {
    let uri = "spotify:track:queued";
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.start_spotify_queue_slot(queue_track(Some(uri), "Queued"), 0, false);
    app.skip_unavailable_queue_song(uri);
    assert!(app.queue_now_is_spotify());
    assert!(app.refuse_resume_after_unavailable_halt());

    app.set_queue_slot_playing(true);
    app.skip_unavailable_queue_song("spotify:track:other");
    assert!(app.queue_now_is_spotify());
    assert!(rx.try_recv().is_err());

    app.skip_unavailable_queue_song(uri);
    assert!(!app.queue_owns_playback());
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::AdvanceAfterSpotifyTrack(_))
    ));
  }
}
