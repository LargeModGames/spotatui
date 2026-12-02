use super::*;

/// Minimal source-agnostic snapshot of the signed-in user, used for playlist
/// ownership checks and market/country resolution. Holds only string fields so
/// no `rspotify::model` type leaks into [`App`] state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserInfo {
  pub id: String,
  pub display_name: Option<String>,
  /// ISO 3166-1 alpha-2 country code (e.g. `"US"`), when known.
  pub country: Option<String>,
}

/// State backing the recap popup.
#[derive(Clone, Debug)]
pub struct RecapPromptState {
  pub path: PathBuf,
  pub listens: usize,
  /// The year of the December year recap; `None` for the monthly recap.
  pub year: Option<i32>,
}

// Is it possible to compose enums?
#[derive(PartialEq, Debug)]
pub enum TrackTableContext {
  MyPlaylists,
  AlbumSearch,
  PlaylistSearch,
  SavedTracks,
  RecommendedTracks,
  LocalPlaylist,
  SubsonicPlaylist,
  YouTubePlaylist,
  QobuzPlaylist,
  AppleMusicPlaylist,
}

/// The five search result pages. Their cursors and focus are `App.view`'s
/// `search_*` fields.
#[derive(Default)]
pub struct SearchResult {
  /// The query these results answer; `None` for a search that did not name one.
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub query: Option<String>,
  pub albums: Option<crate::core::pagination::Paged<crate::core::plugin_api::AlbumInfo>>,
  pub artists: Option<crate::core::pagination::Paged<crate::core::plugin_api::ArtistInfo>>,
  pub playlists: Option<crate::core::pagination::Paged<crate::core::plugin_api::PlaylistInfo>>,
  pub tracks: Option<crate::core::pagination::Paged<crate::core::plugin_api::TrackInfo>>,
  pub shows: Option<crate::core::pagination::Paged<crate::core::plugin_api::ShowInfo>>,
}

/// The shared track table's rows and what they are. Its cursor is
/// `App.view.track_table_index`, its scroll offset `view.track_table_scroll_offset`.
#[derive(Default)]
pub struct TrackTable {
  pub tracks: Vec<TrackInfo>,
  pub context: Option<TrackTableContext>,
}

/// The track table as the TrackTable revision last counted it.
#[derive(Default)]
pub struct TrackTableView {
  /// The list the rows belong to; `None` while it loads, or for a table that is not a playlist.
  pub uri: Option<String>,
  pub tracks: Vec<TrackInfo>,
  pub has_more: bool,
  /// Each row's position in its Spotify playlist, for a remove; `None` for any other table.
  pub positions: Option<Vec<usize>>,
  /// The seed track id when the rows are that track's recommendations.
  pub radio: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PendingTrackSelection {
  Index(usize),
}

#[cfg(feature = "cover-art")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewInputSource {
  #[default]
  Keyboard,
  Mouse,
}

#[cfg(feature = "cover-art")]
#[derive(Clone, Debug)]
pub(crate) enum BrowsePreviewItem {
  Track(TrackInfo),
  Playlist(PlaylistInfo),
  Artist(crate::core::plugin_api::ArtistInfo),
  Album(crate::core::plugin_api::AlbumInfo),
  Show(crate::core::plugin_api::ShowInfo),
}

#[cfg(feature = "cover-art")]
impl BrowsePreviewItem {
  pub(crate) fn title(&self, strings: &crate::core::i18n::Strings) -> String {
    match self {
      Self::Track(track) => track.display_name(strings).to_string(),
      Self::Playlist(playlist) => playlist.display_name(strings).to_string(),
      Self::Artist(artist) => artist.name.clone(),
      Self::Album(album) => album.name.clone(),
      Self::Show(show) => show.name.clone(),
    }
  }

  pub(crate) fn image_url(&self) -> Option<&str> {
    match self {
      Self::Track(track) => track.image_url.as_deref(),
      Self::Playlist(playlist) => playlist.image_url.as_deref(),
      Self::Artist(artist) => artist.image_url.as_deref(),
      Self::Album(album) => album.image_url.as_deref(),
      Self::Show(show) => show.image_url.as_deref(),
    }
  }
}

#[cfg(feature = "cover-art")]
#[derive(Clone, Debug)]
pub(crate) struct HoveredPreviewItem {
  pub route: RouteId,
  pub active_block: ActiveBlock,
  pub item: BrowsePreviewItem,
}

impl App {
  pub fn replace_track_table_tracks(&mut self, tracks: Vec<TrackInfo>) {
    #[cfg(feature = "cover-art")]
    let rows_changed = self.track_table.tracks != tracks;
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.playlist_track_positions = None;

    let track_count = tracks.len();
    self.track_table.tracks = tracks;
    #[cfg(feature = "cover-art")]
    if rows_changed {
      self.view.hovered_preview_item = None;
    }
    if track_count > 0 {
      if let Some(pending) = self.pending_track_table_selection.take() {
        self.view.track_table_index = match pending {
          // Short of the parked row while more pages load: wait for them on the last row.
          PendingTrackSelection::Index(index)
            if index >= track_count && self.track_table_has_more_rows() =>
          {
            self.pending_track_table_selection = Some(pending);
            track_count - 1
          }
          PendingTrackSelection::Index(index) => index.min(track_count.saturating_sub(1)),
        };
      } else {
        self.clamp_track_table_cursor();
      }
    } else {
      self.view.track_table_index = 0;
    }
  }

