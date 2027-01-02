use super::*;
use std::ops::{Deref, DerefMut};

/// The form of a playlist id in the events: the bare Spotify id, or the full
/// URI of another account provider. `None` for a text that is neither.
pub(crate) fn account_playlist_id(id_or_uri: &str) -> Option<String> {
  if id_or_uri.starts_with("ytmusic:playlist:") {
    return Some(id_or_uri.to_string());
  }
  crate::infra::network::ids::playlist_id(id_or_uri).map(|id| id.id().to_string())
}

/// The URI of an account item. A bare id is Spotify's, and a full URI stays.
pub(crate) fn account_uri(kind: &str, id: &str) -> String {
  if id.contains(':') {
    return id.to_string();
  }
  format!("spotify:{kind}:{id}")
}

/// The kind and the id in the URI of an account provider. `None` for another source.
pub(crate) fn split_account_uri(uri: &str) -> Option<(&str, &str)> {
  let item = uri
    .strip_prefix("spotify:")
    .or_else(|| uri.strip_prefix("ytmusic:"))?;
  item.split_once(':')
}

/// The URI of a YouTube Music URI or link; `None` for any other text.
#[cfg(feature = "youtube-music")]
pub(crate) fn youtube_music_uri(text: &str) -> Option<String> {
  crate::infra::ytmusic::map::uri_of(text)
}

#[cfg(not(feature = "youtube-music"))]
pub(crate) fn youtube_music_uri(_text: &str) -> Option<String> {
  None
}

/// The last part of the URI of an account playlist. `None` for another URI.
pub(crate) fn account_playlist_uri_id(uri: &str) -> Option<&str> {
  match split_account_uri(uri) {
    Some(("playlist", id)) => Some(id),
    _ => None,
  }
}

/// Whether `uri` is a song of an account provider.
pub(crate) fn is_account_song(uri: &str) -> bool {
  matches!(split_account_uri(uri), Some(("track", _)))
}

/// One channel of the YouTube Music sign-in.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct YouTubeMusicChannel {
  /// `None` for the login itself.
  pub id: Option<String>,
  pub name: String,
  pub handle: Option<String>,
  pub image_url: Option<String>,
  pub selected: bool,
}

/// The YouTube Music sign-in for every frontend. It holds no credential.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct YouTubeMusicAccount {
  pub signed_in: bool,
  /// A sign-in runs: its browser window opens or is open.
  pub signing_in: bool,
  pub channels: Vec<YouTubeMusicChannel>,
}

/// What a frontend can ask of the YouTube Music sign-in.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
pub enum YouTubeMusicRequest {
  /// Open the sign-in window.
  SignIn,
  CancelSignIn,
  SignOut,
  /// Act for another channel of the sign-in, by its [`YouTubeMusicChannel::id`].
  UseChannel {
    id: Option<String>,
  },
}

/// Declare [`ParkedLibrary`] and its swap with the live fields of the same names.
macro_rules! account_library {
  (
    app { $($field:ident: $type:ty,)* }
    view { $($cursor:ident: $cursor_type:ty,)* }
  ) => {
    /// The library of the account provider that is not on screen. The live fields
    /// hold the library of [`App::library_source`].
    #[derive(Default)]
    pub(super) struct ParkedLibrary {
      $($field: $type,)*
      $($cursor: $cursor_type,)*
    }

    impl App {
      fn exchange_library(&mut self, parked: &mut ParkedLibrary) {
        $(std::mem::swap(&mut self.$field, &mut parked.$field);)*
        $(std::mem::swap(&mut self.view.$cursor, &mut parked.$cursor);)*
        self.playlist_display_order.take();
      }
    }
  };
}

