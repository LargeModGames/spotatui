use super::*;

fn sort_playlist_track_matches(matches: &mut [(TrackInfo, usize)], sort_state: SortState) {
  if sort_state.field == SortField::Default {
    return;
  }

  use crate::core::sort::sort_by_key_with_order;
  match sort_state.field {
    SortField::Name => {
      sort_by_key_with_order(matches, sort_state.order, |(t, _)| t.name.to_lowercase())
    }
    SortField::Artist => sort_by_key_with_order(matches, sort_state.order, |(t, _)| {
      t.artists.first().map(|s| s.to_lowercase())
    }),
    SortField::Album => {
      sort_by_key_with_order(matches, sort_state.order, |(t, _)| t.album.to_lowercase())
    }
    SortField::Duration => {
      sort_by_key_with_order(matches, sort_state.order, |(t, _)| t.duration_ms)
    }
    SortField::DateAdded => {
      sort_by_key_with_order(matches, sort_state.order, |(_, position)| *position)
    }
    // Dates are `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, so the strings order
    // chronologically; a track without one sorts first, like Saved Albums.
    SortField::ReleaseDate => {
      sort_by_key_with_order(matches, sort_state.order, |(t, _)| t.release_date.clone())
    }
    SortField::Default | SortField::RecentlyPlayed => {}
  }
}

impl App {
  pub fn set_playlist_tracks_to_table_continuous(&mut self) {
    // A late page must not replace the filtered rows; clearing the filter
    // shows the pages again.
    if self.is_playlist_track_filter_active() {
      return;
    }
    // Reuse the unchanged prefix when another page lands. Still project
    // every page in order so a replacement, a filter or a gap can shorten it.
    let mut tracks = std::mem::take(&mut self.track_table.tracks);
    let mut track_ids = Vec::with_capacity(tracks.len());
    let mut positions = Vec::with_capacity(tracks.len());
    let mut expected_offset = 0;
    let mut seen_offsets = HashSet::new();
    let mut active_index = 0;
    let mut active_page = None;

    for (page_index, page) in self.playlist_track_pages.pages.iter().enumerate() {
      if page.offset != expected_offset || !seen_offsets.insert(page.offset) {
        break;
      }

      for (position, item) in page.items.iter() {
        if let PlayableInfo::Track(track) = item {
          if let Some(id) = track.id.as_ref() {
            track_ids.push(id.clone());
          }
          if tracks.get(positions.len()) != Some(track) {
            tracks.truncate(positions.len());
            tracks.push(track.clone());
          }
          positions.push(*position as usize);
        }
      }

      expected_offset = expected_offset.saturating_add(page.limit);
      active_index = page_index;
      active_page = Some(page);

      if page.next.is_none() {
        break;
      }
    }

    self.playlist_track_pages.index = active_index;
    self.playlist_tracks = active_page.cloned();
    self.playlist_offset = 0;
    tracks.truncate(positions.len());
    self.replace_track_table_tracks(tracks);
    self.playlist_track_positions = Some(positions);
    self.check_liked_tracks(track_ids);
  }

  /// Whether the read of a later page of the open playlist can start now. It
  /// marks the page as in flight.
  pub(crate) fn begin_playlist_tracks_prefetch(
    &mut self,
    playlist_id: &str,
    offset: u32,
    generation: u64,
  ) -> bool {
    self.playlist_tracks_prefetch_generation == generation
      && self.is_playlist_track_table_active_for(playlist_id)
      && self
        .playlist_track_pages
        .page_index_for_offset(offset)
        .is_none()
      && self.playlist_tracks_prefetch_in_flight.insert(offset)
  }

  /// End the read of the page at `offset` that an open or a scroll asked for.
  pub(crate) fn end_playlist_tracks_read(&mut self, playlist_id: &str, offset: u32) {
    self.playlist_tracks_prefetch_in_flight.remove(&offset);
    if self.pending_playlist_open.as_deref() == Some(playlist_id) {
      self.pending_playlist_open = None;
    }
  }

  /// Show a page of the playlist that `generation` opened and return its index.
  /// `None` when the table shows another list now.
  pub(crate) fn store_playlist_tracks_page(
    &mut self,
    playlist_id: &str,
    generation: u64,
    page: Paged<(u32, PlayableInfo)>,
  ) -> Option<usize> {
    if self.playlist_tracks_prefetch_generation != generation
      || !self.is_playlist_track_table_active_for(playlist_id)
    {
      return None;
    }
    let index = self.playlist_track_pages.upsert_page_by_offset(page);
    self.set_playlist_tracks_to_table_continuous();
    Some(index)
  }

  /// Only warm a row in the signed-in YouTube Music sidebar. A late hover
  /// from an old library must never fetch a playlist for the new account.
  pub(crate) fn prefetch_playlist(&self, uri: String) {
    if cfg!(feature = "youtube-music")
      && self.active_source == Source::YouTubeMusic
      && self.youtube_music_account().signed_in
      && self.pending_playlist_open.is_none()
      && uri.starts_with("ytmusic:playlist:")
      && !crate::core::playlist_sync::is_personal_list(&uri)
      && self.all_playlists().iter().any(|row| row.uri == uri)
    {
      self.dispatch_without_spinner(IoEvent::PrefetchPlaylist(
        uri,
        self.youtube_music_library_epoch,
      ));
    }
  }

  /// Open a playlist's track table: navigate immediately (the cleared table is
  /// the loading state) and fetch page 1. The fetch response used to be what
  /// pushed the route, so a queued or slow fetch made Enter look dead and
  /// trained users to spam it — each press queuing another full fetch. Now
  /// the screen opens on the first press, and a repeat press while the same
  /// open is still in flight only re-ensures navigation instead of dispatching
  /// a duplicate fetch.
  pub fn open_playlist_tracks(&mut self, playlist_id: String, context: TrackTableContext) {
    if self.pending_playlist_open.as_ref() == Some(&playlist_id) {
      // Same open already in flight: just make sure the screen is shown.
      if self.get_current_route().id != RouteId::TrackTable {
        self.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
      }
      return;
    }
    self.pending_playlist_open = Some(playlist_id.clone());
    self.reset_playlist_tracks_view(playlist_id.clone(), context);
    self.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    #[cfg(feature = "youtube-music")]
    if crate::infra::ytmusic::show_recent_playlist(self, &playlist_id) {
      return;
    }
    self.set_status_message(self.strings().status.app.loading_playlist, 3);
    self.dispatch(IoEvent::GetPlaylistItems(playlist_id, self.playlist_offset));
  }

