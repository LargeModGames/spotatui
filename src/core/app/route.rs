use super::*;

pub(super) const DEFAULT_ROUTE: Route = Route {
  id: RouteId::Home,
  active_block: ActiveBlock::Empty,
  hovered_block: ActiveBlock::Library,
};

#[derive(PartialEq, Debug, Default)]
pub enum SearchResultBlock {
  AlbumSearch,
  SongSearch,
  ArtistSearch,
  PlaylistSearch,
  ShowSearch,
  /// The video list of a YouTube search.
  VideoSearch,
  #[default]
  Empty,
}

#[derive(PartialEq, Debug, Clone)]
pub enum ArtistBlock {
  TopTracks,
  Albums,
  RelatedArtists,
  Empty,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DialogContext {
  PlaylistWindow,
  PlaylistSearch,
  AddTrackToPlaylistPicker,
  RemoveTrackFromPlaylistConfirm,
  PersistKeybindingFallback,
  /// Confirm deleting a local YouTube playlist (sidebar `D` under the
  /// YouTube source).
  YouTubePlaylistWindow,
  /// Pick the source a highlighted playlist is mirrored onto.
  PlaylistSyncPicker,
  /// Confirm removing the highlighted playlist-sync link (`D` on the sync screen).
  RemovePlaylistSyncLinkConfirm,
  /// The question before the YouTube Music sign-in, then the wait for the browser.
  YouTubeMusicSignIn,
  /// Pick a channel of the YouTube Music sign-in, or sign out.
  #[allow(dead_code)]
  YouTubeMusicAccount,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ActiveBlock {
  Analysis,
  PlayBar,
  AlbumTracks,
  AlbumList,
  ArtistBlock,
  Empty,
  Error,
  HelpMenu,
  Home,
  Input,
  Library,
  MyPlaylists,
  Podcasts,
  EpisodeTable,
  RecentlyPlayed,
  SearchResultBlock,
  SelectDevice,
  TrackTable,
  Discover,
  Artists,
  LyricsView,
  CoverArtView,
  #[cfg_attr(not(feature = "youtube-video"), allow(dead_code))]
  Video,
  MiniPlayer,
  Dialog(DialogContext),

  AnnouncementPrompt,
  RecapPrompt,
  CommunityPinPrompt,
  ExitPrompt,
  Settings,
  SortMenu,
  Queue,
  Party,
  CreatePlaylistForm,
  Friends,
  LocalBrowser,
  Stats,
  PlaylistSync,
  /// The AI DJ screen's prompt + transcript.
  #[cfg(feature = "ai-dj")]
  AiDj,
  /// A plugin-registered custom screen (the screen name lives in
  /// [`RouteId::PluginScreen`]; `ActiveBlock` is `Copy` and can't carry it).
  /// Only script effects construct it.
  #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
  PluginScreen,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum SidebarBlock {
  #[default]
  Library,
  Playlists,
}

impl From<SidebarBlock> for ActiveBlock {
  fn from(block: SidebarBlock) -> Self {
    match block {
      SidebarBlock::Library => ActiveBlock::Library,
      SidebarBlock::Playlists => ActiveBlock::MyPlaylists,
    }
  }
}

impl From<ActiveBlock> for SidebarBlock {
  fn from(block: ActiveBlock) -> Self {
    match block {
      ActiveBlock::Library => SidebarBlock::Library,
      ActiveBlock::MyPlaylists => SidebarBlock::Playlists,
      _ => SidebarBlock::Library, // fallback for non-sidebar blocks
    }
  }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[allow(clippy::enum_variant_names)]
pub enum InputContext {
  #[default]
  GlobalSearch,
  SavedTrackSearch,
  PlaylistTrackSearch,
}

#[derive(Clone, PartialEq, Debug)]
pub enum RouteId {
  Analysis,
  AlbumTracks,
  AlbumList,
  Artist,
  LyricsView,
  CoverArtView,
  #[cfg_attr(not(feature = "youtube-video"), allow(dead_code))]
  Video,
  MiniPlayer,
  Error,
  Home,
  RecentlyPlayed,
  Search,
  SelectedDevice,
  TrackTable,
  Discover,
  Artists,
  Podcasts,
  PodcastEpisodes,
  Recommendations,
  Dialog,

  AnnouncementPrompt,
  RecapPrompt,
  CommunityPinPrompt,
  ExitPrompt,
  Settings,
  HelpMenu,
  Queue,
  Party,
  CreatePlaylist,
  Friends,
  /// Only reachable when `local-files` is built in (the sidebar row that opens it
  /// is gated on that feature).
  #[cfg_attr(not(feature = "local-files"), allow(dead_code))]
  LocalBrowser,
  Stats,
  PlaylistSync,
  #[cfg(feature = "ai-dj")]
  AiDj,
  /// A plugin-registered custom screen, keyed by its registered name.
  /// Only script effects construct it.
  #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
  PluginScreen(String),
}

impl RouteId {
  /// Routes that can be shown at startup with no extra context (no album/artist
  /// id, search query, etc.). These are the only routes `startup_route` may
  /// select.
  pub const STARTUP_OPTIONS: &'static [RouteId] = &[
    RouteId::Home,
    RouteId::RecentlyPlayed,
    RouteId::Podcasts,
    RouteId::Discover,
    RouteId::Artists,
    RouteId::AlbumList,
    RouteId::Stats,
  ];

  /// What a startup route needs before its screen opens populated.
  pub(crate) fn startup_requirement(&self, source: Source) -> Requirement {
    match self {
      RouteId::Home | RouteId::Stats => Requirement::None,
      RouteId::Discover if source == Source::YouTubeMusic => {
        Requirement::Capability(Capability::Catalog)
      }
      _ if source == Source::YouTubeMusic => Requirement::Capability(Capability::Library),
      _ => Requirement::SpotifySession,
    }
  }

  /// Parse a `startup_route` config token. Unknown / non-context-free strings
  /// return `None` (the caller logs a warning and falls back to Home).
  pub fn from_config_str(s: &str) -> Option<RouteId> {
    match s.trim().to_ascii_lowercase().as_str() {
      "home" => Some(RouteId::Home),
      "recently_played" | "recent" => Some(RouteId::RecentlyPlayed),
      "podcasts" => Some(RouteId::Podcasts),
      "discover" => Some(RouteId::Discover),
      "artists" | "library" => Some(RouteId::Artists),
      "album_list" | "albums" => Some(RouteId::AlbumList),
      "stats" => Some(RouteId::Stats),
      _ => None,
    }
  }

  /// The config-file token for this route (inverse of `from_config_str`).
  pub fn to_config_str(&self) -> &'static str {
    match self {
      RouteId::Home => "home",
      RouteId::RecentlyPlayed => "recently_played",
      RouteId::Podcasts => "podcasts",
      RouteId::Discover => "discover",
      RouteId::Artists => "artists",
      RouteId::AlbumList => "album_list",
      RouteId::Stats => "stats",
      _ => "home",
    }
  }
}

#[derive(Debug)]
pub struct Route {
  pub id: RouteId,
  pub active_block: ActiveBlock,
  pub hovered_block: ActiveBlock,
}

/// Which panel of the combined Source & Device picker (the `d` screen) has
/// keyboard focus.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum SourceFocus {
  Source,
  #[default]
  Devices,
}

impl App {
  /// Open the combined Source & Device picker. The picker opens immediately so
  /// it is reachable offline or when Local is the active source. Initial focus
  /// is the Source panel unless Spotify is active (devices are Spotify Connect
  /// only), and only Spotify needs a `me/player/devices` fetch: an
  /// unauthenticated or offline session must not surface a spurious error.
  pub(crate) fn open_source_device_picker(&mut self) {
    self.view.source_list_index = Source::picker_sources()
      .iter()
      .position(|s| *s == self.active_source)
      .unwrap_or(0);
    self.view.source_device_focus = if self.active_source == Source::Spotify {
      SourceFocus::Devices
    } else {
      SourceFocus::Source
    };
    self.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
    if self.active_source == Source::Spotify {
      self.dispatch(IoEvent::GetDevices);
    }
  }