account_library! {
  app {
    library: Library,
    episode_table_context: EpisodeTableContext,
    selected_show_full: Option<SelectedFullShow>,
    selected_show_simplified: Option<SelectedShow>,
    artists: Vec<ArtistInfo>,
    user: Option<UserInfo>,
    playlists: Option<Paged<PlaylistInfo>>,
    all_playlists: Vec<PlaylistInfo>,
    _playlist_folder_nodes: Option<Vec<PlaylistFolderNode>>,
    playlist_folder_items: Vec<PlaylistFolderItem>,
    current_playlist_folder_id: usize,
    playlist_refresh_generation: u64,
    recently_played: Option<CursorPaged<TrackInfo>>,
    recently_played_reads: u64,
    recently_played_landed: u64,
    saved_tracks_prefetch_generation: u64,
    saved_tracks_prefetch_in_flight: HashSet<u32>,
    saved_table_rows: std::sync::Weak<Vec<TrackInfo>>,
    saved_artists_prefetch_generation: usize,
    saved_artists_prefetch_in_flight: Option<String>,
    pending_artist_selection: Option<usize>,
    discover_shelves: Option<Arc<Vec<DiscoverShelf>>>,
    discover_loading: bool,
    browse_categories: Option<Arc<Vec<BrowseCategory>>>,
    browse_categories_loading: bool,
    browse_page: Option<Arc<BrowsePage>>,
    browse_page_loading: Option<String>,
    browse_page_failed: Option<String>,
    browse_page_generation: u64,
    last_played_context: Option<String>,
    last_played_album: Option<String>,
  }
  view {
    selected_playlist_index: Option<usize>,
    active_playlist_index: Option<usize>,
    album_list_index: usize,
    artists_list_index: usize,
    shows_list_index: usize,
    episode_list_index: usize,
    recently_played_index: usize,
    discover_selected_index: usize,
  }
}

/// The id of the YouTube Music user, and the owner of the playlists that are own.
pub(crate) const YOUTUBE_MUSIC_USER: &str = "ytmusic:me";

/// The playlist that holds the Liked Songs of YouTube Music.
pub(crate) const YOUTUBE_MUSIC_LIKED: &str = "ytmusic:playlist:LM";

/// The account provider of an item, by its id or URI.
pub(crate) fn provider_of(id: &str) -> Source {
  if id.starts_with("ytmusic:") {
    Source::YouTubeMusic
  } else {
    Source::Spotify
  }
}

/// The playlists of one account provider, live or parked.
pub(crate) struct PlaylistShelf<'a> {
  pub user: Option<&'a UserInfo>,
  pub playlists: &'a [PlaylistInfo],
  pub folder_items: &'a [PlaylistFolderItem],
}

/// The account provider whose library a browse source shows.
pub(crate) fn library_of(source: Source) -> Source {
  match source {
    Source::YouTubeMusic => Source::YouTubeMusic,
    _ => Source::Spotify,
  }
}

impl App {
  /// The live fields hold the library that the browse source shows, not one
  /// that a background task borrowed.
  pub(crate) fn library_is_shown(&self) -> bool {
    self.library_source == library_of(self.active_source)
  }

  /// The number of the YouTube Music library: another one for each account and channel.
  #[cfg(any(feature = "gui", feature = "youtube-music"))]
  #[cfg_attr(not(any(feature = "gui", feature = "dj-core")), allow(dead_code))]
  pub(crate) fn youtube_music_library(&self) -> u64 {
    self.youtube_music_library_epoch
  }

  /// The number of the shown YouTube Music library; `None` while Spotify's shows.
  #[cfg(feature = "youtube-music")]
  pub(crate) fn shown_youtube_music_library(&self) -> Option<u64> {
    let shown = library_of(self.active_source) == Source::YouTubeMusic;
    shown.then_some(self.youtube_music_library_epoch)
  }

  pub(crate) fn youtube_music_account(&self) -> &YouTubeMusicAccount {
    &self.youtube_music_account
  }

  pub(crate) fn set_youtube_music_account(&mut self, account: YouTubeMusicAccount) {
    if self.youtube_music_account != account {
      if self.youtube_music_account.signing_in && !account.signing_in {
        self.close_youtube_music_sign_in();
      }
      self.youtube_music_account = account;
      self.display_revisions.bump(DisplayDomain::Source);
      self.display_revisions.bump(DisplayDomain::Library);
      self.display_revisions.bump(DisplayDomain::LikedSongs);
      self.display_revisions.bump(DisplayDomain::Settings);
    }
  }

  pub(crate) fn update_youtube_music_account(
    &mut self,
    change: impl FnOnce(&mut YouTubeMusicAccount),
  ) {
    let mut account = self.youtube_music_account.clone();
    change(&mut account);
    self.set_youtube_music_account(account);
  }

  /// Send one account request. The wait shows at once, because the browser
  /// needs seconds to open.
  pub(crate) fn request_youtube_music(&mut self, request: YouTubeMusicRequest) {
    let signing_in = match request {
      YouTubeMusicRequest::SignIn => true,
      YouTubeMusicRequest::CancelSignIn | YouTubeMusicRequest::SignOut => false,
      YouTubeMusicRequest::UseChannel { .. } => self.youtube_music_account.signing_in,
    };
    self.update_youtube_music_account(|account| account.signing_in = signing_in);
    self.dispatch_without_spinner(IoEvent::YtMusicAccount(request));
  }