  /// Open a decoded source's playlist or folder in the shared track table,
  /// routed by URI scheme. Leaves the Spotify page cache alone.
  pub(crate) fn open_source_playlist_tracks(&mut self, uri: String) {
    if uri.starts_with("applemusic:") {
      self.source_table_uri = None;
      self.show_tracks_in_table(Vec::new(), TrackTableContext::AppleMusicPlaylist);
      self.browse_apple_music(crate::infra::apple_music::Browse::Tracks(uri));
      return;
    }
    let (context, event): (_, fn(String, u64) -> IoEvent) = if uri.starts_with("file:") {
      (TrackTableContext::LocalPlaylist, IoEvent::GetLocalTracks)
    } else if uri.starts_with("subsonic:") {
      (
        TrackTableContext::SubsonicPlaylist,
        IoEvent::GetSubsonicTracks,
      )
    } else if uri.starts_with(YOUTUBE_PLAYLIST_PREFIX) {
      (
        TrackTableContext::YouTubePlaylist,
        IoEvent::GetYouTubeTracks,
      )
    } else if uri.starts_with("qobuz:") {
      (TrackTableContext::QobuzPlaylist, IoEvent::GetQobuzTracks)
    } else {
      // Unknown scheme: silent no-op, like the other opening paths.
      return;
    };
    self.source_table_uri = None;
    self.show_tracks_in_table(Vec::new(), context);
    // The empty table is the loading state. Bind the epoch before the request
    // enters the queue, since the same URI can be opened again before it runs.
    self.source_track_table_load_epoch = Some(self.track_table_epoch);
    self.dispatch_without_spinner(event(uri, self.track_table_epoch));
  }

  /// Whether a decoded-source list load still owns the empty track table: the
  /// search box's loading indicator, which these loads no longer pin globally.
  pub fn is_source_track_table_loading(&self) -> bool {
    self
      .source_track_table_load_epoch
      .is_some_and(|epoch| self.is_current_source_track_table_load(epoch))
  }

  /// The pump finished the list load opened at `epoch`, whatever its result.
  pub(crate) fn finish_source_track_table_load(&mut self, epoch: u64) {
    if self.source_track_table_load_epoch == Some(epoch) {
      self.source_track_table_load_epoch = None;
    }
  }

  /// Whether the shared track table still belongs to this playlist request.
  pub(crate) fn is_current_source_track_table_load(&self, epoch: u64) -> bool {
    // Opening an album from search can change the context without replacing
    // the rows or bumping the epoch.
    self.track_table_epoch == epoch
      && matches!(
        self.track_table.context,
        Some(
          TrackTableContext::LocalPlaylist
            | TrackTableContext::SubsonicPlaylist
            | TrackTableContext::QobuzPlaylist
            | TrackTableContext::YouTubePlaylist
        )
      )
  }