  /// Switch the active browse source and mirror + persist the choice so the
  /// selection survives restarts. Clears stale search results from the previous
  /// source and never interrupts playback (routing goes by URI scheme).
  pub fn set_active_source(&mut self, source: Source) {
    if self.active_source != source {
      self.cancel_apple_music_browse();
      self.cancel_youtube_search();
      self.display_revisions.bump(DisplayDomain::Source);
      self.display_revisions.bump(DisplayDomain::Party);
      self.view.playlist_scroll_offset.set(0);
      self.set_search_results(SearchResult::default());
    }
    self.active_source = source;
    self.runtime_state.active_source = source;
    self.show_library_of_source();
    // The Spotify scope reaches disk when the login succeeds (see
    // `persist_active_source`), so a cancelled login never forces a browser at
    // the next boot.
    if source == Source::Spotify && !self.spotify_connected {
      return;
    }
    self.persist_active_source();
  }

  /// Whether the active browse scope and the session can serve a row or key.
  pub(crate) fn availability(&self, requirement: Requirement) -> Availability {
    availability(requirement, self.active_source, self.sessions())
  }

  /// Write the current browse scope to `state.yml`.
  pub(crate) fn persist_active_source(&mut self) {
    if let Err(e) = self.save_runtime_state(
      &crate::core::state::PersistedRuntimeState::active_source(self.runtime_state.active_source),
    ) {
      log::warn!("[source] failed to persist active_source: {e}");
    }
  }

