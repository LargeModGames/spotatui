use super::*;

/// Every sidebar row with what it needs; `App::library_rows` is the filtered list.
pub(crate) fn library_row_requirements() -> &'static [(LibraryTarget, Requirement)] {
  &[
    (
      LibraryTarget::Discover,
      Requirement::Capability(Capability::Catalog),
    ),
    (
      LibraryTarget::RecentlyPlayed,
      Requirement::Capability(Capability::Library),
    ),
    (LibraryTarget::Friends, Requirement::None),
    (LibraryTarget::Stats, Requirement::None),
    (LibraryTarget::PlaylistSync, Requirement::None),
    (
      LibraryTarget::LikedSongs,
      Requirement::Capability(Capability::Library),
    ),
    (
      LibraryTarget::Albums,
      Requirement::Capability(Capability::Library),
    ),
    (
      LibraryTarget::Artists,
      Requirement::Capability(Capability::Library),
    ),
    (
      LibraryTarget::Podcasts,
      Requirement::Capability(Capability::Library),
    ),
    #[cfg(feature = "local-files")]
    (LibraryTarget::LocalFiles, Requirement::None),
    #[cfg(feature = "ai-dj")]
    (LibraryTarget::AiDj, Requirement::None),
  ]
}

impl App {
  // Library display state. Every write goes through a `_mut` accessor, which bumps the Library revision.

  pub(crate) fn library(&self) -> &Library {
    &self.library
  }

  pub(crate) fn library_mut(&mut self) -> &mut Library {
    self.restart_saved_tracks_series();
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.library
  }

  pub(crate) fn playlists(&self) -> &Option<Paged<PlaylistInfo>> {
    &self.playlists
  }

  pub(crate) fn playlists_mut(&mut self) -> &mut Option<Paged<PlaylistInfo>> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.playlists
  }

  pub(crate) fn all_playlists(&self) -> &Vec<PlaylistInfo> {
    &self.all_playlists
  }

  pub(crate) fn all_playlists_mut(&mut self) -> &mut Vec<PlaylistInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    self.playlist_display_order.take();
    &mut self.all_playlists
  }

  pub(crate) fn playlist_folder_items(&self) -> &Vec<PlaylistFolderItem> {
    &self.playlist_folder_items
  }

  pub(crate) fn playlist_folder_items_mut(&mut self) -> &mut Vec<PlaylistFolderItem> {
    self.display_revisions.bump(DisplayDomain::Library);
    self.playlist_display_order.take();
    &mut self.playlist_folder_items
  }

  pub(crate) fn liked_song_ids_set(&self) -> &HashSet<String> {
    &self.liked_song_ids_set
  }

  pub(crate) fn liked_song_ids_set_mut(&mut self) -> &mut HashSet<String> {
    // Liked IDs appear in Playback, Search and LikedMarks, not in the
    // sidebar payload. Let note_display_changes publish only affected rows.
    #[cfg(feature = "gui")]
    {
      self.liked_marks_inputs = None;
    }
    self.search_liked_inputs = None;
    &mut self.liked_song_ids_set
  }

  pub(crate) fn followed_artist_ids_set(&self) -> &HashSet<String> {
    &self.followed_artist_ids_set
  }

  pub(crate) fn followed_artist_ids_set_mut(&mut self) -> &mut HashSet<String> {
    self.display_revisions.bump(DisplayDomain::Library);
    // The artist page shows whether its artist is followed.
    self.display_revisions.bump(DisplayDomain::Artist);
    &mut self.followed_artist_ids_set
  }

  pub(crate) fn saved_album_ids_set(&self) -> &HashSet<String> {
    &self.saved_album_ids_set
  }

  pub(crate) fn saved_album_ids_set_mut(&mut self) -> &mut HashSet<String> {
    self.display_revisions.bump(DisplayDomain::Library);
    // The album page shows whether its album is saved.
    self.display_revisions.bump(DisplayDomain::Album);
    &mut self.saved_album_ids_set
  }

  pub(crate) fn saved_show_ids_set(&self) -> &HashSet<String> {
    &self.saved_show_ids_set
  }

  pub(crate) fn saved_show_ids_set_mut(&mut self) -> &mut HashSet<String> {
    self.display_revisions.bump(DisplayDomain::Library);
    // The show page shows whether its show is saved.
    self.display_revisions.bump(DisplayDomain::Show);
    &mut self.saved_show_ids_set
  }

  pub(crate) fn user(&self) -> &Option<UserInfo> {
    &self.user
  }

  pub(crate) fn user_mut(&mut self) -> &mut Option<UserInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.user
  }

  pub(crate) fn playlist_folder_nodes(&self) -> &Option<Vec<PlaylistFolderNode>> {
    &self._playlist_folder_nodes
  }

  pub(crate) fn playlist_folder_nodes_mut(&mut self) -> &mut Option<Vec<PlaylistFolderNode>> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self._playlist_folder_nodes
  }
}

impl App {
  /// The sidebar rows the active source and the session can serve.
  pub(crate) fn library_rows(&self) -> Vec<LibraryTarget> {
    library_row_requirements()
      .iter()
      .filter(|(_, needs)| self.availability(*needs).is_available())
      .map(|(target, _)| *target)
      .collect()
  }

  /// Where the selected row sits among the rows offered now; the top row when it is hidden.
  pub(crate) fn library_cursor(&self) -> usize {
    self
      .library_rows()
      .iter()
      .position(|row| *row == self.view.library_selected)
      .unwrap_or(0)
  }
}

/// The selected playlist of the sidebar, the open folder and the selected row.
type PlaylistSelection = (Option<String>, usize, Option<usize>);

/// The folders of the sidebar playlists and the rows that show them.
pub(crate) type PlaylistFolders = (Vec<PlaylistFolderNode>, Vec<PlaylistFolderItem>);

type PlaylistTree = (
  Vec<PlaylistInfo>,
  Option<Vec<PlaylistFolderNode>>,
  Vec<PlaylistFolderItem>,
);

/// A refresh of the playlists that has shown its first page.
pub(crate) struct PlaylistsRefresh {
  generation: u64,
  selection_before: PlaylistSelection,
  selection_shown: PlaylistSelection,
}

/// Put `row` on top of the loaded pages in place of its old copy. `None` only takes it out.
fn change_library_row<'a, T: 'a>(
  pages: impl Iterator<Item = &'a mut Vec<T>>,
  mut row: Option<T>,
  is_row: impl Fn(&T) -> bool,
) {
  for items in pages {
    items.retain(|known| !is_row(known));
    if let Some(row) = row.take() {
      items.insert(0, row);
    }
  }
}

fn build_flat_playlist_items(playlists: &[PlaylistInfo]) -> Vec<PlaylistFolderItem> {
  playlists
    .iter()
    .enumerate()
    .map(|(index, _)| PlaylistFolderItem::Playlist {
      index,
      current_id: 0,
    })
    .collect()
}

impl App {
  fn playlist_selection(&self) -> PlaylistSelection {
    (
      self.get_selected_playlist_id(),
      self.current_playlist_folder_id,
      self.view.selected_playlist_index,
    )
  }

  /// Show the first page of a playlist refresh at once, unless the selected
  /// playlist is on a later page. `has_more` tells that later pages follow.
  pub(crate) fn begin_playlists_refresh(
    &mut self,
    first_page: Paged<PlaylistInfo>,
    has_more: bool,
  ) -> PlaylistsRefresh {
    let selection_before = self.playlist_selection();
    let had_playlists = !self.all_playlists.is_empty();
    // After an overtaken refresh, the list on screen can be its first page only.
    if has_more && had_playlists && self.library.playlists_before_refresh.is_none() {
      self.library.playlists_before_refresh = Some((
        self.all_playlists.clone(),
        self.playlist_folder_nodes().clone(),
        self.playlist_folder_items.clone(),
      ));
    }
    self.playlist_refresh_generation = self.playlist_refresh_generation.wrapping_add(1);
    let first_items = first_page.items.clone();
    *self.playlists_mut() = Some(first_page);
    let selected_is_in_first_page = selection_before.0.is_some()
      && first_items
        .iter()
        .any(|playlist| playlist.id == selection_before.0);
    if !had_playlists || selection_before.0.is_none() || selected_is_in_first_page {
      *self.playlist_folder_items_mut() = build_flat_playlist_items(&first_items);
      *self.all_playlists_mut() = first_items;
      self.plugin_data_generations.bump(PluginDataKind::Playlists);
      self.restore_playlist_selection(selection_before.clone());
    }
    PlaylistsRefresh {
      generation: self.playlist_refresh_generation,
      selection_shown: self.playlist_selection(),
      selection_before,
    }
  }

  /// Change the rows of a flat list at once. A refresh in flight is older than
  /// the change, so it does not land.
  #[cfg(feature = "youtube-music")]
  pub(crate) fn change_flat_playlists(&mut self, change: impl Fn(&mut Vec<PlaylistInfo>)) {
    let (playlist_id, _, index) = self.playlist_selection();
    self.playlist_refresh_generation = self.playlist_refresh_generation.wrapping_add(1);
    change(self.all_playlists_mut());
    if let Some((playlists, _, items)) = &mut self.library.playlists_before_refresh {
      change(playlists);
      *items = build_flat_playlist_items(playlists);
    }
    *self.playlist_folder_items_mut() = build_flat_playlist_items(&self.all_playlists);
    self.restore_playlist_selection((playlist_id, 0, index));
    self.plugin_data_generations.bump(PluginDataKind::Playlists);
  }

  /// Whether no newer refresh started since `refresh`.
  pub(crate) fn is_current_playlists_refresh(&self, refresh: &PlaylistsRefresh) -> bool {
    self.playlist_refresh_generation == refresh.generation
  }

  /// Show the complete list. Without `folders` it is flat. `rootlist_account`
  /// names the account whose missing pins go, when the folders are complete.
  pub(crate) fn finish_playlists_refresh(
    &mut self,
    refresh: PlaylistsRefresh,
    playlists: Vec<PlaylistInfo>,
    folders: Option<PlaylistFolders>,
    rootlist_account: Option<&str>,
  ) -> bool {
    if !self.is_current_playlists_refresh(&refresh) {
      return false;
    }
    self.library.playlists_before_refresh = None;
    // A choice that the user made since the first page wins.
    let current = self.playlist_selection();
    let selection = if current == refresh.selection_shown {
      refresh.selection_before
    } else {
      current
    };
    let (nodes, items) = match folders {
      Some((nodes, items)) => (Some(nodes), items),
      None => (None, build_flat_playlist_items(&playlists)),
    };
    *self.all_playlists_mut() = playlists;
    self.plugin_data_generations.bump(PluginDataKind::Playlists);
    *self.playlist_folder_items_mut() = items;
    if let Some(nodes) = &nodes {
      self.prune_playlist_pins(nodes, rootlist_account);
    }
    *self.playlist_folder_nodes_mut() = nodes;
    self.restore_playlist_selection(selection);
    true
  }

  /// End a refresh whose later page failed: a complete old list comes back.
  pub(crate) fn abort_playlists_refresh(&mut self, refresh: PlaylistsRefresh) {
    if !self.is_current_playlists_refresh(&refresh) {
      return;
    }
    if let Some((playlists, nodes, items)) = self.library.playlists_before_refresh.take() {
      *self.all_playlists_mut() = playlists;
      *self.playlist_folder_nodes_mut() = nodes;
      *self.playlist_folder_items_mut() = items;
      self.restore_playlist_selection(refresh.selection_before);
    }
    let message = self.strings().status.infra.playlist_refresh_partial;
    self.set_status_message(message, 8);
  }

