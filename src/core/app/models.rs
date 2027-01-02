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
  /// The video rows of a YouTube search; `None` for every other source.
  pub videos: Option<crate::core::pagination::Paged<crate::core::plugin_api::TrackInfo>>,
  pub shows: Option<crate::core::pagination::Paged<crate::core::plugin_api::ShowInfo>>,
}

/// The shared track table's rows and what they are. Its cursor is
/// `App.view.track_table_index`, its scroll offset `view.track_table_scroll_offset`.
#[derive(Default)]
pub struct TrackTable {
  /// Immutable rows shared with the last published display snapshot.
  pub tracks: Arc<Vec<TrackInfo>>,
  pub context: Option<TrackTableContext>,
}

/// The track table as the TrackTable revision last counted it.
#[derive(Default)]
pub struct TrackTableView {
  /// The list the rows belong to; `None` while it loads, or for a table that is not a playlist.
  pub uri: Option<String>,
  pub tracks: Arc<Vec<TrackInfo>>,
  /// The GUI receives these rows on the LikedSongs channel.
  pub saved_tracks: bool,
  pub has_more: bool,
  /// Each row's position in its Spotify playlist, for a remove; `None` for any other table.
  pub positions: Option<Vec<usize>>,
  /// The seed track id when the rows are that track's recommendations.
  pub radio: Option<String>,
}

/// The last radio request. Its rows land only while no other list opened.
pub(super) struct RadioRequest {
  seed: Option<String>,
  /// The user wants to hear it, and not only to see its rows again.
  plays: bool,
  epoch: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PendingTrackSelection {
  Index(usize),
}

#[cfg(feature = "gui")]
pub(super) struct LikedMarksInputs {
  rows: [u64; 4],
  table: Option<u64>,
  series: u64,
  pages: usize,
}

impl App {
  pub fn replace_track_table_tracks(&mut self, tracks: Vec<TrackInfo>) {
    self.track_table.tracks = tracks.into();
    self.track_rows_replaced();
  }

  /// A growing saved list no longer needs its old, private display snapshot.
  /// Other consumers can retain their own snapshots across this update.
  pub(super) fn append_saved_rows(&mut self, tail: Vec<TrackInfo>) {
    debug_assert!(!tail.is_empty());
    let published = Arc::ptr_eq(&self.track_table_view.tracks, &self.track_table.tracks);
    if published {
      self.track_table_view.tracks = Arc::default();
    }
    Arc::make_mut(&mut self.track_table.tracks).extend(tail);
    self.track_rows_replaced();
    if published {
      self.note_track_table_changes();
    }
  }

  fn track_rows_replaced(&mut self) {
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.playlist_track_positions = None;
    let track_count = self.track_table.tracks.len();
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
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.track_table.tracks = tracks.into();
    self.track_table.context = Some(context);
    self.view.track_table_index = 0;
  }

  /// Keep the track table cursor inside the rows the table holds now.
  pub(crate) fn clamp_track_table_cursor(&mut self) {
    let max_index = self.track_table.tracks.len().saturating_sub(1);
    if self.view.track_table_index > max_index {
      self.view.track_table_index = max_index;
    }
  }

  /// The track ids among the search results that are in Liked Songs.
  pub(crate) fn search_liked_ids(&self) -> Vec<String> {
    self
      .search_results
      .tracks
      .iter()
      .flat_map(|page| &page.items)
      .filter(|track| track.uri.as_deref().is_some_and(is_account_song))
      .filter_map(|track| track.id.as_ref())
      .filter(|id| self.liked_song_ids_set.contains(*id))
      .cloned()
      .collect()
  }