  /// Fetch the sidebar data a browse source needs; Spotify's playlists arrive
  /// with the session.
  pub(crate) fn load_source_sidebar(&mut self, source: Source) {
    let event = match source {
      Source::Local => IoEvent::GetLocalPlaylists,
      Source::Subsonic => IoEvent::GetSubsonicPlaylists,
      Source::Radio => IoEvent::GetRadioStations,
      Source::YouTube => IoEvent::GetYouTubePlaylists,
      Source::Qobuz => IoEvent::GetQobuzPlaylists,
      Source::AppleMusic => {
        self.browse_apple_music(crate::infra::apple_music::Browse::Playlists);
        return;
      }
      Source::YouTubeMusic if !self.youtube_music_account().signed_in => return,
      Source::YouTubeMusic => {
        self.dispatch(IoEvent::GetUser);
        self.fetch_mobile_home();
        IoEvent::GetPlaylists
      }
      Source::Spotify => return,
    };
    self.dispatch(event);
  }

  /// Starts the in-app Spotify login when there is no Spotify session.
  pub(crate) fn begin_spotify_login_if_needed(&mut self) {
    if !self.spotify_connected {
      self.dispatch(IoEvent::BeginSpotifyLogin);
    }
  }

  // The navigation_stack actually only controls the large block to the right of `library` and
  // `playlists`
  pub fn push_navigation_stack(&mut self, next_route_id: RouteId, next_active_block: ActiveBlock) {
    info!("navigating to {:?}", next_route_id);
    if !self
      .navigation_stack
      .last()
      .map(|last_route| last_route.id == next_route_id)
      .unwrap_or(false)
    {
      self.navigation_stack.push(Route {
        id: next_route_id,
        active_block: next_active_block,
        hovered_block: next_active_block,
      });
      self.display_revisions.bump(DisplayDomain::Route);
    }
  }

  pub fn pop_navigation_stack(&mut self) -> Option<Route> {
    info!("navigating back");
    if self.navigation_stack.len() == 1 {
      None
    } else {
      let popped = self.navigation_stack.pop();
      self.display_revisions.bump(DisplayDomain::Route);
      // Leaving the error screen dismisses the error. Done here rather than in
      // a key handler so every back path clears it (the escape key, the
      // configurable back key, a script's `Back`), and so a frontend with no
      // back key at all is not the odd one out. Keyed on the frame that was
      // POPPED, not on the new top: pressing `d` from the error page stacks the
      // device picker over it, and coming back must still show the message.
      if popped
        .as_ref()
        .is_some_and(|route| route.id == RouteId::Error)
      {
        self.clear_api_error();
      }
      popped
    }
  }

  /// Remove every frame still serving as the error screen.
  ///
  /// Matched on the id AND the block: a producer that rewrites the current
  /// frame in place could leave a `{ Error, Input }` frame holding text-input
  /// focus, and an id-only match would drop its keystrokes into the global
  /// bindings. No such producer exists today; such a frame no longer draws
  /// the error screen, so leaving it is harmless.
  ///
  /// Both `push_navigation_stack` and the frames below the top are covered:
  /// pushes dedupe only against the top frame, so navigating away and failing
  /// again buries a second error frame that would otherwise resurface later
  /// rendering an unrelated message, or an empty one.
  ///
  /// Cannot empty the stack: the bottom frame is `DEFAULT_ROUTE` (Home) or a
  /// `RouteId::STARTUP_OPTIONS` route, and `Error` is in neither.
  pub(super) fn drop_error_routes(&mut self) {
    self.drop_routes(RouteId::Error, ActiveBlock::Error);
  }

