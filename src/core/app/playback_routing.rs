use super::*;

#[cfg(test)]
pub(crate) const NOTHING_PLAYING_STATUS: &str = "Nothing is playing";

/// The status for a Spotify gesture the parked native backend cannot serve.
#[cfg(all(test, feature = "streaming"))]
const SPOTIFY_PARKED_STATUS: &str = "Press play to resume Spotify";

/// The status shown when a Spotify-bound request finds no session.
#[cfg(test)]
pub(crate) const SPOTIFY_NOT_CONNECTED_STATUS: &str =
  "Spotify not connected. Press `d` and pick Spotify to log in.";

/// Who owns the audio output, in the order the transport chains check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaybackOwner {
  /// The native queue slot (a decoded track or a queued Spotify track).
  Queue,
  /// A decoded source's sink (Local, Subsonic, Qobuz, Radio, YouTube).
  Decoded,
  /// Music.app plays the audio and publishes its own Now Playing entry;
  /// spotatui is its remote. There is no `LocalPlayer` behind it.
  AppleMusic,
  /// librespot as the active Connect device.
  #[cfg_attr(not(feature = "streaming"), allow(dead_code))]
  NativeSpotify,
  /// A Spotify session with no local player: an external device or idle.
  Spotify,
  /// No player and no session.
  None,
}

impl PlaybackOwner {
  /// Whether the native queue slot or a decoded source holds the sink.
  pub(crate) fn owns_local_sink(self) -> bool {
    match self {
      PlaybackOwner::Queue | PlaybackOwner::Decoded => true,
      PlaybackOwner::AppleMusic
      | PlaybackOwner::NativeSpotify
      | PlaybackOwner::Spotify
      | PlaybackOwner::None => false,
    }
  }
}

/// A Connect device id, with the reported name as a fallback when Spotify omits the id.
#[derive(Debug)]
enum SpotifyDevice {
  Id(String),
  Name(String),
}

fn spotify_device_id(context: &CurrentPlaybackContext) -> Option<&str> {
  context.device.id.as_deref().filter(|id| !id.is_empty())
}

impl SpotifyDevice {
  fn from_context(context: &CurrentPlaybackContext) -> Self {
    match spotify_device_id(context) {
      Some(id) => Self::Id(id.to_string()),
      None => Self::Name(context.device.name.clone()),
    }
  }

  fn matches(&self, context: &CurrentPlaybackContext) -> bool {
    match (self, spotify_device_id(context)) {
      (Self::Id(id), Some(current)) => id == current,
      (Self::Name(name), None) => *name == context.device.name,
      _ => false,
    }
  }