  /// Show `tracks` in the shared table with the cursor on the top row.
  pub(crate) fn set_track_table(&mut self, tracks: Vec<TrackInfo>, context: TrackTableContext) {
    // Another list replaced the Music one: its later pages must not land here.
    if context != TrackTableContext::AppleMusicPlaylist {
      self.cancel_apple_music_browse();
    }
    #[cfg(feature = "cover-art")]
    let rows_changed = self.track_table.tracks != tracks;
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.track_table.tracks = tracks;
    self.track_table.context = Some(context);
    self.view.track_table_index = 0;
    #[cfg(feature = "cover-art")]
    if rows_changed {
      self.view.hovered_preview_item = None;
    }
  }

  /// Keep the track table cursor inside the rows the table holds now.
  pub(crate) fn clamp_track_table_cursor(&mut self) {
    let max_index = self.track_table.tracks.len().saturating_sub(1);
    if self.view.track_table_index > max_index {
      self.view.track_table_index = max_index;
    }
  }

  /// The Spotify track ids among the search results that are in Liked Songs.
  pub(crate) fn search_liked_ids(&self) -> Vec<String> {
    self
      .search_results
      .tracks
      .iter()
      .flat_map(|page| &page.items)
      .filter(|track| {
        track
          .uri
          .as_deref()
          .is_some_and(|uri| uri.starts_with("spotify:track:"))
      })
      .filter_map(|track| track.id.clone())
      .filter(|id| self.liked_song_ids_set.contains(id))
      .collect()
  }

  /// Bump Search when the liked marks of its results change; they land after the results.
  pub(super) fn note_search_liked_changes(&mut self) {
    let liked = self.search_liked_ids();
    if liked != self.search_liked_view {
      self.search_liked_view = liked;
      self.display_revisions.bump(DisplayDomain::Search);
    }
  }

  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  /// The liked track ids among the track table, the album page, the artist's top
  /// tracks, recently played and Liked Songs, sorted.
  pub(crate) fn visible_liked_ids(&self) -> Vec<String> {
    let album: &[TrackInfo] = match self.album_table_context {
      AlbumTableContext::Full => self
        .selected_album_full
        .as_ref()
        .map_or(&[], |selected| &selected.album.tracks),
      AlbumTableContext::Simplified => self
        .selected_album_simplified
        .as_ref()
        .map_or(&[], |selected| &selected.tracks.items),
    };
    let liked: std::collections::BTreeSet<&String> = self
      .track_table
      .tracks
      .iter()
      .chain(album)
      .chain(self.artist.iter().flat_map(|artist| &artist.top_tracks))
      .chain(self.recently_played.iter().flat_map(|page| &page.items))
      .chain(
        self
          .library
          .saved_tracks
          .pages
          .iter()
          .flat_map(|page| &page.items),
      )
      .filter_map(|track| track.id.as_ref())
      .filter(|id| self.liked_song_ids_set.contains(*id))
      .collect();
    liked.into_iter().cloned().collect()
  }

  /// Bump LikedMarks when the liked state of a visible row changes.
  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub(super) fn note_liked_marks_changes(&mut self) {
    #[cfg(feature = "gui")]
    {
      let liked = self.visible_liked_ids();
      if liked != self.liked_marks_view {
        self.liked_marks_view = liked;
        self.display_revisions.bump(DisplayDomain::LikedMarks);
      }
    }
  }

  /// The liked marks the LikedMarks revision counted.
  #[cfg(feature = "gui")]
  pub(crate) fn liked_marks_view(&self) -> &[String] {
    &self.liked_marks_view
  }