  /// Remove every frame with this id and block, wherever it sits in the stack.
  pub(super) fn drop_routes(&mut self, id: RouteId, block: ActiveBlock) {
    let before = self.navigation_stack.len();
    self
      .navigation_stack
      .retain(|route| !(route.id == id && route.active_block == block));
    if self.navigation_stack.len() != before {
      self.display_revisions.bump(DisplayDomain::Route);
    }
  }

  pub fn navigation_depth(&self) -> usize {
    self.navigation_stack.len()
  }

  pub fn get_current_route(&self) -> &Route {
    // if for some reason there is no route return the default
    self.navigation_stack.last().unwrap_or(&DEFAULT_ROUTE)
  }

  /// True while the YouTube video view is the current route (pauses MilkDrop).
  #[cfg_attr(
    not(any(feature = "youtube-video", feature = "milkdrop")),
    allow(dead_code)
  )]
  pub(crate) fn is_video_route(&self) -> bool {
    self.get_current_route().id == RouteId::Video
  }

  fn get_current_route_mut(&mut self) -> &mut Route {
    self.navigation_stack.last_mut().unwrap()
  }

  pub fn set_current_route_state(
    &mut self,
    active_block: Option<ActiveBlock>,
    hovered_block: Option<ActiveBlock>,
  ) {
    let current_route = self.get_current_route_mut();
    let before = (current_route.active_block, current_route.hovered_block);
    if let Some(active_block) = active_block {
      current_route.active_block = active_block;
    }
    if let Some(hovered_block) = hovered_block {
      current_route.hovered_block = hovered_block;
    }
    if (current_route.active_block, current_route.hovered_block) != before {
      self.display_revisions.bump(DisplayDomain::Route);
    }
  }

  /// Opens the audio analysis screen with the visualizer `V` last picked.
  pub fn get_audio_analysis(&mut self) {
    info!("entering audio analysis view");
    if self.get_current_route().id != RouteId::Analysis {
      self.push_navigation_stack(RouteId::Analysis, ActiveBlock::Analysis);
    }
  }

  /// Open the album page of the item playing now, through the ownership
  /// order (episodes open their show). A queued Spotify track resolves through
  /// the slot; any other owner answers with a status message.
  pub(crate) fn jump_to_album(&mut self) {
    // Build the event under the borrow so only the payload is cloned, never
    // the whole playback context.
    let event = match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => {
        Ok(IoEvent::GetAlbumTracks(Box::new(track.album.clone())))
      }
      PlayingItem::Spotify(PlayableItem::Episode(episode)) => Ok(IoEvent::GetShowEpisodes(
        Box::new(crate::core::plugin_api::ShowInfo::from(&episode.show)),
      )),
      PlayingItem::Spotify(_) => return,
      PlayingItem::QueuedSpotify(track) => {
        album_request(track).ok_or(self.strings().status.app.queued_no_album)
      }
      PlayingItem::NotSpotify => self
        .playing_youtube_music_show()
        .map(|uri| IoEvent::GetShow(uri.to_string()))
        .or_else(|| self.playing_youtube_music_track().and_then(album_request))
        .ok_or(self.strings().status.app.jump_album_spotify),
      PlayingItem::Nothing => Err(self.strings().status.app.nothing_playing),
    };
    match event {
      Ok(event) => self.dispatch(event),
      Err(status) => self.set_status_message(status, 4),
    }
  }

  /// Open the album list of the first artist of the track playing now,
  /// through the ownership order. Episodes have no artist page.
  pub(crate) fn jump_to_artist_album(&mut self) {
    let artist = match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => track
        .artists
        .first()
        .and_then(|artist| {
          artist
            .id
            .as_ref()
            .map(|id| (id.id().to_string(), artist.name.clone()))
        })
        .ok_or(self.strings().status.app.playing_no_artist),
      PlayingItem::Spotify(_) => return,
      PlayingItem::QueuedSpotify(track) => {
        first_artist(track).ok_or(self.strings().status.app.queued_no_artist)
      }
      PlayingItem::NotSpotify => match self.playing_youtube_music_track() {
        Some(track) => first_artist(track).ok_or(self.strings().status.app.playing_no_artist),
        None => Err(self.strings().status.app.jump_artist_spotify),
      },
      PlayingItem::Nothing => Err(self.strings().status.app.nothing_playing),
    };
    match artist {
      Ok((artist_id, artist_name)) => self.get_artist(artist_id, artist_name),
      Err(status) => self.set_status_message(status, 4),
    }
  }

  /// Open the context (album/artist/playlist) that playback runs in, through
  /// the ownership order. The queue slot plays outside any context, so a
  /// queued track answers with a status message. A context with no item (an
  /// ad plays) still opens.
  pub(crate) fn jump_to_context(&mut self) {
    match self.playing_item() {
      PlayingItem::Spotify(_) | PlayingItem::Nothing => {}
      PlayingItem::QueuedSpotify(_) => {
        self.set_status_message(self.strings().status.app.queue_no_context, 4);
        return;
      }
      PlayingItem::NotSpotify => {
        self.jump_to_youtube_music_context();
        return;
      }
    }
    let context = self
      .current_playback_context
      .as_ref()
      .and_then(|playback| playback.context.as_ref())
      .map(|context| (context._type.clone(), account_playlist_id(&context.uri)));
    let Some((context_type, playlist)) = context else {
      self.set_status_message(self.strings().status.app.nothing_playing, 4);
      return;
    };
    match context_type {
      rspotify::model::enums::Type::Album => self.jump_to_album(),
      rspotify::model::enums::Type::Artist => self.jump_to_artist_album(),
      rspotify::model::enums::Type::Playlist => {
        if let Some(playlist_id) = playlist {
          self.open_playlist_tracks(playlist_id, TrackTableContext::MyPlaylists);
        }
      }
      _ => {}
    }
  }

  fn jump_to_youtube_music_context(&mut self) {
    let playing =
      crate::infra::media_metadata::tracking_playback_snapshot(self).filter(|playing| {
        let uri = playing.item_uri.as_deref();
        uri.is_some_and(|uri| uri.starts_with("ytmusic:"))
      });
    let status = &self.strings().status.app;
    match playing.map(|playing| playing.context_uri) {
      Some(Some(uri)) => self.open_youtube_music_context(&uri),
      Some(None) => self.set_status_message(status.queue_no_context, 4),
      None => self.set_status_message(status.jump_context_spotify, 4),
    }
  }

  fn open_youtube_music_context(&mut self, uri: &str) {
    if let Some(playlist_id) = account_playlist_id(uri) {
      self.open_playlist_tracks(playlist_id, TrackTableContext::MyPlaylists);
    } else if uri.starts_with("ytmusic:album:") {
      self.dispatch(IoEvent::GetAlbum(uri.to_string()));
    } else if uri.starts_with("ytmusic:show:") {
      self.dispatch(IoEvent::GetShow(uri.to_string()));
    } else if uri.starts_with("ytmusic:artist:") {
      self.jump_to_artist_album();
    }
  }

  /// Generate a listening recap: the selected period on the Stats screen
  /// when that screen is current, 30 days anywhere else.
  pub(crate) fn generate_recap(&mut self) {
    let period = if self.get_current_route().active_block == ActiveBlock::Stats {
      self.stats_period
    } else {
      RecapPeriod::ThirtyDays
    };
    self.dispatch(IoEvent::GenerateRecap(period));
  }

  /// A recap of the selected Stats period; a frontend with no Stats route asks for it by name.
  pub(crate) fn generate_stats_recap(&mut self) {
    self.dispatch(IoEvent::GenerateRecap(self.stats_period));
  }
}