  /// Show the rows of the decoded-source list `uri` in the shared track table.
  /// The caller checks the request under the same App lock.
  #[cfg_attr(
    not(any(
      feature = "local-files",
      feature = "subsonic",
      feature = "youtube",
      feature = "qobuz"
    )),
    allow(dead_code)
  )]
  pub(crate) fn set_source_track_table(
    &mut self,
    uri: &str,
    tracks: Vec<TrackInfo>,
    context: TrackTableContext,
  ) {
    self.set_track_table(tracks, context);
    self.source_table_uri = Some(uri.to_string());
  }

  /// Show a decoded source's search hits as a songs-only result set with the
  /// songs block focused. The album/artist blocks stay empty: their Enter
  /// paths dispatch Spotify-bound events.
  #[cfg(any(
    feature = "subsonic",
    feature = "qobuz",
    feature = "internet-radio",
    feature = "youtube"
  ))]
  pub(crate) fn show_source_search_tracks(&mut self, query: &str, tracks: Vec<TrackInfo>) {
    let total = tracks.len() as u32;
    // No cursor clamp here, unlike set_search_results: the hidden blocks keep
    // their cursors for the next Spotify search, as before.
    self.search_results = SearchResult {
      tracks: Some(Paged {
        items: tracks,
        total,
        ..Default::default()
      }),
      query: Some(query.to_string()),
      ..Default::default()
    };
    self.display_revisions.bump(DisplayDomain::Search);
    self.view.search_selected_tracks_index = Some(0);
    self.view.search_selected_videos_index = Some(0);
    self.view.search_hovered_block = SearchResultBlock::SongSearch;
    self.view.search_selected_block = SearchResultBlock::Empty;
  }

  /// Populate source search hits only if the active browse source has not
  /// changed since the search started (`source_rev`).
  #[cfg(any(
    feature = "subsonic",
    feature = "qobuz",
    feature = "internet-radio",
    feature = "youtube"
  ))]
  pub(crate) fn show_source_search_tracks_if_current(
    &mut self,
    source_rev: u64,
    query: &str,
    tracks: Vec<TrackInfo>,
  ) -> bool {
    if self.source_revision() != source_rev {
      return false;
    }
    self.show_source_search_tracks(query, tracks);
    true
  }

  /// Add the video rows of a YouTube search to the song rows of the same query.
  #[cfg(feature = "youtube")]
  pub(crate) fn show_source_search_videos_if_current(
    &mut self,
    source_rev: u64,
    query: &str,
    videos: Vec<TrackInfo>,
  ) -> bool {
    if self.source_revision() != source_rev || self.search_results.query.as_deref() != Some(query) {
      return false;
    }
    let total = videos.len() as u32;
    self.search_results.videos = Some(Paged {
      items: videos,
      total,
      ..Default::default()
    });
    self.display_revisions.bump(DisplayDomain::Search);
    true
  }

  /// Keep the handle of a new YouTube search and abort the one before it.
  #[cfg(feature = "youtube")]
  pub(crate) fn replace_youtube_search(&mut self, search: tokio::task::AbortHandle) {
    if let Some(previous) = self.youtube_search.replace(search) {
      previous.abort();
    }
  }

  /// Abort the running YouTube search and number the one the user submits now.
  pub(crate) fn begin_youtube_search(&mut self) -> u64 {
    self.cancel_youtube_search();
    #[cfg(feature = "youtube")]
    {
      self.youtube_search_generation += 1;
      self.youtube_search_generation
    }
    #[cfg(not(feature = "youtube"))]
    {
      0
    }
  }

  /// No newer YouTube search was submitted and the source did not change. An
  /// abort cannot stop a task in the middle of a poll, so a search checks this
  /// under the lock before it starts and before it writes.
  #[cfg(feature = "youtube")]
  pub(crate) fn is_newest_youtube_search(&self, generation: u64, source_rev: u64) -> bool {
    self.youtube_search_generation == generation && self.source_revision() == source_rev
  }

  /// Abort the YouTube search that runs off the pump, if any.
  pub(super) fn cancel_youtube_search(&mut self) {
    #[cfg(feature = "youtube")]
    if let Some(search) = self.youtube_search.take() {
      search.abort();
    }
  }

  /// A source search that runs off the pump has not finished yet.
  pub fn is_source_search_running(&self) -> bool {
    #[cfg(feature = "youtube")]
    {
      self
        .youtube_search
        .as_ref()
        .is_some_and(|search| !search.is_finished())
    }
    #[cfg(not(feature = "youtube"))]
    {
      false
    }
  }

  pub fn reset_playlist_tracks_view(&mut self, playlist_id: String, context: TrackTableContext) {
    self.active_saved_track_filter = None;
    self.view.input_context = InputContext::GlobalSearch;
    self.track_table_epoch = self.track_table_epoch.wrapping_add(1);
    self.clear_playlist_pages();
    self.playlist_track_table_id = Some(playlist_id);
    self.pending_track_table_selection = None;
    self.view.track_table_index = 0;
    self.track_table.tracks.clear();
    self.track_table.context = Some(context);
    self.playlist_track_positions = None;
  }

  pub(super) fn clear_playlist_pages(&mut self) {
    self.playlist_tracks_prefetch_generation =
      self.playlist_tracks_prefetch_generation.wrapping_add(1);
    self.playlist_tracks_prefetch_in_flight.clear();
    self.playlist_track_table_id = None;
    self.active_playlist_track_filter = None;
    self.pending_playlist_track_search = None;
    self.playlist_track_pages.clear();
    self.playlist_tracks = None;
    self.playlist_offset = 0;
  }

  /// Mark the open playlist's cached pages as stale after a mutation (an add
  /// or a remove). `is_complete` then reads false, so the next search or sort
  /// walks Spotify again instead of reading pages that no longer match the
  /// server. This checks the same condition as the cached search and sort, not
  /// the current route, so an edit made from another screen (search results,
  /// MCP, the DJ or a Lua plugin) still lands: going Back does not reload the
  /// pages. No-op when `playlist_id` is not the active playlist track table;
  /// `reset_playlist_tracks_view` clears the mark via `clear()` when a
  /// playlist opens.
  pub fn mark_playlist_track_pages_stale(&mut self, playlist_id: &str) {
    #[cfg(feature = "youtube-music")]
    if playlist_id.starts_with("ytmusic:") {
      if let Some(service) = self.youtube_music() {
        service.forget_pages(playlist_id);
      }
    }
    if self.is_playlist_track_table_active_for(playlist_id) {
      self.playlist_track_pages.mark_stale();
    }
  }

  /// Refetch the open playlist from its first page: a remove moved the
  /// position of every later row. A filtered table keeps the stale mark only.
  pub(crate) fn reload_playlist_tracks(&mut self, playlist_id: String) {
    let context = match self.track_table.context {
      Some(TrackTableContext::MyPlaylists) => TrackTableContext::MyPlaylists,
      Some(TrackTableContext::PlaylistSearch) => TrackTableContext::PlaylistSearch,
      _ => return,
    };
    if !self.is_playlist_track_table_active_for(&playlist_id)
      || self.is_playlist_track_filter_active()
    {
      return;
    }
    let cursor = self.view.track_table_index;
    self.reset_playlist_tracks_view(playlist_id.clone(), context);
    // A frontend shows the list as loading, not as empty, until the first page lands.
    self.pending_playlist_open = Some(playlist_id.clone());
    self.pending_track_table_selection = Some(PendingTrackSelection::Index(cursor));
    self.dispatch(IoEvent::GetPlaylistItems(playlist_id, 0));
  }

  pub fn is_playlist_track_filter_active(&self) -> bool {
    self.active_playlist_track_filter.is_some()
  }

  pub fn clear_playlist_track_filter(&mut self) {
    self.active_playlist_track_filter = None;
    self.pending_playlist_track_search = None;
    self.view.input_context = InputContext::GlobalSearch;
    if self.playlist_track_pages.pages.is_empty() {
      self.track_table.tracks.clear();
      self.view.track_table_index = 0;
      self.playlist_track_positions = None;
      return;
    }
    // An add or remove may have left the cached pages behind the playlist.
    // Restoring them would show the rows from before that edit, the removed
    // track included, so walk Spotify again from the first page.
    if self.playlist_track_pages.stale {
      self.refetch_stale_playlist_tracks();
      return;
    }
    self.set_playlist_tracks_to_table_continuous();
  }

  /// Rebuild the page cache and the visible table from the first page after an
  /// add or remove left the cached pages stale. Reuses the open-playlist reset,
  /// so the fetch responses rebuild the table through the one existing
  /// `set_playlist_tracks_to_table_continuous` restore path.
  fn refetch_stale_playlist_tracks(&mut self) {
    let Some(playlist_id) = self.current_playlist_track_table_id() else {
      return;
    };
    let Some(context) = self.track_table.context.take() else {
      return;
    };
    self.reset_playlist_tracks_view(playlist_id.clone(), context);
    self.set_status_message(self.strings().status.app.loading_playlist, 3);
    self.dispatch(IoEvent::GetPlaylistItems(playlist_id, 0));
  }

  /// Whether the open playlist can be read again now, after an add or a remove.
  /// It marks the first page as in flight. The old pages stay until that lands.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn begin_playlist_tracks_reload(&mut self) -> bool {
    if self.playlist_track_pages.reloading && self.playlist_tracks_prefetch_in_flight.contains(&0) {
      return false;
    }
    self.playlist_track_pages.reloading = true;
    self.playlist_tracks_prefetch_generation =
      self.playlist_tracks_prefetch_generation.wrapping_add(1);
    self.playlist_tracks_prefetch_in_flight.clear();
    self.playlist_tracks_prefetch_in_flight.insert(0)
  }

  pub fn apply_playlist_track_search_results(
    &mut self,
    playlist_id: &str,
    query: String,
    mut matches: Vec<(TrackInfo, usize)>,
  ) -> bool {
    if !self.playlist_track_search_is_current(playlist_id, &query) {
      return false;
    }

    sort_playlist_track_matches(&mut matches, self.playlist_sort);

    let track_ids = matches
      .iter()
      .filter_map(|(track, _)| track.id.clone())
      .collect();
    let tracks: Vec<TrackInfo> = matches.iter().map(|(track, _)| track.clone()).collect();
    let positions: Vec<usize> = matches.into_iter().map(|(_, position)| position).collect();

    self.active_playlist_track_filter = Some(query);
    self.pending_playlist_track_search = None;
    // A row parked for an unfiltered page would land when the filter clears.
    self.forget_pending_row_selection();
    self.view.track_table_index = 0;
    self.track_table.tracks = tracks;
    self.playlist_track_positions = Some(positions);
    self.check_liked_tracks(track_ids);
    true
  }

  /// Whether the search for `query` still owns this table: a newer submit, a
  /// clear or another playlist supersedes it.
  pub(crate) fn playlist_track_search_is_current(&self, playlist_id: &str, query: &str) -> bool {
    self.is_playlist_track_table_active_for(playlist_id)
      && self.pending_playlist_track_search.as_deref() == Some(query)
  }

  /// Ends a failed search; false when a newer one owns the table.
  pub(crate) fn fail_playlist_track_search(&mut self, playlist_id: &str, query: &str) -> bool {
    let current = self.playlist_track_search_is_current(playlist_id, query);
    if current {
      self.pending_playlist_track_search = None;
    }
    current
  }

  pub fn is_playlist_track_table_context(&self) -> bool {
    matches!(
      self.track_table.context,
      Some(TrackTableContext::MyPlaylists) | Some(TrackTableContext::PlaylistSearch)
    )
  }

  pub fn current_playlist_track_table_id(&self) -> Option<String> {
    self
      .is_playlist_track_table_context()
      .then_some(self.playlist_track_table_id.clone())
      .flatten()
  }

  pub fn current_playlist_track_total(&self) -> Option<u32> {
    self.current_playlist_track_table_id()?;
    self
      .playlist_tracks
      .as_ref()
      .map(|playlist_tracks| playlist_tracks.total)
      .or_else(|| {
        self
          .playlist_track_pages
          .pages
          .first()
          .map(|page| page.total)
      })
  }

  pub fn is_playlist_track_table_active_for(&self, playlist_id: &str) -> bool {
    self
      .current_playlist_track_table_id()
      .is_some_and(|current| current == playlist_id)
  }

  pub fn is_current_route_playlist_track_table_for(&self, playlist_id: &str) -> bool {
    self.get_current_route().id == RouteId::TrackTable
      && self.is_playlist_track_table_active_for(playlist_id)
  }

  pub fn next_missing_playlist_tracks_offset(&self, page_index: usize) -> Option<u32> {
    let playlist_tracks_page = self.playlist_track_pages.get_results(Some(page_index))?;
    playlist_tracks_page.next.as_ref()?;

    let next_offset = playlist_tracks_page.offset + playlist_tracks_page.limit;
    self
      .playlist_track_pages
      .page_index_for_offset(next_offset)
      .is_none()
      .then_some(next_offset)
  }

  pub fn next_missing_playlist_tracks_offset_continuous(&self) -> Option<u32> {
    let playlist_tracks_page = self
      .playlist_track_pages
      .get_results(Some(self.playlist_track_pages.index))?;
    playlist_tracks_page.next.as_ref()?;
    Some(playlist_tracks_page.offset + playlist_tracks_page.limit)
  }

  pub fn current_playlist_has_more_tracks(&self) -> bool {
    if self.is_playlist_track_filter_active() {
      return false;
    }

    self
      .playlist_tracks
      .as_ref()
      .is_some_and(|playlist_tracks| playlist_tracks.next.is_some())
  }

  pub fn selected_playlist_track_position(&self) -> Option<usize> {
    self
      .playlist_track_positions
      .as_ref()
      .and_then(|positions| positions.get(self.view.track_table_index))
      .copied()
  }

  pub fn get_playlist_tracks_next(&mut self) {
    if self.is_playlist_track_filter_active() {
      return;
    }

    let Some(playlist_id) = self.current_playlist_track_table_id() else {
      return;
    };
    if !self.current_playlist_has_more_tracks() {
      return;
    }

    if let Some(next_offset) = self.next_missing_playlist_tracks_offset_continuous() {
      if self
        .playlist_track_pages
        .page_index_for_offset(next_offset)
        .is_some()
      {
        self.set_playlist_tracks_to_table_continuous();
      } else if !self
        .playlist_tracks_prefetch_in_flight
        .contains(&next_offset)
      {
        self.playlist_tracks_prefetch_in_flight.insert(next_offset);
        self.dispatch(IoEvent::GetPlaylistItems(playlist_id, next_offset));
      }
    }
  }

  pub fn apply_sorted_playlist_tracks_if_current(
    &mut self,
    playlist_id: &str,
    tracks: Vec<TrackInfo>,
  ) -> bool {
    if !self.is_playlist_track_table_active_for(playlist_id) {
      return false;
    }

    self.replace_track_table_tracks(tracks);
    self.view.track_table_index = 0;
    true
  }
}