  /// The end of a sign-in takes its dialog away, also from under an error page.
  fn close_youtube_music_sign_in(&mut self) {
    let dialog = ActiveBlock::Dialog(DialogContext::YouTubeMusicSignIn);
    if self.get_current_route().active_block == dialog {
      self.clear_dialog_state();
    }
    self.drop_routes(RouteId::Dialog, dialog);
  }

  /// The signed-in user of one account provider, also when the other library is live.
  pub(crate) fn user_of(&self, source: Source) -> Option<&UserInfo> {
    self.playlist_shelf(source).user
  }

  #[cfg(feature = "youtube-music")]
  pub(crate) fn youtube_music(&self) -> Option<Arc<crate::infra::ytmusic::Service>> {
    self.youtube_music.clone()
  }

  #[cfg(feature = "youtube-music")]
  pub(crate) fn set_youtube_music(&mut self, service: Arc<crate::infra::ytmusic::Service>) {
    self.youtube_music = Some(service);
  }

  pub(crate) fn sessions(&self) -> Sessions {
    Sessions {
      spotify: self.spotify_connected,
      youtube_music: self.youtube_music_account.signed_in,
    }
  }

  /// Whether a tool looks up names on YouTube Music too: while it is the browse
  /// source, or with no Spotify session when the user signed in to it or no
  /// other catalogue is compiled in.
  #[cfg(feature = "dj-core")]
  pub(crate) fn tools_search_youtube_music(&self) -> bool {
    let sessions = self.sessions();
    cfg!(feature = "youtube-music")
      && (self.active_source == Source::YouTubeMusic
        || (!sessions.spotify && (sessions.youtube_music || !cfg!(feature = "youtube"))))
  }

  /// Whether the shown provider has a home page. YouTube Music has one with no sign-in.
  pub(super) fn catalog_available(&self) -> bool {
    self.library_source == Source::YouTubeMusic || self.spotify_connected
  }