  /// Put the sidebar cursor back on a playlist, or near its old row when it is gone.
  fn restore_playlist_selection(
    &mut self,
    (preferred_playlist_id, preferred_folder_id, preferred_selected_index): PlaylistSelection,
  ) {
    if self.playlist_folder_items.is_empty() {
      self.current_playlist_folder_id = 0;
      self.view.selected_playlist_index = None;
      return;
    }

    let folder_has_visible = |folder_id: usize| {
      self.playlist_folder_items.iter().any(|item| match item {
        PlaylistFolderItem::Folder(folder) => folder.current_id == folder_id,
        PlaylistFolderItem::Playlist { current_id, .. } => *current_id == folder_id,
        PlaylistFolderItem::CommunityPin => false,
      })
    };

    self.current_playlist_folder_id = if folder_has_visible(preferred_folder_id) {
      preferred_folder_id
    } else {
      0
    };

    if let Some(id) = preferred_playlist_id.as_deref() {
      let is_it = |app: &App, item: &PlaylistFolderItem| {
        app
          .get_playlist_for_item(item)
          .is_some_and(|playlist| playlist.id.as_deref() == Some(id))
      };
      // Sidebar rows are offset by the leading "+ Add Playlist" row.
      let row_of = |app: &App| {
        let mut items = app.get_playlist_display_items().into_iter();
        items.position(|item| is_it(app, item)).map(|at| at + 1)
      };
      let mut row = row_of(self);
      if row.is_none() {
        let folder = self
          .playlist_folder_items
          .iter()
          .find_map(|item| match item {
            PlaylistFolderItem::Playlist { current_id, .. } if is_it(self, item) => {
              Some(*current_id)
            }
            _ => None,
          });
        if let Some(folder) = folder {
          self.current_playlist_folder_id = folder;
          row = row_of(self);
        }
      }
      if row.is_some() {
        self.view.selected_playlist_index = row;
        return;
      }
    }

    if self.get_playlist_display_count() == 0 {
      self.current_playlist_folder_id = 0;
    }
    // Sidebar rows run 0..=count: row 0 is "+ Add Playlist", items follow, so a
    // preferred row clamps to `count` (the last item), not `count - 1`.
    let count = self.get_playlist_display_count();
    self.view.selected_playlist_index =
      (count > 0).then(|| preferred_selected_index.unwrap_or(0).min(count));
  }
}

#[derive(Clone, Default)]
pub struct Library {
  pub saved_tracks: ScrollableResultPages<Paged<TrackInfo>>,
  pub saved_albums: ScrollableResultPages<Paged<SavedAlbumInfo>>,
  pub saved_shows: ScrollableResultPages<Paged<ShowInfo>>,
  pub saved_artists: ScrollableResultPages<CursorPaged<ArtistInfo>>,
  pub show_episodes: ScrollableResultPages<Paged<EpisodeInfo>>,
  /// The place in the library of each saved album that came without a save date.
  album_places: std::collections::HashMap<String, u32>,
  /// The complete playlists, while a refresh reads them again.
  playlists_before_refresh: Option<PlaylistTree>,
}

// Is it possible to compose enums?
#[derive(Clone, PartialEq, Debug, Copy)]
pub enum AlbumTableContext {
  Simplified,
  Full,
}

#[derive(Clone, PartialEq, Debug, Copy, Default)]
pub enum EpisodeTableContext {
  Simplified,
  #[default]
  Full,
}

#[derive(Clone)]
pub struct SelectedShow {
  pub show: ShowInfo,
}

#[derive(Clone)]
pub struct SelectedFullShow {
  pub show: ShowInfo,
}