  /// Bump Search when the liked marks of its results change; they land after the results.
  pub(super) fn note_search_liked_changes(&mut self) {
    // Saved pages add IDs directly. Other writes invalidate this cache in
    // liked_song_ids_set_mut, including replacements with the same length.
    let count = self.liked_song_ids_set.len();
    let revision = self.display_revisions.get(DisplayDomain::Search);
    if self.search_liked_inputs == Some((revision, count)) {
      return;
    }
    let liked = self.search_liked_ids();
    if liked != self.search_liked_view {
      self.search_liked_view = liked;
      self.display_revisions.bump(DisplayDomain::Search);
    }
    self.search_liked_inputs = Some((self.display_revisions.get(DisplayDomain::Search), count));
  }

  #[cfg(feature = "gui")]
  /// The liked track ids among the track table, the album page, the artist's top
  /// tracks, recently played and Liked Songs, sorted.
  fn visible_liked_ids(&self) -> std::collections::BTreeSet<String> {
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
    // The saved prefix is already covered by the page cache below.
    let table = if self.table_is_saved_prefix() {
      &[][..]
    } else {
      self.track_table.tracks.as_slice()
    };
    table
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
      .cloned()
      .collect()
  }

  /// Bump LikedMarks when the liked state of a visible row changes.
  pub(super) fn note_liked_marks_changes(&mut self) {
    #[cfg(feature = "gui")]
    {
      let inputs = LikedMarksInputs {
        rows: [
          DisplayDomain::Album,
          DisplayDomain::Artist,
          DisplayDomain::RecentlyPlayed,
          DisplayDomain::Library,
        ]
        .map(|domain| self.display_revisions.get(domain)),
        // A saved prefix contributes no IDs beyond the saved pages themselves.
        table: (!self.table_is_saved_prefix())
          .then(|| self.display_revisions.get(DisplayDomain::TrackTable)),
        series: self.saved_tracks_series,
        pages: self.library.saved_tracks.pages.len(),
      };
      // A replacement or removal changes the series. Edits through
      // liked_song_ids_set_mut invalidate these inputs altogether.
      let first = self
        .liked_marks_inputs
        .as_ref()
        .filter(|old| {
          old.rows == inputs.rows
            && old.table == inputs.table
            && old.series == inputs.series
            && old.pages <= inputs.pages
        })
        .map(|old| old.pages);
      self.liked_marks_inputs = Some(inputs);
      if let Some(first) = first {
        let pages = &self.library.saved_tracks.pages[first..];
        if pages.is_empty() {
          return;
        }
        self.liked_marks_added.clear();
        for id in pages
          .iter()
          .flat_map(|page| &page.items)
          .filter_map(|row| row.id.as_ref())
          .filter(|id| self.liked_song_ids_set.contains(*id))
        {
          if self.liked_marks_view.insert(id.clone()) {
            self.liked_marks_added.push(id.clone());
          }
        }
        if self.liked_marks_added.is_empty() {
          return;
        }
      } else {
        let liked = self.visible_liked_ids();
        if liked == self.liked_marks_view {
          return;
        }
        self.liked_marks_view = liked;
        self.liked_marks_added.clear();
      }
      self.display_revisions.bump(DisplayDomain::LikedMarks);
    }
  }

  #[cfg(feature = "gui")]
  pub(crate) fn liked_marks_view(&self) -> &std::collections::BTreeSet<String> {
    &self.liked_marks_view
  }

  /// A nonempty tail is valid only against the immediately preceding revision.
  #[cfg(feature = "gui")]
  pub(crate) fn liked_marks_added(&self) -> &[String] {
    &self.liked_marks_added
  }