  /// The playlist the track table holds, once its rows landed.
  fn track_table_uri(&self) -> Option<String> {
    match self.track_table.context {
      Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch)
        if self.pending_playlist_open.is_none() =>
      {
        self.playlist_track_table_id.as_ref().map(|id| id.uri())
      }
      Some(
        TrackTableContext::LocalPlaylist
        | TrackTableContext::SubsonicPlaylist
        | TrackTableContext::YouTubePlaylist
        | TrackTableContext::QobuzPlaylist
        | TrackTableContext::AppleMusicPlaylist,
      ) => self.source_table_uri.clone(),
      _ => None,
    }
  }

  /// Bump TrackTable when its rows or their list change; many producers write the table.
  pub(super) fn note_track_table_changes(&mut self) {
    let uri = self.track_table_uri();
    let has_more = self.track_table_has_more_rows();
    let positions = match self.track_table.context {
      Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch) if uri.is_some() => {
        self.playlist_track_positions.clone()
      }
      _ => None,
    };
    let radio = match self.track_table.context {
      Some(TrackTableContext::RecommendedTracks) => self.radio_seed_id.clone(),
      _ => None,
    };
    let view = &self.track_table_view;
    if view.uri == uri
      && view.has_more == has_more
      && view.positions == positions
      && view.radio == radio
      && view.tracks == self.track_table.tracks
    {
      return;
    }
    self.track_table_view = TrackTableView {
      uri,
      tracks: self.track_table.tracks.clone(),
      has_more,
      positions,
      radio,
    };
    self.display_revisions.bump(DisplayDomain::TrackTable);
  }

  /// The track table the TrackTable revision counted.
  #[cfg(feature = "gui")]
  pub(crate) fn track_table_view(&self) -> &TrackTableView {
    &self.track_table_view
  }

  /// Name the seed track of the recommendation rows the caller writes with it.
  pub(crate) fn set_radio_seed_id(&mut self, id: Option<String>) {
    self.radio_seed_id = id;
  }

  /// Start a radio request; its rows may land until another list opens in the table.
  pub(super) fn begin_radio_request(&mut self) {
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.radio_epoch = Some(self.track_table_epoch);
  }

  /// No other list opened in the track table since the last radio request.
  pub(crate) fn radio_result_is_current(&self) -> bool {
    self.radio_epoch == Some(self.track_table_epoch)
  }

  pub(crate) fn search_results(&self) -> &SearchResult {
    &self.search_results
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn note_keyboard_input(&mut self) {
    self.view.preview_input_source = PreviewInputSource::Keyboard;
    self.clear_hovered_preview_item();
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn note_mouse_input(&mut self) {
    self.view.preview_input_source = PreviewInputSource::Mouse;
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn clear_hovered_preview_item(&mut self) {
    self.view.hovered_preview_item = None;
    self.view.hovered_playlist_index = None;
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn set_hovered_playlist_index(&mut self, index: usize) {
    self.view.hovered_playlist_index = Some(index);
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn set_hovered_preview_item(
    &mut self,
    route: RouteId,
    active_block: ActiveBlock,
    item: BrowsePreviewItem,
  ) {
    self.view.hovered_preview_item = Some(HoveredPreviewItem {
      route,
      active_block,
      item,
    });
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn preview_item(&self) -> Option<BrowsePreviewItem> {
    let route = self.get_current_route();
    if self.view.preview_input_source == PreviewInputSource::Mouse {
      if let Some(hovered) = &self.view.hovered_preview_item {
        if hovered.route == route.id
          && (hovered.active_block == route.active_block
            || hovered.active_block == route.hovered_block)
        {
          return Some(hovered.item.clone());
        }
      }
    }
    self
      .preview_playlist()
      .map(BrowsePreviewItem::Playlist)
      .or_else(|| self.selected_preview_item())
  }

  #[cfg(all(test, feature = "cover-art"))]
  pub(crate) fn preview_track_name(&self) -> Option<String> {
    match self.preview_item()? {
      BrowsePreviewItem::Track(track) => Some(track.name),
      _ => None,
    }
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn selected_preview_item(&self) -> Option<BrowsePreviewItem> {
    if let Some(item) = self.selected_search_preview_item() {
      return Some(item);
    }
    self.selected_preview_track().map(BrowsePreviewItem::Track)
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn selected_search_preview_item(&self) -> Option<BrowsePreviewItem> {
    let route = self.get_current_route();
    if route.id != RouteId::Search || route.active_block != ActiveBlock::SearchResultBlock {
      return None;
    }
    let block = self.view.search_selected_block;
    let index = match block {
      SearchResultBlock::AlbumSearch => self.view.search_selected_album_index?,
      SearchResultBlock::SongSearch => self.view.search_selected_tracks_index?,
      SearchResultBlock::ArtistSearch => self.view.search_selected_artists_index?,
      SearchResultBlock::PlaylistSearch => self.view.search_selected_playlists_index?,
      SearchResultBlock::ShowSearch => self.view.search_selected_shows_index?,
      SearchResultBlock::Empty => return None,
    };
    self.search_preview_item_at_index(block, index)
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn search_preview_item_at_index(
    &self,
    block: SearchResultBlock,
    index: usize,
  ) -> Option<BrowsePreviewItem> {
    let results = self.search_results();
    match block {
      SearchResultBlock::AlbumSearch => results
        .albums
        .as_ref()?
        .items
        .get(index)
        .cloned()
        .map(BrowsePreviewItem::Album),
      SearchResultBlock::SongSearch => results
        .tracks
        .as_ref()?
        .items
        .get(index)
        .cloned()
        .map(BrowsePreviewItem::Track),
      SearchResultBlock::ArtistSearch => results
        .artists
        .as_ref()?
        .items
        .get(index)
        .cloned()
        .map(BrowsePreviewItem::Artist),
      SearchResultBlock::PlaylistSearch => results
        .playlists
        .as_ref()?
        .items
        .get(index)
        .cloned()
        .map(BrowsePreviewItem::Playlist),
      SearchResultBlock::ShowSearch => results
        .shows
        .as_ref()?
        .items
        .get(index)
        .cloned()
        .map(BrowsePreviewItem::Show),
      SearchResultBlock::Empty => None,
    }
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn browse_preview_panel_art_requests(
    &self,
    max: usize,
  ) -> Vec<crate::core::art::CoverArtRequest> {
    fn cover_art_request_for_track(track: &TrackInfo) -> Option<crate::core::art::CoverArtRequest> {
      #[cfg(feature = "local-files")]
      if let Some(uri) = track.uri.as_deref() {
        if uri.starts_with("file://") {
          if let Ok(path) = crate::infra::local::file_uri_to_path(uri) {
            return Some(crate::core::art::CoverArtRequest::LocalFile {
              key: uri.to_string(),
              path,
            });
          }
        }
      }
      track
        .image_url
        .as_ref()
        .map(|url| crate::core::art::CoverArtRequest::Url(url.clone()))
    }

    let route = self.get_current_route();
    let mut out: Vec<crate::core::art::CoverArtRequest> = Vec::new();
    let push_request = |request: crate::core::art::CoverArtRequest,
                        out: &mut Vec<crate::core::art::CoverArtRequest>| {
      if out.len() >= max {
        return;
      }
      if !out.iter().any(|r| r.key() == request.key()) {
        out.push(request);
      }
    };

    match route.id {
      RouteId::Search if route.active_block == ActiveBlock::SearchResultBlock => {
        let block = self.view.search_selected_block;
        let (selected, offset, len): (usize, usize, usize) = match block {
          SearchResultBlock::SongSearch => (
            self.view.search_selected_tracks_index.unwrap_or(0),
            self.view.search_tracks_scroll_offset.get(),
            self
              .search_results()
              .tracks
              .as_ref()
              .map_or(0, |p| p.items.len()),
          ),
          SearchResultBlock::AlbumSearch => (
            self.view.search_selected_album_index.unwrap_or(0),
            self.view.search_albums_scroll_offset.get(),
            self
              .search_results()
              .albums
              .as_ref()
              .map_or(0, |p| p.items.len()),
          ),
          SearchResultBlock::ArtistSearch => (
            self.view.search_selected_artists_index.unwrap_or(0),
            self.view.search_artists_scroll_offset.get(),
            self
              .search_results()
              .artists
              .as_ref()
              .map_or(0, |p| p.items.len()),
          ),
          SearchResultBlock::PlaylistSearch => (
            self.view.search_selected_playlists_index.unwrap_or(0),
            self.view.search_playlists_scroll_offset.get(),
            self
              .search_results()
              .playlists
              .as_ref()
              .map_or(0, |p| p.items.len()),
          ),
          SearchResultBlock::ShowSearch => (
            self.view.search_selected_shows_index.unwrap_or(0),
            self.view.search_shows_scroll_offset.get(),
            self
              .search_results()
              .shows
              .as_ref()
              .map_or(0, |p| p.items.len()),
          ),
          SearchResultBlock::Empty => return out,
        };
        let start = offset.min(len.saturating_sub(1));
        let end = (start + 30).min(len);
        for i in start..end {
          if let Some(item) = self.search_preview_item_at_index(block, i) {
            let request = match &item {
              BrowsePreviewItem::Track(track) => cover_art_request_for_track(track),
              _ => item
                .image_url()
                .map(|url| crate::core::art::CoverArtRequest::Url(url.to_string())),
            };
            if let Some(request) = request {
              push_request(request, &mut out);
            }
          }
        }
        let _ = selected;
      }
      RouteId::TrackTable | RouteId::Recommendations
        if route.active_block == ActiveBlock::TrackTable =>
      {
        let offset = self.view.track_table_scroll_offset.get();
        let len = self.track_table.tracks.len();
        let start = offset.min(len.saturating_sub(1));
        let end = (start + 30).min(len);
        for i in start..end {
          if let Some(track) = self.track_table.tracks.get(i) {
            if let Some(request) = cover_art_request_for_track(track) {
              push_request(request, &mut out);
            }
          }
        }
      }
      RouteId::RecentlyPlayed if route.active_block == ActiveBlock::RecentlyPlayed => {
        let len = self.recently_played.as_ref().map_or(0, |p| p.items.len());
        let start = self.view.recently_played_index.saturating_sub(15).min(len);
        let end = (start + 30).min(len);
        if let Some(page) = self.recently_played.as_ref() {
          for i in start..end {
            if let Some(track) = page.items.get(i) {
              if let Some(request) = cover_art_request_for_track(track) {
                push_request(request, &mut out);
              }
            }
          }
        }
      }
      RouteId::AlbumTracks if route.active_block == ActiveBlock::AlbumTracks => {
        match self.album_table_context {
          AlbumTableContext::Full => {
            if let Some(selected) = self.selected_album_full.as_ref() {
              let len = selected.album.tracks.len();
              let start = self
                .view
                .saved_album_tracks_index
                .saturating_sub(15)
                .min(len);
              let end = (start + 30).min(len);
              for i in start..end {
                if let Some(mut track) = selected.album.tracks.get(i).cloned() {
                  if track.image_url.is_none() {
                    track.image_url = selected.album.image_url.clone();
                  }
                  if let Some(request) = cover_art_request_for_track(&track) {
                    push_request(request, &mut out);
                  }
                }
              }
            }
          }
          AlbumTableContext::Simplified => {
            if let Some(selected) = self.selected_album_simplified.as_ref() {
              let len = selected.tracks.items.len();
              let start = selected.selected_index.saturating_sub(15).min(len);
              let end = (start + 30).min(len);
              for i in start..end {
                if let Some(mut track) = selected.tracks.items.get(i).cloned() {
                  if track.image_url.is_none() {
                    track.image_url = selected.album.image_url.clone();
                  }
                  if let Some(request) = cover_art_request_for_track(&track) {
                    push_request(request, &mut out);
                  }
                }
              }
            }
          }
        }
      }
      RouteId::Artist if route.active_block == ActiveBlock::ArtistBlock => {
        if let Some(artist) = self.artist.as_ref() {
          if artist.artist_selected_block == ArtistBlock::TopTracks {
            let len = artist.top_tracks.len();
            let start = artist.selected_top_track_index.saturating_sub(15).min(len);
            let end = (start + 30).min(len);
            for i in start..end {
              if let Some(track) = artist.top_tracks.get(i) {
                if let Some(request) = cover_art_request_for_track(track) {
                  push_request(request, &mut out);
                }
              }
            }
          }
        }
      }
      RouteId::Queue if route.active_block == ActiveBlock::Queue => {
        let len = self.native_queue.len();
        let idx = self.view.queue_selected_index.saturating_sub(1);
        let start = idx.saturating_sub(15).min(len.saturating_sub(1));
        let end = (start + 30).min(len);
        for i in start..end {
          if let Some(track) = self.native_queue.get(i) {
            if let Some(request) = cover_art_request_for_track(track) {
              push_request(request, &mut out);
            }
          }
        }
      }
      _ => {}
    }
    out
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn selected_preview_track(&self) -> Option<TrackInfo> {
    let route = self.get_current_route();
    let index = match route.id {
      RouteId::Search => self.view.search_selected_tracks_index?,
      RouteId::TrackTable | RouteId::Recommendations => self.view.track_table_index,
      RouteId::AlbumTracks => match self.album_table_context {
        AlbumTableContext::Full => self.view.saved_album_tracks_index,
        AlbumTableContext::Simplified => self.selected_album_simplified.as_ref()?.selected_index,
      },
      RouteId::RecentlyPlayed => self.view.recently_played_index,
      RouteId::Artist => self.artist.as_ref()?.selected_top_track_index,
      RouteId::Queue => self.view.queue_selected_index.checked_sub(1)?,
      RouteId::CreatePlaylist => self.view.create_playlist_selected_result,
      _ => return None,
    };
    self.preview_track_at_index(index, route.active_block)
  }

  #[cfg(feature = "cover-art")]
  pub(crate) fn hover_preview_track_at_index(&self, index: usize) -> Option<TrackInfo> {
    let block = self.get_current_route().hovered_block;
    self.preview_track_at_index(index, block)
  }

  #[cfg(feature = "cover-art")]
  fn preview_track_at_index(&self, index: usize, block: ActiveBlock) -> Option<TrackInfo> {
    let route = self.get_current_route();
    match route.id {
      RouteId::Search => {
        if block != ActiveBlock::SearchResultBlock
          || self.view.search_selected_block != SearchResultBlock::SongSearch
        {
          return None;
        }
        self
          .search_results
          .tracks
          .as_ref()?
          .items
          .get(index)
          .cloned()
      }
      RouteId::TrackTable | RouteId::Recommendations => {
        if block != ActiveBlock::TrackTable {
          return None;
        }
        self.track_table.tracks.get(index).cloned()
      }
      RouteId::AlbumTracks => {
        if block != ActiveBlock::AlbumTracks {
          return None;
        }
        let mut track = match self.album_table_context {
          AlbumTableContext::Full => self
            .selected_album_full
            .as_ref()?
            .album
            .tracks
            .get(index)?
            .clone(),
          AlbumTableContext::Simplified => self
            .selected_album_simplified
            .as_ref()?
            .tracks
            .items
            .get(index)?
            .clone(),
        };
        let album_art = match self.album_table_context {
          AlbumTableContext::Full => self
            .selected_album_full
            .as_ref()?
            .album
            .image_url
            .as_deref(),
          AlbumTableContext::Simplified => self
            .selected_album_simplified
            .as_ref()?
            .album
            .image_url
            .as_deref(),
        };
        if track.image_url.is_none() {
          track.image_url = album_art.map(str::to_string);
        }
        Some(track)
      }
      RouteId::RecentlyPlayed => {
        if block != ActiveBlock::RecentlyPlayed {
          return None;
        }
        self.recently_played.as_ref()?.items.get(index).cloned()
      }
      RouteId::Artist => {
        if block != ActiveBlock::ArtistBlock {
          return None;
        }
        let artist = self.artist.as_ref()?;
        if artist.artist_selected_block != ArtistBlock::TopTracks {
          return None;
        }
        artist.top_tracks.get(index).cloned()
      }
      RouteId::Queue => {
        if block != ActiveBlock::Queue {
          return None;
        }
        self.native_queue.get(index).cloned()
      }
      RouteId::CreatePlaylist => {
        if block != ActiveBlock::CreatePlaylistForm {
          return None;
        }
        match self.view.create_playlist_focus {
          CreatePlaylistFocus::SearchResults => {
            self.create_playlist_search_results.get(index).cloned()
          }
          CreatePlaylistFocus::AddedTracks => self.create_playlist_tracks.get(index).cloned(),
          CreatePlaylistFocus::SearchInput => None,
        }
      }
      _ => None,
    }
  }

  /// Replace every search page, keeping each cursor inside its new page.
  pub(crate) fn set_search_results(&mut self, results: SearchResult) {
    #[cfg(feature = "cover-art")]
    {
      self.view.hovered_preview_item = None;
    }
    self.search_results = results;
    self.clamp_search_cursors();
    self.display_revisions.bump(DisplayDomain::Search);
  }

  /// Keep every search cursor inside its page after the pages were replaced:
  /// a shorter page must never leave a cursor past its end.
  fn clamp_search_cursors(&mut self) {
    let pages = &self.search_results;
    clamp_cursor(
      &mut self.view.search_selected_tracks_index,
      page_len(&pages.tracks),
    );
    clamp_cursor(
      &mut self.view.search_selected_artists_index,
      page_len(&pages.artists),
    );
    clamp_cursor(
      &mut self.view.search_selected_album_index,
      page_len(&pages.albums),
    );
    clamp_cursor(
      &mut self.view.search_selected_playlists_index,
      page_len(&pages.playlists),
    );
    clamp_cursor(
      &mut self.view.search_selected_shows_index,
      page_len(&pages.shows),
    );
  }

  /// Test seed: a `view` write in a test outside `tui/` is counted by `view_writes_outside_tui`.
  #[cfg(test)]
  pub(crate) fn select_track_row(&mut self, index: usize) {
    self.view.track_table_index = index;
  }

  pub(crate) fn select_search_result_row(
    &mut self,
    block: SearchResultBlock,
    index: Option<usize>,
  ) {
    self.view.search_selected_tracks_index = None;
    self.view.search_selected_album_index = None;
    self.view.search_selected_artists_index = None;
    self.view.search_selected_playlists_index = None;
    self.view.search_selected_shows_index = None;
    match block {
      SearchResultBlock::AlbumSearch => self.view.search_selected_album_index = index,
      SearchResultBlock::SongSearch => self.view.search_selected_tracks_index = index,
      SearchResultBlock::ArtistSearch => self.view.search_selected_artists_index = index,
      SearchResultBlock::PlaylistSearch => self.view.search_selected_playlists_index = index,
      SearchResultBlock::ShowSearch => self.view.search_selected_shows_index = index,
      SearchResultBlock::Empty => {}
    }
    self.view.search_selected_block = block;
  }

  /// Park a row index for the page a `LoadMore` is about to fetch; the next
  /// `replace_track_table_tracks` moves the cursor there.
  pub fn select_row_when_next_page_lands(&mut self, index: usize) {
    self.pending_track_table_selection = Some(PendingTrackSelection::Index(index));
  }

  pub(crate) fn select_artist_when_next_page_lands(&mut self, index: usize) {
    self.pending_artist_selection = Some(index);
  }

  /// Drop a row parked for an in-flight page: the user moved on since.
  pub(crate) fn forget_pending_row_selection(&mut self) {
    self.pending_track_table_selection = None;
  }

  fn track_table_has_more_rows(&self) -> bool {
    match self.track_table.context {
      Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch) => {
        self.current_playlist_has_more_tracks()
      }
      Some(TrackTableContext::SavedTracks) => self.current_saved_tracks_has_more_tracks(),
      _ => false,
    }
  }

  #[cfg(test)]
  pub(crate) fn pending_track_table_selection(&self) -> Option<PendingTrackSelection> {
    self.pending_track_table_selection
  }
}

fn page_len<T>(page: &Option<Paged<T>>) -> usize {
  page.as_ref().map(|p| p.items.len()).unwrap_or(0)
}

fn clamp_cursor(index: &mut Option<usize>, len: usize) {
  *index = match (*index, len) {
    (_, 0) => None,
    (Some(i), len) => Some(i.min(len - 1)),
    (None, _) => None,
  };
}

#[cfg(test)]
mod tests {
  use super::*;

  fn page_of(len: usize) -> Option<Paged<u32>> {
    Some(Paged {
      items: (0..len as u32).collect(),
      total: len as u32,
      ..Default::default()
    })
  }

  /// Replacing a long page (e.g. 21 playlists, selected index 20) with a
  /// shorter one (e.g. 2 playlists) must clamp the selected index into range
  /// instead of leaving it pointing past the end — this is the root cause of
  /// panic-1 (unchecked `.items[selected_index]` indexing downstream).
  #[test]
  fn clamp_selects_last_valid_index_when_new_page_is_shorter() {
    let mut index = Some(20);
    let new_page = page_of(2);
    clamp_cursor(&mut index, page_len(&new_page));
    assert_eq!(index, Some(1));
  }

  #[test]
  fn clamp_resets_to_none_when_new_page_is_empty() {
    let mut index = Some(20);
    let empty_page: Option<Paged<u32>> = page_of(0);
    clamp_cursor(&mut index, page_len(&empty_page));
    assert_eq!(index, None);

    let mut index = Some(0);
    let none_page: Option<Paged<u32>> = None;
    clamp_cursor(&mut index, page_len(&none_page));
    assert_eq!(index, None);
  }

  #[test]
  fn clamp_leaves_in_range_index_untouched() {
    let mut index = Some(1);
    let new_page = page_of(5);
    clamp_cursor(&mut index, page_len(&new_page));
    assert_eq!(index, Some(1));
  }

  #[test]
  fn clamp_leaves_none_as_none_when_page_is_nonempty() {
    let mut index = None;
    let new_page = page_of(5);
    clamp_cursor(&mut index, page_len(&new_page));
    assert_eq!(index, None);
  }

  #[test]
  fn replacing_search_results_clamps_a_stale_cursor_and_bumps_the_search_revision() {
    use crate::core::test_helpers::playlist_info;
    let mut app = App::default();
    app.view.search_selected_playlists_index = Some(20);
    let before = app.display_revisions().get(DisplayDomain::Search);

    app.set_search_results(SearchResult {
      playlists: Some(Paged {
        items: vec![playlist_info("p1", "One", "owner", false)],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });

    assert_eq!(app.view.search_selected_playlists_index, Some(0));
    assert_eq!(
      app.display_revisions().get(DisplayDomain::Search),
      before + 1
    );
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn album_preview_uses_its_own_selection_and_falls_back_to_album_art() {
    use crate::core::plugin_api::AlbumInfo;
    use crate::core::test_helpers::full_track;

    let album_art = "https://example.com/album";
    let track_art = "https://example.com/track";
    let mut first = TrackInfo::from(&full_track("0000000000000000000001", "First"));
    first.image_url = Some(track_art.to_string());
    let mut second = TrackInfo::from(&full_track("0000000000000000000002", "Second"));
    second.image_url = None;
    let album = AlbumInfo {
      image_url: Some(album_art.to_string()),
      ..Default::default()
    };
    let mut app = App::default();
    app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
    app.selected_album_full = Some(SelectedFullAlbum {
      album: AlbumInfo {
        tracks: vec![first.clone(), second.clone()],
        ..album.clone()
      },
      selected_index: 0,
    });
    app.selected_album_simplified = Some(SelectedAlbum {
      album,
      tracks: Paged {
        items: vec![first, second],
        total: 2,
        ..Default::default()
      },
      selected_index: 1,
    });

    for (context, name, art) in [
      (AlbumTableContext::Full, "First", track_art),
      (AlbumTableContext::Simplified, "Second", album_art),
    ] {
      app.album_table_context = context;
      let track = app.selected_preview_track().unwrap();
      assert_eq!(track.name, name);
      assert_eq!(track.image_url.as_deref(), Some(art));
      let requests = app.browse_preview_panel_art_requests(10);
      assert_eq!(
        requests
          .iter()
          .map(|request| request.key())
          .collect::<Vec<_>>(),
        [track_art, album_art]
      );
    }
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovered_song_is_used_when_mouse_was_the_last_input() {
    use crate::core::test_helpers::full_track;

    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    let tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "First")),
      TrackInfo::from(&full_track("0000000000000000000002", "Second")),
    ];
    app.set_track_table(tracks.clone(), TrackTableContext::SavedTracks);
    app.select_track_row(1);
    app.set_hovered_preview_item(
      RouteId::TrackTable,
      ActiveBlock::TrackTable,
      BrowsePreviewItem::Track(tracks[0].clone()),
    );
    app.note_mouse_input();

    assert_eq!(app.preview_track_name(), Some("First".to_string()));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn replacing_the_track_table_clears_a_stale_hovered_preview() {
    use crate::core::test_helpers::full_track;

    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    let tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "First")),
      TrackInfo::from(&full_track("0000000000000000000002", "Second")),
    ];
    app.set_track_table(tracks.clone(), TrackTableContext::SavedTracks);
    app.select_track_row(1);
    app.set_hovered_preview_item(
      RouteId::TrackTable,
      ActiveBlock::TrackTable,
      BrowsePreviewItem::Track(tracks[0].clone()),
    );
    app.note_mouse_input();
    assert_eq!(app.preview_track_name(), Some("First".to_string()));

    let replacement = TrackInfo::from(&full_track("0000000000000000000003", "Replacement"));
    app.set_track_table(vec![replacement], TrackTableContext::SavedTracks);

    assert_eq!(app.preview_track_name(), Some("Replacement".to_string()));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn replacing_the_track_table_with_the_same_rows_keeps_the_hovered_preview() {
    use crate::core::test_helpers::full_track;

    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    let tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "First")),
      TrackInfo::from(&full_track("0000000000000000000002", "Second")),
    ];
    app.set_track_table(tracks.clone(), TrackTableContext::SavedTracks);
    app.select_track_row(1);
    app.set_hovered_preview_item(
      RouteId::TrackTable,
      ActiveBlock::TrackTable,
      BrowsePreviewItem::Track(tracks[0].clone()),
    );
    app.note_mouse_input();

    app.replace_track_table_tracks(tracks);

    assert_eq!(app.preview_track_name(), Some("First".to_string()));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn every_search_result_type_provides_a_preview_and_prefetches_its_art() {
    use crate::core::plugin_api::{AlbumInfo, ArtistInfo, ShowInfo};
    use crate::core::test_helpers::{full_track, playlist_info};

    let mut song = TrackInfo::from(&full_track("0000000000000000000001", "Song Name"));
    song.image_url = Some("https://example.com/song".to_string());
    let mut playlist = playlist_info("playlist", "Playlist Name", "Owner", false);
    playlist.image_url = Some("https://example.com/playlist".to_string());
    let mut app = App::default();
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app.set_search_results(SearchResult {
      albums: Some(Paged {
        items: vec![AlbumInfo {
          name: "Album Name".to_string(),
          image_url: Some("https://example.com/album".to_string()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      artists: Some(Paged {
        items: vec![ArtistInfo {
          name: "Artist Name".to_string(),
          image_url: Some("https://example.com/artist".to_string()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      playlists: Some(Paged {
        items: vec![playlist],
        total: 1,
        ..Default::default()
      }),
      shows: Some(Paged {
        items: vec![ShowInfo {
          name: "Show Name".to_string(),
          image_url: Some("https://example.com/show".to_string()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      tracks: Some(Paged {
        items: vec![song],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });

    for (block, title, art) in [
      (SearchResultBlock::AlbumSearch, "Album Name", "album"),
      (SearchResultBlock::ArtistSearch, "Artist Name", "artist"),
      (
        SearchResultBlock::PlaylistSearch,
        "Playlist Name",
        "playlist",
      ),
      (SearchResultBlock::ShowSearch, "Show Name", "show"),
      (SearchResultBlock::SongSearch, "Song Name", "song"),
    ] {
      app.select_search_result_row(block, Some(0));
      assert_eq!(
        app.selected_preview_item().unwrap().title(app.strings()),
        title
      );
      let requests = app.browse_preview_panel_art_requests(10);
      assert_eq!(requests.len(), 1, "{block:?}");
      assert_eq!(requests[0].key(), format!("https://example.com/{art}"));
      assert!(app.search_preview_item_at_index(block, 1).is_none());
    }

    app.select_search_result_row(SearchResultBlock::Empty, None);
    assert!(app.selected_preview_item().is_none());
    assert!(app.browse_preview_panel_art_requests(10).is_empty());
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn track_table_prefetch_skips_missing_and_duplicate_art_and_limits_requests() {
    use crate::core::test_helpers::full_track;

    let urls = [
      "https://example.com/first",
      "https://example.com/second",
      "https://example.com/third",
    ];
    let template = TrackInfo::from(&full_track("0000000000000000000001", "Song"));
    let tracks = [
      None,
      Some(urls[0]),
      Some(urls[0]),
      Some(urls[1]),
      Some(urls[2]),
    ]
    .map(|url| TrackInfo {
      image_url: url.map(str::to_string),
      ..template.clone()
    });
    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_track_table(tracks.into(), TrackTableContext::SavedTracks);

    for max in [0, 2, 10] {
      let requests = app.browse_preview_panel_art_requests(max);
      assert_eq!(
        requests
          .iter()
          .map(|request| request.key())
          .collect::<Vec<_>>(),
        urls[..max.min(urls.len())]
      );
    }
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn prefetch_and_highlighted_track_follow_the_active_browse_panel() {
    use crate::core::pagination::CursorPaged;
    use crate::core::test_helpers::full_track;

    let mut track = TrackInfo::from(&full_track("0000000000000000000001", "Song"));
    let url = "https://example.com/cover";
    track.image_url = Some(url.to_string());
    let mut app = App::default();
    app.recently_played = Some(CursorPaged {
      items: vec![track.clone()],
      ..Default::default()
    });
    app.artist = Some(Artist {
      artist_id: "artist".to_string(),
      artist_name: "Artist".to_string(),
      image_url: None,
      albums: Paged::default(),
      related_artists: Vec::new(),
      top_tracks: vec![track.clone()],
      selected_album_index: 0,
      selected_related_artist_index: 0,
      selected_top_track_index: 0,
      artist_hovered_block: ArtistBlock::TopTracks,
      artist_selected_block: ArtistBlock::TopTracks,
    });
    app.native_queue.push(track.clone());

    for (route, block) in [
      (RouteId::RecentlyPlayed, ActiveBlock::RecentlyPlayed),
      (RouteId::Artist, ActiveBlock::ArtistBlock),
      (RouteId::Queue, ActiveBlock::Queue),
    ] {
      app.push_navigation_stack(route, block);
      assert_eq!(app.hover_preview_track_at_index(0), Some(track.clone()));
      assert!(app.hover_preview_track_at_index(1).is_none());
      let requests = app.browse_preview_panel_art_requests(10);
      assert_eq!(requests.len(), 1);
      assert_eq!(requests[0].key(), url);
    }
    // Queue row zero is Now Playing, not the first upcoming song.
    assert!(app.selected_preview_track().is_none());

    app.pop_navigation_stack();
    app.artist.as_mut().unwrap().artist_selected_block = ArtistBlock::Albums;
    assert!(app.selected_preview_track().is_none());
    assert!(app.browse_preview_panel_art_requests(10).is_empty());
  }

  #[cfg(all(feature = "cover-art", feature = "local-files"))]
  #[test]
  fn preview_prefetch_reads_local_art_from_the_audio_file() {
    use crate::core::art::CoverArtRequest;
    use crate::core::test_helpers::full_track;

    #[cfg(windows)]
    let path = PathBuf::from(r"C:\Music\A Song.flac");
    #[cfg(not(windows))]
    let path = PathBuf::from("/music/A Song.flac");
    let uri = url::Url::from_file_path(&path).unwrap().to_string();
    let mut track = TrackInfo::from(&full_track("0000000000000000000001", "Song"));
    track.uri = Some(uri.clone());
    track.image_url = Some("https://example.com/fallback".to_string());
    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_track_table(vec![track], TrackTableContext::SavedTracks);

    assert!(matches!(
      app.browse_preview_panel_art_requests(10).as_slice(),
      [CoverArtRequest::LocalFile { key, path: requested_path }]
        if key == &uri && requested_path == &path
    ));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn keyboard_input_reverts_the_preview_to_the_selected_song() {
    use crate::core::test_helpers::full_track;

    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    let tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "First")),
      TrackInfo::from(&full_track("0000000000000000000002", "Second")),
    ];
    app.set_track_table(tracks.clone(), TrackTableContext::SavedTracks);
    app.select_track_row(1);
    app.set_hovered_preview_item(
      RouteId::TrackTable,
      ActiveBlock::TrackTable,
      BrowsePreviewItem::Track(tracks[0].clone()),
    );
    app.note_mouse_input();
    app.note_keyboard_input();

    assert_eq!(app.preview_track_name(), Some("Second".to_string()));
  }
}