#[derive(Clone)]
pub struct SelectedAlbum {
  pub album: crate::core::plugin_api::AlbumInfo,
  pub tracks: crate::core::pagination::Paged<crate::core::plugin_api::TrackInfo>,
  pub selected_index: usize,
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct SelectedFullAlbum {
  pub album: crate::core::plugin_api::AlbumInfo,
  pub selected_index: usize,
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct Artist {
  pub artist_id: String,
  pub artist_name: String,
  pub image_url: Option<String>,
  pub albums: crate::core::pagination::Paged<crate::core::plugin_api::AlbumInfo>,
  pub related_artists: Vec<crate::core::plugin_api::ArtistInfo>,
  pub top_tracks: Vec<crate::core::plugin_api::TrackInfo>,
  pub selected_album_index: usize,
  pub selected_related_artist_index: usize,
  pub selected_top_track_index: usize,
  pub artist_hovered_block: ArtistBlock,
  pub artist_selected_block: ArtistBlock,
}

impl Artist {
  /// Whether the RelatedArtists block has anything to show.
  pub fn related_artists_visible(&self) -> bool {
    !self.related_artists.is_empty()
  }

  /// Whether the TopTracks block has anything to show
  pub fn top_tracks_visible(&self) -> bool {
    !self.top_tracks.is_empty()
  }
}

impl App {
  #[cfg(feature = "gui")]
  pub(crate) fn last_played_context(&self) -> Option<&str> {
    self.last_played_context.as_deref()
  }

  pub fn set_last_played_context(&mut self, uri: Option<String>) {
    self.last_played_context = uri;
  }

  #[cfg(feature = "gui")]
  pub(crate) fn last_played_album(&self) -> Option<&str> {
    self.last_played_album.as_deref()
  }

  pub fn set_last_played_album(&mut self, uri: Option<String>) {
    self.last_played_album = uri;
  }

  /// Start a listening-history read and return its identity.
  pub(crate) fn begin_recently_played_read(&mut self) -> u64 {
    self.recently_played_reads = self.recently_played_reads.wrapping_add(1);
    self.recently_played_reads
  }

  /// Whether a read that started after `read` already wrote its answer.
  pub(crate) fn recently_played_read_is_stale(&self, read: u64) -> bool {
    read <= self.recently_played_landed
  }

  /// Record the answer of `read`, unless a newer read already wrote one.
  pub(crate) fn land_recently_played_read(&mut self, read: u64) -> bool {
    let lands = !self.recently_played_read_is_stale(read);
    if lands {
      self.recently_played_landed = read;
    }
    lands
  }

  /// Ask which of the shown tracks are liked.
  pub(super) fn check_liked_tracks(&mut self, ids: Vec<String>) {
    #[cfg(feature = "youtube-music")]
    if ids.first().is_some_and(|uri| uri.starts_with("ytmusic:")) {
      if self.youtube_music_account().signed_in {
        let mut unknown = ids;
        if let Some(service) = self.youtube_music() {
          service.retain_unrated_songs(&mut unknown);
        }
        if !unknown.is_empty() {
          self.dispatch_without_spinner(IoEvent::CurrentUserSavedTracksContains(unknown));
        }
      }
      return;
    }
    if !ids.is_empty() {
      self.dispatch(IoEvent::CurrentUserSavedTracksContains(ids));
    }
  }

  /// Show the listening history of `read`, unless a newer read already did.
  /// `context` and `album` are the URIs behind the newest play. `open` goes to
  /// the screen of the history.
  pub(crate) fn store_recently_played(
    &mut self,
    read: u64,
    history: CursorPaged<TrackInfo>,
    context: Option<String>,
    album: Option<String>,
    open: bool,
  ) {
    if self.land_recently_played_read(read) {
      let ids: Vec<String> = history
        .items
        .iter()
        .filter_map(|track| track.id.clone())
        .collect();
      self.check_liked_tracks(ids);
      self.recently_played = Some(history);
      self.set_last_played_context(context);
      self.set_last_played_album(album);
      self.sort_recently_played_items();
      self.bump_display(DisplayDomain::RecentlyPlayed);
      self
        .plugin_data_generations
        .bump(PluginDataKind::RecentlyPlayed);
    }
    if open && self.library_is_shown() {
      self.push_navigation_stack(RouteId::RecentlyPlayed, ActiveBlock::RecentlyPlayed);
    }
  }

  /// Sort the recently-played track list in place per `recently_played_sort`.
  /// `Default` keeps the API's play order (a re-fetch restores it).
  pub fn sort_recently_played_items(&mut self) {
    let sort_state = self.recently_played_sort;
    if sort_state.field == SortField::Default {
      return;
    }
    if let Some(page) = self.recently_played.as_mut() {
      use crate::core::sort::sort_by_key_with_order;
      match sort_state.field {
        SortField::Name => {
          sort_by_key_with_order(&mut page.items, sort_state.order, |t| t.name.to_lowercase())
        }
        SortField::Artist => sort_by_key_with_order(&mut page.items, sort_state.order, |t| {
          t.artists.first().map(|s| s.to_lowercase())
        }),
        SortField::Album => sort_by_key_with_order(&mut page.items, sort_state.order, |t| {
          t.album.to_lowercase()
        }),
        _ => {}
      }
    }
  }

  /// Sort one list surface by a field, like the sort menu's Enter.
  pub(crate) fn apply_sort_field(&mut self, context: SortContext, field: SortField) {
    if context == SortContext::SidebarPlaylists && !context.available_fields().contains(&field) {
      return;
    }
    let mut state = self.sort_state(context);
    state.apply_field(field);
    self.set_sort_state(context, state);

    // Actually sort the data
    match context {
      SortContext::SidebarPlaylists => {}
      SortContext::PlaylistTracks => {
        if let Some(playlist_id) = self.current_playlist_track_table_id() {
          if self.try_sort_playlist_tracks_from_cached_pages(&playlist_id) {
            return;
          }

          self.dispatch(IoEvent::FetchAllPlaylistTracksAndSort(playlist_id));
        }
      }
      SortContext::SavedAlbums => self.sort_saved_albums(),
      SortContext::SavedArtists => self.sort_saved_artists(),
      SortContext::RecentlyPlayed => self.sort_recently_played_items(),
    }
  }

  /// Flip the recorded direction without re-sorting loaded rows (the sort
  /// menu's uppercase shortcut, quirk kept).
  pub(crate) fn toggle_sort_order(&mut self, context: SortContext) {
    // The sidebar offers three fixed orders, without descending variants.
    if context == SortContext::SidebarPlaylists {
      return;
    }
    let mut state = self.sort_state(context);
    state.order = state.order.toggle();
    self.set_sort_state(context, state);
  }

  pub(crate) fn sort_state(&self, context: SortContext) -> SortState {
    match context {
      SortContext::SidebarPlaylists => SortState {
        field: self.runtime_state.playlist_sidebar_order.field(),
        order: crate::core::sort::SortOrder::Ascending,
      },
      SortContext::PlaylistTracks => self.playlist_sort,
      SortContext::SavedAlbums => self.album_sort,
      SortContext::SavedArtists => self.artist_sort,
      SortContext::RecentlyPlayed => self.recently_played_sort,
    }
  }

  fn set_sort_state(&mut self, context: SortContext, state: SortState) {
    match context {
      SortContext::SidebarPlaylists => {
        if let Some(order) = SidebarPlaylistOrder::from_field(state.field) {
          self.set_playlist_sidebar_order(order);
        }
      }
      SortContext::PlaylistTracks => self.playlist_sort = state,
      SortContext::SavedAlbums => self.album_sort = state,
      SortContext::SavedArtists => self.artist_sort = state,
      SortContext::RecentlyPlayed => self.recently_played_sort = state,
    }
  }

  fn sort_saved_albums(&mut self) {
    use crate::core::sort::{sort_by_key_with_order, SortOrder};

    let sort_state = self.album_sort;

    let library = self.library_mut();
    let places = &library.album_places;
    // The library arrives newest saved first, with or without the dates.
    let added = |a: &SavedAlbumInfo| {
      let place = a.album.id.as_ref().and_then(|id| places.get(id));
      (a.added_at.clone(), std::cmp::Reverse(place))
    };

    // Sort library.saved_albums pages
    for page in &mut library.saved_albums.pages {
      match sort_state.field {
        SortField::Name => sort_by_key_with_order(&mut page.items, sort_state.order, |a| {
          a.album.name.to_lowercase()
        }),
        SortField::Artist => sort_by_key_with_order(&mut page.items, sort_state.order, |a| {
          a.album
            .artists
            .first()
            .map(|artist| artist.name.to_lowercase())
            .unwrap_or_default()
        }),
        SortField::DateAdded => sort_by_key_with_order(&mut page.items, sort_state.order, added),
        // Spotify dates are `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, so the strings
        // order chronologically; an album without one sorts first.
        SortField::ReleaseDate => sort_by_key_with_order(&mut page.items, sort_state.order, |a| {
          a.album.release_date.clone()
        }),
        // Whatever order the user picked since, Default is the newest first.
        SortField::Default => sort_by_key_with_order(&mut page.items, SortOrder::Descending, added),
        _ => {}
      }
    }
  }

  fn sort_saved_artists(&mut self) {
    use crate::core::sort::sort_by_key_with_order;

    let sort_state = self.artist_sort;
    if sort_state.field != SortField::Name {
      return;
    }

    // Sort library.saved_artists pages
    for page in &mut self.library_mut().saved_artists.pages {
      sort_by_key_with_order(&mut page.items, sort_state.order, |a| a.name.to_lowercase());
    }

    // Also sort the app.artists vec
    sort_by_key_with_order(&mut self.artists, sort_state.order, |a| {
      a.name.to_lowercase()
    });
    self.display_revisions.bump(DisplayDomain::Artist);
  }

  pub(crate) fn reload_stats(&mut self) {
    self.stats_loading = true;
    self.display_revisions.bump(DisplayDomain::Stats);
    self.dispatch(IoEvent::LoadListeningStats(self.stats_period));
  }

  pub(crate) fn stats_loading(&self) -> bool {
    self.stats_loading
  }

  /// Cycling periods quickly can race two loads; only the response for the
  /// currently selected period lands.
  pub(crate) fn land_listening_stats(&mut self, period: RecapPeriod, stats: StatsData) {
    if self.stats_period != period {
      return;
    }
    self.stats_data = Some(stats);
    self.stats_loading = false;
    self.display_revisions.bump(DisplayDomain::Stats);
  }

  pub(crate) fn fail_listening_stats(&mut self) {
    self.stats_loading = false;
    self.display_revisions.bump(DisplayDomain::Stats);
  }

  /// The period is written before the fetch: the result handler only accepts
  /// data for the current period.
  pub(crate) fn set_stats_period(&mut self, period: RecapPeriod) {
    self.stats_period = period;
    self.stats_data = None;
    self.reload_stats();
  }

  pub(crate) fn cycle_stats_period(&mut self, forward: bool) {
    let period = if forward {
      self.stats_period.next()
    } else {
      self.stats_period.prev()
    };
    self.set_stats_period(period);
  }

  /// Follow only contiguous offsets. Background page arrivals need the index
  /// even when another table is open and no saved rows need materializing.
  fn saved_prefix_pages(&self) -> &[Paged<TrackInfo>] {
    let pages = &self.library.saved_tracks.pages;
    let mut expected_offset = 0;
    let mut count = 0;
    for page in pages {
      if page.offset != expected_offset {
        break;
      }
      count += 1;
      expected_offset = page.offset.saturating_add(page.limit);
      if page.next.is_none() || expected_offset == page.offset {
        break;
      }
    }
    &pages[..count]
  }

  /// The saved tracks cached from offset 0 up to the first gap, the index of that
  /// run's last page, and whether a page follows it.
  pub(crate) fn saved_tracks_prefix(&self) -> (Vec<TrackInfo>, usize, bool) {
    let pages = self.saved_prefix_pages();
    let mut tracks = Vec::with_capacity(pages.iter().map(|page| page.items.len()).sum());
    for page in pages {
      tracks.extend_from_slice(&page.items);
    }
    (
      tracks,
      pages.len().saturating_sub(1),
      pages.last().is_some_and(|page| page.next.is_some()),
    )
  }

  pub fn saved_artists_prefetch_generation(&self) -> usize {
    self.saved_artists_prefetch_generation
  }

  pub fn forget_pending_artist_selection(&mut self) {
    self.pending_artist_selection = None;
  }

  /// The saved pages no longer continue the ones before.
  pub(super) fn restart_saved_tracks_series(&mut self) {
    self.saved_table_rows = std::sync::Weak::new();
    #[cfg(feature = "gui")]
    {
      self.saved_tracks_series = self.saved_tracks_series.wrapping_add(1);
    }
  }

  /// The Liked Songs page cache; a write bumps `LikedSongs`, not `Library`.
  pub(crate) fn saved_tracks_mut(&mut self) -> &mut ScrollableResultPages<Paged<TrackInfo>> {
    self.restart_saved_tracks_series();
    self.display_revisions.bump(DisplayDomain::LikedSongs);
    &mut self.library.saved_tracks
  }

  /// Whether the read of a later Liked Songs page can start now. It marks the
  /// page as in flight.
  pub(crate) fn begin_saved_tracks_prefetch(&mut self, offset: u32, generation: u64) -> bool {
    self.saved_tracks_prefetch_generation == generation
      && self
        .library
        .saved_tracks
        .page_index_for_offset(offset)
        .is_none()
      && self.saved_tracks_prefetch_in_flight.insert(offset)
  }

  /// Keep a Liked Songs page, mark its songs as liked and return its index.
  /// The first page tells the length of the list, also when a later one corrects it.
  pub(crate) fn store_saved_tracks_page(&mut self, page: Paged<TrackInfo>) -> usize {
    let total = page.total;
    // Every new ID is visible in this very page. On a strict append we can
    // update LikedMarks from its rows alone, unlike an arbitrary like edit.
    self
      .liked_song_ids_set
      .extend(page.items.iter().filter_map(|row| row.id.clone()));
    if self
      .library
      .saved_tracks
      .pages
      .last()
      .is_some_and(|last| page.offset > last.offset)
    {
      self.display_revisions.bump(DisplayDomain::LikedSongs);
      self.library.saved_tracks.pages[0].total = total;
      self.library.saved_tracks.upsert_page_by_offset(page)
    } else {
      self.saved_tracks_mut().upsert_page_by_offset(page)
    }
  }

  /// The pages from the top with no gap. The number stays the same while they only grow.
  #[cfg(feature = "gui")]
  pub(crate) fn saved_pages_for_display(&self) -> (u64, &[Paged<TrackInfo>]) {
    (self.saved_tracks_series, self.saved_prefix_pages())
  }

  /// A full wire snapshot can borrow the table while it covers every cached row.
  #[cfg(feature = "gui")]
  pub(crate) fn saved_rows_for_display(&self) -> Option<Arc<Vec<TrackInfo>>> {
    (self.table_is_saved_prefix()
      && self.track_table.tracks.len()
        == self
          .saved_prefix_pages()
          .iter()
          .map(|p| p.items.len())
          .sum::<usize>())
    .then(|| Arc::clone(&self.track_table.tracks))
  }

  pub(super) fn table_is_saved_prefix(&self) -> bool {
    self.track_table.context == Some(TrackTableContext::SavedTracks)
      && self
        .saved_table_rows
        .upgrade()
        .is_some_and(|rows| Arc::ptr_eq(&rows, &self.track_table.tracks))
  }

  pub fn set_saved_tracks_to_table_continuous(&mut self) {
    if self.active_saved_track_filter.is_some() {
      return;
    }

    let prefix = self.saved_prefix_pages();
    let active_index = prefix.len().saturating_sub(1);
    let count = prefix.iter().map(|page| page.items.len()).sum::<usize>();
    let keep = self.track_table.tracks.len();
    // Only tail appends preserve the marker. A replaced, filtered or
    // edited table has a different allocation, even if its length matches.
    if keep > 0 && count > keep && self.table_is_saved_prefix() {
      let tail = prefix
        .iter()
        .flat_map(|page| &page.items)
        .skip(keep)
        .cloned()
        .collect();
      self.library.saved_tracks.index = active_index;
      self.saved_table_rows = std::sync::Weak::new();
      self.append_saved_rows(tail);
    } else {
      let (tracks, _, _) = self.saved_tracks_prefix();
      self.library.saved_tracks.index = active_index;
      self.replace_track_table_tracks(tracks);
      self.track_table.context = Some(TrackTableContext::SavedTracks);
    }
    self.saved_table_rows = Arc::downgrade(&self.track_table.tracks);
  }

  /// Refresh the table from the Liked Songs cache only while the table still shows Liked Songs.
  pub(crate) fn refresh_saved_tracks_table(&mut self) {
    if self.library_is_shown() && self.track_table.context == Some(TrackTableContext::SavedTracks) {
      self.set_saved_tracks_to_table_continuous();
    } else {
      self.library.saved_tracks.index = self.saved_prefix_pages().len().saturating_sub(1);
    }
  }

  pub fn reset_saved_tracks_view(&mut self) {
    self.active_saved_track_filter = None;
    self.active_playlist_track_filter = None;
    self.pending_playlist_track_search = None;
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.saved_tracks_prefetch_generation = self.saved_tracks_prefetch_generation.wrapping_add(1);
    self.saved_tracks_prefetch_in_flight.clear();
    self.saved_tracks_mut().clear();
    self.pending_track_table_selection = None;
    self.view.track_table_index = 0;
    self.track_table.tracks = Default::default();
    self.track_table.context = Some(TrackTableContext::SavedTracks);
  }

  /// Open a library sidebar section: the whole Enter consequence of a
  /// library row (fetches, route pushes, bookkeeping), moved verbatim from
  /// the library handler so every frontend fires the same sequence through
  /// `Action::OpenLibrary`.
  pub fn open_library_section(&mut self, target: LibraryTarget) {
    match target {
      LibraryTarget::Discover => {
        self.fetch_discover();
        self.push_navigation_stack(RouteId::Discover, ActiveBlock::Discover);
      }
      // The row pushes the route immediately; only the global navigate
      // binding defers the push to the network result.
      LibraryTarget::RecentlyPlayed => {
        self.dispatch(IoEvent::GetRecentlyPlayed);
        self.push_navigation_stack(RouteId::RecentlyPlayed, ActiveBlock::RecentlyPlayed);
      }
      LibraryTarget::Friends => {
        self.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);
        // Load friend code + friends list on first open (or if empty)
        if self.friend_code.is_none() {
          self.dispatch(IoEvent::GetFriendCode);
        }
        if self.friends.is_empty() && !self.friends_loading {
          self.dispatch(IoEvent::GetFriends);
        }
        self.last_friends_refresh_at = std::time::Instant::now();
      }
      LibraryTarget::Stats => {
        self.reload_stats();
        self.push_navigation_stack(RouteId::Stats, ActiveBlock::Stats);
      }
      LibraryTarget::PlaylistSync => {
        self.push_navigation_stack(RouteId::PlaylistSync, ActiveBlock::PlaylistSync);
      }
      LibraryTarget::LikedSongs => {
        self.clear_saved_track_filter();
        self.reset_saved_tracks_view();
        self.dispatch(IoEvent::GetCurrentSavedTracks(None));
        self.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
      }
      LibraryTarget::Albums => {
        self.dispatch(IoEvent::GetCurrentUserSavedAlbums(None));
        self.push_navigation_stack(RouteId::AlbumList, ActiveBlock::AlbumList);
      }
      LibraryTarget::Artists => {
        // Bump generation to invalidate any in-flight requests from previous visits
        self.saved_artists_prefetch_generation =
          self.saved_artists_prefetch_generation.wrapping_add(1);
        self.saved_artists_prefetch_in_flight = None;
        self.forget_pending_artist_selection();

        self.dispatch(IoEvent::GetFollowedArtists(None));
        self.push_navigation_stack(RouteId::Artists, ActiveBlock::Artists);
      }
      LibraryTarget::Podcasts => {
        self.dispatch(IoEvent::GetCurrentUserSavedShows(None));
        self.push_navigation_stack(RouteId::Podcasts, ActiveBlock::Podcasts);
      }
      // The row cannot be selected in builds without `local-files`, so the
      // arm is a no-op there.
      LibraryTarget::LocalFiles => {
        #[cfg(feature = "local-files")]
        self.push_navigation_stack(RouteId::LocalBrowser, ActiveBlock::LocalBrowser);
      }
      // The row cannot be selected in builds without `ai-dj`, so the arm is
      // a no-op there.
      LibraryTarget::AiDj => {
        #[cfg(feature = "ai-dj")]
        self.open_ai_dj_screen();
      }
    }
  }

  pub fn clear_saved_track_filter(&mut self) {
    let showing_saved_tracks = self.track_table.context == Some(TrackTableContext::SavedTracks);
    self.active_saved_track_filter = None;
    self.view.input_context = InputContext::GlobalSearch;

    // Don't overwrite the table if the user has navigated away to a playlist or album!
    if !showing_saved_tracks {
      return;
    }

    if self.library.saved_tracks.pages.is_empty() {
      self.track_table.tracks = Default::default();
      self.view.track_table_index = 0;
      return;
    }
    self.set_saved_tracks_to_table_continuous();
  }

  pub fn apply_saved_track_search_results(&mut self, query: String, matches: Vec<TrackInfo>) {
    self.active_saved_track_filter = Some(query);
    self.forget_pending_row_selection();
    self.view.track_table_index = 0;
    self.track_table.tracks = matches.into();
  }

  pub(crate) fn try_search_saved_tracks_from_cached_pages(&mut self, query: &str) -> bool {
    if self.track_table.context != Some(TrackTableContext::SavedTracks)
      || !self.library.saved_tracks.is_complete()
    {
      return false;
    }

    let terms: Vec<String> = query.split_whitespace().map(|s| s.to_lowercase()).collect();

    let mut matches_row = playlist_track_matcher(&terms);
    let mut matches = Vec::new();
    for page in &self.library.saved_tracks.pages {
      for track in &page.items {
        // If track has an ID and the user unliked it in this session, skip it!
        if let Some(id) = &track.id {
          if !self.liked_song_ids_set().contains(id) {
            continue;
          }
        }

        if matches_row(track) {
          matches.push(track.clone());
        }
      }
    }

    self.apply_saved_track_search_results(query.to_string(), matches);
    true
  }

  pub fn is_saved_track_filter_active(&self) -> bool {
    self.track_table.context == Some(TrackTableContext::SavedTracks)
      && self.active_saved_track_filter.is_some()
  }

  pub fn next_missing_saved_tracks_offset(&self, page_index: usize) -> Option<u32> {
    let saved_tracks_page = self.library.saved_tracks.get_results(Some(page_index))?;
    saved_tracks_page.next.as_ref()?;

    let next_offset = saved_tracks_page.offset + saved_tracks_page.limit;
    self
      .library
      .saved_tracks
      .page_index_for_offset(next_offset)
      .is_none()
      .then_some(next_offset)
  }

  pub fn next_missing_saved_tracks_offset_continuous(&self) -> Option<u32> {
    let saved_tracks_page = self
      .library
      .saved_tracks
      .get_results(Some(self.library.saved_tracks.index))?;
    saved_tracks_page.next.as_ref()?;
    Some(saved_tracks_page.offset + saved_tracks_page.limit)
  }

  pub fn current_saved_tracks_has_more_tracks(&self) -> bool {
    self
      .library
      .saved_tracks
      .get_results(Some(self.library.saved_tracks.index))
      .is_some_and(|saved_tracks| saved_tracks.next.is_some())
  }

  /// Flatten all cached pages in order, deduplicating by artist ID.
  pub(crate) fn saved_artists_flattened(&self) -> Vec<ArtistInfo> {
    let mut seen_ids = std::collections::HashSet::new();
    let mut artists = Vec::new();

    for page in &self.library.saved_artists.pages {
      for artist in &page.items {
        if let Some(ref id) = artist.id {
          if !seen_ids.insert(id.clone()) {
            continue; // Skip duplicate if already seen
          }
        }
        artists.push(artist.clone());
      }
    }

    artists
  }

  /// Check whether the last cached page has a next page available.
  pub fn current_saved_artists_has_more(&self) -> bool {
    self
      .library
      .saved_artists
      .pages
      .last()
      .is_some_and(|page| page.has_next())
  }

  /// Get the `after` cursor for fetching the next page (ID of the last loaded artist).
  pub fn next_saved_artists_cursor(&self) -> Option<String> {
    if !self.current_saved_artists_has_more() {
      return None;
    }
    self
      .library
      .saved_artists
      .pages
      .last()
      .and_then(|page| page.cursor_after.clone())
  }

  /// Show a page of the followed artists: the first one, or the one after the
  /// cursor `after`. A page of a list that was loaded again since is dropped.
  pub(crate) fn store_saved_artists_page(
    &mut self,
    generation: usize,
    after: Option<&str>,
    page: CursorPaged<ArtistInfo>,
  ) {
    if self.saved_artists_prefetch_generation != generation
      || (after.is_some() && self.next_saved_artists_cursor().as_deref() != after)
    {
      return;
    }
    let artists = &mut self.library_mut().saved_artists;
    if after.is_none() {
      artists.clear();
    }
    artists.add_pages(page);
    self.set_saved_artists_to_table_continuous();
  }

  /// Replace `self.artists` with all cached pages and apply any pending landing selection.
  pub fn set_saved_artists_to_table_continuous(&mut self) {
    self.saved_artists_prefetch_in_flight = None;

    let unsorted_artists = self.saved_artists_flattened();

    // Grab the ID of the target artist before sorting
    let target_artist_id = self.pending_artist_selection.take().and_then(|target| {
      let clamped = target.min(unsorted_artists.len().saturating_sub(1));
      unsorted_artists.get(clamped).and_then(|a| a.id.clone())
    });

    self.artists = unsorted_artists;
    self.sort_saved_artists();

    self.display_revisions.bump(DisplayDomain::Artist);

    let max_idx = self.artists.len().saturating_sub(1);

    // Resolve landing by artist ID after sorting
    if let Some(target_id) = target_artist_id {
      if let Some(pos) = self
        .artists
        .iter()
        .position(|a| a.id.as_deref() == Some(&target_id))
      {
        self.view.artists_list_index = pos;
        return;
      }
    }

    self.view.artists_list_index = self.view.artists_list_index.min(max_idx);
  }

  pub fn get_current_user_saved_artists_next(&mut self) {
    if !self.current_saved_artists_has_more() {
      return;
    }

    if let Some(cursor) = self.next_saved_artists_cursor() {
      // If this cursor is already fetching, ignore
      if self.saved_artists_prefetch_in_flight.as_deref() == Some(&cursor) {
        return;
      }

      self.saved_artists_prefetch_in_flight = Some(cursor.clone());
      self.dispatch(IoEvent::GetFollowedArtists(Some(cursor)));
    }
  }

  pub fn clear_saved_artists_in_flight(&mut self) {
    self.saved_artists_prefetch_in_flight = None;
    self.forget_pending_artist_selection();
  }

  pub fn get_current_user_saved_tracks_next(&mut self) {
    if !self.current_saved_tracks_has_more_tracks() {
      return;
    }

    if let Some(next_offset) = self.next_missing_saved_tracks_offset_continuous() {
      if self
        .library
        .saved_tracks
        .page_index_for_offset(next_offset)
        .is_some()
      {
        self.set_saved_tracks_to_table_continuous();
      } else if !self.saved_tracks_prefetch_in_flight.contains(&next_offset) {
        self.saved_tracks_prefetch_in_flight.insert(next_offset);
        self.dispatch(IoEvent::GetCurrentSavedTracks(Some(next_offset)));
      }
    }
  }

  pub fn get_current_user_saved_albums_next(&mut self) {
    let Some(current) = self.library.saved_albums.get_results(None) else {
      return;
    };
    if !current.has_next() {
      return;
    }
    let next_offset = current.offset + current.limit;
    if self
      .library
      .saved_albums
      .get_results(Some(self.library.saved_albums.index + 1))
      .is_some()
    {
      self.library_mut().saved_albums.index += 1;
    } else {
      self.dispatch(IoEvent::GetCurrentUserSavedAlbums(Some(next_offset)));
    }
    // Back to the top row, where the next page opens.
    self.view.album_list_index = 0;
  }

  /// Show a fetched saved-albums page; `first` starts the list over so a
  /// refetched first page drops the stale later pages.
  pub(crate) fn store_saved_albums_page(&mut self, mut page: Paged<SavedAlbumInfo>, first: bool) {
    // Every album on a saved-albums page is saved, so the album page's
    // heart can show its state without a separate save check.
    for saved_album in &page.items {
      if let Some(id) = saved_album.album.id.as_deref() {
        self.saved_album_ids_set_mut().insert(id.to_string());
      }
    }
    let library = self.library_mut();
    if first {
      library.saved_albums = ScrollableResultPages::new();
      library.album_places.clear();
    }
    for (place, saved_album) in (page.offset..).zip(&page.items) {
      if let (Some(id), true) = (&saved_album.album.id, saved_album.added_at.is_empty()) {
        library.album_places.insert(id.clone(), place);
      }
    }
    let albums = &mut library.saved_albums;
    // An album that was saved meanwhile is already on top of the list.
    let others = albums
      .pages
      .iter()
      .filter(|other| other.offset != page.offset);
    let shown: HashSet<String> = others
      .flat_map(|other| &other.items)
      .filter_map(|row| row.album.id.clone())
      .collect();
    page
      .items
      .retain(|row| row.album.id.as_ref().is_none_or(|id| !shown.contains(id)));
    match albums
      .pages
      .iter()
      .position(|cached| cached.offset == page.offset)
    {
      Some(slot) => {
        albums.pages[slot] = page;
        albums.index = slot;
      }
      None => albums.add_pages(page),
    }
    // Open in the order `default_sort_saved_albums` set, like Saved Artists.
    self.sort_saved_albums();
  }

  /// Show a fetched saved-shows page and mark its shows as saved; `first`
  /// starts the list over so a refetched first page drops the stale later pages.
  pub(crate) fn store_saved_shows_page(&mut self, page: Paged<ShowInfo>, first: bool) {
    let ids: Vec<String> = page
      .items
      .iter()
      .filter_map(|show| show.id.clone())
      .collect();
    self.saved_show_ids_set_mut().extend(ids);
    self.view.shows_list_index = 0;
    let shows = &mut self.library_mut().saved_shows;
    if first {
      *shows = ScrollableResultPages::new();
    }
    match shows
      .pages
      .iter()
      .position(|cached| cached.offset == page.offset)
    {
      Some(slot) => {
        shows.pages[slot] = page;
        shows.index = slot;
      }
      None => shows.add_pages(page),
    }
  }

  /// Drop the cached episodes: they belong to the show opened before.
  pub(crate) fn clear_show_episodes(&mut self) {
    self.display_revisions.bump(DisplayDomain::Show);
    self.library.show_episodes = ScrollableResultPages::new();
  }

  /// The id of the show the episode table shows.
  pub(crate) fn selected_show_id(&self) -> Option<&str> {
    match self.episode_table_context {
      EpisodeTableContext::Full => self.selected_show_full.as_ref()?.show.id.as_deref(),
      EpisodeTableContext::Simplified => self.selected_show_simplified.as_ref()?.show.id.as_deref(),
    }
  }

  /// Show a fetched episode page of the open show; `first` starts the list over.
  pub(crate) fn store_show_episodes_page(&mut self, page: Paged<EpisodeInfo>, first: bool) {
    // Only the show page draws episodes, so a page never resends the library.
    self.display_revisions.bump(DisplayDomain::Show);
    self.view.episode_list_index = 0;
    let episodes = &mut self.library.show_episodes;
    if first {
      *episodes = ScrollableResultPages::new();
    }
    match episodes
      .pages
      .iter()
      .position(|cached| cached.offset == page.offset)
    {
      Some(slot) => {
        episodes.pages[slot] = page;
        episodes.index = slot;
      }
      None => episodes.add_pages(page),
    }
  }

  pub fn get_current_user_saved_albums_previous(&mut self) {
    if self.library.saved_albums.index > 0 {
      self.library_mut().saved_albums.index -= 1;
    }
  }

  /// An album tap carries an offset. Only reuse a complete list for that album.
  #[cfg(feature = "streaming")]
  pub(crate) fn loaded_album_tracks(&self, uri: &str) -> Option<&[TrackInfo]> {
    let (album, tracks, total) = match self.album_table_context {
      AlbumTableContext::Full => {
        let album = &self.selected_album_full.as_ref()?.album;
        (album, &album.tracks, album.total_tracks?)
      }
      AlbumTableContext::Simplified => {
        let selected = self.selected_album_simplified.as_ref()?;
        (
          &selected.album,
          &selected.tracks.items,
          selected.tracks.total,
        )
      }
    };
    (album.uri.as_deref() == Some(uri) && tracks.len() == total as usize && total > 0)
      .then_some(tracks)
  }

  /// Open a saved album's track list from the visible saved-albums page.
  pub fn open_saved_album(&mut self, album_id: String) {
    let Some(album) = self
      .library
      .saved_albums
      .get_results(None)
      .and_then(|albums| {
        albums
          .items
          .iter()
          .find(|saved| saved.album.id.as_deref() == Some(album_id.as_str()))
      })
      .map(|saved| &saved.album)
    else {
      return;
    };
    // The library cache embeds only the first page of each album's
    // tracklist (50 tracks max); refetch longer albums in full.
    let cached_is_complete = match album.total_tracks {
      Some(total) => album.tracks.len() as u32 >= total,
      None => !album.tracks.is_empty(),
    };
    if !cached_is_complete {
      // GetAlbum sets the Full context and pushes AlbumTracks itself.
      self.dispatch(IoEvent::GetAlbum(album_id));
      return;
    }
    self.selected_album_full = Some(SelectedFullAlbum {
      album: album.clone(),
      selected_index: 0,
    });
    self.page_request = Some(album_id);
    self.album_table_context = AlbumTableContext::Full;
    self.display_revisions.bump(DisplayDomain::Album);
    self.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
  }

  /// Put a changed album on top of the loaded saved albums, or take it out.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn show_saved_album(&mut self, row: SavedAlbumInfo, saved: bool) {
    let Some(id) = row.album.id.clone() else {
      return;
    };
    let library = self.library_mut();
    library.album_places.remove(&id);
    change_library_row(
      library.saved_albums.pages.iter_mut().map(|p| &mut p.items),
      saved.then_some(row),
      |row| row.album.id.as_ref() == Some(&id),
    );
    if saved {
      self.saved_album_ids_set_mut().insert(id);
    } else {
      self.saved_album_ids_set_mut().remove(&id);
    }
    self.sort_saved_albums();
  }