  /// The playlist the track table holds, once its rows landed.
  fn track_table_uri(&self) -> Option<String> {
    match self.track_table.context {
      Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch)
        if self.pending_playlist_open.is_none() =>
      {
        self
          .playlist_track_table_id
          .as_deref()
          .map(|id| account_uri("playlist", id))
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
    let saved_tracks = self.track_table.context == Some(TrackTableContext::SavedTracks);
    let has_more = self.track_table_has_more_rows();
    let positions = match self.track_table.context {
      Some(TrackTableContext::MyPlaylists | TrackTableContext::PlaylistSearch) if uri.is_some() => {
        self.playlist_track_positions.as_ref()
      }
      _ => None,
    };
    let radio = match self.track_table.context {
      Some(TrackTableContext::RecommendedTracks) => self.radio_seed_id.clone(),
      _ => None,
    };
    let view = &mut self.track_table_view;
    if view.uri == uri
      && view.saved_tracks == saved_tracks
      && view.has_more == has_more
      && view.positions.as_ref() == positions
      && view.radio == radio
    {
      if Arc::ptr_eq(&view.tracks, &self.track_table.tracks) {
        return;
      }
      if view.tracks == self.track_table.tracks {
        // A refresh replaced the rows with equal ones. Share the allocation
        // again without asking clients to redraw the same table.
        view.tracks = self.track_table.tracks.clone();
        return;
      }
    }
    self.track_table_view = TrackTableView {
      uri,
      tracks: self.track_table.tracks.clone(),
      saved_tracks,
      has_more,
      positions: positions.cloned(),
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
  pub(super) fn begin_radio_request(&mut self, seed: Option<String>, plays: bool) {
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.radio_request = Some(RadioRequest {
      seed,
      plays,
      epoch: self.track_table_epoch,
    });
  }

  /// No other list opened in the track table since the last radio request.
  pub(crate) fn radio_result_is_current(&self) -> bool {
    self
      .radio_request
      .as_ref()
      .is_some_and(|request| request.epoch == self.track_table_epoch)
  }

  /// The radio of `seed` is the last one that the user asked for, and no other list opened since.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn radio_is_wanted(&self, seed: &str) -> bool {
    let request = self.radio_request.as_ref();
    request.is_some_and(|request| request.seed.as_deref() == Some(seed))
      && self.radio_result_is_current()
  }

  /// The last radio request starts the playback too.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn radio_plays(&self) -> bool {
    self
      .radio_request
      .as_ref()
      .is_some_and(|request| request.plays)
  }

  pub(crate) fn search_results(&self) -> &SearchResult {
    &self.search_results
  }

  /// The song rows and then the video rows of the search results.
  #[cfg(feature = "youtube")]
  pub(crate) fn search_playable_rows(&self) -> impl Iterator<Item = &TrackInfo> {
    let pages = &self.search_results;
    [&pages.tracks, &pages.videos]
      .into_iter()
      .flatten()
      .flat_map(|page| page.items.iter())
  }

  /// Replace every search page, keeping each cursor inside its new page.
  pub(crate) fn set_search_results(&mut self, results: SearchResult) {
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
    clamp_cursor(
      &mut self.view.search_selected_videos_index,
      page_len(&pages.videos),
    );
  }

  /// Test seed: a `view` write in a test outside `tui/` is counted by `view_writes_outside_tui`.
  #[cfg(test)]
  pub(crate) fn select_track_row(&mut self, index: usize) {
    self.view.track_table_index = index;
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

  #[test]
  fn search_marks_follow_new_pages_same_size_like_edits_and_replaced_results() {
    let tracks =
      ["t1", "t2"].map(|id| TrackInfo::from(&crate::core::test_helpers::full_track(id, "Song")));
    let page = |items| Paged {
      items,
      ..Default::default()
    };
    let results = |items| SearchResult {
      tracks: Some(page(items)),
      ..Default::default()
    };
    let mut app = App::default();
    app.set_search_results(results(tracks.to_vec()));
    app.liked_song_ids_set_mut().insert("t1".into());
    app.note_display_changes();
    assert_eq!(app.search_liked_view, ["t1"]);
    let seen = app.display_revisions().get(DisplayDomain::Search);
    app.note_display_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Search), seen);

    app.liked_song_ids_set_mut().remove("t1");
    app.liked_song_ids_set_mut().insert("t2".into());
    app.note_display_changes();
    assert_eq!(app.search_liked_view, ["t2"]);
    assert_eq!(app.display_revisions().get(DisplayDomain::Search), seen + 1);
    app.store_saved_tracks_page(page(vec![tracks[0].clone()]));
    app.note_display_changes();
    assert_eq!(app.search_liked_view, ["t1", "t2"]);
    app.set_search_results(results(vec![tracks[0].clone()]));
    app.note_display_changes();
    assert_eq!(app.search_liked_view, ["t1"]);
  }