/// The request for the album page of a track. A track listed from an album page
/// carries no album id of its own; the track lookup finds the album instead.
fn album_request(track: &TrackInfo) -> Option<IoEvent> {
  if let Some(album_id) = &track.album_id {
    return Some(IoEvent::GetAlbum(album_id.clone()));
  }
  let track_id = track.id.as_ref().or(track.uri.as_ref())?;
  Some(IoEvent::GetAlbumForTrack(track_id.clone()))
}

fn first_artist(track: &TrackInfo) -> Option<(String, String)> {
  let artist = track.artist_refs.first()?;
  Some((artist.id.clone()?, artist.name.clone()))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  /// A Spotify session whose cached context names a track with an artist id.
  #[cfg(feature = "streaming")]
  fn app_with_suspended_context() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut track = full_track("0000000000000000000001", "Suspended");
    track.artists[0].id = Some(
      rspotify::model::idtypes::ArtistId::from_id("0OdUWJ0sBjDrqHygGUXeCF")
        .unwrap()
        .into_static(),
    );
    app.current_playback_context = Some(playing_track_context(track));
    (app, rx)
  }

  #[cfg(feature = "streaming")]
  fn queue_spotify_track(app: &mut App, track: TrackInfo) {
    app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Spotify { track });
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn jump_to_album_opens_the_queued_tracks_album_not_the_suspended_one() {
    let (mut app, rx) = app_with_suspended_context();
    let mut track = queue_track(Some("spotify:track:queued"), "Queued");
    track.album_id = Some("queuedalbum".to_string());
    queue_spotify_track(&mut app, track);

    app.jump_to_album();

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetAlbum(id)) if id == "queuedalbum"));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn jump_to_album_reports_a_queued_track_without_an_album_id() {
    let (mut app, rx) = app_with_suspended_context();
    queue_spotify_track(&mut app, queue_track(None, "Queued"));

    app.jump_to_album();

    assert!(rx.try_recv().is_err());
    assert_eq!(
      app.status_message(),
      Some("The queued track has no album ID")
    );
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn jump_to_artist_album_opens_the_queued_tracks_artist() {
    let (mut app, rx) = app_with_suspended_context();
    let mut track = queue_track(Some("spotify:track:queued"), "Queued");
    track.artist_refs = vec![crate::core::plugin_api::ArtistRef {
      id: Some("queuedartist".to_string()),
      name: "Queued Artist".to_string(),
    }];
    queue_spotify_track(&mut app, track);

    app.jump_to_artist_album();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetArtist(id, name, _)) if id == "queuedartist" && name == "Queued Artist"
    ));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn jump_to_context_refuses_the_queue_slot() {
    let (mut app, rx) = app_with_suspended_context();
    queue_spotify_track(
      &mut app,
      queue_track(Some("spotify:track:queued"), "Queued"),
    );

    app.jump_to_context();

    assert!(rx.try_recv().is_err());
    assert_eq!(
      app.status_message(),
      Some("The queue slot has no play context")
    );
  }

  #[test]
  fn jump_to_album_reports_nothing_playing_without_a_session() {
    let (mut app, rx) = session_free_app();

    app.jump_to_album();

    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some(NOTHING_PLAYING_STATUS));
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn jump_to_album_looks_the_album_up_from_a_queued_track_without_an_album_id() {
    let (mut app, rx) = app_with_suspended_context();
    let mut track = queue_track(Some("spotify:track:queued"), "Queued");
    track.id = Some("queuedtrack".to_string());
    queue_spotify_track(&mut app, track);

    app.jump_to_album();

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetAlbumForTrack(id)) if id == "queuedtrack"));
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_playing_youtube_music_song_opens_its_album_and_its_artist() {
    let (mut app, rx) = session_free_app();
    let mut track = queue_track(Some("ytmusic:track:song"), "Song");
    track.album_id = Some("ytmusic:album:album".to_string());
    track.artist_refs = vec![crate::core::plugin_api::ArtistRef {
      id: Some("ytmusic:artist:artist".to_string()),
      name: "Artist".to_string(),
    }];
    crate::core::test_helpers::play_on_youtube_music(&mut app, track);

    app.jump_to_album();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(&*event, IoEvent::GetAlbum(id) if id == "ytmusic:album:album")));

    app.jump_to_artist_album();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(&*event, IoEvent::GetArtist(id, ..) if id == "ytmusic:artist:artist")));
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_playing_youtube_music_episode_opens_its_show() {
    let test = crate::infra::progressive_playback::testing::session_app(&["one"]).await;
    let mut app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_mut().unwrap();
    session.context = Some("ytmusic:show:PLtalk".into());
    session.tracks[0].uri = Some("ytmusic:episode:one".into());
    app.jump_to_album();
    assert!(
      matches!(test.mock.events.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(&*event, IoEvent::GetShow(id) if id == "ytmusic:show:PLtalk"))
    );
  }

  #[test]
  fn jump_to_context_reports_nothing_playing_without_a_context() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.current_playback_context = Some(make_external_context());

    app.jump_to_context();

    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some(NOTHING_PLAYING_STATUS));
  }

  #[test]
  fn a_youtube_music_context_opens_its_playlist_or_its_album() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut sent = |uri: &str| {
      app.open_youtube_music_context(uri);
      match rx.try_recv() {
        Ok(IoEvent::YtMusic(event)) => *event,
        _ => panic!("no request for YouTube Music"),
      }
    };
    let playlist = "ytmusic:playlist:PL1";
    assert!(matches!(sent(playlist), IoEvent::GetPlaylistItems(id, _) if id == playlist));
    let album = "ytmusic:album:MPREb_1";
    assert!(matches!(sent(album), IoEvent::GetAlbum(id) if id == album));
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_queued_youtube_music_track_has_no_context_to_open() {
    use crate::core::test_helpers::{play_on_youtube_music, youtube_music_track};
    let mut app = App::default();
    play_on_youtube_music(&mut app, youtube_music_track("song1", "Song One"));
    app.jump_to_context();
    assert_eq!(
      app.status_message(),
      Some("The queue slot has no play context")
    );
  }

  #[test]
  fn jump_to_context_opens_the_context_when_no_item_plays() {
    use rspotify::model::{context::Context, enums::Type};
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut context = make_external_context();
    context.context = Some(Context {
      uri: "spotify:playlist:37i9dQZF1DX4WYpdgoIcn6".to_string(),
      href: String::new(),
      external_urls: std::collections::HashMap::new(),
      _type: Type::Playlist,
    });
    app.current_playback_context = Some(context);

    app.jump_to_context();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetPlaylistItems(id, _)) if id == "37i9dQZF1DX4WYpdgoIcn6"
    ));
  }

  fn route_rev(app: &App) -> u64 {
    app.display_revisions().get(DisplayDomain::Route)
  }

  #[test]
  fn pushing_a_new_route_bumps_the_route_revision_and_a_repeat_push_does_not() {
    let mut app = make_app_simple();
    let rev = route_rev(&app);

    app.push_navigation_stack(RouteId::Search, ActiveBlock::Input);
    assert_eq!(route_rev(&app), rev + 1);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::Input);
    assert_eq!(route_rev(&app), rev + 1);
  }

  #[test]
  fn popping_a_route_bumps_the_route_revision_and_popping_the_last_does_not() {
    let mut app = make_app_simple();
    app.push_navigation_stack(RouteId::Search, ActiveBlock::Input);
    let rev = route_rev(&app);

    app.pop_navigation_stack();
    assert_eq!(route_rev(&app), rev + 1);
    app.pop_navigation_stack();
    assert_eq!(route_rev(&app), rev + 1);
  }

  #[test]
  fn changing_the_current_route_state_bumps_the_route_revision_once() {
    let mut app = make_app_simple();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Empty));
    let rev = route_rev(&app);

    app.set_current_route_state(Some(ActiveBlock::Library), None);
    assert_eq!(route_rev(&app), rev + 1);
    app.set_current_route_state(Some(ActiveBlock::Library), None);
    assert_eq!(route_rev(&app), rev + 1);
  }

  #[test]
  fn switching_the_browse_source_bumps_the_source_revision_once() {
    let mut app = make_app_simple();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    let rev = app.display_revisions().get(DisplayDomain::Source);

    app.set_active_source(Source::Local);
    assert_eq!(app.display_revisions().get(DisplayDomain::Source), rev + 1);
    app.set_active_source(Source::Local);
    assert_eq!(app.display_revisions().get(DisplayDomain::Source), rev + 1);
  }

  #[test]
  fn switching_the_browse_source_clears_the_previous_sources_search_results() {
    let mut app = make_app_simple();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_search_results(SearchResult {
      query: Some("kygo".into()),
      ..Default::default()
    });
    app.set_active_source(Source::Local);
    assert!(app.search_results().query.is_none());
  }

  #[test]
  fn switching_the_browse_source_clears_stale_search_results() {
    use crate::core::pagination::Paged;
    use crate::core::test_helpers::playlist_info;

    let mut app = make_app_simple();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_active_source(Source::YouTube);
    app.set_search_results(SearchResult {
      query: Some("Kygo Firestone".to_string()),
      playlists: Some(Paged {
        items: vec![playlist_info("p1", "Firestone", "owner", false)],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    assert!(app.search_results().playlists.is_some());

    // Picking the same source leaves existing results intact.
    app.set_active_source(Source::YouTube);
    assert_eq!(
      app.search_results().query.as_deref(),
      Some("Kygo Firestone")
    );

    // Switching to another source clears stale results from the old source.
    app.set_active_source(Source::Spotify);
    assert!(app.search_results().playlists.is_none());
    assert!(app.search_results().query.is_none());
  }
}