  /// Put a changed show on top of the loaded saved shows, or take it out.
  #[cfg(feature = "youtube-music")]
  pub(crate) fn show_saved_show(&mut self, uri: &str, saved: bool) {
    let show = self.known_show(uri).filter(|_| saved).cloned();
    if saved {
      self.saved_show_ids_set_mut().insert(uri.to_string());
    } else {
      self.saved_show_ids_set_mut().remove(uri);
    }
    let pages = &mut self.library_mut().saved_shows.pages;
    change_library_row(pages.iter_mut().map(|page| &mut page.items), show, |row| {
      row.id.as_deref() == Some(uri)
    });
    if let Some(page) = pages.first_mut() {
      page.limit = page.items.len() as u32;
      page.total = page.limit;
    }
  }

  /// Put a changed artist on top of the loaded followed artists, or take it out.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn show_followed_artist(&mut self, artist: ArtistInfo, followed: bool) {
    let Some(id) = artist.id.clone() else {
      return;
    };
    let pages = &mut self.library_mut().saved_artists.pages;
    change_library_row(
      pages.iter_mut().map(|page| &mut page.items),
      followed.then_some(artist),
      |row| row.id.as_ref() == Some(&id),
    );
    if followed {
      self.followed_artist_ids_set_mut().insert(id);
    } else {
      self.followed_artist_ids_set_mut().remove(&id);
    }
    self.set_saved_artists_to_table_continuous();
  }

  /// Save or unsave the item playing right now, through the ownership order.
  pub fn toggle_save_current_item(&mut self) {
    let refused = self.strings().status.app.current_source_cannot_like;
    let uri = match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => Ok(track.id.as_ref().map(|id| id.uri())),
      PlayingItem::Spotify(PlayableItem::Episode(episode)) => Ok(Some(episode.id.uri())),
      PlayingItem::Spotify(_) | PlayingItem::Nothing => Ok(None),
      PlayingItem::QueuedSpotify(track) => track.uri.clone().ok_or(refused).map(Some),
      PlayingItem::NotSpotify => match self.playing_youtube_music_track() {
        Some(track) => Ok(track.uri.clone()),
        None => Err(refused),
      },
    };
    match uri {
      Ok(Some(uri)) => self.dispatch(IoEvent::ToggleSaveTrack(uri)),
      Ok(None) => {}
      Err(status) => self.set_status_message(status, 4),
    }
  }

  pub fn get_current_user_saved_shows_next(&mut self) {
    let shows = &self.library.saved_shows;
    if shows.get_results(Some(shows.index + 1)).is_some() {
      self.library_mut().saved_shows.index += 1;
    } else if let Some(page) = shows.get_results(None).filter(|page| page.has_next()) {
      self.dispatch(IoEvent::GetCurrentUserSavedShows(Some(
        page.offset + page.limit,
      )));
    }
  }

  pub fn get_current_user_saved_shows_previous(&mut self) {
    if self.library.saved_shows.index > 0 {
      self.library_mut().saved_shows.index -= 1;
    }
  }

  /// Next page of the open show's episodes; a no-op when no show is open.
  pub(crate) fn get_episode_table_next(&mut self) {
    let Some(show_id) = self.selected_episode_show_id() else {
      return;
    };
    let episodes = &self.library.show_episodes;
    if episodes.get_results(Some(episodes.index + 1)).is_some() {
      self.library_mut().show_episodes.index += 1;
    } else if let Some(page) = episodes.get_results(None).filter(|page| page.has_next()) {
      self.dispatch(IoEvent::GetCurrentShowEpisodes(
        show_id,
        Some(page.offset + page.limit),
      ));
    }
  }

  pub fn get_episode_table_previous(&mut self) {
    if self.library.show_episodes.index > 0 {
      self.library_mut().show_episodes.index -= 1;
    }
  }

  /// Resolve the currently selected show's id/URI (from the episode-table
  /// context). Returns `None` if the stored domain show has no id.
  pub(crate) fn selected_episode_show_id(&self) -> Option<String> {
    match self.episode_table_context {
      EpisodeTableContext::Full => self
        .selected_show_full
        .as_ref()
        .and_then(|s| s.show.id.clone()),
      EpisodeTableContext::Simplified => self
        .selected_show_simplified
        .as_ref()
        .and_then(|s| s.show.id.clone()),
    }
  }

  pub fn get_artist(&mut self, artist_id: String, input_artist_name: String) {
    let user_country = self.get_user_country();
    self.dispatch(IoEvent::GetArtist(
      artist_id,
      input_artist_name,
      user_country,
    ));
  }

  pub fn get_user_country(&self) -> Option<Country> {
    // `country` is stored as its ISO 3166-1 alpha-2 string (the multi-source
    // domain holds no rspotify types); re-derive the rspotify `Country` here at
    // the boundary, the same way IDs are re-parsed when dispatching IoEvents.
    let code = self
      .user
      .as_ref()
      .and_then(|user| user.country.as_deref())?;
    serde_json::from_value(serde_json::Value::String(code.to_string())).ok()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  #[test]
  fn reconcile_restores_selection_against_folders_first_order() {
    // Root order: P0, folderA, P1, folderB. Restore selection to P1.
    let mut app = App::default();
    // Keep this test about folder-first ordering; the community pin is covered
    // by its own tests.
    app.user_config.behavior.pin_community_playlist = false;
    *app.all_playlists_mut() = vec![
      playlist_info("00000000000000000000p0", "P0", "me", false),
      playlist_info("00000000000000000000p1", "P1", "me", false),
    ];
    *app.playlist_folder_items_mut() = vec![
      PlaylistFolderItem::Playlist {
        index: 0,
        current_id: 0,
      },
      PlaylistFolderItem::Folder(PlaylistFolder {
        generated_name: false,
        name: "A".to_string(),
        current_id: 0,
        target_id: 1,
      }),
      PlaylistFolderItem::Playlist {
        index: 1,
        current_id: 0,
      },
      PlaylistFolderItem::Folder(PlaylistFolder {
        generated_name: false,
        name: "B".to_string(),
        current_id: 0,
        target_id: 2,
      }),
    ];
    app.user_config.behavior.group_folders_first = true;

    app.restore_playlist_selection((Some("00000000000000000000p1".to_string()), 0, None));

    // Sorted display view is [A, B, P0, P1]; P1 is display index 3, which maps
    // to sidebar row 4 (row 0 is the leading "+ Add Playlist" entry).
    let idx = app
      .view
      .selected_playlist_index
      .expect("selection restored");
    assert_eq!(idx, 4);
    assert!(matches!(
      app.get_playlist_display_item_at(idx - 1),
      Some(PlaylistFolderItem::Playlist { index: 1, .. })
    ));
  }

  #[test]
  fn a_failed_refresh_after_an_overtaken_one_brings_the_complete_list_back() {
    let mut app = App::default();
    let playlists = ["a", "b"].map(|id| playlist_info(id, id, "me", false));
    let first_page = || Paged {
      items: playlists[..1].to_vec(),
      ..Default::default()
    };
    let complete = app.begin_playlists_refresh(first_page(), true);
    assert!(app.finish_playlists_refresh(complete, playlists.to_vec(), None, None));

    let overtaken = app.begin_playlists_refresh(first_page(), true);
    let failed = app.begin_playlists_refresh(first_page(), true);
    app.abort_playlists_refresh(overtaken);
    assert_eq!(app.all_playlists().len(), 1);
    app.abort_playlists_refresh(failed);

    assert_eq!(app.all_playlists(), &playlists);
    assert_eq!(app.playlist_folder_items().len(), 2);
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_failed_refresh_keeps_a_playlist_that_was_created_during_it() {
    let mut app = App::default();
    let playlists = ["a", "b"].map(|id| playlist_info(id, id, "me", false));
    let first_page = || Paged {
      items: playlists[..1].to_vec(),
      ..Default::default()
    };
    let complete = app.begin_playlists_refresh(first_page(), true);
    assert!(app.finish_playlists_refresh(complete, playlists.to_vec(), None, None));

    app.begin_playlists_refresh(first_page(), true);
    app.change_flat_playlists(|rows| rows.insert(0, playlist_info("new", "new", "me", false)));
    let failed = app.begin_playlists_refresh(first_page(), true);
    app.abort_playlists_refresh(failed);

    let names: Vec<_> = app.all_playlists().iter().map(|row| &row.name).collect();
    assert_eq!(names, ["new", "a", "b"]);
    assert_eq!(app.playlist_folder_items().len(), 3);
  }

  #[test]
  fn an_older_history_read_lands_only_until_a_newer_one_lands() {
    let mut app = App::default();
    let opened = app.begin_recently_played_read();
    let home = app.begin_recently_played_read();
    // A newer read that fails leaves the older answer free to land.
    assert!(app.land_recently_played_read(opened));
    assert!(app.land_recently_played_read(home));
    let late = app.begin_recently_played_read();
    let newest = app.begin_recently_played_read();
    assert!(app.land_recently_played_read(newest));
    assert!(app.recently_played_read_is_stale(late));
    assert!(!app.land_recently_played_read(late));
  }

  #[test]
  fn default_sort_recently_played_seeds_state_and_sorts_items() {
    let (tx, _rx) = channel();
    let mut config = UserConfig::new();
    config.behavior.default_sort_recently_played = "name:desc".to_string();
    let mut app = App::new(tx, config, Some(SystemTime::now()));
    assert_eq!(app.recently_played_sort.field, SortField::Name);
    assert_eq!(app.recently_played_sort.order, SortOrder::Descending);

    app.recently_played = Some(crate::core::pagination::CursorPaged {
      items: vec![
        queue_track(None, "Alpha"),
        queue_track(None, "Charlie"),
        queue_track(None, "Bravo"),
      ],
      limit: 3,
      next: None,
      cursor_after: None,
      total: None,
    });

    app.sort_recently_played_items();

    let names: Vec<_> = app
      .recently_played
      .as_ref()
      .unwrap()
      .items
      .iter()
      .map(|t| t.name.as_str())
      .collect();
    assert_eq!(names, vec!["Charlie", "Bravo", "Alpha"]);
  }

  #[test]
  fn a_radio_result_is_dropped_once_liked_songs_opened_after_the_request() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.get_recommendations_for_track_id("0000000000000000000001".to_string(), true);
    assert!(app.radio_result_is_current());

    app.reset_saved_tracks_view();

    assert!(!app.radio_result_is_current());
  }

  #[test]
  fn reset_saved_tracks_view_clears_cached_pages_and_bumps_generation() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.saved_tracks_prefetch_generation = 7;
    let saved_tracks_domain_page = crate::infra::network::mapping::map_page(
      &saved_tracks_page(
        0,
        2,
        &["0000000000000000000001", "0000000000000000000002"],
        false,
      ),
      |st| TrackInfo::from(&st.track),
    );
    app.library.saved_tracks.add_pages(saved_tracks_domain_page);
    app.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ]
    .into();
    app.view.track_table_index = 1;

    app.reset_saved_tracks_view();

    assert_eq!(app.saved_tracks_prefetch_generation, 8);
    assert!(app.library.saved_tracks.pages.is_empty());
    assert!(app.track_table.tracks.is_empty());
    assert_eq!(app.view.track_table_index, 0);
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SavedTracks)
    );
  }

  #[cfg(feature = "streaming")]
  mod queued_spotify_like {
    use super::*;
    use crate::infra::queue::QueueNowPlaying;
    use std::sync::mpsc::Receiver;

    /// An app whose cached playback context still names the suspended context's
    /// last Spotify track — the regression target: Like must never save it
    /// while the queue slot owns playback.
    #[allow(deprecated)]
    fn app_with_stale_context() -> (App, Receiver<IoEvent>) {
      let (tx, rx) = channel();
      let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
      app.current_playback_context = Some(CurrentPlaybackContext {
        device: Device {
          id: Some("native-device".to_string()),
          is_active: true,
          is_private_session: false,
          is_restricted: false,
          name: "spotatui".to_string(),
          _type: DeviceType::Computer,
          volume_percent: Some(50),
        },
        repeat_state: RepeatState::Off,
        shuffle_state: false,
        context: None,
        timestamp: Utc::now(),
        progress: None,
        is_playing: true,
        item: Some(PlayableItem::Track(FullTrack {
          album: SimplifiedAlbum::default(),
          artists: vec![SimplifiedArtist::default()],
          available_markets: Vec::new(),
          disc_number: 1,
          duration: chrono::Duration::milliseconds(180_000),
          explicit: false,
          external_ids: Default::default(),
          external_urls: Default::default(),
          href: None,
          id: Some(
            TrackId::from_id("0000000000000000000009")
              .unwrap()
              .into_static(),
          ),
          is_local: false,
          is_playable: Some(true),
          linked_from: None,
          restrictions: None,
          name: "Cached".to_string(),
          popularity: 50,
          preview_url: None,
          track_number: 1,
          r#type: rspotify::model::Type::Track,
        })),
        currently_playing_type: CurrentlyPlayingType::Track,
        actions: Actions::default(),
      });
      (app, rx)
    }

    #[test]
    fn like_saves_the_queued_spotify_track_not_the_cached_context_item() {
      let (mut app, rx) = app_with_stale_context();
      app.queue_now = Some(QueueNowPlaying::Spotify {
        track: queue_track(Some("spotify:track:queued"), "Queued"),
      });

      app.toggle_save_current_item();

      assert!(
        matches!(rx.try_recv(), Ok(IoEvent::ToggleSaveTrack(uri)) if uri == "spotify:track:queued"),
        "expected the queue slot's own track to be liked"
      );
      assert!(app.status_message.is_none());
    }

    #[test]
    fn like_for_uri_less_queued_track_never_falls_back_to_cached_context() {
      let (mut app, rx) = app_with_stale_context();
      app.queue_now = Some(QueueNowPlaying::Spotify {
        track: queue_track(None, "Queued"),
      });

      app.toggle_save_current_item();

      assert!(rx.try_recv().is_err(), "nothing may be dispatched");
      assert_eq!(
        app.status_message.as_deref(),
        Some("The current playback source cannot be liked")
      );
    }
  }

  #[test]
  fn playlist_sort_dispatches_for_current_playlist_table_id() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let sidebar_playlist = playlist_info(
      "37i9dQZF1DXcBWIGoYBM5M",
      "Sidebar Playlist",
      "spotatui-test-user",
      false,
    );
    let search_playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.all_playlists = vec![sidebar_playlist];
    app.view.active_playlist_index = Some(0);
    app.track_table.context = Some(TrackTableContext::PlaylistSearch);
    app.playlist_track_table_id = Some(search_playlist_id.clone());

    app.apply_sort_field(SortContext::PlaylistTracks, SortField::Name);

    match rx.recv().unwrap() {
      IoEvent::FetchAllPlaylistTracksAndSort(playlist_id) => {
        assert_eq!(playlist_id, search_playlist_id);
      }
      _ => panic!("expected playlist sort fetch"),
    }
  }

  fn saved_album_page(offset: u32, ids: &[&str], has_next: bool) -> Paged<SavedAlbumInfo> {
    Paged {
      items: ids
        .iter()
        .map(|id| SavedAlbumInfo {
          album: crate::core::plugin_api::AlbumInfo {
            id: Some(id.to_string()),
            ..Default::default()
          },
          added_at: String::new(),
        })
        .collect(),
      offset,
      limit: ids.len() as u32,
      total: 6,
      next: has_next.then(|| "https://example.com/me/albums?next".to_string()),
      previous: None,
    }
  }

  #[test]
  fn release_date_sort_puts_the_newest_saved_album_first_when_descending() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut page = saved_album_page(0, &["mid", "undated", "new", "old"], false);
    let dates = [Some("2019-06"), None, Some("2024-05-17"), Some("1999")];
    for (item, date) in page.items.iter_mut().zip(dates) {
      item.album.release_date = date.map(str::to_string);
    }
    app.library.saved_albums.upsert_page_by_offset(page);

    // The first press sorts ascending, the second flips to descending.
    app.apply_sort_field(SortContext::SavedAlbums, SortField::ReleaseDate);
    app.apply_sort_field(SortContext::SavedAlbums, SortField::ReleaseDate);

    let ids: Vec<&str> = app.library.saved_albums.pages[0]
      .items
      .iter()
      .filter_map(|a| a.album.id.as_deref())
      .collect();
    assert_eq!(ids, ["new", "mid", "old", "undated"]);
  }

  #[test]
  fn a_later_page_does_not_bring_an_album_that_moved_to_the_top() {
    let mut app = App::default();
    app.store_saved_albums_page(saved_album_page(0, &["a", "b"], true), true);
    let again = saved_album_page(0, &["c"], false).items.remove(0);
    app.show_saved_album(again, true);
    app.store_saved_albums_page(saved_album_page(2, &["c", "d"], false), false);

    let pages = app.library().saved_albums.pages.iter();
    let rows = pages.flat_map(|page| &page.items);
    let copies = rows.filter(|row| row.album.id.as_deref() == Some("c"));
    assert_eq!(copies.count(), 1);
  }

  #[test]
  fn albums_without_a_save_date_sort_by_their_place_in_the_library() {
    let mut app = App::default();
    app.store_saved_albums_page(saved_album_page(0, &["newest", "middle"], true), true);
    app.store_saved_albums_page(saved_album_page(2, &["older", "oldest"], false), false);
    let order = |app: &App| {
      let pages = &app.library.saved_albums.pages;
      let ids = pages.iter().flat_map(|page| &page.items);
      ids
        .map(|saved| saved.album.id.clone().unwrap())
        .collect::<Vec<_>>()
    };

    app.apply_sort_field(SortContext::SavedAlbums, SortField::DateAdded);
    assert_eq!(order(&app), ["middle", "newest", "oldest", "older"]);
    app.apply_sort_field(SortContext::SavedAlbums, SortField::Default);
    assert_eq!(order(&app), ["newest", "middle", "older", "oldest"]);
  }

  #[test]
  fn an_album_that_is_saved_again_goes_on_top() {
    let mut app = App::default();
    for field in [SortField::Default, SortField::DateAdded] {
      app.album_sort = SortState {
        field,
        order: SortOrder::Descending,
      };
      app.store_saved_albums_page(saved_album_page(0, &["new", "middle", "old"], false), true);
      let old = app.library.saved_albums.pages[0].items[2].clone();

      app.show_saved_album(old.clone(), false);
      assert_eq!(saved_album_ids(&app), ["new", "middle"]);
      app.show_saved_album(old, true);
      assert_eq!(saved_album_ids(&app), ["old", "new", "middle"]);
    }
  }

  #[test]
  fn a_saved_album_with_no_known_length_is_read_before_it_opens() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.store_saved_albums_page(saved_album_page(0, &["ytmusic:album:a"], false), true);

    app.open_saved_album("ytmusic:album:a".to_string());

    assert!(
      matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event)) if matches!(&*event, IoEvent::GetAlbum(id) if id == "ytmusic:album:a"))
    );
    assert_ne!(app.get_current_route().id, RouteId::AlbumTracks);
  }

  fn saved_album_ids(app: &App) -> Vec<&str> {
    app.library.saved_albums.pages[0]
      .items
      .iter()
      .filter_map(|a| a.album.id.as_deref())
      .collect()
  }

  fn app_with_saved_albums_in_library_order() -> App {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let mut page = saved_album_page(0, &["zebra", "apple", "mango"], false);
    let added = [
      "2024-05-17T00:00:00+00:00",
      "2020-01-01T00:00:00+00:00",
      "2010-01-01T00:00:00+00:00",
    ];
    let names = ["Zebra", "Apple", "Mango"];
    for ((item, at), name) in page.items.iter_mut().zip(added).zip(names) {
      item.added_at = at.to_string();
      item.album.name = name.to_string();
    }
    app.library.saved_albums.upsert_page_by_offset(page);
    app
  }

  #[test]
  fn default_sort_restores_the_saved_album_library_order() {
    let mut app = app_with_saved_albums_in_library_order();

    app.apply_sort_field(SortContext::SavedAlbums, SortField::Name);
    assert_eq!(saved_album_ids(&app), ["apple", "mango", "zebra"]);

    app.apply_sort_field(SortContext::SavedAlbums, SortField::Default);
    assert_eq!(saved_album_ids(&app), ["zebra", "apple", "mango"]);
  }

  #[test]
  fn stored_saved_albums_page_follows_the_default_sort() {
    let (tx, _rx) = channel();
    let mut config = UserConfig::new();
    config.behavior.default_sort_saved_albums = "name".to_string();
    let mut app = App::new(tx, config, Some(SystemTime::now()));
    let mut page = saved_album_page(0, &["zebra", "apple", "mango"], false);
    let names = ["Zebra", "Apple", "Mango"];
    for (item, name) in page.items.iter_mut().zip(names) {
      item.album.name = name.to_string();
    }

    app.store_saved_albums_page(page, true);

    assert_eq!(saved_album_ids(&app), ["apple", "mango", "zebra"]);
  }

  #[test]
  fn default_sort_twice_keeps_the_newest_saved_album_first() {
    let mut app = app_with_saved_albums_in_library_order();

    app.apply_sort_field(SortContext::SavedAlbums, SortField::Name);
    app.apply_sort_field(SortContext::SavedAlbums, SortField::Default);
    app.apply_sort_field(SortContext::SavedAlbums, SortField::Default);

    assert_eq!(saved_album_ids(&app), ["zebra", "apple", "mango"]);
  }

  #[test]
  fn saved_albums_next_fetches_the_following_offset_and_resets_the_cursor() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .library
      .saved_albums
      .upsert_page_by_offset(saved_album_page(0, &["a1", "a2"], true));
    app.view.album_list_index = 1;

    app.get_current_user_saved_albums_next();

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetCurrentUserSavedAlbums(Some(2)))
    ));
    assert_eq!(app.view.album_list_index, 0);
  }

  #[test]
  fn saved_albums_next_on_the_final_page_fetches_nothing() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .library
      .saved_albums
      .upsert_page_by_offset(saved_album_page(0, &["a1", "a2"], false));
    app.view.album_list_index = 1;

    app.get_current_user_saved_albums_next();

    assert!(rx.try_recv().is_err());
    assert_eq!(app.view.album_list_index, 1);
    assert_eq!(app.library.saved_albums.index, 0);
  }

  #[test]
  fn saved_albums_next_flips_to_a_cached_page_without_fetching() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .library
      .saved_albums
      .upsert_page_by_offset(saved_album_page(0, &["a1", "a2"], true));
    app
      .library
      .saved_albums
      .upsert_page_by_offset(saved_album_page(2, &["a3", "a4"], true));
    app.view.album_list_index = 1;

    app.get_current_user_saved_albums_next();

    assert!(rx.try_recv().is_err());
    assert_eq!(app.library.saved_albums.index, 1);
    assert_eq!(app.view.album_list_index, 0);
  }

  #[test]
  fn a_saved_albums_page_marks_its_albums_saved() {
    let mut app = App::default();
    app.store_saved_albums_page(saved_album_page(0, &["a1", "a2"], true), true);
    app.store_saved_albums_page(saved_album_page(2, &["a3"], false), false);

    assert!(app.saved_album_ids_set().contains("a1"));
    assert!(app.saved_album_ids_set().contains("a2"));
    assert!(app.saved_album_ids_set().contains("a3"));
  }

  #[test]
  fn a_saved_albums_page_fetched_again_replaces_its_cached_copy() {
    let mut app = App::default();
    app.store_saved_albums_page(saved_album_page(0, &["a1", "a2"], true), true);
    app.store_saved_albums_page(saved_album_page(2, &["a3", "a4"], true), false);

    // Reopening Albums fetches the first page again, which drops the stale
    // later pages so a save/unsave cannot leave a duplicate or a gap behind.
    app.store_saved_albums_page(saved_album_page(0, &["b1", "b2"], true), true);

    let albums = &app.library.saved_albums;
    assert_eq!(albums.pages.len(), 1);
    assert_eq!(albums.index, 0);
    assert_eq!(albums.pages[0].items[0].album.id.as_deref(), Some("b1"));

    // The second page is fetched fresh, not read from a stale cached copy.
    app.get_current_user_saved_albums_next();
    app.store_saved_albums_page(saved_album_page(2, &["a3", "a4"], true), false);
    assert_eq!(app.library.saved_albums.pages.len(), 2);
    assert_eq!(app.library.saved_albums.index, 1);
  }

  #[test]
  fn an_unsave_refetch_of_the_first_page_drops_the_stale_second_page() {
    let mut app = App::default();
    // Two cached pages; the user is viewing the second.
    app.store_saved_albums_page(saved_album_page(0, &["a1", "a2"], true), true);
    app.store_saved_albums_page(saved_album_page(2, &["a3", "a4"], true), false);
    app.library.saved_albums.index = 1;

    // Unsaving a1 refetches the first page (now a2, a3) as a fresh first load.
    app.store_saved_albums_page(saved_album_page(0, &["a2", "a3"], true), true);

    // a3 must no longer linger in a stale second page.
    let ids: Vec<&str> = app
      .library
      .saved_albums
      .pages
      .iter()
      .flat_map(|page| page.items.iter())
      .filter_map(|saved| saved.album.id.as_deref())
      .collect();
    assert_eq!(ids, ["a2", "a3"]);
  }

  #[test]
  fn background_saved_index_stops_when_the_offset_cannot_advance() {
    let mut app = App::default();
    for (offset, limit) in [(0, 50), (50, 0), (100, 50)] {
      app.saved_tracks_mut().upsert_page_by_offset(Paged {
        offset,
        limit,
        next: Some("next".into()),
        ..Default::default()
      });
    }
    app.refresh_saved_tracks_table();
    assert_eq!(app.library.saved_tracks.index, 1);
    assert_eq!(app.saved_tracks_prefix(), (Vec::new(), 1, true));
  }

  #[test]
  fn saved_tracks_prefix_stops_at_the_first_gap_in_the_cache() {
    let mut app = App::default();
    let page = |offset: u32, ids: &[&str]| Paged {
      items: ids
        .iter()
        .map(|id| TrackInfo::from(&full_track(id, id)))
        .collect(),
      offset,
      limit: 2,
      total: 6,
      next: Some("next".to_string()),
      previous: None,
    };
    app
      .library
      .saved_tracks
      .upsert_page_by_offset(page(0, &["t1", "t2"]));
    app
      .library
      .saved_tracks
      .upsert_page_by_offset(page(4, &["t5", "t6"]));

    let (tracks, last_page, has_more) = app.saved_tracks_prefix();

    assert_eq!(tracks.len(), 2);
    assert_eq!(last_page, 0);
    assert!(has_more);
    assert_eq!(App::default().saved_tracks_prefix(), (vec![], 0, false));

    let mut last = page(2, &["t3", "t4"]);
    last.next = None;
    app.library.saved_tracks.upsert_page_by_offset(last);

    let (tracks, last_page, has_more) = app.saved_tracks_prefix();

    assert_eq!(tracks.len(), 4);
    assert_eq!(last_page, 1);
    assert!(!has_more);
  }

  /// A Liked Songs page of the shape the network layer caches it in.
  fn saved_track_page(offset: u32, ids: &[&str], has_next: bool) -> Paged<TrackInfo> {
    Paged {
      items: ids
        .iter()
        .enumerate()
        .map(|(index, id)| TrackInfo::from(&full_track(id, &format!("Track {offset}-{index}"))))
        .collect(),
      limit: ids.len() as u32,
      next: has_next.then(|| "https://example.com/me/tracks?next".to_string()),
      offset,
      previous: None,
      total: 4,
    }
  }

  /// A Liked Songs table over a cache of `pages`, whose every id is in the liked
  /// set — the state `try_search_saved_tracks_from_cached_pages` reads.
  fn saved_track_search_app(pages: &[(u32, &[&str], bool)]) -> App {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    for (offset, ids, has_next) in pages {
      app
        .library
        .saved_tracks
        .upsert_page_by_offset(saved_track_page(*offset, ids, *has_next));
      for id in *ids {
        app.liked_song_ids_set_mut().insert(id.to_string());
      }
    }
    app.set_saved_tracks_to_table_continuous();
    app
  }

  fn cached_track_names(app: &App) -> Vec<String> {
    app
      .track_table
      .tracks
      .iter()
      .map(|track| track.name.clone())
      .collect()
  }

  #[test]
  fn appending_a_saved_page_reuses_the_unshared_table() {
    let mut app = saved_track_search_app(&[(0, &["0000000000000000000001"], true)]);
    app.note_display_changes();
    let before = Arc::as_ptr(&app.track_table.tracks);
    app.store_saved_tracks_page(saved_track_page(1, &["0000000000000000000002"], false));
    app.refresh_saved_tracks_table();
    assert_eq!(Arc::as_ptr(&app.track_table.tracks), before);
    assert_eq!(app.track_table.tracks.len(), 2);
    assert!(app.table_is_saved_prefix());
  }

  #[cfg(feature = "gui")]
  #[test]
  fn incremental_liked_marks_ignore_unliked_rows_and_rescan_after_shrink() {
    let mut app = saved_track_search_app(&[(0, &["0000000000000000000001"], true)]);
    app.note_display_changes();
    app
      .library
      .saved_tracks
      .upsert_page_by_offset(saved_track_page(1, &["0000000000000000000002"], false));
    app.note_liked_marks_changes();
    assert_eq!(app.liked_marks_view().len(), 1);
    app.library.saved_tracks.pages.pop();
    app.note_liked_marks_changes();
    assert_eq!(app.liked_marks_view().len(), 1);
  }

  #[test]
  fn joining_a_gap_keeps_the_published_snapshot_and_resolves_the_parked_cursor() {
    let mut app = saved_track_search_app(&[
      (0, &["0000000000000000000001"], true),
      (2, &["0000000000000000000003"], false),
    ]);
    app.note_display_changes();
    let first = app.track_table_view.tracks.clone();
    app.select_row_when_next_page_lands(2);
    app.store_saved_tracks_page(saved_track_page(1, &["0000000000000000000002"], true));
    app.refresh_saved_tracks_table();
    app.note_display_changes();

    assert_eq!(first.len(), 1);
    assert_eq!(
      cached_track_names(&app),
      ["Track 0-0", "Track 1-0", "Track 2-0"]
    );
    assert_eq!(app.view.track_table_index, 2);
    assert_eq!(app.library.saved_tracks.index, 2);
    assert!(Arc::ptr_eq(
      &app.track_table.tracks,
      &app.track_table_view.tracks
    ));
  }

  #[test]
  fn appending_saved_tracks_never_reuses_a_different_table_of_the_same_length() {
    let mut app = saved_track_search_app(&[(0, &["0000000000000000000001"], true)]);
    assert!(app.table_is_saved_prefix());
    Arc::make_mut(&mut app.track_table.tracks)[0].name = "Edited table".into();
    assert!(!app.table_is_saved_prefix());
    app.store_saved_tracks_page(saved_track_page(1, &["0000000000000000000002"], false));
    app.refresh_saved_tracks_table();
    assert_eq!(cached_track_names(&app), ["Track 0-0", "Track 1-0"]);
    assert!(app.table_is_saved_prefix());
    app.library_mut().saved_tracks.pages[0].items[0].name = "Corrected".into();
    assert!(!app.table_is_saved_prefix());
    app.refresh_saved_tracks_table();
    assert_eq!(cached_track_names(&app), ["Corrected", "Track 1-0"]);
  }

  #[test]
  fn growing_a_replaced_saved_page_refreshes_existing_row_metadata() {
    let mut app = saved_track_search_app(&[(0, &["0000000000000000000001"], true)]);
    app.note_display_changes();
    let mut first = saved_track_page(0, &["0000000000000000000001"], true);
    first.items[0].name = "Corrected".into();
    app.store_saved_tracks_page(first);
    app.store_saved_tracks_page(saved_track_page(1, &["0000000000000000000002"], false));
    app.refresh_saved_tracks_table();
    assert_eq!(cached_track_names(&app), ["Corrected", "Track 1-0"]);
  }

  #[test]
  fn saved_track_search_filters_the_complete_liked_cache() {
    let mut app = saved_track_search_app(&[
      (
        0,
        &["0000000000000000000001", "0000000000000000000002"],
        true,
      ),
      (
        2,
        &["0000000000000000000003", "0000000000000000000004"],
        false,
      ),
    ]);
    app.view.track_table_index = 1;
    app.select_row_when_next_page_lands(1);

    assert!(app.try_search_saved_tracks_from_cached_pages("track 2-1"));

    assert!(app.is_saved_track_filter_active());
    assert_eq!(app.active_saved_track_filter.as_deref(), Some("track 2-1"));
    assert_eq!(cached_track_names(&app), vec!["Track 2-1"]);
    assert_eq!(
      app.view.track_table_index, 0,
      "the cursor resets onto the hits"
    );
    assert!(
      app.pending_track_table_selection.is_none(),
      "a row parked for the unfiltered page is dropped"
    );
  }

  #[test]
  fn saved_track_search_skips_tracks_unliked_this_session() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    )]);
    // Unliked from the table: the id leaves the liked set the filter reads.
    app
      .liked_song_ids_set_mut()
      .remove("0000000000000000000002");

    assert!(app.try_search_saved_tracks_from_cached_pages("track 0"));

    assert_eq!(cached_track_names(&app), vec!["Track 0-0"]);
  }

  #[test]
  fn saved_track_search_is_refused_off_the_liked_songs_table() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    )]);
    app.track_table.context = Some(TrackTableContext::MyPlaylists);

    assert!(!app.try_search_saved_tracks_from_cached_pages("track 0"));

    assert!(!app.is_saved_track_filter_active());
    assert_eq!(app.track_table.tracks.len(), 2, "the rows are untouched");
  }

  #[test]
  fn saved_track_search_waits_for_the_whole_cache() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    )]);
    assert!(
      !app.library.saved_tracks.is_complete(),
      "a page still follows, so a match could hide below the cache"
    );

    assert!(!app.try_search_saved_tracks_from_cached_pages("track 0-1"));

    assert!(!app.is_saved_track_filter_active());
    assert_eq!(app.track_table.tracks.len(), 2, "the rows are untouched");
  }

  #[test]
  fn a_late_liked_page_does_not_replace_the_filtered_rows() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    )]);
    assert!(app.try_search_saved_tracks_from_cached_pages("track 0-1"));

    // The prefetched page lands while the filter is up.
    app
      .library
      .saved_tracks
      .upsert_page_by_offset(saved_track_page(2, &["0000000000000000000003"], true));
    app.refresh_saved_tracks_table();

    assert_eq!(cached_track_names(&app), vec!["Track 0-1"]);
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SavedTracks)
    );
  }

  #[test]
  fn clearing_the_saved_track_filter_restores_the_cached_liked_view() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    )]);
    app.view.track_table_index = 1;
    app.select_row_when_next_page_lands(1);
    assert!(app.try_search_saved_tracks_from_cached_pages("track 0-1"));
    app.view.input_context = InputContext::SavedTrackSearch;

    app.clear_saved_track_filter();

    assert!(!app.is_saved_track_filter_active());
    assert_eq!(app.view.input_context, InputContext::GlobalSearch);
    assert_eq!(cached_track_names(&app), vec!["Track 0-0", "Track 0-1"]);
    assert_eq!(app.view.track_table_index, 0, "the parked row is dropped");
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SavedTracks)
    );
  }

  #[test]
  fn clearing_the_saved_track_filter_empties_a_table_with_no_cache() {
    let mut app = saved_track_search_app(&[(
      0,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    )]);
    assert!(app.try_search_saved_tracks_from_cached_pages("track 0-1"));
    app.saved_tracks_mut().clear();

    app.clear_saved_track_filter();

    assert!(!app.is_saved_track_filter_active());
    assert!(app.track_table.tracks.is_empty());
    assert_eq!(app.view.track_table_index, 0);
  }

  #[test]
  fn reopening_liked_songs_drops_an_active_filter() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    app.active_saved_track_filter = Some("track 0-1".to_string());
    app.track_table.tracks = vec![TrackInfo::from(&full_track(
      "0000000000000000000002",
      "Track 0-1",
    ))]
    .into();

    app.open_library_section(LibraryTarget::LikedSongs);

    assert!(!app.is_saved_track_filter_active());
    assert!(app.track_table.tracks.is_empty());
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetCurrentSavedTracks(None))
    ));
  }

  fn saved_artist_page(ids: &[&str], has_next: bool) -> CursorPaged<ArtistInfo> {
    CursorPaged {
      items: ids
        .iter()
        .map(|id| ArtistInfo {
          id: Some(id.to_string()),
          name: format!("Artist {id}"),
          ..Default::default()
        })
        .collect(),
      limit: ids.len() as u32,
      total: None,
      next: has_next.then(|| {
        format!(
          "https://example.com/me/following?after={}",
          ids.last().unwrap_or(&"")
        )
      }),
      cursor_after: has_next.then(|| ids.last().unwrap_or(&"").to_string()),
    }
  }

  #[test]
  fn current_saved_artists_has_more_and_cursor_reflect_cached_pages() {
    let mut app = App::default();

    // Empty pages: no more, no cursor
    assert!(!app.current_saved_artists_has_more());
    assert_eq!(app.next_saved_artists_cursor(), None);

    // Final page (has_next = false): no more, no cursor
    app
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a1", "a2"], false));
    assert!(!app.current_saved_artists_has_more());
    assert_eq!(app.next_saved_artists_cursor(), None);

    // Page with more following: reports true and returns cursor_after
    let mut app_with_more = App::default();
    app_with_more
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a1", "a2"], true));
    assert!(app_with_more.current_saved_artists_has_more());
    assert_eq!(
      app_with_more.next_saved_artists_cursor(),
      Some("a2".to_string())
    );
  }

  #[test]
  fn saved_artists_next_dispatches_with_cursor_and_guards_in_flight() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a1", "a2"], true));

    // First fetch: dispatches event and sets in-flight marker
    app.get_current_user_saved_artists_next();

    assert_eq!(app.saved_artists_prefetch_in_flight.as_deref(), Some("a2"));
    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetFollowedArtists(Some(cursor))) if cursor == "a2"
    ));

    // Second immediate fetch with same cursor: ignored by in-flight guard!
    app.get_current_user_saved_artists_next();
    assert!(
      rx.try_recv().is_err(),
      "duplicate in-flight fetch must be ignored"
    );
  }

  #[test]
  fn saved_artists_next_on_final_page_does_nothing() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a1", "a2"], false));

    app.get_current_user_saved_artists_next();

    assert!(rx.try_recv().is_err());
    assert!(app.saved_artists_prefetch_in_flight.is_none());
  }

  #[test]
  fn clear_saved_artists_in_flight_resets_guard_and_pending_selection() {
    let mut app = App {
      saved_artists_prefetch_in_flight: Some("cursor_token".to_string()),
      pending_artist_selection: Some(15),
      ..Default::default()
    };

    app.clear_saved_artists_in_flight();

    assert!(app.saved_artists_prefetch_in_flight.is_none());
    assert!(app.pending_artist_selection.is_none());
  }

  #[test]
  fn artists_of_the_library_in_the_background_keep_the_cursor_of_the_screen() {
    let mut app = App::default();
    app.set_active_source(Source::YouTubeMusic);
    app.store_saved_artists_page(0, None, saved_artist_page(&["a1", "a2", "a3"], false));
    app.view.artists_list_index = 2;

    app.with_library(Source::Spotify, |app| {
      app.store_saved_artists_page(0, None, saved_artist_page(&["b1"], false));
    });

    assert_eq!(app.view.artists_list_index, 2);
    assert_eq!(app.artists.len(), 3);
  }

  #[test]
  fn a_change_of_the_hidden_artists_leaves_the_cursor_of_the_screen() {
    let mut app = App::default();
    app.view.artists_list_index = 30;
    let artist = ArtistInfo {
      id: Some("ytmusic:artist:a".to_string()),
      uri: None,
      name: "Band".to_string(),
      image_url: None,
    };
    app.with_library(Source::YouTubeMusic, |app| {
      app.show_followed_artist(artist, true);
    });
    assert_eq!(app.view.artists_list_index, 30);
  }

  #[test]
  fn saved_artists_flattened_deduplicates_by_artist_id() {
    let mut app = App::default();
    // Page 1 has ["a1", "a2"]
    app
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a1", "a2"], true));
    // Page 2 has ["a2", "a3"] (duplicate "a2"!)
    app
      .library_mut()
      .saved_artists
      .add_pages(saved_artist_page(&["a2", "a3"], false));

    app.set_saved_artists_to_table_continuous();

    // Verifies the `continue; // Skip duplicate` line was executed
    assert_eq!(app.artists.len(), 3);
    let ids: Vec<&str> = app.artists.iter().filter_map(|a| a.id.as_deref()).collect();
    assert_eq!(ids, vec!["a1", "a2", "a3"]);
  }
}