  /// The playlists of `source`, for a reader that cannot use [`Self::with_library`].
  pub(crate) fn playlist_shelf(&self, source: Source) -> PlaylistShelf<'_> {
    if source == self.library_source {
      return PlaylistShelf {
        user: self.user.as_ref(),
        playlists: &self.all_playlists,
        folder_items: &self.playlist_folder_items,
      };
    }
    let parked = &self.parked_library;
    PlaylistShelf {
      user: parked.user.as_ref(),
      playlists: &parked.all_playlists,
      folder_items: &parked.playlist_folder_items,
    }
  }

  /// The YouTube Music show at `uri`, when a screen or the library brought it.
  pub(crate) fn known_show(&self, uri: &str) -> Option<&ShowInfo> {
    let (selected, library) = if self.library_source == Source::YouTubeMusic {
      (&self.selected_show_full, &self.library)
    } else {
      let parked = &self.parked_library;
      (&parked.selected_show_full, &parked.library)
    };
    let hits = self
      .search_results
      .shows
      .iter()
      .flat_map(|page| &page.items);
    let saved = library
      .saved_shows
      .pages
      .iter()
      .flat_map(|page| &page.items);
    selected
      .iter()
      .map(|selected| &selected.show)
      .chain(hits)
      .chain(saved)
      .find(|show| show.id.as_deref() == Some(uri))
  }

  /// Run `work` with the library of `source` in the live fields.
  pub(crate) fn with_library<T>(&mut self, source: Source, work: impl FnOnce(&mut Self) -> T) -> T {
    let previous = self.library_source;
    self.swap_library(source);
    let result = work(self);
    self.swap_library(previous);
    result
  }

  /// Follow the browse source with the library. The screens that show the old
  /// library leave the navigation stack.
  pub(super) fn show_library_of_source(&mut self) {
    let source = library_of(self.active_source);
    if source == self.library_source {
      return;
    }
    self.saved_tracks_prefetch_generation = self.saved_tracks_prefetch_generation.wrapping_add(1);
    self.saved_tracks_prefetch_in_flight.clear();
    let shows_saved_tracks = self.track_table.context == Some(TrackTableContext::SavedTracks);
    self.swap_library(source);
    self.restart_saved_tracks_series();
    self.leave_library_screens(shows_saved_tracks);
    self.view.playlist_picker_folder_id = 0;
    for domain in [
      DisplayDomain::Library,
      DisplayDomain::LikedSongs,
      DisplayDomain::RecentlyPlayed,
      DisplayDomain::Show,
    ] {
      self.display_revisions.bump(domain);
    }
  }

  fn leave_library_screens(&mut self, close_table: bool) {
    let stays = |route: &Route| {
      !matches!(
        route.id,
        RouteId::AlbumList
          | RouteId::Artists
          | RouteId::Discover
          | RouteId::Podcasts
          | RouteId::PodcastEpisodes
          | RouteId::RecentlyPlayed
      )
    };
    // The first one can be the `startup_route`, and the stack is never empty.
    if let Some(first) = self
      .navigation_stack
      .first_mut()
      .filter(|first| !stays(first))
    {
      *first = DEFAULT_ROUTE;
    }
    self.navigation_stack.retain(stays);
    if close_table {
      self.leave_track_table();
    }
    self.display_revisions.bump(DisplayDomain::Route);
  }

  fn leave_track_table(&mut self) {
    let mut first = true;
    self
      .navigation_stack
      .retain(|route| std::mem::take(&mut first) || route.id != RouteId::TrackTable);
    self.active_saved_track_filter = None;
    self.pending_track_table_selection = None;
    self.set_track_table(Vec::new(), TrackTableContext::MyPlaylists);
    self.track_table.context = None;
    self.display_revisions.bump(DisplayDomain::TrackTable);
    self.display_revisions.bump(DisplayDomain::Route);
  }

  /// Empty the library of the YouTube Music account, after a sign-out or a switch.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn clear_youtube_music_library(&mut self) {
    self.with_library(Source::YouTubeMusic, |app| {
      // The answers of the old account carry the old numbers.
      let mut empty = ParkedLibrary {
        playlist_refresh_generation: app.playlist_refresh_generation.wrapping_add(1),
        saved_tracks_prefetch_generation: app.saved_tracks_prefetch_generation.wrapping_add(1),
        saved_artists_prefetch_generation: app.saved_artists_prefetch_generation.wrapping_add(1),
        recently_played_reads: app.recently_played_reads.wrapping_add(1),
        recently_played_landed: app.recently_played_reads.wrapping_add(1),
        browse_page_generation: app.browse_page_generation.wrapping_add(1),
        selected_playlist_index: Some(0),
        ..Default::default()
      };
      app.exchange_library(&mut empty);
      app.restart_saved_tracks_series();
    });
    self.youtube_music_library_epoch = self.youtube_music_library_epoch.wrapping_add(1);
    let is_other = |id: &String| !id.starts_with("ytmusic:");
    self.liked_song_ids_set_mut().retain(is_other);
    self.liked_lookup_pending.retain(is_other);
    self.followed_artist_ids_set.retain(is_other);
    self.saved_album_ids_set.retain(is_other);
    self.saved_show_ids_set.retain(is_other);
    self.liked_state_epoch = self.liked_state_epoch.wrapping_add(1);
    #[cfg(feature = "dj-core")]
    {
      self.dj.youtube_music_index.library = None;
    }
    // The shared table can still show a playlist from a parked library.
    let mut close_table = false;
    if self
      .playlist_track_table_id
      .as_deref()
      .is_some_and(|id| provider_of(id) == Source::YouTubeMusic)
    {
      close_table = self.is_playlist_track_table_context();
      self.pending_playlist_open = None;
      self.clear_playlist_pages();
    }
    if self.library_source == Source::YouTubeMusic {
      self.set_search_results(SearchResult::default());
      close_table |= self.track_table.context == Some(TrackTableContext::SavedTracks);
      self.leave_library_screens(close_table);
    } else if close_table {
      self.leave_track_table();
    }
    for domain in [
      DisplayDomain::Source,
      DisplayDomain::Library,
      DisplayDomain::LikedSongs,
      DisplayDomain::RecentlyPlayed,
      DisplayDomain::Show,
      DisplayDomain::Artist,
      DisplayDomain::Album,
    ] {
      self.display_revisions.bump(domain);
    }
  }

  fn swap_library(&mut self, source: Source) {
    if source == self.library_source {
      return;
    }
    self.library_source = source;
    let mut parked = std::mem::take(&mut self.parked_library);
    self.exchange_library(&mut parked);
    self.parked_library = parked;
  }

  /// Address an account or catalog request to the provider that answers it.
  pub(crate) fn address_to_provider(&self, event: IoEvent) -> IoEvent {
    if event.is_for_youtube_music(self.library_source) {
      IoEvent::YtMusic(Box::new(event))
    } else {
      event
    }
  }
}