  fn id(&self) -> Option<&str> {
    match self {
      Self::Id(id) => Some(id),
      Self::Name(_) => None,
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpotifyControl {
  Playing,
  Shuffle,
}

#[derive(Debug)]
enum SpotifyControlTarget {
  Device(String),
  // Read and set under the App lock so Pause can distinguish queued and running retries.
  IdleResume {
    started: AtomicBool,
    resumed_device: OnceLock<String>,
  },
  AfterIdleResume(Arc<SpotifyControlRequest>),
}

#[derive(Debug)]
pub(crate) struct SpotifyControlRequest {
  pub(crate) control: SpotifyControl,
  pub(crate) enabled: bool,
  sequence: u64,
  pressed_at: Instant,
  #[cfg(feature = "streaming")]
  native_generation: Option<u64>,
  target: SpotifyControlTarget,
}

impl SpotifyControlRequest {
  pub(crate) fn device_id(&self) -> Option<&str> {
    match &self.target {
      SpotifyControlTarget::Device(id) => Some(id),
      SpotifyControlTarget::IdleResume { .. } => None,
      SpotifyControlTarget::AfterIdleResume(resume) => match &resume.target {
        SpotifyControlTarget::IdleResume { resumed_device, .. } => {
          resumed_device.get().map(String::as_str)
        }
        _ => None,
      },
    }
  }

  pub(crate) fn is_idle_resume_pause(&self) -> bool {
    !self.enabled && self.follows_idle_resume()
  }

  pub(crate) fn follows_idle_resume(&self) -> bool {
    matches!(self.target, SpotifyControlTarget::AfterIdleResume(_))
  }

  pub(crate) fn record_resumed_device(&self, device_id: &str) {
    let target = match &self.target {
      SpotifyControlTarget::AfterIdleResume(resume) => &resume.target,
      target => target,
    };
    if let SpotifyControlTarget::IdleResume { resumed_device, .. } = target {
      let _ = resumed_device.set(device_id.to_string());
    }
  }
}

#[derive(Clone, Copy)]
pub(crate) enum SpotifySeekCommand {
  Position(u32),
  NextTrack,
}

pub(crate) struct SpotifySeekRequest {
  pub(super) target: SpotifySeekTarget,
  pub(crate) command: SpotifySeekCommand,
}

impl SpotifySeekRequest {
  pub(crate) fn device_id(&self) -> Option<&str> {
    self.target.device.id()
  }

  pub(crate) fn expected_item(&self) -> &SpotifySeekItem {
    &self.target.item
  }

  pub(crate) fn expected_playback_id(&self) -> Option<&str> {
    self.target.playback_id.as_deref()
  }

  #[cfg(feature = "soloist")]
  pub(super) fn soloist_item_generation(&self) -> Option<soloist::ItemGeneration> {
    self.target.soloist_item_generation
  }
}

pub(super) struct SpotifySeekTarget {
  device: SpotifyDevice,
  item: SpotifySeekItem,
  pub(super) playback_id: Option<String>,
  #[cfg(feature = "soloist")]
  soloist_item_generation: Option<soloist::ItemGeneration>,
}

pub(crate) enum SpotifySeekItem {
  Track(rspotify::model::TrackId<'static>),
  Episode(rspotify::model::EpisodeId<'static>),
  // For tracks without a Spotify id, keep the seek only while the playback
  // state still has the same timestamp.
  Unidentified(chrono::DateTime<chrono::Utc>),
}

#[cfg(feature = "soloist")]
pub(super) enum SoloistSnapshotSource {
  Live,
  Poll { suppress_progress: bool },
}

/// The item a track-level action on "what is playing now" can act on.
pub(super) enum PlayingItem<'a> {
  /// Spotify owns playback and the cached context names the item. Under
  /// native streaming it lags the player after a skip until the next poll.
  Spotify(&'a PlayableItem),
  /// A Spotify track plays through the native queue slot; the cached context
  /// names the suspended context's track, so the slot's own track is the item.
  QueuedSpotify(&'a TrackInfo),
  /// A decoded source or a decoded queue item owns the sink.
  NotSpotify,
  /// No owner, or a Spotify owner with no item.
  Nothing,
}

/// What [`App::playing_track_details`] reports beyond the playback snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayingTrackDetails {
  /// Spotify base62 track id, to match against the snapshot's `item_id`.
  pub id: Option<String>,
  /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`; Spotify reports an unknown date as `0000`.
  pub release_date: Option<String>,
  /// 1-based; 0 when unknown.
  pub track_number: u32,
  /// 1-based; 0 when unknown.
  pub disc_number: u32,
  pub explicit: bool,
  /// The Connect device the cached context names.
  pub device: Option<String>,
}

/// The pure half of [`App::playing_item`], so every owner is testable without
/// an audio device.
fn resolve_playing_item<'a>(
  owner: PlaybackOwner,
  slot_track: Option<&'a TrackInfo>,
  slot_is_spotify: bool,
  cached_item: Option<&'a PlayableItem>,
) -> PlayingItem<'a> {
  match owner {
    PlaybackOwner::Queue => match slot_track {
      Some(track) if slot_is_spotify => PlayingItem::QueuedSpotify(track),
      _ => PlayingItem::NotSpotify,
    },
    PlaybackOwner::Decoded | PlaybackOwner::AppleMusic => PlayingItem::NotSpotify,
    PlaybackOwner::NativeSpotify | PlaybackOwner::Spotify => {
      cached_item.map_or(PlayingItem::Nothing, PlayingItem::Spotify)
    }
    PlaybackOwner::None => PlayingItem::Nothing,
  }
}

impl App {
  /// Resolve the item playing now through the ownership order.
  pub(super) fn playing_item(&self) -> PlayingItem<'_> {
    resolve_playing_item(
      self.playback_owner(),
      self.queue_now_track(),
      self.queue_now_is_spotify(),
      self
        .current_playback_context
        .as_ref()
        .and_then(|context| context.item.as_ref()),
    )
  }

  /// The track-level details the playback snapshot does not carry, for the
  /// Spotify track playing now. `None` for an episode, a decoded owner, or
  /// nothing playing. The cached context lags the native player after a skip,
  /// so a caller matches `id` against the snapshot's item before using it.
  pub(crate) fn playing_track_details(&self) -> Option<PlayingTrackDetails> {
    use rspotify::prelude::Id;
    let device = || {
      self
        .current_playback_context
        .as_ref()
        .map(|context| context.device.name.clone())
        .filter(|name| !name.is_empty())
    };
    match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => Some(PlayingTrackDetails {
        id: track.id.as_ref().map(|id| id.id().to_string()),
        release_date: track.album.release_date.clone(),
        track_number: track.track_number,
        disc_number: u32::try_from(track.disc_number).unwrap_or(0),
        explicit: track.explicit,
        device: device(),
      }),
      PlayingItem::QueuedSpotify(track) => Some(PlayingTrackDetails {
        id: track.id.clone(),
        release_date: track.release_date.clone(),
        track_number: track.track_number,
        disc_number: 0,
        explicit: track.explicit,
        device: device(),
      }),
      PlayingItem::Spotify(_) | PlayingItem::NotSpotify | PlayingItem::Nothing => None,
    }
  }

  /// Ask for Spotify's queue for the now playing panel's "Up next". The fetch
  /// goes out from [`Self::follow_up_next`] once it can follow the right item.
  pub(crate) fn request_up_next(&mut self) {
    self.up_next_pending = true;
  }

  /// Open the terminal's now playing panel when
  /// `behavior.now_playing_panel_on_startup` is set, with the "Up next" fetch
  /// Enter on the playbar requests. Runs before the first frame, so there is
  /// no terminal size yet to warn about a narrow terminal.
  pub(crate) fn open_now_playing_panel_on_startup(&mut self) {
    if self.user_config.behavior.now_playing_panel_on_startup && !self.view.now_playing_panel {
      self.view.now_playing_panel = true;
      self.request_up_next();
    }
  }

  /// Send a requested "Up next" fetch when it is due, given the id of the item
  /// playing now. Only the queue screen fetched Spotify's queue before. A
  /// request stays pending while the panel is open and no fetch can go out, and
  /// a closed panel drops it, since opening the panel requests one anyway.
  pub(crate) fn follow_up_next(&mut self, playing_id: Option<&str>) {
    if !self.up_next_pending {
      return;
    }
    if !self.view.now_playing_panel {
      self.up_next_pending = false;
    } else if self.spotify_connected && self.up_next_can_follow(playing_id) {
      self.up_next_pending = false;
      self.apply(crate::core::action::Action::RefreshQueue);
    }
  }

  /// Whether a queue fetch now would answer for `playing_id`. A fetch with no
  /// Spotify item to follow only reports a failed load, and under native
  /// streaming the cached context names the previous item for a moment after a
  /// skip, so the fetch waits for it. A queue slot's track is not the cached one.
  fn up_next_can_follow(&self, playing_id: Option<&str>) -> bool {
    match self.playing_item() {
      PlayingItem::QueuedSpotify(_) => true,
      PlayingItem::Spotify(_) => match (self.cached_playback_item_id(), playing_id) {
        (Some(cached), Some(playing)) => cached == playing,
        // A Spotify local file has no id to compare.
        _ => true,
      },
      PlayingItem::NotSpotify | PlayingItem::Nothing => false,
    }
  }

  pub(crate) fn playback_owner(&self) -> PlaybackOwner {
    // First: a claim holds from the start request until Music acknowledges a
    // pause, so nothing below can take the sink back in between.
    if self.apple_music_owns_playback() {
      return PlaybackOwner::AppleMusic;
    }
    if self.queue_owns_playback() {
      return PlaybackOwner::Queue;
    }
    if self.active_decoded_source() {
      return PlaybackOwner::Decoded;
    }
    #[cfg(feature = "streaming")]
    if self.is_native_streaming_active_for_playback() {
      return PlaybackOwner::NativeSpotify;
    }
    if self.spotify_connected {
      return PlaybackOwner::Spotify;
    }
    PlaybackOwner::None
  }

  /// Whether librespot is the right player for a command aimed at it. True
  /// under a Spotify queue slot, whose track librespot plays.
  pub(crate) fn native_should_drive(&self) -> bool {
    !self.active_decoded_source() && !self.apple_music_owns_playback()
  }

  /// Whether a path that restores or continues the cached Spotify context may
  /// run. Also false under a queue slot, whose direct load suspended it.
  pub(crate) fn native_context_should_drive(&self) -> bool {
    self.native_should_drive() && !self.queue_owns_playback()
  }

  /// The count a startup radio restore compares before it takes the sink.
  #[cfg(feature = "internet-radio")]
  pub(crate) fn playback_requests(&self) -> u64 {
    self.playback_requests
  }

  /// Make a pending startup radio restore yield to a newer playback intent.
  pub(crate) fn invalidate_radio_restore(&mut self) {
    #[cfg(feature = "internet-radio")]
    {
      self.playback_requests = self.playback_requests.wrapping_add(1);
    }
  }

  /// Keep the old radio session published while a replacement is staged.
  #[cfg(feature = "internet-radio")]
  pub(crate) fn set_radio_retuning(&mut self, retuning: bool) {
    self.radio_retuning = retuning;
  }

  /// Whether the pump is preparing a player to replace the current station.
  #[cfg(feature = "internet-radio")]
  pub(crate) fn radio_retuning(&self) -> bool {
    self.radio_retuning
  }

  /// Record that `source` took the audio sink; its start path calls this
  /// before it pauses librespot.
  #[cfg(any(test, feature = "audio-decode"))]
  pub(crate) fn claim_decoded_sink(&mut self, source: Source) {
    self.decoded_sink_claim = Some(source);
  }

  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn begin_decoded_start(&mut self) -> u64 {
    self.decoded_start_generation = self.decoded_start_generation.wrapping_add(1);
    self.decoded_start_generation
  }

  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn decoded_start_is_current(&self, generation: u64) -> bool {
    self.decoded_start_generation == generation && !self.apple_music_owns_playback()
  }

  /// Spotify takes the sink back: an explicit Spotify start reached the
  /// network layer.
  pub(crate) fn release_decoded_sink_claim(&mut self) {
    #[cfg(any(test, feature = "audio-decode"))]
    {
      self.decoded_sink_claim = None;
    }
  }

  /// Whether a decoded source holds the sink claim, session or not.
  pub(crate) fn decoded_sink_claimed(&self) -> bool {
    #[cfg(any(test, feature = "audio-decode"))]
    {
      self.decoded_sink_claim.is_some()
    }
    #[cfg(not(any(test, feature = "audio-decode")))]
    {
      false
    }
  }

  /// The last arm of a transport chain: the Web API when a session exists,
  /// otherwise a source-neutral status instead of the "not connected" nag. A
  /// parked native backend takes a bare resume as its rebuild and refuses the
  /// rest.
  pub(crate) fn dispatch_spotify_fallback(&mut self, event: IoEvent) {
    // The Apple Music router in the pump turns it into a Music command.
    if self.apple_music_owns_playback() {
      self.dispatch(event);
      return;
    }
    if self.playback_owner() == PlaybackOwner::None {
      self.set_status_message(self.strings().status.app.nothing_playing, 4);
      return;
    }
    #[cfg(feature = "streaming")]
    if matches!(event, IoEvent::PausePlayback) && self.cancel_parked_spotify_resume() {
      return;
    }
    #[cfg(feature = "streaming")]
    if self.native_parked_here() {
      if matches!(event, IoEvent::StartPlayback(None, None, None)) {
        self.resume_parked_spotify(None);
      } else {
        self.refuse_parked_gesture();
      }
      return;
    }
    if matches!(event, IoEvent::PausePlayback) {
      if let Some(request) = self
        .pending_spotify_playing
        .as_ref()
        .filter(|request| self.spotify_control_is_current(request))
        .cloned()
      {
        if let SpotifyControlTarget::IdleResume { started, .. } = &request.target {
          let started = started.load(Ordering::Relaxed);
          self.pending_spotify_playing = None;
          self.confirmed_idle_spotify_resume = None;
          // A running retry can report its actual destination before the pause runs.
          if started {
            self.queue_spotify_control(
              SpotifyControl::Playing,
              false,
              SpotifyControlTarget::AfterIdleResume(request),
              Instant::now(),
            );
          }
          return;
        }
      }
    }
    let control = match event {
      IoEvent::StartPlayback(None, None, None) => Some((SpotifyControl::Playing, true)),
      IoEvent::PausePlayback => Some((SpotifyControl::Playing, false)),
      IoEvent::Shuffle(enabled) => Some((SpotifyControl::Shuffle, enabled)),
      _ => None,
    };
    if let Some((control, enabled)) = control {
      if let Some(device_id) = self.spotify_control_context().and_then(spotify_device_id) {
        self.queue_spotify_control(
          control,
          enabled,
          SpotifyControlTarget::Device(device_id.into()),
          Instant::now(),
        );
        return;
      }
      if control == SpotifyControl::Playing {
        let resume = self
          .pending_spotify_playing
          .as_deref()
          .and_then(|request| match &request.target {
            SpotifyControlTarget::AfterIdleResume(resume) => Some(Arc::clone(resume)),
            _ => None,
          })
          .or_else(|| self.confirmed_idle_spotify_resume.clone());
        if let Some(resume) = resume {
          // Before the next poll, successive Play/Pause presses still refer
          // to this resume and its eventual destination.
          self.confirmed_idle_spotify_resume = None;
          self.queue_spotify_control(
            control,
            enabled,
            SpotifyControlTarget::AfterIdleResume(resume),
            Instant::now(),
          );
          return;
        }
      }
    }
    self.dispatch(event);
  }

  fn spotify_control_context(&self) -> Option<&CurrentPlaybackContext> {
    // A bound request needs a device ID. The ordinary transport can still
    // ask Spotify to use its current device when the report has no ID, and it
    // decides whether a rebuild of our own device comes back playing.
    let context = self.external_spotify_context()?;
    let device_id = spotify_device_id(context)?;
    let native_id = self.native_device_id.as_deref();
    #[cfg(feature = "streaming")]
    let native_id = native_id.or_else(|| {
      self
        .native_playback_recovery
        .as_ref()
        .and_then(|snapshot| snapshot.disconnected_device_id.as_deref())
    });
    (native_id != Some(device_id) && !self.soloist_is_target()).then_some(context)
  }

  fn external_spotify_context(&self) -> Option<&CurrentPlaybackContext> {
    self
      .current_playback_context
      .as_ref()
      .filter(|_| self.playback_owner() == PlaybackOwner::Spotify && !self.native_parked_here())
  }

  fn pending_spotify_control_mut(
    &mut self,
    control: SpotifyControl,
  ) -> &mut Option<Arc<SpotifyControlRequest>> {
    match control {
      SpotifyControl::Playing => &mut self.pending_spotify_playing,
      SpotifyControl::Shuffle => &mut self.pending_spotify_shuffle,
    }
  }

  fn pending_spotify_control(
    &self,
    control: SpotifyControl,
  ) -> Option<&Arc<SpotifyControlRequest>> {
    match control {
      SpotifyControl::Playing => self.pending_spotify_playing.as_ref(),
      SpotifyControl::Shuffle => self.pending_spotify_shuffle.as_ref(),
    }
  }

  fn queue_spotify_control(
    &mut self,
    control: SpotifyControl,
    enabled: bool,
    target: SpotifyControlTarget,
    pressed_at: Instant,
  ) {
    self.spotify_control_sequence += 1;
    let request = Arc::new(SpotifyControlRequest {
      control,
      enabled,
      sequence: self.spotify_control_sequence,
      pressed_at,
      #[cfg(feature = "streaming")]
      native_generation: self.native_playback_restore_generation(),
      target,
    });
    if self.try_dispatch(IoEvent::SpotifyControl(Arc::clone(&request))) {
      *self.pending_spotify_control_mut(control) = Some(request);
    }
  }

  #[cfg(feature = "streaming")]
  fn resume_parked_spotify(&mut self, carried: Option<&StartPlaybackRequest>) {
    if self.native_backend_pending {
      self.park_start_playback(None, None, None, carried);
      self.refuse_parked_gesture();
    } else if self.native_playback_recovery.is_none() {
      self.set_status_message(self.strings().status.app.nothing_playing, 4);
    } else {
      self.set_native_playback_intent(true);
      self.reacquire_parked_backend();
    }
  }

  #[cfg(feature = "streaming")]
  pub(super) fn cancel_parked_spotify_resume(&mut self) -> bool {
    if !self.parked_spotify_resume_pending() {
      return false;
    }
    self.parked_spotify_resume = None;
    self.pause_native_playback();
    true
  }

  #[cfg(feature = "streaming")]
  fn parked_spotify_resume_pending(&self) -> bool {
    self
      .parked_spotify_resume
      .as_ref()
      .is_some_and(|(generation, start)| {
        self.native_playback_restore_generation() == Some(*generation)
          && start.pressed_at.elapsed() <= max_parked_start_age()
      })
      && matches!(
        self.playback_owner(),
        PlaybackOwner::Spotify | PlaybackOwner::NativeSpotify
      )
      && (self.native_parked_here()
        || self.current_playback_context.is_none()
        || self.playback_owner() == PlaybackOwner::NativeSpotify)
  }

  pub(crate) fn spotify_control_state(&self, control: SpotifyControl) -> Option<bool> {
    #[cfg(feature = "streaming")]
    if control == SpotifyControl::Playing && self.parked_spotify_resume_pending() {
      return Some(true);
    }
    if let Some(request) = self
      .pending_spotify_control(control)
      .filter(|request| self.spotify_control_is_current(request))
    {
      return Some(request.enabled);
    }
    if control == SpotifyControl::Playing
      && self.confirmed_idle_spotify_resume.is_some()
      && self.spotify_idle_resume_target()
    {
      return Some(true);
    }
    let context = self.spotify_control_context()?;
    Some(match control {
      SpotifyControl::Playing => context.is_playing,
      SpotifyControl::Shuffle => context.shuffle_state,
    })
  }

  pub(crate) fn spotify_control_is_current(&self, request: &Arc<SpotifyControlRequest>) -> bool {
    self
      .pending_spotify_control(request.control)
      .is_some_and(|pending| Arc::ptr_eq(pending, request))
      && if request.follows_idle_resume() {
        self.playback_owner() == PlaybackOwner::Spotify && !self.soloist_is_target()
      } else {
        match request.device_id() {
          Some(id) => self.spotify_control_context().and_then(spotify_device_id) == Some(id),
          None => self.spotify_idle_resume_target(),
        }
      }
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn spotify_control_is_pending(&self, request: &Arc<SpotifyControlRequest>) -> bool {
    self
      .pending_spotify_control(request.control)
      .is_some_and(|pending| Arc::ptr_eq(pending, request))
  }

  fn spotify_idle_resume_target(&self) -> bool {
    self.current_playback_context.is_none()
      && self.playback_owner() == PlaybackOwner::Spotify
      && !self.native_parked_here()
      && !self.soloist_is_target()
  }

  /// Claim the queued retry at the start of its turn on the serial pump.
  pub(crate) fn begin_idle_spotify_resume(&self, request: &Arc<SpotifyControlRequest>) -> bool {
    if !self.spotify_control_is_current(request) {
      return false;
    }
    match &request.target {
      SpotifyControlTarget::IdleResume { started, .. } => !started.swap(true, Ordering::Relaxed),
      SpotifyControlTarget::AfterIdleResume(_) => request.enabled,
      SpotifyControlTarget::Device(_) => false,
    }
  }

  /// The serial pump can only have one started idle retry. A superseding
  /// gesture removes it before the remote Play response arrives.
  pub(crate) fn confirm_idle_spotify_resume(&mut self, request: &Arc<SpotifyControlRequest>) {
    if self.spotify_control_is_current(request) {
      self.confirmed_idle_spotify_resume = Some(match &request.target {
        SpotifyControlTarget::AfterIdleResume(resume) => Arc::clone(resume),
        _ => Arc::clone(request),
      });
    }
  }

  /// Keep the latest confirmation on the same device underneath any newer intent.
  pub(crate) fn apply_spotify_control_result(&mut self, request: &Arc<SpotifyControlRequest>) {
    let Some(id) = request.device_id() else {
      return;
    };
    if self.spotify_control_context().and_then(spotify_device_id) != Some(id) {
      return;
    }
    let confirmed = match request.control {
      SpotifyControl::Playing => &mut self.confirmed_spotify_playing_sequence,
      SpotifyControl::Shuffle => &mut self.confirmed_spotify_shuffle_sequence,
    };
    if request.sequence <= *confirmed {
      return;
    }
    *confirmed = request.sequence;

    #[cfg(feature = "streaming")]
    let pause_native = request.control == SpotifyControl::Playing
      && !request.enabled
      && self.spotify_control_is_current(request)
      && request.native_generation == self.native_playback_restore_generation()
      && self
        .pending_start_playback
        .as_ref()
        .is_none_or(|start| start.pressed_at <= request.pressed_at);
    let seek_holds_progress = self.api_seek_holds_progress();
    let duration_ms = self.playing_duration_ms();
    let Some(context) = self.current_playback_context.as_mut() else {
      return;
    };
    match request.control {
      SpotifyControl::Playing => {
        if let Some(duration_ms) =
          duration_ms.filter(|_| !seek_holds_progress && context.is_playing != request.enabled)
        {
          // Project the position using the old play state, then sample it
          // again at the transition so the next tick only counts the new state.
          let now = Instant::now();
          let (position_ms, sampled_at) = match (context.progress, self.polled_progress_at) {
            (Some(position), Some(at)) => (position.num_milliseconds().max(0) as u128, at),
            _ => (self.song_progress_ms, self.last_tick_at),
          };
          let elapsed_ms = if context.is_playing {
            now.saturating_duration_since(sampled_at).as_millis()
          } else {
            0
          };
          let position_ms = (position_ms + elapsed_ms).min(u128::from(duration_ms));
          self.song_progress_ms = position_ms;
          context.progress = Some(chrono::TimeDelta::milliseconds(position_ms as i64));
          self.polled_progress_at = Some(now);
          self.track_end_progress_at = Some(now);
        }
        context.is_playing = request.enabled;
        #[cfg(feature = "streaming")]
        if pause_native {
          self.pending_start_playback = None;
          self.native_load_watchdog = None;
          self.set_native_playback_intent(false);
          if let Some(player) = &self.streaming_player {
            player.cancel_play_after_transfer();
          }
        }
      }
      SpotifyControl::Shuffle => {
        context.shuffle_state = request.enabled;
        self.runtime_state.shuffle_enabled = request.enabled;
        self.schedule_state_save(PersistedRuntimeState::shuffle_enabled(request.enabled));
      }
    }
    self.poll_playback_soon();
  }

  /// A reply to an older command must leave a newer intent in place.
  pub(crate) fn finish_spotify_control(&mut self, request: &Arc<SpotifyControlRequest>) {
    let pending = self.pending_spotify_control_mut(request.control);
    if pending
      .as_ref()
      .is_some_and(|pending| Arc::ptr_eq(pending, request))
    {
      *pending = None;
    }
  }

  pub(super) fn spotify_seek_target(&self) -> Option<SpotifySeekTarget> {
    let context = self.external_spotify_context()?;
    let item = match context.item.as_ref()? {
      PlayableItem::Track(track) => track.id.clone().map_or(
        SpotifySeekItem::Unidentified(context.timestamp),
        SpotifySeekItem::Track,
      ),
      PlayableItem::Episode(episode) => SpotifySeekItem::Episode(episode.id.clone()),
      PlayableItem::Unknown(_) => return None,
    };
    Some(SpotifySeekTarget {
      device: SpotifyDevice::from_context(context),
      item,
      playback_id: self.spotify_playback_id.clone(),
      #[cfg(feature = "soloist")]
      soloist_item_generation: if self.soloist_is_target() {
        self.active_soloist_item_generation()
      } else {
        None
      },
    })
  }

  pub(super) fn spotify_seek_is_current(&self, target: &SpotifySeekTarget) -> bool {
    let Some(context) = self.external_spotify_context() else {
      return false;
    };
    #[cfg(feature = "soloist")]
    if target
      .soloist_item_generation
      .is_some_and(|expected| self.active_soloist_item_generation() != Some(expected))
    {
      return false;
    }
    target.device.matches(context)
      && target
        .playback_id
        .as_ref()
        .is_none_or(|id| self.spotify_playback_id.as_ref() == Some(id))
      && match (&target.item, context.item.as_ref()) {
        (SpotifySeekItem::Track(id), Some(PlayableItem::Track(track))) => {
          track.id.as_ref() == Some(id)
        }
        (SpotifySeekItem::Episode(id), Some(PlayableItem::Episode(episode))) => *id == episode.id,
        (SpotifySeekItem::Unidentified(timestamp), Some(PlayableItem::Track(track))) => {
          track.id.is_none() && *timestamp == context.timestamp
        }
        _ => false,
      }
  }

  /// Publish a successful poll. The retry clock can also move on an error or
  /// native event, so it cannot identify a new progress sample on its own.
  pub(crate) fn set_polled_playback(
    &mut self,
    context: CurrentPlaybackContext,
    received_at: Instant,
  ) {
    self.confirmed_idle_spotify_resume = None;
    for pending in [
      &mut self.pending_spotify_playing,
      &mut self.pending_spotify_shuffle,
    ] {
      if pending
        .as_ref()
        .is_some_and(|request| match request.device_id() {
          Some(device_id) => Some(device_id) != spotify_device_id(&context),
          None => !request.follows_idle_resume(),
        })
      {
        *pending = None;
      }
    }
    self.current_playback_context = Some(context);
    self.polled_progress_at = Some(received_at);
    self.track_end_progress_at = Some(received_at);
    self.discard_stale_api_seek();
  }

  /// Answer a Spotify gesture the parked native backend cannot serve.
  pub(crate) fn refuse_parked_gesture(&mut self) {
    #[cfg(feature = "streaming")]
    if self.native_backend_pending {
      self.set_status_message(self.strings().status.app.native_reconnecting, 5);
      return;
    }
    self.set_status_message(self.strings().status.app.spotify_parked, 4);
  }

  /// Whether the cached Spotify playback belongs to the parked native backend,
  /// whoever owns the sink now.
  pub(crate) fn native_parked_owns_context(&self) -> bool {
    #[cfg(feature = "streaming")]
    {
      self.native_backend_parked()
        && match self.current_playback_context.as_ref() {
          Some(ctx) => ctx.device.id.is_some() && ctx.device.id == self.native_device_id,
          None => self.native_playback_recovery.is_some(),
        }
    }
    #[cfg(not(feature = "streaming"))]
    {
      false
    }
  }

  /// Whether another Spotify Connect device plays the cached playback.
  #[cfg(feature = "streaming")]
  pub(crate) fn spotify_playing_elsewhere(&self) -> bool {
    self.current_playback_context.as_ref().is_some_and(|ctx| {
      ctx.is_playing && ctx.device.id.is_some() && ctx.device.id != self.native_device_id
    })
  }

  /// Position anchor and time left at that anchor, unless its end poll already ran.
  pub(super) fn track_end_poll_sample(&self) -> Option<(Instant, u128)> {
    let context = self.current_playback_context.as_ref()?;
    if !context.is_playing || self.track_end_polled_for == Some(context.timestamp) {
      return None;
    }
    let duration_ms = match context.item.as_ref()? {
      PlayableItem::Track(track) => track.duration.num_milliseconds(),
      PlayableItem::Episode(episode) => episode.duration.num_milliseconds(),
      _ => return None,
    };
    let progress_ms = context.progress?.num_milliseconds();
    let left_ms = u128::try_from(duration_ms.saturating_sub(progress_ms)).ok()?;
    Some((self.track_end_progress_at?, left_ms))
  }

  /// The id of the item the cached playback names. The cached context deliberately, not
  /// [`App::playing_item`], which resolves the owner first.
  pub(crate) fn cached_playback_item_id(&self) -> Option<String> {
    match self.current_playback_context.as_ref()?.item.as_ref()? {
      PlayableItem::Track(track) => track.id.as_ref().map(|id| id.id().to_string()),
      PlayableItem::Episode(episode) => Some(episode.id.id().to_string()),
      _ => None,
    }
  }

  /// Mark the track-end poll as spent for the cached playback state.
  pub(crate) fn spend_track_end_poll(&mut self) {
    self.track_end_polled_for = self.current_playback_context.as_ref().map(|c| c.timestamp);
  }

  /// Device id of the cached playback, playing or paused.
  #[cfg(feature = "streaming")]
  pub(crate) fn cached_playback_device_id(&self) -> Option<&str> {
    self
      .current_playback_context
      .as_ref()
      .and_then(|ctx| ctx.device.id.as_deref())
  }

  /// An idle poll invalidates the remote device and track. Local playback and
  /// recovery can outlast an idle Spotify Connect response.
  pub(crate) fn clear_idle_spotify_playback(&mut self) {
    #[cfg(feature = "streaming")]
    if !self.native_handed_off() {
      let cached_device = self.cached_playback_device_id();
      let cached_local =
        cached_device.is_some() && cached_device == self.native_device_id.as_deref();
      if cached_local || self.is_native_streaming_active_for_playback() {
        return;
      }
    }

    self.confirmed_idle_spotify_resume = None;
    let pending_resume = self
      .pending_spotify_playing
      .as_ref()
      .filter(|request| request.enabled && self.spotify_control_is_current(request))
      .cloned();

    self.current_playback_context = None;
    self.spotify_context_name = None;
    self.polled_progress_at = None;
    self.track_end_progress_at = None;
    self.spotify_playback_id = None;
    self.pending_spotify_playing = None;
    self.pending_spotify_shuffle = None;
    self.discard_stale_api_seek();

    if let Some(request) = pending_resume {
      if request.device_id().is_none() {
        // A second idle poll must leave the already queued retry intact.
        self.pending_spotify_playing = Some(request);
      } else if self.native_parked_here() {
        #[cfg(feature = "streaming")]
        {
          if self
            .pending_start_playback
            .as_ref()
            .is_some_and(|start| start.pressed_at > request.pressed_at)
          {
            return;
          }
          if request.pressed_at.elapsed() > max_parked_start_age() {
            self.set_status_message(self.strings().status.app.native_request_expired, 6);
            return;
          }
          let mut carried = StartPlaybackRequest::pressed(None, None, None);
          carried.pressed_at = request.pressed_at;
          self.resume_parked_spotify(Some(&carried));
          if self.native_backend_pending
            && self
              .pending_start_playback
              .as_ref()
              .is_none_or(|start| start.same_target(None, None, None))
          {
            self.record_parked_spotify_resume(request.pressed_at);
          }
        }
      } else {
        self.queue_spotify_control(
          SpotifyControl::Playing,
          true,
          SpotifyControlTarget::IdleResume {
            started: AtomicBool::new(false),
            resumed_device: OnceLock::new(),
          },
          request.pressed_at,
        );
      }
    }
  }

  /// Whether Spotify transport would land on the parked native backend.
  pub(crate) fn native_parked_here(&self) -> bool {
    #[cfg(feature = "streaming")]
    {
      self.native_parked_owns_context() && self.playback_owner() == PlaybackOwner::Spotify
    }
    #[cfg(not(feature = "streaming"))]
    {
      false
    }
  }

  /// `Some(true)` when a decoded source owns the sink and plays, `Some(false)`
  /// when it owns the sink and is paused, `None` when none owns it.
  pub(crate) fn decoded_playing_state(&self) -> Option<bool> {
    #[cfg(feature = "audio-decode")]
    {
      self
        .active_decoded_player()
        .map(|p| !self.decoded_player_paused(p))
    }
    #[cfg(not(feature = "audio-decode"))]
    {
      None
    }
  }

  /// Check if native streaming is the active playback device
  /// Returns true while the player is connected or reconnecting and it is the
  /// currently active device.
  #[cfg(feature = "streaming")]
  pub(super) fn is_native_streaming_active_for_playback(&self) -> bool {
    // Keep routing controls to the native backend during its bounded in-place
    // reconnect; StreamingPlayer queues Spirc-dependent commands in that window.
    let player_available = self
      .streaming_player
      .as_ref()
      .is_some_and(|p| p.is_available());

    if !player_available {
      return false;
    }

    // Get native device name from player
    let native_device_name = self
      .streaming_player
      .as_ref()
      .map(|p| p.device_name().to_lowercase());

    // If no context yet (e.g., at startup), use the app state flag which is
    // set when the native streaming device is activated/selected.
    let Some(ref ctx) = self.current_playback_context else {
      return self.is_streaming_active;
    };

    // First, check if the current playback device matches the native streaming device ID
    if let (Some(current_id), Some(native_id)) =
      (ctx.device.id.as_ref(), self.native_device_id.as_ref())
    {
      if current_id == native_id {
        return true;
      }
    }

    // Fallback: strict name match (case-insensitive), but only while we have
    // fresh native activity or a recent explicit activation. After a recovery,
    // Spotify can keep returning the old "spotatui" device while the new native
    // player is connected but stopped/not active.
    if let Some(native_name) = native_device_name.as_ref() {
      let current_device_name = ctx.device.name.to_lowercase();
      if current_device_name == native_name.as_str() && self.has_fresh_native_activity() {
        return true;
      }
    }

    // No match - not the active device
    false
  }

  /// Whether Spotify playback is happening on an *external* Connect device
  /// (i.e. a Spotify context exists and it is not our own native streaming
  /// device). When true, `z` on a Spotify track keeps today's Web-API
  /// `AddItemToQueue` behavior instead of routing to the native queue. Under a
  /// build without native streaming, any Spotify context is external by
  /// definition.
  pub fn spotify_external_device_active(&self) -> bool {
    #[cfg(feature = "streaming")]
    {
      // Soloist keeps its own queue: a queued Spotify track goes to it, never to librespot.
      (self.current_playback_context.is_some() || self.soloist_engine_installed())
        && !self.is_native_streaming_active_for_playback()
        && !self.native_parked_owns_context()
    }
    #[cfg(not(feature = "streaming"))]
    {
      self.current_playback_context.is_some()
    }
  }

  /// Whether the Soloist engine runs in place of librespot.
  #[cfg(feature = "streaming")]
  pub fn soloist_engine_installed(&self) -> bool {
    #[cfg(feature = "soloist")]
    {
      self.soloist_link.is_some()
    }
    #[cfg(not(feature = "soloist"))]
    {
      false
    }
  }

  /// The device name to pick in Spotify while the Soloist pairing guide shows.
  pub fn soloist_pairing_device(&self) -> Option<&str> {
    self
      .soloist_pairing
      .then_some(self.user_config.behavior.streaming_device_name.as_str())
  }

  pub(crate) fn dismiss_soloist_pairing(&mut self) {
    self.set_soloist_pairing(false);
  }

  pub(super) fn set_soloist_pairing(&mut self, shown: bool) {
    if self.soloist_pairing != shown {
      self.soloist_pairing = shown;
      self.display_revisions.bump(DisplayDomain::Status);
    }
  }

  /// Whether the offer to set up Soloist shows.
  pub fn soloist_offer_shows(&self) -> bool {
    self.soloist_offer
  }

  /// Offer Soloist once per run, when this build can run it and librespot is the engine.
  #[cfg(feature = "streaming")]
  pub(crate) fn offer_soloist_setup(&mut self) {
    #[cfg(feature = "soloist")]
    if !self.soloist_offered
      && !self.soloist_engine_selected()
      && !cfg!(all(target_os = "macos", target_arch = "x86_64"))
    {
      self.soloist_offered = true;
      self.soloist_offer = true;
      self.display_revisions.bump(DisplayDomain::Status);
    }
  }

  pub(crate) fn answer_soloist_offer(&mut self, set_up: bool) {
    if !self.soloist_offer {
      return;
    }
    self.soloist_offer = false;
    self.display_revisions.bump(DisplayDomain::Status);
    if set_up {
      self.view.settings_category = SettingsCategory::Behavior;
      self.open_settings_screen();
      if let Some(index) = self
        .settings_items
        .iter()
        .position(|item| item.id == "behavior.playback_engine")
      {
        self.view.settings_selected_index = index;
      }
    }
  }

  /// Whether a Spotify command goes to Soloist: its device is the active one,
  /// or no device is and Soloist is logged in.
  pub fn soloist_is_target(&self) -> bool {
    #[cfg(feature = "soloist")]
    {
      let Some(link) = self.soloist_link.as_ref() else {
        return false;
      };
      self.playback_owner() == PlaybackOwner::Spotify
        && soloist_targets(
          link.snapshot().logged_in,
          self
            .current_playback_context
            .as_ref()
            .and_then(|context| context.device.id.as_deref()),
          link.device_id(),
        )
    }
    #[cfg(not(feature = "soloist"))]
    {
      false
    }
  }

  /// Write Soloist's live state over the stored context when it is Soloist's,
  /// keeping the seek's position clock when the reported position is stale.
  #[cfg(feature = "soloist")]
  pub(super) fn overlay_soloist_snapshot(&mut self, source: SoloistSnapshotSource) {
    let (polled, allow_progress) = match source {
      SoloistSnapshotSource::Live => (false, !self.api_seek_holds_progress()),
      SoloistSnapshotSource::Poll { suppress_progress } => (true, !suppress_progress),
    };
    let Some(link) = self.soloist_link.as_ref() else {
      return;
    };
    let Some(context) = self.current_playback_context.as_mut() else {
      return;
    };
    if context.device.id.as_deref() != Some(link.device_id()) {
      return;
    }
    let wrote_position = overlay_soloist(
      context,
      &link.snapshot(),
      chrono::Utc::now().timestamp_millis(),
      allow_progress,
    );
    if let Some(progress) = context
      .progress
      .filter(|_| allow_progress && (polled || wrote_position))
    {
      self.song_progress_ms = progress.num_milliseconds().max(0) as u128;
      let now = Instant::now();
      self.instant_since_last_current_playback_poll = now;
      self.polled_progress_at = Some(now);
      self.track_end_progress_at = Some(now);
    }
  }

  /// The stream Soloist reports, worded like the Qobuz badge, while it plays for us.
  pub(crate) fn soloist_quality_label(&self) -> Option<String> {
    #[cfg(feature = "soloist")]
    {
      if !self.soloist_is_target() {
        return None;
      }
      self
        .soloist_link
        .as_ref()
        .and_then(|link| link.quality())
        .map(|quality| quality.label())
    }
    #[cfg(not(feature = "soloist"))]
    {
      None
    }
  }

  /// Whether any decoded-audio source (local file, Subsonic, internet radio, or
  /// YouTube) currently owns the playback session.
  ///
  /// Starting a non-Spotify source pauses or parks librespot; it never clears
  /// `is_streaming_active` / `current_playback_context`, so
  /// [`is_native_streaming_active_for_playback`](Self::is_native_streaming_active_for_playback)
  /// can stay true while a decoded source owns the rodio sink. The direct-control
  /// transport methods (next/prev/volume) use this guard to route to the active
  /// source via `IoEvent` dispatch instead of driving the paused librespot.
  ///
  /// Radio is included: routing Next/volume to radio's dispatcher (which no-ops
  /// or handles it) is still correct — we must never drive librespot while a
  /// source is playing. In a build with all source features off this reduces to
  /// `false`.
  pub(crate) fn active_decoded_source(&self) -> bool {
    // The native queue slot playing a decoded track owns the sink even when no
    // per-source `*_playback` context is set (e.g. queueing from an idle app).
    #[cfg(feature = "audio-decode-queue")]
    if self.queue_now_decoded_player().is_some() {
      return true;
    }
    // A queued Spotify track owns the sink via librespot; any remaining
    // `*_playback` below is a suspended context, not the active source.
    if self.queue_now_is_spotify() {
      return false;
    }
    // A decoded start in flight, or a source whose session died with nothing to
    // replace it, still owns the sink: librespot is paused or parked underneath.
    #[cfg(any(test, feature = "audio-decode"))]
    if self.decoded_sink_claim.is_some() {
      return true;
    }
    #[cfg(feature = "local-files")]
    if self.local_playback.is_some() {
      return true;
    }
    #[cfg(feature = "subsonic")]
    if self.subsonic_playback.is_some() {
      return true;
    }
    #[cfg(feature = "qobuz")]
    if self.qobuz_playback.is_some() {
      return true;
    }
    #[cfg(feature = "internet-radio")]
    if self.radio_playback.is_some() {
      return true;
    }
    #[cfg(feature = "youtube")]
    if self.youtube_playback.is_some() {
      return true;
    }
    false
  }

  /// Whether a *queueable* decoded source (Local / Subsonic / YouTube) — one with
  /// its own track queue — currently owns playback. Unlike
  /// [`active_decoded_source`](Self::active_decoded_source) this **excludes**
  /// internet radio (an infinite stream with no queue) and the native queue slot
  /// (a suspended context is not the active source). This is the gate for the
  /// decoded repeat/shuffle controls, which only make sense over a real queue.
  /// Also gates which playbar buttons are drawn and clickable (see
  /// `playbar_supported_controls`).
  pub(crate) fn active_queueable_decoded_source(&self) -> bool {
    // The native queue owning the sink is out of scope for repeat/shuffle; any
    // per-source `*_playback` below is then a suspended context, not active.
    if self.queue_owns_playback() {
      return false;
    }
    #[cfg(feature = "local-files")]
    if self.local_playback.is_some() {
      return true;
    }
    #[cfg(feature = "subsonic")]
    if self.subsonic_playback.is_some() {
      return true;
    }
    #[cfg(feature = "qobuz")]
    if self.qobuz_playback.is_some() {
      return true;
    }
    #[cfg(feature = "youtube")]
    if self.youtube_playback.is_some() {
      return true;
    }
    false
  }

  /// Take every decoded session except the optional `keep` source, so one backend can own the
  /// output device, and return their players. Stop them off the `App` lock: a
  /// sink clear waits for the audio thread.
  #[cfg(feature = "audio-decode")]
  pub(crate) fn take_decoded_sessions_except(
    &mut self,
    keep: Option<Source>,
  ) -> Vec<std::sync::Arc<crate::infra::audio::LocalPlayer>> {
    use std::sync::Arc;
    let mut players = Vec::new();
    #[cfg(feature = "local-files")]
    if keep != Some(Source::Local) {
      players.extend(self.local_playback.take().map(|s| Arc::clone(&s.player)));
    }
    #[cfg(feature = "subsonic")]
    if keep != Some(Source::Subsonic) {
      players.extend(self.subsonic_playback.take().map(|s| Arc::clone(&s.player)));
    }
    #[cfg(feature = "qobuz")]
    if keep != Some(Source::Qobuz) {
      players.extend(self.qobuz_playback.take().map(|s| Arc::clone(&s.player)));
    }
    #[cfg(feature = "internet-radio")]
    if keep != Some(Source::Radio) {
      players.extend(self.radio_playback.take().map(|s| Arc::clone(&s.player)));
    }
    #[cfg(feature = "youtube")]
    if keep != Some(Source::YouTube) {
      players.extend(self.youtube_playback.take().map(|s| Arc::clone(&s.player)));
    }
    players
  }

  /// Retire the outgoing decoded handles once their replacement is ready.
  /// The queue slot may share its player with the context it suspended.
  #[cfg(any(feature = "local-files", feature = "internet-radio"))]
  pub(crate) fn retire_decoded_playback(&mut self) {
    #[allow(unused_mut)]
    let mut players = self.take_decoded_sessions_except(None);
    #[cfg(feature = "audio-decode-queue")]
    players.extend(self.take_queue_now_decoded_player());
    #[cfg(feature = "queue")]
    {
      self.queue_now = None;
      self.queue_suspended = None;
      self.queue_slot_desired_playing = true;
    }
    for player in players {
      player.retire();
    }
  }

  /// Carry the current player identity on an automatic advance or recovery.
  /// The pump may have already started preparing its successor.
  #[cfg(feature = "audio-decode-queue")]
  pub(crate) fn dispatch_decoded_followup(&mut self, event: IoEvent) {
    if let Some(player) = self.active_decoded_player() {
      self.dispatch(IoEvent::DecodedFollowup(
        Arc::downgrade(player),
        Box::new(event),
      ));
    }
  }

  /// Whether the decoded source that owns the sink is between tracks: its
  /// snapshot can name the next track while the sink still plays the last one.
  pub(crate) fn decoded_change_pending(&self) -> bool {
    #[cfg(feature = "audio-decode")]
    {
      #[cfg(feature = "audio-decode-queue")]
      if let Some(crate::infra::queue::QueueNowPlaying::Decoded(d)) = self.queue_now.as_ref() {
        return d.advancing;
      }
      if self.queue_now_is_spotify() {
        return false;
      }
      #[cfg(feature = "local-files")]
      if let Some(s) = &self.local_playback {
        return s.advancing;
      }
      #[cfg(feature = "subsonic")]
      if let Some(s) = &self.subsonic_playback {
        return s.advancing;
      }
      #[cfg(feature = "qobuz")]
      if let Some(s) = &self.qobuz_playback {
        return s.advancing;
      }
      #[cfg(feature = "youtube")]
      if let Some(s) = &self.youtube_playback {
        return s.advancing;
      }
      false
    }
    #[cfg(not(feature = "audio-decode"))]
    {
      false
    }
  }

  /// The player of whichever decoded source (local file, Subsonic, Qobuz,
  /// internet radio, or YouTube) currently owns the session, or `None` when
  /// Spotify (or nothing) owns it. All five decode through the same `LocalPlayer`
  /// sink, so a single accessor covers transport/seek routing for every one.
  /// Ordering mirrors [`Self::active_decoded_source`].
  #[cfg(feature = "audio-decode")]
  pub fn active_decoded_player(&self) -> Option<&std::sync::Arc<crate::infra::audio::LocalPlayer>> {
    #[cfg(feature = "audio-decode-queue")]
    if let Some(p) = self.queue_now_decoded_player() {
      return Some(p);
    }
    // A queued Spotify track owns the sink via librespot; any remaining
    // `*_playback` below is a suspended context, not the active source.
    if self.queue_now_is_spotify() {
      return None;
    }
    self.decoded_context_player()
  }

  /// Whether `player` is paused as the user sees it: a YouTube track change in
  /// its stage reports how the new track starts, not the sink the stage paused.
  #[cfg(feature = "audio-decode")]
  pub(crate) fn decoded_player_paused(
    &self,
    player: &std::sync::Arc<crate::infra::audio::LocalPlayer>,
  ) -> bool {
    // A queue slot on the suspended session's player has its own pause state.
    #[cfg(feature = "youtube")]
    if let Some(s) = self
      .youtube_playback
      .as_ref()
      .filter(|s| !self.queue_owns_playback() && std::sync::Arc::ptr_eq(&s.player, player))
    {
      return s.is_paused();
    }
    player.is_paused()
  }

  /// The decoded context's player, including when a Spotify queue slot suspended it.
  #[cfg(feature = "audio-decode")]
  pub(crate) fn decoded_context_player(
    &self,
  ) -> Option<&std::sync::Arc<crate::infra::audio::LocalPlayer>> {
    #[cfg(feature = "local-files")]
    if let Some(s) = &self.local_playback {
      return Some(&s.player);
    }
    #[cfg(feature = "subsonic")]
    if let Some(s) = &self.subsonic_playback {
      return Some(&s.player);
    }
    #[cfg(feature = "qobuz")]
    if let Some(s) = &self.qobuz_playback {
      return Some(&s.player);
    }
    #[cfg(feature = "internet-radio")]
    if let Some(s) = &self.radio_playback {
      return Some(&s.player);
    }
    #[cfg(feature = "youtube")]
    if let Some(s) = &self.youtube_playback {
      return Some(&s.player);
    }
    None
  }

  /// The current playback position, in milliseconds, of the active *seekable*
  /// decoded source (local file, Subsonic, or YouTube).
  ///
  /// Read live from the source player's sink. Internet radio is intentionally
  /// **excluded** — a live stream is not seekable — so radio returns `None` here
  /// and seek keys become correct no-ops for radio. In a build with all seekable
  /// source features off this reduces to `None`.
  pub(super) fn active_source_position_ms(&self) -> Option<u128> {
    #[cfg(feature = "audio-decode-queue")]
    if let Some(p) = self.queue_now_decoded_player() {
      return Some(p.position().as_millis());
    }
    // A queued Spotify track owns the sink; librespot events drive progress and
    // any remaining `*_playback` below is a suspended context.
    if self.queue_now_is_spotify() {
      return None;
    }
    #[cfg(feature = "local-files")]
    if let Some(local) = &self.local_playback {
      return Some(local.player.position().as_millis());
    }
    #[cfg(feature = "subsonic")]
    if let Some(subsonic) = &self.subsonic_playback {
      return Some(subsonic.player.position().as_millis());
    }
    #[cfg(feature = "qobuz")]
    if let Some(qobuz) = &self.qobuz_playback {
      return Some(qobuz.player.position().as_millis());
    }
    #[cfg(feature = "youtube")]
    if let Some(youtube) = &self.youtube_playback {
      return Some(youtube.player.position().as_millis());
    }
    None
  }

  /// The delivered Qobuz stream quality, worded like the TUI playbar: `FLAC 24/96`.
  fn qobuz_quality_label(&self) -> Option<String> {
    #[cfg(feature = "qobuz")]
    {
      // A queue slot plays its own stream; `qobuz_playback` is then the suspended context.
      if self.queue_owns_playback() {
        return None;
      }
      self
        .qobuz_playback
        .as_ref()
        .and_then(|qobuz| qobuz.quality)
        .map(|quality| quality.label())
    }
    #[cfg(not(feature = "qobuz"))]
    {
      None
    }
  }

  pub(crate) fn set_spotify_context_name(&mut self, name: Option<(String, String)>) {
    self.spotify_context_name = name;
  }

  /// The "Playing from" name of the context the snapshot plays; none for a queue slot.
  fn playback_context_name(
    &self,
    snapshot: Option<&crate::infra::media_metadata::PlaybackSnapshot>,
  ) -> Option<String> {
    if self.queue_owns_playback() {
      return None;
    }
    let snapshot = snapshot?;
    context_display_name(
      snapshot.context_uri.as_deref()?,
      self.spotify_context_name.as_ref(),
      self.all_playlists(),
      &snapshot.metadata.album,
      &self.polled_track_artists(snapshot.item_uri.as_deref()),
      self.strings(),
    )
  }

  /// The polled track's artists as (uri, name), when that track is the one playing.
  fn polled_track_artists(&self, item_uri: Option<&str>) -> Vec<(String, String)> {
    let Some(PlayableItem::Track(track)) = self
      .current_playback_context
      .as_ref()
      .and_then(|context| context.item.as_ref())
    else {
      return Vec::new();
    };
    if track.id.as_ref().map(|id| id.uri()).as_deref() != item_uri {
      return Vec::new();
    }
    track
      .artists
      .iter()
      .filter_map(|artist| Some((artist.id.as_ref()?.uri(), artist.name.clone())))
      .collect()
  }

  /// Bump the Playback and Queue revisions when what a frontend shows of them
  /// changed; the playback position is not part of it.
  pub(crate) fn note_display_changes(&mut self) {
    let snapshot =
      crate::infra::media_metadata::current_playback_snapshot(self).map(|mut snapshot| {
        snapshot.progress_ms = 0;
        snapshot
      });
    let liked = snapshot
      .as_ref()
      .and_then(|snapshot| snapshot.item_id.as_ref())
      .is_some_and(|id| self.liked_song_ids_set.contains(id));
    let device = self
      .current_playback_context
      .as_ref()
      .map(|ctx| ctx.device.name.clone());
    let item_uri = snapshot
      .as_ref()
      .and_then(|snapshot| snapshot.item_uri.as_deref());
    let quality = match item_uri {
      Some(uri) if uri.starts_with("qobuz:") => self.qobuz_quality_label(),
      Some(uri) if uri.starts_with("spotify:") => self.soloist_quality_label(),
      _ => None,
    };
    let context_name = self.playback_context_name(snapshot.as_ref());
    let view = (
      snapshot,
      self.desired_volume(),
      device,
      liked,
      quality,
      context_name,
    );
    if view != self.playback_view {
      self.playback_view = view;
      self.display_revisions.bump(DisplayDomain::Playback);
    }

    if self.queue_view.0 != self.queue
      || self.queue_view.1 != self.native_queue
      || self.queue_view.2.as_ref() != self.queue_now_track()
    {
      self.queue_view = (
        self.queue.clone(),
        self.native_queue.clone(),
        self.queue_now_track().cloned(),
      );
      self.display_revisions.bump(DisplayDomain::Queue);
    }
    self.note_discover_changes();
    self.note_browse_changes();
    self.note_search_liked_changes();
    self.note_track_table_changes();
    self.note_liked_marks_changes();
  }
}

/// A context's name: Spotify's own for the same uri, else the library playlist,
/// Liked Songs, the album, or the credited artist (uri, name) whose uri it is.
pub(crate) fn context_display_name(
  uri: &str,
  described: Option<&(String, String)>,
  playlists: &[PlaylistInfo],
  album: &str,
  artists: &[(String, String)],
  strings: &crate::core::i18n::Strings,
) -> Option<String> {
  if let Some((_, name)) = described.filter(|(described_uri, _)| described_uri == uri) {
    return Some(name.clone());
  }
  if uri.contains(":collection") {
    return Some(strings.sidebar.liked_songs.to_string());
  }
  match uri.split(':').nth(1)? {
    "playlist" => playlists
      .iter()
      .find(|p| p.uri == uri)
      .map(|p| p.name.clone()),
    "album" => (!album.is_empty()).then(|| album.to_string()),
    "artist" => artists
      .iter()
      .find(|(artist_uri, _)| artist_uri == uri)
      .map(|(_, name)| name.clone()),
    _ => None,
  }
}

/// By id only: another device can carry the name "spotatui".
#[cfg(feature = "soloist")]
fn soloist_targets(logged_in: bool, active_device_id: Option<&str>, soloist_id: &str) -> bool {
  match active_device_id {
    Some(id) => id == soloist_id,
    None => logged_in,
  }
}

/// Returns whether it wrote Soloist's position as the progress.
#[cfg(feature = "soloist")]
fn overlay_soloist(
  context: &mut rspotify::model::CurrentPlaybackContext,
  snapshot: &crate::infra::soloist::link::Snapshot,
  now_ms: i64,
  allow_progress: bool,
) -> bool {
  use crate::infra::soloist::protocol::Repeat;
  context.is_playing = snapshot.status.is_playing();
  let context_uri = context.item.as_ref().and_then(|item| match item {
    PlayableItem::Track(track) => track.id.as_ref().map(|id| id.uri()),
    PlayableItem::Episode(episode) => Some(episode.id.uri()),
    PlayableItem::Unknown(_) => None,
  });
  // Until the poll brings the new item, the new track's position must not land under the old one.
  let same_item = !matches!(
    (snapshot.item_uri.as_deref(), context_uri.as_deref()),
    (Some(soloist), Some(context)) if soloist != context
  );
  let anchor = snapshot.position.filter(|_| allow_progress && same_item);
  if let Some(anchor) = anchor {
    let position = if context.is_playing {
      anchor.at(now_ms)
    } else {
      anchor.position_ms
    };
    context.progress = Some(chrono::Duration::milliseconds(position as i64));
  }
  if let Some(volume) = snapshot.volume {
    context.device.volume_percent = Some(u32::from(volume));
  }
  context.shuffle_state = snapshot.shuffle;
  context.repeat_state = match snapshot.repeat {
    Repeat::Off => rspotify::model::RepeatState::Off,
    Repeat::Context => rspotify::model::RepeatState::Context,
    Repeat::Track => rspotify::model::RepeatState::Track,
  };
  anchor.is_some()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  #[test]
  fn playback_status_fixtures_match_the_english_catalog() {
    let strings = &crate::core::i18n::EN.status.app;
    assert_eq!(NOTHING_PLAYING_STATUS, strings.nothing_playing);
    assert_eq!(SPOTIFY_NOT_CONNECTED_STATUS, strings.spotify_not_connected);
    #[cfg(feature = "streaming")]
    assert_eq!(SPOTIFY_PARKED_STATUS, strings.spotify_parked);
  }

  #[test]
  fn collection_contexts_follow_the_language_without_replacing_spotify_descriptions() {
    for strings in [
      &crate::core::i18n::EN,
      &crate::core::i18n::ZH_HANS,
      &crate::core::i18n::ZH_HANT,
    ] {
      let uri = "spotify:user:me:collection";
      assert_eq!(
        context_display_name(uri, None, &[], "", &[], strings),
        Some(strings.sidebar.liked_songs.to_string())
      );
      let described = (uri.to_string(), "{name} 中文".to_string());
      assert_eq!(
        context_display_name(uri, Some(&described), &[], "", &[], strings),
        Some("{name} 中文".to_string())
      );
    }
  }

  #[test]
  fn context_display_name_prefers_spotifys_description_for_the_same_uri() {
    let described = ("spotify:playlist:p1".to_string(), "Daily Mix 1".to_string());
    let playlists = [crate::core::test_helpers::playlist_info(
      "p1", "Road", "me", false,
    )];
    assert_eq!(
      context_display_name(
        "spotify:playlist:p1",
        Some(&described),
        &playlists,
        "",
        &[],
        &crate::core::i18n::EN
      ),
      Some("Daily Mix 1".to_string())
    );
  }

  #[test]
  fn a_description_of_another_context_is_ignored() {
    let described = ("spotify:playlist:other".to_string(), "Old".to_string());
    let playlists = [crate::core::test_helpers::playlist_info(
      "p1", "Road", "me", false,
    )];
    assert_eq!(
      context_display_name(
        "spotify:playlist:p1",
        Some(&described),
        &playlists,
        "",
        &[],
        &crate::core::i18n::EN
      ),
      Some("Road".to_string())
    );
  }

  #[test]
  fn the_fallbacks_name_the_album_liked_songs_and_the_context_artist() {
    let artists = [
      ("spotify:artist:a".to_string(), "First".to_string()),
      ("spotify:artist:x".to_string(), "Second".to_string()),
    ];
    let name =
      |uri| context_display_name(uri, None, &[], "Album", &artists, &crate::core::i18n::EN);
    assert_eq!(name("spotify:album:a"), Some("Album".to_string()));
    assert_eq!(
      name("spotify:user:me:collection"),
      Some("Liked Songs".to_string())
    );
    assert_eq!(name("spotify:artist:x"), Some("Second".to_string()));
    assert_eq!(
      name("spotify:artist:z"),
      None,
      "an uncredited context artist"
    );
  }

  #[test]
  fn an_unknown_context_kind_has_no_name() {
    assert_eq!(
      context_display_name(
        "spotify:show:s",
        None,
        &[],
        "Album",
        &[],
        &crate::core::i18n::EN
      ),
      None
    );
    assert_eq!(
      context_display_name(
        "spotify:playlist:p9",
        None,
        &[],
        "",
        &[],
        &crate::core::i18n::EN
      ),
      None
    );
  }

  #[test]
  fn a_failed_pause_reveals_the_play_confirmed_while_pause_was_pending() {
    use crate::core::action::Action;

    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut phone = make_external_context();
    phone.is_playing = false;
    app.set_polled_playback(phone, Instant::now());
    app.apply(Action::Play);
    let Ok(IoEvent::SpotifyControl(play)) = rx.try_recv() else {
      panic!("expected play");
    };
    app.apply(Action::Pause);
    let Ok(IoEvent::SpotifyControl(pause)) = rx.try_recv() else {
      panic!("expected pause");
    };

    app.apply_spotify_control_result(&play);
    app.finish_spotify_control(&play);
    assert!(app.command_poll_at().is_some());
    assert!(app.spotify_control_is_current(&pause));
    assert_eq!(
      app.spotify_control_state(SpotifyControl::Playing),
      Some(false)
    );

    app.finish_spotify_control(&pause);
    assert_eq!(
      app.spotify_control_state(SpotifyControl::Playing),
      Some(true)
    );
    app.apply(Action::Pause);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(request))
      if request.control == SpotifyControl::Playing && !request.enabled));
  }

  #[test]
  fn an_older_shuffle_success_cannot_overwrite_a_newer_confirmed_preference() {
    use crate::core::action::Action;

    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.set_polled_playback(make_external_context(), Instant::now());
    app.apply(Action::SetShuffle(true));
    let Ok(IoEvent::SpotifyControl(on)) = rx.try_recv() else {
      panic!("expected shuffle on");
    };
    app.apply(Action::SetShuffle(false));
    let Ok(IoEvent::SpotifyControl(off)) = rx.try_recv() else {
      panic!("expected shuffle off");
    };

    app.apply_spotify_control_result(&off);
    app.finish_spotify_control(&off);
    app.apply_spotify_control_result(&on);

    assert_eq!(
      app.spotify_control_state(SpotifyControl::Shuffle),
      Some(false)
    );
    assert!(!app.runtime_state.shuffle_enabled);
    assert_eq!(app.pending_state_save_patch.shuffle_enabled, Some(false));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_empty_poll_after_a_handoff_forgets_the_phone_that_left() {
    let mut app = App {
      current_playback_context: Some(make_external_context()),
      ..Default::default()
    };
    app.mark_native_handed_off();

    app.clear_idle_spotify_playback();

    assert_eq!(app.cached_playback_device_id(), None);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn an_empty_poll_keeps_the_parked_native_context() {
    let (mut app, _rx, _recovery_rx) = parked_native_app();

    app.clear_idle_spotify_playback();

    assert_eq!(app.cached_playback_device_id(), Some("spotatui"));
    assert!(app.native_parked_owns_context());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_bare_resume_rebuilds_the_parked_backend_only_while_its_device_holds_the_playback() {
    let (mut app, rx, mut recovery_rx) = parked_native_app();
    app.toggle_playback();
    assert!(rx.try_recv().is_err());
    assert!(recovery_rx
      .try_recv()
      .is_ok_and(|request| request.reacquire));
    assert!(app
      .native_playback_recovery
      .as_ref()
      .is_some_and(|snapshot| snapshot.desired_playing));
    app.toggle_playback();
    assert!(recovery_rx.try_recv().is_err());

    // A phone holds the playback: the Web API route of today.
    let (mut app, rx, mut recovery_rx) = parked_native_app();
    app.current_playback_context = Some(make_external_context());
    app.is_streaming_active = false;
    app.toggle_playback();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(request))
      if request.control == SpotifyControl::Playing && !request.enabled));
    assert!(recovery_rx.try_recv().is_err());

    // Nothing is known to resume: no rebuild.
    let (mut app, rx, mut recovery_rx) = parked_native_app();
    app.current_playback_context = None;
    app.native_playback_recovery = None;
    app.is_streaming_active = false;
    app.toggle_playback();
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::StartPlayback(None, None, None))
    ));
    assert!(recovery_rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn pause_disarms_an_idle_resume_converted_to_a_parked_restore() {
    use crate::core::action::Action;

    for installed in [false, true] {
      let (mut app, rx, mut recovery_rx) = parked_native_app();
      let mut phone = make_external_context();
      phone.is_playing = false;
      app.set_polled_playback(phone, Instant::now());
      app.apply(Action::Play);
      assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(_))));
      app.clear_idle_spotify_playback();
      assert!(recovery_rx
        .try_recv()
        .is_ok_and(|request| request.reacquire));
      let generation = app.native_playback_restore_generation();
      assert!(
        app
          .native_playback_recovery
          .as_ref()
          .unwrap()
          .desired_playing
      );
      if installed {
        assert!(app.accept_rebuilt_native_backend());
      }
      app.apply(Action::Pause);
      assert!(
        !app
          .native_playback_recovery
          .as_ref()
          .unwrap()
          .desired_playing
      );
      assert_ne!(app.native_playback_restore_generation(), generation);
      assert!(rx.try_recv().is_err());
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_bare_resume_during_the_rebuild_keeps_an_explicit_parked_start() {
    let (mut app, rx, mut recovery_rx) = parked_native_app();
    app.native_backend_pending = true;
    app.park_start_playback(
      Some("spotify:playlist:explicit".to_string()),
      None,
      None,
      None,
    );

    app.toggle_playback();

    assert_eq!(
      app
        .pending_start_playback
        .as_ref()
        .and_then(|pending| pending.context_uri.as_deref()),
      Some("spotify:playlist:explicit")
    );
    assert!(recovery_rx.try_recv().is_err());
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_play_press_during_the_rebuild_asks_the_restore_to_play() {
    let (mut app, rx, mut recovery_rx) = parked_native_app();
    app.native_backend_pending = true;

    app.toggle_playback();

    assert!(app
      .native_playback_recovery
      .as_ref()
      .is_some_and(|snapshot| snapshot.desired_playing));
    // Cleanup requeues only for a parked start, so the resume must be parked.
    assert!(app.pending_start_playback.is_some());
    assert!(recovery_rx.try_recv().is_err());
    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some("Reconnecting native streaming…"));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_queue_add_is_refused_while_the_parked_device_held_the_playback() {
    let (mut app, rx, _recovery_rx) = parked_native_app();
    app.claim_decoded_sink(Source::YouTube);

    let _ = app.apply(crate::core::action::Action::AddToQueue(
      "spotify:track:x".to_string(),
    ));

    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some(SPOTIFY_PARKED_STATUS));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_phone_stays_bound_during_a_rebuild_even_if_it_shares_our_device_name() {
    let (mut app, rx, _recovery_rx) = parked_native_app();
    app.native_parked = false;
    let mut phone = make_external_context();
    phone.device.name = app.user_config.behavior.streaming_device_name.clone();
    assert_ne!(app.native_device_id, phone.device.id);
    app.runtime_state.spotify_device_id = phone.device.id.clone();

    app.force_native_streaming_recovery(true);
    assert!(app.native_backend_pending && app.native_device_id.is_none());
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
    app.set_polled_playback(phone, Instant::now());
    assert_eq!(app.playback_owner(), PlaybackOwner::Spotify);
    let snapshot = crate::core::plugin_api::playback_state(&app).unwrap();
    assert!(snapshot.is_playing && !snapshot.shuffle);

    app.toggle_playback();
    app.shuffle();

    for (control, enabled) in [
      (SpotifyControl::Playing, false),
      (SpotifyControl::Shuffle, true),
    ] {
      assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifyControl(request))
        if request.device_id() == Some("external") && request.control == control
          && request.enabled == enabled && app.spotify_control_is_current(&request)));
    }
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn the_old_device_id_stays_local_only_while_its_recovery_snapshot_survives() {
    let (mut app, _rx, _recovery_rx) = parked_native_app();
    app.native_parked = false;
    let mut old_device = make_external_context();
    old_device.device.id = app.native_device_id.clone();
    app.force_native_streaming_recovery(true);
    app.set_polled_playback(old_device, Instant::now());

    assert!(app.spotify_control_context().is_none());
    app.clear_native_playback_recovery();
    assert!(app.spotify_control_context().is_some());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_late_phone_pause_preserves_a_newer_play() {
    use crate::core::{action::Action, test_helpers::playing_with_art};

    let plays: [fn(&mut App); 5] = [
      |app| app.set_native_playback_intent(true),
      |app| app.park_start_playback(None, None, None, None),
      |app| app.park_start_playback(Some("spotify:playlist:new".into()), None, None, None),
      App::resume_native_playback,
      |app| {
        app.apply(Action::Play);
      },
    ];
    for play in plays {
      let (mut app, rx, _recovery_rx) = parked_native_app();
      app.set_native_playback_intent(true);
      app.set_polled_playback(
        playing_with_art("0000000000000000000002", ""),
        Instant::now(),
      );
      app.apply(Action::Pause);
      let Ok(IoEvent::SpotifyControl(pause)) = rx.try_recv() else {
        panic!("expected a phone pause");
      };

      play(&mut app);
      let generation = app.native_playback_restore_generation();
      let start = app.pending_start_playback.clone();
      app.native_load_watchdog = Some(Instant::now());
      app.apply_spotify_control_result(&pause);

      assert_eq!(app.native_playback_intent(), Some(true));
      assert_eq!(app.native_playback_restore_generation(), generation);
      assert_eq!(app.pending_start_playback, start);
      assert!(app.native_load_watchdog.is_some());
    }
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn only_a_playing_foreign_device_is_playing_elsewhere() {
    let (mut app, _rx, _recovery_rx) = parked_native_app();
    assert!(!app.spotify_playing_elsewhere());

    app.current_playback_context = Some(make_external_context());
    assert!(app.spotify_playing_elsewhere());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn queueing_a_spotify_track_over_the_parked_device_uses_the_native_queue() {
    let (mut app, rx, _recovery_rx) = parked_native_app();

    app.add_track_to_native_queue(queue_track(Some("spotify:track:x"), "X"));

    assert_eq!(app.native_queue.len(), 1);
    assert!(rx.try_recv().is_err());
    app.current_playback_context = Some(make_external_context());
    assert!(app.spotify_external_device_active());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn spotify_queue_slot_shadows_decoded_activity_checks() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    assert!(!app.active_decoded_source());
    assert!(app.active_source_position_ms().is_none());
    assert_eq!(app.playback_owner(), PlaybackOwner::Queue);
  }

  #[cfg(all(feature = "streaming", feature = "audio-decode"))]
  #[test]
  fn spotify_queue_slot_shadows_decoded_player_lookup() {
    use crate::infra::queue::QueueNowPlaying;
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    assert!(app.active_decoded_player().is_none());
  }

  #[test]
  fn playing_item_follows_the_owner() {
    let slot = queue_track(Some("spotify:track:queued"), "Queued");
    let cached = PlayableItem::Track(full_track("0000000000000000000001", "Cached"));

    assert!(matches!(
      resolve_playing_item(PlaybackOwner::Decoded, None, false, Some(&cached)),
      PlayingItem::NotSpotify
    ));
    assert!(matches!(
      resolve_playing_item(PlaybackOwner::Queue, Some(&slot), false, Some(&cached)),
      PlayingItem::NotSpotify
    ));
    assert!(matches!(
      resolve_playing_item(PlaybackOwner::Queue, Some(&slot), true, Some(&cached)),
      PlayingItem::QueuedSpotify(track) if track.name == "Queued"
    ));
    assert!(matches!(
      resolve_playing_item(PlaybackOwner::Spotify, None, false, Some(&cached)),
      PlayingItem::Spotify(PlayableItem::Track(track)) if track.name == "Cached"
    ));
    assert!(matches!(
      resolve_playing_item(PlaybackOwner::NativeSpotify, None, false, None),
      PlayingItem::Nothing
    ));
    assert!(matches!(
      resolve_playing_item(PlaybackOwner::None, None, false, Some(&cached)),
      PlayingItem::Nothing
    ));
  }

  /// A session playing a Spotify track on another device.
  fn spotify_track_playing() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (mut app, rx) = session_free_app();
    app.spotify_connected = true;
    app.current_playback_context = Some(CurrentPlaybackContext {
      item: Some(PlayableItem::Track(full_track(
        "0000000000000000000001",
        "Playing",
      ))),
      ..make_external_context()
    });
    (app, rx)
  }

  const PLAYING_ID: Option<&str> = Some("0000000000000000000001");

  #[test]
  fn the_now_playing_panel_opens_at_startup_only_when_configured() {
    let (mut app, rx) = spotify_track_playing();
    app.open_now_playing_panel_on_startup();
    assert!(!app.view.now_playing_panel, "closed by default");

    app.user_config.behavior.now_playing_panel_on_startup = true;
    app.open_now_playing_panel_on_startup();
    assert!(app.view.now_playing_panel);
    app.follow_up_next(PLAYING_ID);
    assert!(
      matches!(rx.try_recv(), Ok(IoEvent::GetQueue)),
      "up next loads as when Enter opens the panel"
    );
  }

  #[test]
  fn a_requested_up_next_fetches_the_spotify_queue_once() {
    let (mut app, rx) = spotify_track_playing();
    app.view.now_playing_panel = true;

    app.request_up_next();
    app.follow_up_next(PLAYING_ID);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQueue)));

    app.follow_up_next(PLAYING_ID);
    assert!(rx.try_recv().is_err(), "nothing was requested again");
  }

  #[test]
  fn up_next_fetches_nothing_unless_it_was_requested() {
    let (mut app, rx) = spotify_track_playing();
    app.view.now_playing_panel = true;

    app.follow_up_next(PLAYING_ID);

    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn up_next_waits_for_a_session_and_a_spotify_item() {
    let (mut app, rx) = spotify_track_playing();
    let context = app.current_playback_context.take();
    app.view.now_playing_panel = true;
    app.request_up_next();

    app.follow_up_next(PLAYING_ID);
    assert!(rx.try_recv().is_err(), "no context names the item yet");

    app.current_playback_context = context;
    app.spotify_connected = false;
    app.follow_up_next(PLAYING_ID);
    assert!(rx.try_recv().is_err(), "no session");

    app.spotify_connected = true;
    app.follow_up_next(PLAYING_ID);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQueue)));
  }

  #[test]
  fn up_next_waits_while_the_cached_context_names_the_previous_item() {
    let (mut app, rx) = spotify_track_playing();
    app.view.now_playing_panel = true;
    app.request_up_next();

    app.follow_up_next(Some("0000000000000000000002"));
    assert!(
      rx.try_recv().is_err(),
      "a fetch now would answer for the old item"
    );

    app.follow_up_next(PLAYING_ID);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQueue)));
  }

  #[test]
  fn a_closed_panel_drops_a_requested_up_next() {
    let (mut app, rx) = spotify_track_playing();
    app.request_up_next();
    app.follow_up_next(PLAYING_ID);

    app.view.now_playing_panel = true;
    app.follow_up_next(PLAYING_ID);

    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn playback_owner_is_none_without_a_session() {
    let (app, _rx) = session_free_app();

    assert_eq!(app.playback_owner(), PlaybackOwner::None);
  }

  #[test]
  fn playback_owner_is_spotify_with_a_session_and_no_player() {
    assert_eq!(make_app_simple().playback_owner(), PlaybackOwner::Spotify);
  }

  #[test]
  fn dispatch_spotify_fallback_reports_nothing_playing_without_a_session() {
    let (mut app, rx) = session_free_app();

    app.dispatch_spotify_fallback(IoEvent::NextTrack);

    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message.as_deref(), Some(NOTHING_PLAYING_STATUS));
  }

  #[test]
  fn dispatch_spotify_fallback_dispatches_with_a_session() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));

    app.dispatch_spotify_fallback(IoEvent::NextTrack);

    assert!(matches!(rx.try_recv(), Ok(IoEvent::NextTrack)));
  }

  #[test]
  fn only_the_queue_and_a_decoded_source_own_the_local_sink() {
    assert!(PlaybackOwner::Queue.owns_local_sink());
    assert!(PlaybackOwner::Decoded.owns_local_sink());
    assert!(!PlaybackOwner::NativeSpotify.owns_local_sink());
    assert!(!PlaybackOwner::Spotify.owns_local_sink());
    assert!(!PlaybackOwner::None.owns_local_sink());
  }

  #[test]
  fn a_claimed_decoded_sink_owns_playback_without_a_session() {
    let mut app = make_app_simple();
    app.claim_decoded_sink(Source::YouTube);

    assert!(app.active_decoded_source());
    assert!(app.decoded_sink_claimed());
    assert_eq!(app.playback_owner(), PlaybackOwner::Decoded);
    assert!(!app.active_queueable_decoded_source());
    assert!(app.active_source_position_ms().is_none());
  }

  #[test]
  fn a_native_queue_change_moves_the_queue_revision_once() {
    let mut app = make_app_simple();
    app.note_display_changes();
    let rev = app.display_revisions().get(DisplayDomain::Queue);

    app.native_queue.push(TrackInfo::from(&full_track(
      "0000000000000000000001",
      "Queued",
    )));
    app.note_display_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Queue), rev + 1);
    app.note_display_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Queue), rev + 1);
  }

  #[test]
  fn a_position_change_alone_leaves_the_playback_revision() {
    let mut app = make_app_simple();
    app.is_streaming_active = true;
    app.last_track_id = Some("track".to_string());
    app.native_track_info = Some(NativeTrackInfo {
      name: "Track".to_string(),
      ..Default::default()
    });
    app.native_is_playing = Some(true);
    app.runtime_state.volume_percent = 40;
    app.note_display_changes();
    let seen = app.display_revisions().get(DisplayDomain::Playback);

    app.song_progress_ms = 30_000;
    app.note_display_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Playback), seen);

    app.native_is_playing = Some(false);
    app.note_display_changes();
    app.runtime_state.volume_percent = 20;
    app.note_display_changes();
    app.liked_song_ids_set.insert("track".to_string());
    app.note_display_changes();
    assert_eq!(
      app.display_revisions().get(DisplayDomain::Playback),
      seen + 3
    );
  }
  #[test]
  fn releasing_the_claim_hands_the_sink_back_to_spotify() {
    let mut app = make_app_simple();
    app.claim_decoded_sink(Source::YouTube);
    app.release_decoded_sink_claim();

    assert!(!app.active_decoded_source());
    assert_eq!(app.playback_owner(), PlaybackOwner::Spotify);
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn a_spotify_queue_slot_shadows_the_claim() {
    use crate::infra::queue::QueueNowPlaying;
    let mut app = make_app_simple();
    app.claim_decoded_sink(Source::YouTube);
    app.queue_now = Some(QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    assert!(!app.active_decoded_source());
    assert_eq!(app.playback_owner(), PlaybackOwner::Queue);
  }

  #[test]
  fn a_decoded_owner_drives_neither_native_predicate() {
    let mut app = make_app_simple();
    assert!(app.native_should_drive());
    assert!(app.native_context_should_drive());

    #[cfg(feature = "streaming")]
    {
      app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Spotify {
        track: queue_track(Some("spotify:track:queued"), "Queued"),
      });
      assert!(app.native_should_drive(), "librespot plays the slot");
      assert!(!app.native_context_should_drive());
      app.queue_now = None;
    }

    app.claim_decoded_sink(Source::Qobuz);
    assert!(!app.native_should_drive());
    assert!(!app.native_context_should_drive());
  }
}

#[cfg(all(test, feature = "soloist"))]
mod soloist_tests {
  use super::*;
  use crate::core::app::test_support::*;
  use crate::infra::soloist::protocol::{Event, PlaybackState, PositionAnchor, Repeat, Status};
  use crate::infra::soloist::SoloistLink;

  const SOLOIST_ID: &str = "soloist-device";

  fn app_with_soloist() -> (App, Arc<SoloistLink>) {
    let mut app = make_app_simple();
    let (link, _rx) = SoloistLink::test_pair(SOLOIST_ID);
    app.install_soloist_link(link.clone());
    (app, link)
  }

  fn soloist_context() -> rspotify::model::CurrentPlaybackContext {
    let mut context = make_external_context();
    context.device.id = Some(SOLOIST_ID.to_string());
    context.device.name = "spotatui".to_string();
    context.is_playing = false;
    context
  }

  fn playing_state() -> Event {
    Event::State(Box::new(PlaybackState {
      status: Status::Playing,
      item_uri: Some("spotify:track:x".to_string()),
      item_is_episode: false,
      context_uri: None,
      position: Some(PositionAnchor {
        position_ms: 5_000,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
        speed: 1.0,
      }),
      volume: Some(30),
      is_active: true,
      shuffle: true,
      repeat: Repeat::Track,
    }))
  }

  #[test]
  fn soloist_targets_matches_by_id_not_name() {
    assert!(soloist_targets(false, Some(SOLOIST_ID), SOLOIST_ID));
    assert!(!soloist_targets(true, Some("phone"), SOLOIST_ID));
    assert!(soloist_targets(true, None, SOLOIST_ID));
    assert!(!soloist_targets(false, None, SOLOIST_ID));
  }

  #[test]
  fn soloist_is_the_target_when_no_device_is_active() {
    let (mut app, link) = app_with_soloist();
    assert!(!app.soloist_is_target(), "not logged in yet");
    app.apply_soloist_event(
      &link,
      &Event::Auth {
        logged_in: true,
        is_active: false,
      },
    );
    assert!(app.soloist_is_target());
    app.current_playback_context = Some(make_external_context());
    assert!(!app.soloist_is_target(), "another device plays");
  }

  #[test]
  fn overlay_writes_the_websocket_state_onto_soloists_context() {
    let (mut app, link) = app_with_soloist();
    app.current_playback_context = Some(soloist_context());
    app.apply_soloist_event(&link, &playing_state());

    let context = app.current_playback_context.as_ref().unwrap();
    assert!(context.is_playing);
    assert!(context.shuffle_state);
    assert_eq!(context.repeat_state, rspotify::model::RepeatState::Track);
    assert_eq!(context.device.volume_percent, Some(30));
    assert!(context.progress.unwrap().num_milliseconds() >= 5_000);
    assert!(app.song_progress_ms >= 5_000);
  }

  #[test]
  fn overlay_ignores_another_device() {
    let (mut app, link) = app_with_soloist();
    app.current_playback_context = Some(make_external_context());
    app.apply_soloist_event(&link, &playing_state());

    let context = app.current_playback_context.as_ref().unwrap();
    assert!(!context.shuffle_state);
    assert_eq!(context.device.volume_percent, Some(50));
  }

  #[test]
  fn poll_overlay_keeps_websocket_state_over_a_lagging_cluster() {
    let (mut app, link) = app_with_soloist();
    app.current_playback_context = Some(soloist_context());
    app.apply_soloist_event(&link, &playing_state());

    app.current_playback_context = Some(soloist_context());
    app.overlay_soloist_snapshot(SoloistSnapshotSource::Poll {
      suppress_progress: false,
    });
    let polled = app.current_playback_context.as_ref().unwrap();
    assert!(polled.is_playing);
    assert_eq!(polled.device.volume_percent, Some(30));
  }

  #[test]
  fn a_poll_during_a_soloist_seek_preserves_live_controls_without_resyncing_position() {
    let (mut app, link) = app_with_soloist();
    let (tx, rx) = channel();
    app.io_tx = Some(tx);
    let mut polled = playing_track_context(full_track("x", "Track"));
    polled.device.id = Some(SOLOIST_ID.to_string());
    polled.is_playing = false;
    polled.progress = Some(chrono::Duration::milliseconds(10_000));
    app.current_playback_context = Some(polled.clone());
    let Event::State(mut playing) = playing_state() else {
      unreachable!();
    };
    playing.position.as_mut().unwrap().speed = 0.0;
    app.apply_soloist_event(&link, &Event::State(playing));

    app.seek_to(60_000);
    let Ok(IoEvent::SpotifySeek(request)) = rx.try_recv() else {
      panic!("expected a seek on the Soloist track");
    };
    let anchor = app.instant_since_last_current_playback_poll;
    let now = Instant::now();
    let stale_request_at = now - Duration::from_secs(1);
    let applied_at = now - Duration::from_millis(600);
    let requested_during_settle = applied_at + Duration::from_millis(100);
    let received_during_settle = applied_at + Duration::from_millis(200);
    for (applied_at, requested_at, received_at) in [
      (None, stale_request_at, now),
      (Some(applied_at), stale_request_at, now),
      (
        Some(applied_at),
        requested_during_settle,
        received_during_settle,
      ),
    ] {
      if let Some(applied_at) = applied_at {
        app.finish_spotify_seek(&request, Some(applied_at));
      }
      app.apply_playback_poll(polled.clone(), requested_at, received_at, None);
      let context = app.current_playback_context.as_ref().unwrap();
      assert!(context.is_playing);
      assert!(context.shuffle_state);
      assert_eq!(context.repeat_state, rspotify::model::RepeatState::Track);
      assert_eq!(context.device.volume_percent, Some(30));
      assert_eq!(context.progress.unwrap().num_milliseconds(), 10_000);
      assert_eq!(app.song_progress_ms, 60_000);
      assert_eq!(app.instant_since_last_current_playback_poll, anchor);
      assert!(app.polled_progress_at.is_none());
      assert!(app.track_end_progress_at.is_none());
    }

    app.apply_playback_poll(polled, now, now, None);
    assert_eq!(app.song_progress_ms, 5_000);
    assert!(app.polled_progress_at.is_some());
  }

  #[test]
  fn a_new_soloist_track_keeps_its_position_off_the_old_item() {
    let (mut app, link) = app_with_soloist();
    let soloist_track_context = |id: &str| {
      let mut context = playing_track_context(full_track(id, id));
      context.device.id = Some(SOLOIST_ID.to_string());
      context.progress = Some(chrono::Duration::milliseconds(170_000));
      context
    };
    app.current_playback_context = Some(soloist_track_context("oldtrack"));
    app.song_progress_ms = 179_000;

    app.apply_soloist_event(
      &link,
      &Event::Track {
        uri: Some("spotify:track:newtrack".to_string()),
        is_episode: false,
      },
    );
    app.apply_soloist_event(
      &link,
      &Event::Position(PositionAnchor {
        position_ms: 0,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
        speed: 1.0,
      }),
    );

    let context = app.current_playback_context.as_ref().unwrap();
    assert_eq!(context.progress.unwrap().num_milliseconds(), 170_000);
    assert_eq!(app.song_progress_ms, 179_000, "the clock went back");

    let mut lagging = soloist_track_context("oldtrack");
    lagging.progress = Some(chrono::Duration::milliseconds(178_000));
    app.current_playback_context = Some(lagging);
    app.overlay_soloist_snapshot(SoloistSnapshotSource::Poll {
      suppress_progress: false,
    });
    assert_eq!(
      app.song_progress_ms, 178_000,
      "a lagging poll keeps its own progress"
    );

    app.current_playback_context = Some(soloist_track_context("newtrack"));
    app.overlay_soloist_snapshot(SoloistSnapshotSource::Poll {
      suppress_progress: false,
    });
    assert!(
      app.song_progress_ms < 5_000,
      "the poll did not resync the clock"
    );
  }

  #[test]
  fn a_poll_before_the_new_tracks_position_keeps_the_api_progress() {
    let (mut app, link) = app_with_soloist();
    let (tx, rx) = channel();
    app.io_tx = Some(tx);
    app.current_playback_context = Some(soloist_context());
    app.apply_soloist_event(&link, &playing_state());
    app.apply_soloist_event(
      &link,
      &Event::Track {
        uri: Some("spotify:track:newtrack".to_string()),
        is_episode: false,
      },
    );

    let mut polled = playing_track_context(full_track("newtrack", "New"));
    polled.device.id = Some(SOLOIST_ID.to_string());
    polled.progress = Some(chrono::Duration::milliseconds(2_000));
    app.current_playback_context = Some(polled);
    app.overlay_soloist_snapshot(SoloistSnapshotSource::Poll {
      suppress_progress: false,
    });
    assert_eq!(app.song_progress_ms, 2_000);

    app.song_progress_ms = 9_000;
    app.apply_soloist_event(&link, &Event::Playback(Status::Playing));
    assert_eq!(app.song_progress_ms, 9_000, "an event rewound the clock");

    app.seek_to(60_000);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::SpotifySeek(_))));
    let anchor = app.instant_since_last_current_playback_poll;
    let now = Instant::now();
    let polled = app
      .current_playback_context
      .clone()
      .expect("Soloist context");
    app.apply_playback_poll(polled, now, now, None);
    assert_eq!(app.song_progress_ms, 60_000, "a poll undid the seek");
    assert_eq!(app.instant_since_last_current_playback_poll, anchor);

    let Event::State(mut cached) = playing_state() else {
      unreachable!()
    };
    cached.item_uri = Some("spotify:track:newtrack".to_string());
    app.apply_soloist_event(&link, &Event::State(cached));
    assert_eq!(app.song_progress_ms, 60_000, "an event undid the seek");
    assert_eq!(app.instant_since_last_current_playback_poll, anchor);
    assert!(app.polled_progress_at.is_none());
  }
}