  #[test]
  fn equal_table_replacements_share_rows_without_publishing_a_new_revision() {
    let mut app = App::default();
    let mut track = TrackInfo::from(&crate::core::test_helpers::full_track("t1", "Song"));
    app.set_track_table(vec![track.clone()], TrackTableContext::SavedTracks);
    app.note_display_changes();
    let first = app.display_revisions().get(DisplayDomain::TrackTable);
    app.set_track_table(vec![track.clone()], TrackTableContext::SavedTracks);
    app.note_display_changes();
    assert_eq!(
      app.display_revisions().get(DisplayDomain::TrackTable),
      first
    );
    assert!(Arc::ptr_eq(
      &app.track_table_view.tracks,
      &app.track_table.tracks
    ));
    track.name.push('!');
    app.set_track_table(vec![track], TrackTableContext::SavedTracks);
    app.note_display_changes();
    assert_eq!(
      app.display_revisions().get(DisplayDomain::TrackTable),
      first + 1
    );
    assert_eq!(app.track_table_view.tracks[0].name, "Song!");
  }

  #[cfg(feature = "gui")]
  #[test]
  fn incremental_marks_match_a_full_scan_after_sparse_pages_edits_and_replacements() {
    let rows = crate::core::test_helpers::perf_tracks(120);
    let mut app = App::default();
    app.reset_saved_tracks_view();
    for (offset, start) in [(0, 0), (40, 35), (20, 20), (60, 60), (60, 85), (80, 5)] {
      app.store_saved_tracks_page(Paged {
        items: rows[start..start + 20].to_vec(),
        offset,
        limit: 20,
        total: 100,
        next: (offset < 80).then(|| "next".into()),
        previous: None,
      });
      app.refresh_saved_tracks_table();
      app.note_display_changes();
      assert_eq!(app.liked_marks_view(), &app.visible_liked_ids());
      if offset == 20 {
        let id = rows[1].id.as_ref().unwrap();
        app.liked_song_ids_set_mut().remove(id);
        app.note_display_changes();
        assert!(!app.liked_marks_view().contains(id));
        assert!(app.liked_marks_added().is_empty());
      }
    }
    app.reset_saved_tracks_view();
    app.note_display_changes();
    assert_eq!(app.liked_marks_view(), &app.visible_liked_ids());
  }

  #[cfg(feature = "gui")]
  #[test]
  fn liked_marks_follow_row_replacements_and_background_pages() {
    let mut app = App::default();
    let row = TrackInfo::from(&crate::core::test_helpers::full_track("t1", "Song"));
    app.liked_song_ids_set_mut().insert("t1".into());
    app.note_display_changes();
    assert!(app.liked_marks_view().is_empty());
    app.set_track_table(vec![row.clone()], TrackTableContext::SavedTracks);
    app.note_display_changes();
    assert_eq!(app.liked_marks_view(), &["t1".to_string()].into());
    app.set_track_table(vec![], TrackTableContext::SavedTracks);
    app.note_display_changes();
    assert!(app.liked_marks_view().is_empty());
    app.saved_tracks_mut().upsert_page_by_offset(Paged {
      items: vec![row],
      ..Default::default()
    });
    app.note_display_changes();
    assert_eq!(app.liked_marks_view(), &["t1".to_string()].into());
    let sidebar = app.display_revisions().get(DisplayDomain::Library);
    app.liked_song_ids_set_mut().clear();
    app.note_display_changes();
    assert!(app.liked_marks_view().is_empty());
    assert_eq!(app.display_revisions().get(DisplayDomain::Library), sidebar);
  }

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
}