/// The locked `App` with the library of one provider in its live fields.
pub(crate) struct LibraryGuard<'a> {
  app: tokio::sync::MutexGuard<'a, App>,
  previous: Source,
}

pub(crate) trait LockLibrary {
  /// Lock to work on the library of `source`, whatever the browse source shows.
  async fn lock_library(&self, source: Source) -> LibraryGuard<'_>;
}

impl LockLibrary for tokio::sync::Mutex<App> {
  async fn lock_library(&self, source: Source) -> LibraryGuard<'_> {
    let mut app = self.lock().await;
    let previous = app.library_source;
    app.swap_library(source);
    LibraryGuard { app, previous }
  }
}

impl Deref for LibraryGuard<'_> {
  type Target = App;

  fn deref(&self) -> &App {
    &self.app
  }
}

impl DerefMut for LibraryGuard<'_> {
  fn deref_mut(&mut self) -> &mut App {
    &mut self.app
  }
}

impl Drop for LibraryGuard<'_> {
  fn drop(&mut self) {
    self.app.swap_library(self.previous);
  }
}

#[cfg(test)]
mod tests {
  use super::test_support::session_free_app;
  use super::*;
  use crate::core::test_helpers::{playlist_info, set_test_user};
  use std::sync::mpsc::Receiver;