#[cfg(test)]
mod tests {

  #[test]
  fn clearing_a_stale_playlist_filter_reports_the_refetch_in_the_selected_language() {
    use crate::core::i18n::Language;
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      let (tx, rx) = channel();
      let mut config = UserConfig::new();
      config.behavior.language = language;
      let mut app = App::new(tx, config, Some(SystemTime::now()));
      app.playlist_track_table_id = Some(playlist_id("37i9dQZF1DX4WYpdgoIcn6"));
      app.track_table.context = Some(TrackTableContext::MyPlaylists);
      app
        .playlist_track_pages
        .upsert_page_by_offset(playlist_page(0, 1, &["0000000000000000000001"], false));
      app.playlist_track_pages.mark_stale();
      app.active_playlist_track_filter = Some("歌".to_string());
      app.clear_playlist_track_filter();
      assert_eq!(
        app.status_message(),
        Some(app.strings().status.app.loading_playlist)
      );
      assert!(matches!(rx.try_recv(), Ok(IoEvent::GetPlaylistItems(_, 0))));
    }
  }
  use super::*;
  use crate::core::app::test_support::*;

  #[test]
  fn a_source_playlist_load_keeps_its_loading_flag_until_finished_or_replaced() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.open_source_playlist_tracks("subsonic:playlist:1".into());
    let Ok(IoEvent::GetSubsonicTracks(_, first)) = rx.try_recv() else {
      panic!("expected GetSubsonicTracks");
    };
    assert!(!app.is_loading);
    assert!(app.is_source_track_table_loading());

    app.open_source_playlist_tracks("subsonic:playlist:2".into());
    let Ok(IoEvent::GetSubsonicTracks(_, second)) = rx.try_recv() else {
      panic!("expected GetSubsonicTracks");
    };
    app.finish_source_track_table_load(first);
    assert!(
      app.is_source_track_table_loading(),
      "the older load must not end the newer one's flag"
    );
    app.finish_source_track_table_load(second);
    assert!(!app.is_source_track_table_loading());

    app.open_source_playlist_tracks("subsonic:playlist:3".into());
    app.set_track_table(Vec::new(), TrackTableContext::SavedTracks);
    assert!(
      !app.is_source_track_table_loading(),
      "another list replaced the table the load was filling"
    );
  }

  fn empty_playlist_page(
    offset: u32,
    total: u32,
    limit: u32,
    has_next: bool,
  ) -> Paged<(u32, PlayableInfo)> {
    Paged {
      items: vec![],
      limit,
      next: has_next.then(|| "https://example.com/playlists/test/items?next".to_string()),
      offset,
      previous: None,
      total,
    }
  }

  fn playlist_page(
    offset: u32,
    total: u32,
    ids: &[&str],
    has_next: bool,
  ) -> Paged<(u32, PlayableInfo)> {
    Paged {
      items: ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
          let position = offset + index as u32;
          let track = PlayableInfo::Track(TrackInfo::from(&full_track(
            id,
            &format!("Track {offset}-{index}"),
          )));
          (position, track)
        })
        .collect(),
      limit: ids.len() as u32,
      next: has_next.then(|| "https://example.com/playlists/test/items?next".to_string()),
      offset,
      previous: None,
      total,
    }
  }

  fn playlist_id(id: &str) -> String {
    id.to_string()
  }

  fn track_info(id: &str, name: &str) -> TrackInfo {
    TrackInfo::from(&full_track(id, name))
  }

  #[test]
  fn a_remove_refetches_the_open_playlist_from_its_first_page_and_keeps_the_cursor() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let id = playlist_id("37i9dQZF1DXcBWIGoYBM5M");
    app.playlist_track_table_id = Some(id.clone());
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_offset = 40;
    app.view.track_table_index = 3;

    app.reload_playlist_tracks(id);

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetPlaylistItems(playlist, 0)) if playlist == "37i9dQZF1DXcBWIGoYBM5M"
    ));
    assert_eq!(
      app.pending_track_table_selection,
      Some(PendingTrackSelection::Index(3))
    );
  }

  #[test]
  fn a_radio_result_is_dropped_once_a_playlist_opened_after_the_request() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.get_recommendations_for_track_id("0000000000000000000001".to_string(), true);
    assert!(app.radio_result_is_current());

    app.open_playlist_tracks(
      playlist_id("37i9dQZF1DXcBWIGoYBM5M"),
      TrackTableContext::MyPlaylists,
    );

    assert!(!app.radio_result_is_current());
    app.get_recommendations_for_track_id("0000000000000000000002".to_string(), true);
    assert!(app.radio_result_is_current());
  }

  #[test]
  fn a_remove_from_another_playlist_or_a_filtered_table_refetches_nothing() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.playlist_track_table_id = Some(playlist_id("37i9dQZF1DXcBWIGoYBM5M"));
    app.track_table.context = Some(TrackTableContext::MyPlaylists);

    app.reload_playlist_tracks(playlist_id("1111111111111111111111"));
    app.active_playlist_track_filter = Some("rock".to_string());
    app.reload_playlist_tracks(playlist_id("37i9dQZF1DXcBWIGoYBM5M"));

    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn reset_playlist_tracks_view_clears_cached_pages_and_bumps_generation() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = "37i9dQZF1DXcBWIGoYBM5M".to_string();
    app.playlist_tracks_prefetch_generation = 4;
    app.playlist_track_table_id = Some(playlist_id.clone());
    app
      .playlist_track_pages
      .upsert_page_by_offset(empty_playlist_page(0, 40, 20, true));
    app.playlist_tracks = Some(empty_playlist_page(0, 40, 20, true));
    app.playlist_offset = 20;
    app.view.track_table_index = 1;
    app.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ];

    app.reset_playlist_tracks_view(playlist_id.clone(), TrackTableContext::MyPlaylists);

    assert_eq!(app.playlist_tracks_prefetch_generation, 5);
    assert_eq!(app.playlist_track_table_id, Some(playlist_id));
    assert!(app.playlist_track_pages.pages.is_empty());
    assert!(app.playlist_tracks.is_none());
    assert_eq!(app.playlist_offset, 0);
    assert!(app.track_table.tracks.is_empty());
    assert_eq!(app.view.track_table_index, 0);
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::MyPlaylists)
    );
  }

  #[test]
  fn playlist_next_requests_adjacent_offset_when_cache_is_sparse() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DXcBWIGoYBM5M");
    let first_page = empty_playlist_page(0, 100, 20, true);
    let last_page = empty_playlist_page(80, 100, 20, false);

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app
      .playlist_track_pages
      .upsert_page_by_offset(first_page.clone());
    app.playlist_track_pages.upsert_page_by_offset(last_page);
    app.playlist_tracks = Some(first_page);
    app.playlist_offset = 0;

    app.get_playlist_tracks_next();

    match rx.recv().unwrap() {
      IoEvent::GetPlaylistItems(id, offset) => {
        assert_eq!(id, playlist_id);
        assert_eq!(offset, 20);
      }
      _ => panic!("unexpected event"),
    }
  }

  #[test]
  fn playlist_next_uses_cached_adjacent_page_before_fetching() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let first_page = empty_playlist_page(0, 60, 20, true);
    let second_page = empty_playlist_page(20, 60, 20, true);

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app
      .playlist_track_pages
      .upsert_page_by_offset(first_page.clone());
    app
      .playlist_track_pages
      .upsert_page_by_offset(second_page.clone());
    app.playlist_tracks = Some(first_page);
    app.playlist_offset = 0;

    app.get_playlist_tracks_next();

    assert_eq!(app.playlist_offset, 0);
    assert_eq!(
      app.playlist_tracks.as_ref().map(|page| page.offset),
      Some(20)
    );
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  #[ignore = "local timing of page insertion and display snapshots, no network or audio"]
  fn measure_youtube_music_playlist_table() {
    use crate::core::test_helpers::youtube_music_track;
    use std::time::Instant;

    for total in [500_u32, 1_400, 5_000] {
      let mut samples = Vec::new();
      for _ in 0..7 {
        let mut app = App::default();
        let id = "ytmusic:playlist:PLlarge";
        app.reset_playlist_tracks_view(id.to_owned(), TrackTableContext::MyPlaylists);
        let generation = app.playlist_tracks_prefetch_generation;
        let pages: Vec<_> = (0..total)
          .step_by(100)
          .map(|offset| Paged {
            offset,
            total,
            limit: 100,
            items: (offset..offset + 100)
              .map(|i| {
                let track = youtube_music_track(&format!("{i:011}"), &format!("Song {i}"));
                (i, PlayableInfo::Track(track))
              })
              .collect(),
            next: (offset + 100 < total).then(|| "more".to_string()),
            previous: None,
          })
          .collect();

        let start = Instant::now();
        for page in pages {
          app
            .store_playlist_tracks_page(id, generation, page)
            .unwrap();
          app.note_track_table_changes();
        }
        samples.push(start.elapsed());
        assert_eq!(app.track_table.tracks.len(), total as usize);
        assert_eq!(app.track_table_view.tracks, app.track_table.tracks);
      }
      samples.sort();
      eprintln!(
        "{total} rows, 100 per page, median of seven: {:?}",
        samples[3]
      );
    }
  }

  #[test]
  fn a_growing_playlist_refreshes_changed_metadata_and_can_shrink_again() {
    let mut app = App::default();
    let id = "37i9dQZF1DX4WYpdgoIcn6";
    app.reset_playlist_tracks_view(id.into(), TrackTableContext::MyPlaylists);
    let generation = app.playlist_tracks_prefetch_generation;
    let first = playlist_page(0, 2, &[id], true);
    app
      .store_playlist_tracks_page(id, generation, first.clone())
      .unwrap();
    app.note_track_table_changes();

    let mut changed = first.clone();
    let PlayableInfo::Track(row) = &mut changed.items[0].1 else {
      unreachable!()
    };
    row.name = "Updated title".to_string();
    app
      .store_playlist_tracks_page(id, generation, changed)
      .unwrap();
    app
      .store_playlist_tracks_page(id, generation, playlist_page(1, 2, &[id], false))
      .unwrap();
    app.note_track_table_changes();
    assert_eq!(app.track_table_view.tracks.len(), 2);
    assert_eq!(app.track_table_view.tracks[0].name, "Updated title");
    assert_eq!(app.track_table_view.positions, Some(vec![0, 1]));

    app
      .store_playlist_tracks_page(id, generation, playlist_page(0, 1, &[id], false))
      .unwrap();
    app.note_track_table_changes();
    assert_eq!(app.track_table_view.positions, Some(vec![0]));
    assert_eq!(app.track_table_view.tracks, app.track_table.tracks);
    assert_eq!(app.track_table.tracks.len(), 1);
    assert_eq!(app.track_table.tracks[0].name, "Track 0-0");
  }

  #[test]
  fn playlist_continuous_table_stops_at_sparse_cache_gap() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let first_page = playlist_page(
      0,
      6,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    let sparse_page = playlist_page(
      4,
      6,
      &["0000000000000000000005", "0000000000000000000006"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app.playlist_track_pages.upsert_page_by_offset(first_page);
    app.playlist_track_pages.upsert_page_by_offset(sparse_page);

    app.set_playlist_tracks_to_table_continuous();

    assert_eq!(app.track_table.tracks.len(), 2);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 1]));
    match rx.recv().unwrap() {
      IoEvent::CurrentUserSavedTracksContains(track_ids) => {
        assert_eq!(track_ids.len(), 2);
      }
      _ => panic!("unexpected event"),
    }
  }

  #[test]
  fn playlist_next_cached_page_applies_pending_continuous_index() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let first_page = playlist_page(
      0,
      4,
      &["0000000000000000000001", "0000000000000000000002"],
      true,
    );
    let second_page = playlist_page(
      2,
      4,
      &["0000000000000000000003", "0000000000000000000004"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app
      .playlist_track_pages
      .upsert_page_by_offset(first_page.clone());
    app.playlist_track_pages.upsert_page_by_offset(second_page);
    app.playlist_tracks = Some(first_page);
    app.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ];
    app.view.track_table_index = 1;
    app.pending_track_table_selection = Some(PendingTrackSelection::Index(2));

    app.get_playlist_tracks_next();

    assert_eq!(app.track_table.tracks.len(), 4);
    assert_eq!(app.view.track_table_index, 2);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 1, 2, 3]));
  }

  #[test]
  fn empty_converted_page_with_next_still_advances_prefetch_offset() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");

    // A compacted page: zero domain items, but continuation metadata promises
    // more raw slots. Prefetch must still derive the next offset from it.
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app
      .playlist_track_pages
      .upsert_page_by_offset(empty_playlist_page(0, 60, 20, true));

    assert_eq!(app.next_missing_playlist_tracks_offset(0), Some(20));
  }

  #[test]
  fn continuous_table_reaches_later_page_across_empty_converted_page() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let later_page = playlist_page(
      2,
      4,
      &["0000000000000000000003", "0000000000000000000004"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app
      .playlist_track_pages
      .upsert_page_by_offset(empty_playlist_page(0, 4, 2, true));
    app.playlist_track_pages.upsert_page_by_offset(later_page);

    app.set_playlist_tracks_to_table_continuous();

    // The empty first page contributes no rows but must not stop the later
    // page from reaching the table with its absolute positions intact.
    assert_eq!(app.track_table.tracks.len(), 2);
    assert_eq!(app.playlist_track_positions, Some(vec![2, 3]));
    match rx.recv().unwrap() {
      IoEvent::CurrentUserSavedTracksContains(track_ids) => {
        assert_eq!(track_ids.len(), 2);
      }
      _ => panic!("unexpected event"),
    }
  }

  #[test]
  fn playlist_search_results_preserve_source_positions_and_handle_no_matches() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.pending_playlist_track_search = Some("track".to_string());

    assert!(app.apply_playlist_track_search_results(
      &playlist_id,
      "track".to_string(),
      vec![
        (track_info("0000000000000000000002", "Second"), 8),
        (track_info("0000000000000000000004", "Fourth"), 11),
      ],
    ));

    assert_eq!(app.active_playlist_track_filter, Some("track".to_string()));
    assert!(app.pending_playlist_track_search.is_none());
    assert_eq!(app.track_table.tracks.len(), 2);
    assert_eq!(app.playlist_track_positions, Some(vec![8, 11]));
    match rx.recv().unwrap() {
      IoEvent::CurrentUserSavedTracksContains(track_ids) => {
        assert_eq!(track_ids.len(), 2);
      }
      _ => panic!("unexpected event"),
    }

    app.pending_playlist_track_search = Some("none".to_string());
    assert!(app.apply_playlist_track_search_results(&playlist_id, "none".to_string(), vec![]));
    assert!(app.track_table.tracks.is_empty());
    assert_eq!(app.playlist_track_positions, Some(vec![]));
  }

  #[test]
  fn a_superseded_search_result_is_refused_and_keeps_the_newer_query() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.pending_playlist_track_search = Some("newer".to_string());

    let older = vec![(track_info("0000000000000000000002", "Older"), 1)];
    assert!(!app.apply_playlist_track_search_results(&playlist_id, "older".to_string(), older));
    assert!(!app.fail_playlist_track_search(&playlist_id, "older"));

    assert_eq!(app.pending_playlist_track_search.as_deref(), Some("newer"));
    assert!(app.active_playlist_track_filter.is_none());
    assert!(app.fail_playlist_track_search(&playlist_id, "newer"));
    assert!(app.pending_playlist_track_search.is_none());
  }

  #[test]
  fn a_late_page_does_not_replace_the_filtered_rows() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.pending_playlist_track_search = Some("match".to_string());
    app.select_row_when_next_page_lands(1);
    let matches = vec![(track_info("0000000000000000000002", "Match"), 7)];
    assert!(app.apply_playlist_track_search_results(&playlist_id, "match".to_string(), matches));

    let page = playlist_page(
      0,
      2,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );
    app.playlist_track_pages.upsert_page_by_offset(page);
    app.set_playlist_tracks_to_table_continuous();

    assert_eq!(app.track_table.tracks.len(), 1);
    assert_eq!(app.playlist_track_positions, Some(vec![7]));
    app.clear_playlist_track_filter();
    assert_eq!(app.track_table.tracks.len(), 2);
    assert_eq!(app.view.track_table_index, 0, "the parked row is dropped");
  }

  fn sorted_playlist_search_names(order: SortOrder) -> (Vec<String>, Option<Vec<usize>>) {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.playlist_sort = SortState {
      field: SortField::Name,
      order,
    };
    app.pending_playlist_track_search = Some("fruit".to_string());

    assert!(app.apply_playlist_track_search_results(
      &playlist_id,
      "fruit".to_string(),
      vec![
        (track_info("0000000000000000000001", "Banana"), 1),
        (track_info("0000000000000000000002", "apple"), 2),
        (track_info("0000000000000000000003", "cherry"), 3),
      ],
    ));

    let names = app
      .track_table
      .tracks
      .iter()
      .map(|track| track.name.clone())
      .collect();
    (names, app.playlist_track_positions.clone())
  }

  #[test]
  fn playlist_search_results_sort_by_release_date() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.playlist_sort = SortState {
      field: SortField::ReleaseDate,
      order: SortOrder::Descending,
    };
    app.pending_playlist_track_search = Some("song".to_string());
    let dated = |id: &str, name: &str, date: Option<&str>| TrackInfo {
      release_date: date.map(str::to_string),
      ..track_info(id, name)
    };

    assert!(app.apply_playlist_track_search_results(
      &playlist_id,
      "song".to_string(),
      vec![
        (dated("0000000000000000000001", "old song", Some("1997")), 1),
        (dated("0000000000000000000002", "undated song", None), 2),
        (
          dated("0000000000000000000003", "new song", Some("2019-06-21")),
          3
        ),
      ],
    ));

    let names: Vec<&str> = app
      .track_table
      .tracks
      .iter()
      .map(|track| track.name.as_str())
      .collect();
    assert_eq!(names, ["new song", "old song", "undated song"]);
    assert_eq!(app.playlist_track_positions, Some(vec![3, 1, 2]));
  }

  #[test]
  fn playlist_search_results_sort_names_ignoring_case() {
    let (names, positions) = sorted_playlist_search_names(SortOrder::Ascending);

    assert_eq!(names, vec!["apple", "Banana", "cherry"]);
    assert_eq!(positions, Some(vec![2, 1, 3]));
  }

  #[test]
  fn playlist_search_results_sort_names_descending_ignoring_case() {
    let (names, positions) = sorted_playlist_search_names(SortOrder::Descending);

    assert_eq!(names, vec!["cherry", "Banana", "apple"]);
    assert_eq!(positions, Some(vec![3, 1, 2]));
  }

  #[test]
  fn clearing_playlist_search_restores_cached_continuous_view() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let page = playlist_page(
      0,
      2,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app.playlist_track_pages.upsert_page_by_offset(page);
    app.active_playlist_track_filter = Some("second".to_string());
    app.track_table.tracks = vec![TrackInfo::from(&full_track(
      "0000000000000000000002",
      "Second",
    ))];
    app.playlist_track_positions = Some(vec![1]);

    app.clear_playlist_track_filter();

    assert!(app.active_playlist_track_filter.is_none());
    assert_eq!(app.track_table.tracks.len(), 2);
    assert_eq!(app.playlist_track_positions, Some(vec![0, 1]));
  }

  #[test]
  fn clearing_the_search_after_an_edit_refetches_instead_of_showing_stale_rows() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let page = playlist_page(
      0,
      2,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.playlist_track_pages.upsert_page_by_offset(page);
    // A remove marked the cached pages stale: the removed track is still in
    // them, so restoring the cache would bring it back.
    app.playlist_track_pages.mark_stale();
    app.active_playlist_track_filter = Some("second".to_string());
    app.track_table.tracks = vec![track_info("0000000000000000000002", "Second")];
    app.playlist_track_positions = Some(vec![1]);

    app.clear_playlist_track_filter();

    assert!(app.active_playlist_track_filter.is_none());
    assert!(
      app.track_table.tracks.is_empty(),
      "stale cached rows must not be restored"
    );
    assert!(app.playlist_track_pages.pages.is_empty());
    match rx.recv().unwrap() {
      IoEvent::GetPlaylistItems(id, offset) => {
        assert_eq!(id, playlist_id);
        assert_eq!(offset, 0);
      }
      _ => panic!("expected a fresh first-page fetch"),
    }
  }

  #[test]
  fn apply_sorted_playlist_tracks_if_current_requires_matching_playlist_identity_and_context() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let sidebar_playlist_id = playlist_id("37i9dQZF1DXcBWIGoYBM5M");
    let active_playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let original_track = track_info("0000000000000000000001", "Original");

    app.track_table.tracks = vec![original_track.clone()];
    app.track_table.context = Some(TrackTableContext::PlaylistSearch);
    app.playlist_track_table_id = Some(active_playlist_id.clone());

    assert!(!app.apply_sorted_playlist_tracks_if_current(
      &sidebar_playlist_id,
      vec![track_info("0000000000000000000002", "Wrong Playlist")],
    ));
    assert_eq!(
      app.track_table.tracks[0].id.as_deref(),
      original_track.id.as_deref()
    );

    app.track_table.context = Some(TrackTableContext::SavedTracks);
    assert!(!app.apply_sorted_playlist_tracks_if_current(
      &active_playlist_id,
      vec![track_info("0000000000000000000003", "Wrong Context")],
    ));
    assert_eq!(
      app.track_table.tracks[0].id.as_deref(),
      original_track.id.as_deref()
    );
  }

  #[test]
  fn current_route_playlist_track_table_requires_track_table_route() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let playlist_id = playlist_id("37i9dQZF1DXcBWIGoYBM5M");

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    assert!(app.is_playlist_track_table_active_for(&playlist_id));
    assert!(!app.is_current_route_playlist_track_table_for(&playlist_id));

    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    assert!(app.is_current_route_playlist_track_table_for(&playlist_id));
  }

  #[test]
  fn an_edit_from_another_screen_marks_the_open_playlist_pages_stale() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let open_playlist_id = playlist_id("37i9dQZF1DX4WYpdgoIcn6");
    let other_playlist_id = playlist_id("37i9dQZF1DXcBWIGoYBM5M");
    let page = playlist_page(
      0,
      2,
      &["0000000000000000000001", "0000000000000000000002"],
      false,
    );

    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(open_playlist_id.clone());
    app.playlist_track_pages.upsert_page_by_offset(page);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    assert!(app.playlist_track_pages.is_complete());
    assert!(!app.is_current_route_playlist_track_table_for(&open_playlist_id));

    // An edit to a playlist that isn't open leaves the cache alone.
    app.mark_playlist_track_pages_stale(&other_playlist_id);
    assert!(app.playlist_track_pages.is_complete());

    // An edit to the open playlist from the search screen marks it, so the
    // search or sort after going Back walks Spotify again.
    app.mark_playlist_track_pages_stale(&open_playlist_id);
    assert!(!app.playlist_track_pages.is_complete());
  }

  #[cfg(any(
    feature = "subsonic",
    feature = "qobuz",
    feature = "internet-radio",
    feature = "youtube"
  ))]
  #[test]
  fn a_decoded_source_search_bumps_the_search_revision() {
    let mut app = App::default();
    let before = app.display_revisions().get(DisplayDomain::Search);

    app.show_source_search_tracks(
      "q",
      vec![TrackInfo::from(&full_track(
        "0000000000000000000001",
        "Hit",
      ))],
    );

    assert_eq!(
      app.display_revisions().get(DisplayDomain::Search),
      before + 1
    );
  }

  #[cfg(any(
    feature = "subsonic",
    feature = "qobuz",
    feature = "internet-radio",
    feature = "youtube"
  ))]
  #[test]
  fn stale_source_search_is_dropped_after_source_revision_changes() {
    let mut app = App::default();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_active_source(crate::core::source::Source::YouTube);
    let yt_rev = app.display_revisions().get(DisplayDomain::Source);

    // Source changes before the async search finishes.
    app.set_active_source(crate::core::source::Source::Spotify);
    assert!(!app.show_source_search_tracks_if_current(
      yt_rev,
      "late query",
      vec![TrackInfo::from(&full_track(
        "0000000000000000000002",
        "Late Hit",
      ))],
    ));
    assert!(app.search_results().tracks.is_none());
    assert!(app.search_results().query.is_none());
  }
}