  fn app() -> (App, Receiver<IoEvent>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, rx) = session_free_app();
    app.state_path = Some(dir.path().join("state.yml"));
    app.spotify_connected = true;
    (app, rx, dir)
  }

  fn names(app: &App) -> Vec<&str> {
    app.all_playlists.iter().map(|p| p.name.as_str()).collect()
  }

  #[tokio::test]
  async fn a_late_answer_of_the_hidden_provider_lands_in_its_own_library() {
    let (mut app, _rx, _dir) = app();
    set_test_user(&mut app, "spotify-user");
    app.set_active_source(Source::YouTubeMusic);
    app.all_playlists = vec![playlist_info("ytmusic:playlist:PL1", "Tube", "me", false)];
    let app = tokio::sync::Mutex::new(app);

    {
      let mut spotify = app.lock_library(Source::Spotify).await;
      assert!(!spotify.library_is_shown());
      spotify.all_playlists = vec![playlist_info("37", "Spot", "me", false)];
    }

    let mut app = app.into_inner();
    assert_eq!(names(&app), ["Tube"]);
    assert!(app.user().is_none());
    app.set_active_source(Source::Spotify);
    assert_eq!(names(&app), ["Spot"]);
    assert_eq!(
      app.user().as_ref().map(|user| user.id.as_str()),
      Some("spotify-user")
    );
    app.set_active_source(Source::YouTubeMusic);
    assert_eq!(names(&app), ["Tube"]);
  }

  #[test]
  fn another_source_keeps_the_spotify_library() {
    let (mut app, _rx, _dir) = app();
    app.all_playlists = vec![playlist_info("37", "Spot", "me", false)];
    app.set_active_source(Source::Radio);
    assert_eq!(app.library_source, Source::Spotify);
    assert_eq!(names(&app), ["Spot"]);
  }

  #[test]
  fn a_request_goes_to_the_provider_of_its_id_or_of_the_shown_library() {
    let (mut app, rx, _dir) = app();
    let theirs = |event| matches!(event, Ok(IoEvent::YtMusic(_)));

    app.dispatch(IoEvent::GetPlaylists);
    assert!(!theirs(rx.try_recv()));
    app.dispatch(IoEvent::ToggleSaveTrack("ytmusic:track:abc".to_string()));
    assert!(theirs(rx.try_recv()));

    app.set_active_source(Source::YouTubeMusic);
    while rx.try_recv().is_ok() {}
    app.dispatch(IoEvent::GetPlaylists);
    assert!(theirs(rx.try_recv()));
    app.dispatch(IoEvent::GetAlbum("6akEvsycLGftJxYudPjmqK".to_string()));
    assert!(!theirs(rx.try_recv()));
    app.dispatch(IoEvent::PausePlayback);
    assert!(!theirs(rx.try_recv()));
  }

  #[test]
  fn a_switch_removes_the_screens_of_the_old_library() {
    let (mut app, _rx, _dir) = app();
    app.push_navigation_stack(RouteId::AlbumList, ActiveBlock::AlbumList);
    app.push_navigation_stack(RouteId::Settings, ActiveBlock::Settings);
    app.push_navigation_stack(RouteId::Artists, ActiveBlock::Artists);
    app.set_active_source(Source::YouTubeMusic);
    assert_eq!(app.get_current_route().id, RouteId::Settings);
    app.pop_navigation_stack();
    assert_eq!(app.get_current_route().id, RouteId::Home);

    // A `startup_route` is the first screen.
    app.navigation_stack[0].id = RouteId::AlbumList;
    app.set_active_source(Source::Spotify);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn a_sign_out_empties_only_the_youtube_music_library() {
    let (mut app, _rx, _dir) = app();
    app.all_playlists = vec![playlist_info("37", "Spot", "me", false)];
    app.liked_song_ids_set = ["spotify-id", "ytmusic:track:abc"]
      .map(str::to_string)
      .into_iter()
      .collect();
    let epoch = app.liked_state_epoch;
    app.with_library(Source::YouTubeMusic, |app| {
      app.all_playlists = vec![playlist_info("ytmusic:playlist:PL1", "Tube", "me", false)];
    });

    app.clear_youtube_music_library();

    assert_eq!(names(&app), ["Spot"]);
    assert!(app.liked_song_ids_set.contains("spotify-id"));
    assert_eq!(app.liked_song_ids_set.len(), 1);
    assert_ne!(app.liked_state_epoch, epoch);
    app.set_active_source(Source::YouTubeMusic);
    assert!(names(&app).is_empty());
  }

  #[test]
  fn a_channel_change_drops_the_private_playlist_and_rejects_late_pages() {
    for source in [Source::YouTubeMusic, Source::Spotify] {
      let (mut app, _rx, _dir) = app();
      app.set_active_source(Source::YouTubeMusic);
      let id = "ytmusic:playlist:PL1";
      app.open_playlist_tracks(id.into(), TrackTableContext::MyPlaylists);
      let generation = app.playlist_tracks_prefetch_generation;
      app.set_active_source(source);
      app.set_search_results(SearchResult {
        query: Some("example".into()),
        ..Default::default()
      });
      app.clear_youtube_music_library();

      assert!(app.playlist_track_table_id.is_none());
      assert!(app.pending_playlist_open.is_none());
      assert_ne!(app.get_current_route().id, RouteId::TrackTable);
      assert_eq!(
        app.search_results().query.is_some(),
        source == Source::Spotify
      );
      app.open_playlist_tracks(id.into(), TrackTableContext::MyPlaylists);
      assert!(app
        .store_playlist_tracks_page(id, generation, Default::default())
        .is_none());
    }
  }

  #[test]
  fn a_channel_change_keeps_an_open_spotify_playlist() {
    let (mut app, _rx, _dir) = app();
    let id = "37i9dQZF1DX4WYpdgoIcn6";
    app.open_playlist_tracks(id.into(), TrackTableContext::PlaylistSearch);
    app.clear_youtube_music_library();
    assert_eq!(app.current_playlist_track_table_id().as_deref(), Some(id));
    assert_eq!(app.pending_playlist_open.as_deref(), Some(id));
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
  }

  #[test]
  fn a_late_page_of_the_hidden_provider_leaves_the_cursors_of_the_screen() {
    let (mut app, _rx, _dir) = app();
    app.set_active_source(Source::YouTubeMusic);
    app.view.episode_list_index = 4;
    app.view.discover_selected_index = 4;

    app.with_library(Source::Spotify, |app| {
      app.store_show_episodes_page(Paged::default(), true);
      app.show_discover_shelves(Vec::new());
    });

    assert_eq!(app.view.episode_list_index, 4);
    assert_eq!(app.view.discover_selected_index, 4);
  }

  #[test]
  fn the_albums_of_the_other_provider_open_at_the_first_row() {
    let (mut app, _rx, _dir) = app();
    app.view.album_list_index = 45;
    app.set_active_source(Source::Radio);
    assert_eq!(app.view.album_list_index, 45);
    app.set_active_source(Source::YouTubeMusic);
    assert_eq!(app.view.album_list_index, 0);
    app.view.album_list_index = 7;
    app.clear_youtube_music_library();
    assert_eq!(app.view.album_list_index, 0);
  }
}
