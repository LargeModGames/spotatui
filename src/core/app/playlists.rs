use super::provider::provider_of;
use super::*;
use crate::core::sort::Sorter;

/// Playlist URIs with this scheme address the local YouTube playlists file.
pub(crate) const YOUTUBE_PLAYLIST_PREFIX: &str = "youtube:playlist:";

#[derive(Clone)]
pub struct PendingPlaylistTrackAdd {
  /// Track id/URI passed through to `AddTrackToPlaylist`.
  pub track_id: String,
  pub track_name: String,
}

#[derive(Clone)]
pub struct PendingPlaylistTrackRemoval {
  /// Playlist id/URI passed through to `RemoveTrackFromPlaylistAtPosition`.
  pub playlist_id: String,
  pub playlist_name: String,
  /// Track id/URI passed through to `RemoveTrackFromPlaylistAtPosition`.
  pub track_id: String,
  pub track_name: String,
  pub position: usize,
}

/// A row in the add-to-playlist picker dialog: a navigable folder or an
/// editable destination playlist.
#[derive(Debug)]
pub enum PlaylistPickerRow<'a> {
  Folder(&'a PlaylistFolder),
  Playlist(&'a PlaylistInfo),
}

/// An uppercase term is literal. Prepare the other terms once and reuse
/// the lowercase buffer across ASCII names without changing Unicode folding.
fn playlist_name_matcher(query: &str) -> impl FnMut(&str) -> bool + '_ {
  let (literal, other): (Vec<_>, Vec<_>) = query
    .split_whitespace()
    .partition(|term| term.chars().any(char::is_uppercase));
  let folded: Vec<_> = other.into_iter().map(str::to_lowercase).collect();
  let mut lower = String::new();
  move |name| {
    if !literal.iter().all(|term| name.contains(term)) {
      return false;
    }
    if folded.is_empty() {
      return true;
    }
    if name.is_ascii() {
      lower.clear();
      lower.push_str(name);
      lower.make_ascii_lowercase();
    } else {
      lower = name.to_lowercase();
    }
    folded.iter().all(|term| lower.contains(term))
  }
}

/// Which stage of the "Create Playlist" form we are on
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum CreatePlaylistStage {
  #[default]
  Name,
  AddTracks,
}

/// Which panel inside the AddTracks stage has focus
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum CreatePlaylistFocus {
  #[default]
  SearchInput,
  SearchResults,
  AddedTracks,
}

impl App {
  // The per-source sidebar lists, part of the Library display state.

  pub(crate) fn local_playlists(&self) -> &Vec<PlaylistInfo> {
    &self.local_playlists
  }

  #[cfg_attr(not(feature = "local-files"), allow(dead_code))]
  pub(crate) fn local_playlists_mut(&mut self) -> &mut Vec<PlaylistInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.local_playlists
  }

  pub(crate) fn subsonic_playlists(&self) -> &Vec<PlaylistInfo> {
    &self.subsonic_playlists
  }

  #[cfg_attr(not(feature = "subsonic"), allow(dead_code))]
  pub(crate) fn subsonic_playlists_mut(&mut self) -> &mut Vec<PlaylistInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.subsonic_playlists
  }

  pub(crate) fn qobuz_playlists(&self) -> &Vec<PlaylistInfo> {
    &self.qobuz_playlists
  }

  #[cfg_attr(not(feature = "qobuz"), allow(dead_code))]
  pub(crate) fn qobuz_playlists_mut(&mut self) -> &mut Vec<PlaylistInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.qobuz_playlists
  }

  pub(crate) fn radio_stations(&self) -> &Vec<TrackInfo> {
    &self.radio_stations
  }

  #[cfg_attr(not(feature = "internet-radio"), allow(dead_code))]
  pub(crate) fn radio_stations_mut(&mut self) -> &mut Vec<TrackInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.radio_stations
  }

  pub(crate) fn youtube_playlists(&self) -> &Vec<PlaylistInfo> {
    &self.youtube_playlists
  }

  #[cfg_attr(not(feature = "youtube"), allow(dead_code))]
  pub(crate) fn youtube_playlists_mut(&mut self) -> &mut Vec<PlaylistInfo> {
    self.display_revisions.bump(DisplayDomain::Library);
    &mut self.youtube_playlists
  }
}

impl App {
  pub fn clear_playlist_track_dialog_state(&mut self) {
    self.pending_playlist_track_add = None;
    self.pending_playlist_track_removal = None;
    self.view.playlist_picker_selected_index = 0;
    self.view.playlist_picker_folder_id = 0;
    self.view.playlist_picker_filter.clear();
    self.view.playlist_picker_filter_editing = false;
  }

  pub fn clear_dialog_state(&mut self) {
    self.view.dialog = None;
    self.view.confirm = false;
    self.pending_keybinding_persist = None;
    self.pending_playlist_sync_master = None;
    self.pending_playlist_sync_remove = None;
    self.view.playlist_sync_picker_index = 0;
    self.view.youtube_music_account_choice = None;
    self.clear_playlist_track_dialog_state();
  }

  /// Reset the create-playlist form; the caller pops the frame.
  pub fn clear_create_playlist_form_state(&mut self) {
    self.view.create_playlist_name = Vec::new();
    self.view.create_playlist_name_idx = 0;
    self.view.create_playlist_name_cursor = 0;
    self.view.create_playlist_stage = CreatePlaylistStage::Name;
    self.create_playlist_tracks = Vec::new();
    self.create_playlist_search_results = Vec::new();
    self.view.create_playlist_search_input = Vec::new();
    self.view.create_playlist_search_idx = 0;
    self.view.create_playlist_search_cursor = 0;
    self.view.create_playlist_selected_result = 0;
    self.view.create_playlist_focus = CreatePlaylistFocus::SearchInput;
  }

  /// Offer `tracks` in the create-playlist form, with the cursor on the first one.
  pub(crate) fn set_create_playlist_results(&mut self, tracks: Vec<TrackInfo>) {
    self.create_playlist_search_results = tracks;
    self.view.create_playlist_selected_result = 0;
  }

  /// The signed-in user of the provider that has the playlist.
  fn playlist_user(&self, playlist: &PlaylistInfo) -> Option<&UserInfo> {
    let id = playlist.id.as_deref().unwrap_or(&playlist.uri);
    self.user_of(provider_of(id))
  }

  pub(crate) fn playlist_is_own(&self, playlist: &PlaylistInfo) -> bool {
    // A YouTube Music list names its owner itself, also before the user is known.
    playlist.owner_id.as_deref().is_some_and(|owner| {
      owner == YOUTUBE_MUSIC_USER
        || self
          .playlist_user(playlist)
          .is_some_and(|user| user.id == owner)
    })
  }

  pub fn playlist_is_editable(&self, playlist: &PlaylistInfo) -> bool {
    self.playlist_is_own(playlist)
      || (playlist.collaborative && self.playlist_user(playlist).is_some())
  }

  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub fn editable_playlists(&self) -> Vec<&PlaylistInfo> {
    self.editable_playlists_of(self.library_source)
  }

  fn editable_playlists_of(&self, source: Source) -> Vec<&PlaylistInfo> {
    self
      .playlist_shelf(source)
      .playlists
      .iter()
      .filter(|playlist| self.playlist_is_editable(playlist))
      .collect()
  }

  /// Whose playlists can take `track`. A provider takes only its own tracks.
  fn playlist_source_for(&self, track: &str) -> Source {
    match provider_of(track) {
      Source::Spotify if self.active_source == Source::YouTube => Source::YouTube,
      source => source,
    }
  }

  /// The rows offered by the add-track picker dialog for the pending track:
  /// local YouTube playlists under YouTube (flat), otherwise the user's
  /// editable playlists at the provider of the track plus folder rows scoped to
  /// `playlist_picker_folder_id`, mirroring the sidebar's folder navigation.
  /// A non-empty `playlist_picker_filter` replaces the folder view with a flat
  /// list of the matching destinations from every folder.
  pub fn playlist_picker_items(&self) -> Vec<PlaylistPickerRow<'_>> {
    let pending = self.pending_playlist_track_add.as_ref();
    let source = self.playlist_source_for(pending.map_or("", |pending| &pending.track_id));
    let shelf = self.playlist_shelf(source);
    let query = self.view.playlist_picker_filter.trim();
    let youtube = source == Source::YouTube;
    // Search all folders. Without a filter the YouTube list and a library
    // still waiting for its folders both use the same flat order.
    if !query.is_empty() || youtube || shelf.folder_items.is_empty() {
      let mut matches = playlist_name_matcher(query);
      let candidates = if youtube {
        &self.youtube_playlists
      } else {
        shelf.playlists
      };
      return candidates
        .iter()
        .filter(|playlist| youtube || self.playlist_is_editable(playlist))
        .filter(|playlist| query.is_empty() || matches(&playlist.name))
        .map(PlaylistPickerRow::Playlist)
        .collect();
    }

    let mut rows: Vec<PlaylistPickerRow> = shelf
      .folder_items
      .iter()
      .filter_map(|item| match item {
        PlaylistFolderItem::Folder(f) if f.current_id == self.view.playlist_picker_folder_id => {
          Some(PlaylistPickerRow::Folder(f))
        }
        PlaylistFolderItem::Playlist { index, current_id }
          if *current_id == self.view.playlist_picker_folder_id =>
        {
          shelf
            .playlists
            .get(*index)
            .filter(|playlist| self.playlist_is_editable(playlist))
            .map(PlaylistPickerRow::Playlist)
        }
        _ => None,
      })
      .collect();
    if self.user_config.behavior.group_folders_first {
      rows.sort_by_key(|row| !matches!(row, PlaylistPickerRow::Folder(_)));
    }
    rows
  }

  pub fn begin_add_track_to_playlist_flow(&mut self, track_id: Option<String>, track_name: String) {
    let Some(track_id) = track_id else {
      self.set_status_message(self.strings().status.app.track_cannot_add.to_string(), 4);
      return;
    };

    // Under the YouTube source the destinations are the *local* playlists
    // (youtube_playlists.yml), not the Spotify ones — no user/playlist
    // fetches apply. The picker's Enter routes by source too.
    let source = self.playlist_source_for(&track_id);
    if source == Source::YouTube {
      if self.youtube_playlists.is_empty() {
        // Kick a (re)load in case the file changed on disk; if it is
        // genuinely empty the user needs to create a playlist first.
        self.dispatch(IoEvent::GetYouTubePlaylists);
        self.set_status_message(
          self.strings().status.app.youtube_no_playlists.to_string(),
          4,
        );
        return;
      }
      self.clear_dialog_state();
      self.pending_playlist_track_add = Some(PendingPlaylistTrackAdd {
        track_id,
        track_name,
      });
      self.push_navigation_stack(
        RouteId::Dialog,
        ActiveBlock::Dialog(DialogContext::AddTrackToPlaylistPicker),
      );
      return;
    }

    if source == Source::YouTubeMusic && !self.youtube_music_account.signed_in {
      self.set_status_message(self.strings().status.infra.ytmusic_needs_sign_in, 4);
      return;
    }

    let requested_data = self.with_library(source, |app| {
      let mut requested_data = false;
      if app.user.is_none() {
        app.dispatch(IoEvent::GetUser);
        requested_data = true;
      }
      if app.playlists.is_none() {
        app.dispatch(IoEvent::GetPlaylists);
        requested_data = true;
      }
      requested_data
    });
    if requested_data {
      self.set_status_message(
        self
          .strings()
          .status
          .app
          .playlist_destinations_loading
          .to_string(),
        4,
      );
      return;
    }

    if self.editable_playlists_of(source).is_empty() {
      self.set_status_message(
        self.strings().status.app.no_editable_playlists.to_string(),
        4,
      );
      return;
    }

    self.clear_dialog_state();
    self.pending_playlist_track_add = Some(PendingPlaylistTrackAdd {
      track_id,
      track_name,
    });
    self.push_navigation_stack(
      RouteId::Dialog,
      ActiveBlock::Dialog(DialogContext::AddTrackToPlaylistPicker),
    );
  }

  /// Resolve the track table's current selection and open the
  /// add-to-playlist picker for it. Silent no-op when no row is selected,
  /// exactly like the `w` key that has always driven it.
  /// Add a track to a playlist, routed by the playlist URI's scheme.
  pub(crate) fn add_track_to_playlist(&mut self, playlist: String, track: String) {
    if provider_of(&playlist) != provider_of(&track) {
      self.set_error_status_message(self.strings().status.app.playlist_other_source, 6);
    } else if playlist.starts_with(YOUTUBE_PLAYLIST_PREFIX) {
      self.dispatch(IoEvent::AddTrackToYouTubePlaylist(playlist, track));
    } else {
      self.dispatch(IoEvent::AddTrackToPlaylist(playlist, track));
    }
  }

  /// Take a playlist out of the library of its provider.
  pub(crate) fn unfollow_playlist(&mut self, playlist: String) {
    let user = self.user_of(provider_of(&playlist));
    match user.map(|user| user.id.clone()) {
      Some(user) => self.dispatch(IoEvent::UserUnfollowPlaylist(user, playlist)),
      None => {
        self.set_error_status_message(self.strings().status.app.unfollow_profile_loading, 4);
      }
    }
  }

  /// Remove a track from a playlist, routed by the playlist URI's scheme.
  pub(crate) fn remove_track_from_playlist(
    &mut self,
    playlist: String,
    track: String,
    position: usize,
  ) {
    if playlist.starts_with(YOUTUBE_PLAYLIST_PREFIX) {
      self.dispatch(IoEvent::RemoveTrackFromYouTubePlaylist(playlist, track));
    } else {
      self.dispatch(IoEvent::RemoveTrackFromPlaylistAtPosition(
        playlist, track, position,
      ));
    }
  }

  pub fn begin_add_track_to_playlist_flow_from_selection(&mut self) {
    let Some(track) = self.track_table.tracks.get(self.view.track_table_index) else {
      return;
    };
    let track_id = track.id.clone();
    let track_name = track.name.clone();
    self.begin_add_track_to_playlist_flow(track_id, track_name);
  }

  /// Open the add-to-playlist picker for the item playing now, through the
  /// ownership order. A queued Spotify track stages the slot's own track.
  pub fn begin_add_playing_track_to_playlist_flow(&mut self) {
    match self.playing_item() {
      PlayingItem::Spotify(PlayableItem::Track(track)) => {
        let track_id = track.id.as_ref().map(|id| id.uri());
        let name = track.name.clone();
        self.begin_add_track_to_playlist_flow(track_id, name);
      }
      PlayingItem::Spotify(PlayableItem::Episode(_)) => {
        self.set_status_message(
          self.strings().status.app.playlist_tracks_only.to_string(),
          4,
        );
      }
      PlayingItem::Spotify(_) => {}
      PlayingItem::QueuedSpotify(track) => {
        let track_id = track.uri.clone();
        let name = track.name.clone();
        self.begin_add_track_to_playlist_flow(track_id, name);
      }
      PlayingItem::NotSpotify => match self.playing_youtube_music_track().cloned() {
        Some(track) => self.begin_add_track_to_playlist_flow(track.uri, track.name),
        None => self.set_status_message(self.strings().status.app.track_cannot_add, 4),
      },
      PlayingItem::Nothing => {
        self.set_status_message(self.strings().status.app.no_current_track.to_string(), 4);
      }
    }
  }

  /// Stage a remove-track-from-playlist confirmation for the track table's
  /// current selection and push the confirm dialog. Body moved verbatim
  /// from the track-table handler's `open_remove_from_playlist_dialog`.
  pub fn begin_remove_track_from_playlist_flow(&mut self) {
    // Local YouTube playlist: same confirm dialog, routed (by the
    // `youtube:playlist:` prefix in the pending target) to the local file edit
    // instead of the Spotify API. No snapshot position — removal is by video id.
    if self.track_table.context == Some(TrackTableContext::YouTubePlaylist) {
      let Some(playlist_uri) = self.youtube_open_playlist.clone() else {
        self.set_status_message(
          self
            .strings()
            .status
            .app
            .youtube_no_open_playlist
            .to_string(),
          4,
        );
        return;
      };
      let playlist_name = self
        .youtube_playlists
        .iter()
        .find(|p| p.uri == playlist_uri)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| self.strings().status.app.youtube_playlist.to_string());
      let Some(track) = self.track_table.tracks.get(self.view.track_table_index) else {
        return;
      };
      let Some(track_id) = track.id.clone() else {
        self.set_status_message(self.strings().status.app.track_cannot_edit.to_string(), 4);
        return;
      };
      let track_name = track.name.clone();
      self.clear_dialog_state();
      self.pending_playlist_track_removal = Some(PendingPlaylistTrackRemoval {
        playlist_id: playlist_uri,
        playlist_name,
        track_id,
        track_name,
        position: 0, // unused for local YouTube playlists
      });
      self.push_navigation_stack(
        RouteId::Dialog,
        ActiveBlock::Dialog(DialogContext::RemoveTrackFromPlaylistConfirm),
      );
      return;
    }

    let playlist_context = match self.current_playlist_removal_target() {
      Some(context) => context,
      None => {
        self.set_status_message(
          self
            .strings()
            .status
            .app
            .remove_requires_playlist
            .to_string(),
          4,
        );
        return;
      }
    };

    let track = match self.track_table.tracks.get(self.view.track_table_index) {
      Some(track) => track,
      None => return,
    };

    let track_id = match track.id.clone() {
      Some(id) => id,
      None => {
        self.set_status_message(self.strings().status.app.track_cannot_edit.to_string(), 4);
        return;
      }
    };
    let track_name = track.name.clone();

    let position = match self
      .playlist_track_positions
      .as_ref()
      .and_then(|positions| positions.get(self.view.track_table_index))
      .copied()
    {
      Some(position) => position,
      None => {
        self.set_status_message(
          self
            .strings()
            .status
            .app
            .remove_position_unknown
            .to_string(),
          4,
        );
        return;
      }
    };

    self.clear_dialog_state();
    self.pending_playlist_track_removal = Some(PendingPlaylistTrackRemoval {
      playlist_id: playlist_context.0,
      playlist_name: playlist_context.1,
      track_id,
      track_name,
      position,
    });
    self.push_navigation_stack(
      RouteId::Dialog,
      ActiveBlock::Dialog(DialogContext::RemoveTrackFromPlaylistConfirm),
    );
  }

  /// Whether the table shows `track` as the row at `position` of the playlist.
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn shows_playlist_row(&self, playlist: &str, track: &str, position: usize) -> bool {
    let positions = self.playlist_track_positions.iter().flatten();
    self.is_playlist_track_table_active_for(playlist)
      && positions
        .zip(self.track_table.tracks.iter())
        .any(|(at, row)| *at == position && row.id.as_deref() == Some(track))
  }

  /// The active playlist's (id, name) pair for the removal flow.
  fn current_playlist_removal_target(&self) -> Option<(String, String)> {
    let playlist_id = self.current_playlist_track_table_id()?;
    let playlist_name = self
      .playlist_shelf(provider_of(&playlist_id))
      .playlists
      .iter()
      .find(|playlist| playlist.id.as_deref() == Some(playlist_id.as_str()))
      .map(|playlist| playlist.name.clone())
      .or_else(|| {
        self
          .search_results
          .playlists
          .as_ref()
          .and_then(|playlists| {
            playlists
              .items
              .iter()
              .find(|playlist| playlist.id.as_deref() == Some(playlist_id.as_str()))
          })
          .map(|playlist| playlist.name.clone())
      })?;
    Some((playlist_id, playlist_name))
  }

  /// The sidebar-selected playlist's id for the unfollow confirm; `None` on a
  /// folder or pin row.
  pub fn selected_sidebar_playlist_id(&self) -> Option<String> {
    let selected_index = self.view.selected_playlist_index?;
    // Row 0 is the "+ Add Playlist" entry; display items start at row 1.
    let display_index = selected_index.checked_sub(1)?;
    let index = match self.get_playlist_display_item_at(display_index)? {
      PlaylistFolderItem::Playlist { index, .. } => *index,
      // A folder row or the community pin is not an unfollowable playlist.
      PlaylistFolderItem::Folder(_) | PlaylistFolderItem::CommunityPin => return None,
    };
    self
      .all_playlists
      .get(index)
      .and_then(|playlist| playlist.id.clone())
  }

  /// The highlighted sidebar playlist as a sync endpoint, for the active source.
  pub fn selected_sidebar_playlist_endpoint(&self) -> Option<crate::core::playlist_sync::Endpoint> {
    let index = self.view.selected_playlist_index?;
    let playlist = match self.active_source {
      Source::Spotify | Source::YouTubeMusic => {
        let display_index = index.checked_sub(1)?;
        match self.get_playlist_display_item_at(display_index)? {
          PlaylistFolderItem::Playlist { index, .. } => self
            .all_playlists
            .get(*index)
            .filter(|playlist| !crate::core::playlist_sync::is_personal_list(&playlist.uri))?,
          PlaylistFolderItem::Folder(_) | PlaylistFolderItem::CommunityPin => return None,
        }
      }
      // The Qobuz sidebar also lists the favorites row and favorite albums.
      Source::Qobuz => self
        .qobuz_playlists
        .get(index)
        .filter(|playlist| playlist.uri.starts_with("qobuz:playlist:"))?,
      Source::Subsonic => self.subsonic_playlists.get(index)?,
      Source::YouTube => self.youtube_playlists.get(index)?,
      Source::Local | Source::Radio | Source::AppleMusic => return None,
    };
    Some(crate::core::playlist_sync::Endpoint {
      source: self.active_source,
      playlist_uri: playlist.uri.clone(),
      name: playlist.name.clone(),
    })
  }

  /// The highlighted search-result playlist's Spotify id.
  pub fn selected_search_result_playlist_id(&self) -> Option<String> {
    let playlists = self.search_results.playlists.as_ref()?;
    let selected_index = self.view.search_selected_playlists_index?;
    playlists.items.get(selected_index)?.id.clone()
  }

  pub(crate) fn try_search_playlist_tracks_from_cached_pages(
    &mut self,
    playlist_id: &str,
    query: &str,
  ) -> bool {
    if !self.is_playlist_track_table_active_for(playlist_id)
      || !self.playlist_track_pages.is_complete()
    {
      return false;
    }

    // Must be set so `playlist_track_search_is_current` passes
    self.pending_playlist_track_search = Some(query.to_string());

    let terms: Vec<String> = query.split_whitespace().map(|s| s.to_lowercase()).collect();

    let mut matches_row = playlist_track_matcher(&terms);
    let mut matches = Vec::new();
    for page in &self.playlist_track_pages.pages {
      for (position, item) in &page.items {
        if let PlayableInfo::Track(track) = item {
          if matches_row(track) {
            matches.push((track.clone(), *position as usize));
          }
        }
      }
    }

    self.apply_playlist_track_search_results(playlist_id, query.to_string(), matches)
  }

  pub(crate) fn try_sort_playlist_tracks_from_cached_pages(&mut self, playlist_id: &str) -> bool {
    if !self.is_playlist_track_table_active_for(playlist_id)
      || !self.playlist_track_pages.is_complete()
    {
      return false;
    }

    let mut all_tracks: Vec<TrackInfo> = Vec::new();
    for page in &self.playlist_track_pages.pages {
      for (_, item) in &page.items {
        if let PlayableInfo::Track(track) = item {
          all_tracks.push(track.clone());
        }
      }
    }

    Sorter::new(self.playlist_sort).sort_tracks(&mut all_tracks);
    let _ = self.apply_sorted_playlist_tracks_if_current(playlist_id, all_tracks);
    true
  }
}

/// Reuse one search buffer across a page walk. Keep Unicode lowercasing on
/// the whole string so context-sensitive mappings still match.
pub(crate) fn playlist_track_matcher(terms: &[String]) -> impl FnMut(&TrackInfo) -> bool + '_ {
  let mut fields = String::new();
  move |track| {
    fields.clear();
    fields.push_str(&track.name);
    fields.push(' ');
    fields.push_str(&track.album);
    for artist in &track.artists {
      fields.push(' ');
      fields.push_str(artist);
    }
    if fields.is_ascii() {
      fields.make_ascii_lowercase();
    } else {
      fields = fields.to_lowercase();
    }
    terms.iter().all(|term| fields.contains(term))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const TUBE_SONG: &str = "ytmusic:track:song";

  /// Spotify and YouTube Music each have one own playlist, and Spotify is on screen.
  fn app_with_two_libraries() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.youtube_music_account.signed_in = true;
    for (source, user, list) in [
      (Source::Spotify, "ann", "37i9dQZF1DXcBWIGoYBM5M"),
      (Source::YouTubeMusic, "ytmusic:me", "ytmusic:playlist:PL1"),
    ] {
      app.with_library(source, |app| {
        app.user = Some(user_info(user));
        app.playlists = Some(Paged::default());
        app.all_playlists = vec![
          playlist_info(list, source.label(), user, false),
          playlist_info("other", "Theirs", "friend", false),
        ];
      });
    }
    (app, rx)
  }

  fn picker_names(app: &App) -> Vec<&str> {
    let rows = app.playlist_picker_items();
    let names = rows.iter().map(|row| match row {
      PlaylistPickerRow::Playlist(playlist) => playlist.name.as_str(),
      PlaylistPickerRow::Folder(folder) => folder.name.as_str(),
    });
    names.collect()
  }

  #[test]
  fn the_picker_shows_the_playlists_of_the_provider_of_the_track() {
    for shown in [Source::Spotify, Source::YouTubeMusic, Source::YouTube] {
      let (mut app, _rx) = app_with_two_libraries();
      app.active_source = shown;
      app.show_library_of_source();
      app.begin_add_track_to_playlist_flow(Some(TUBE_SONG.to_string()), "Song".to_string());
      assert_eq!(picker_names(&app), ["YouTube Music"], "{shown:?}");
      app.view.playlist_picker_filter = "music".to_string();
      assert_eq!(picker_names(&app), ["YouTube Music"], "{shown:?}");
    }
    let (mut app, _rx) = app_with_two_libraries();
    app.active_source = Source::YouTubeMusic;
    app.show_library_of_source();
    let song = "spotify:track:0000000000000000000001".to_string();
    app.begin_add_track_to_playlist_flow(Some(song), "Song".to_string());
    assert_eq!(picker_names(&app), ["Spotify"]);
  }

  #[test]
  fn the_picker_loads_the_playlists_of_the_hidden_provider() {
    let (mut app, rx) = app_with_two_libraries();
    app.with_library(Source::YouTubeMusic, |app| app.playlists = None);
    app.begin_add_track_to_playlist_flow(Some(TUBE_SONG.to_string()), "Song".to_string());
    assert!(app.pending_playlist_track_add.is_none());
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(*event, IoEvent::GetPlaylists)));
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn a_track_never_goes_into_a_playlist_of_another_provider() {
    let (mut app, rx) = app_with_two_libraries();
    for (playlist, track) in [
      ("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M", TUBE_SONG),
      ("youtube:playlist:y1", TUBE_SONG),
      ("ytmusic:playlist:PL1", "0000000000000000000001"),
    ] {
      app.add_track_to_playlist(playlist.to_string(), track.to_string());
      assert!(rx.try_recv().is_err(), "{playlist}");
      assert!(app.status_message_is_error());
    }
    app.add_track_to_playlist("ytmusic:playlist:PL1".to_string(), TUBE_SONG.to_string());
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(_))));
  }

  #[cfg(feature = "queue-download")]
  fn play_decoded(app: &mut App, uri: &str) {
    let track = crate::core::app::test_support::queue_track(Some(uri), "Song");
    crate::core::test_helpers::play_on_youtube_music(app, track);
  }

  #[cfg(feature = "queue-download")]
  #[test]
  fn a_playing_song_of_a_source_with_no_account_cannot_be_added() {
    let (mut app, _rx) = app_with_two_libraries();
    play_decoded(&mut app, "subsonic:track:1");
    app.begin_add_playing_track_to_playlist_flow();
    assert_eq!(
      app.status_message(),
      Some("Track cannot be added to playlist")
    );
    assert!(app.pending_playlist_track_add.is_none());
  }

  #[cfg(feature = "queue-download")]
  #[test]
  fn a_playing_youtube_music_song_can_be_liked_and_added() {
    let (mut app, rx) = app_with_two_libraries();
    play_decoded(&mut app, TUBE_SONG);

    app.toggle_save_current_item();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(&*event, IoEvent::ToggleSaveTrack(uri) if uri == TUBE_SONG)));

    app.note_display_changes();
    assert!(!app.playback_view.3);
    app.liked_song_ids_set.insert(TUBE_SONG.to_string());
    app.note_display_changes();
    assert!(app.playback_view.3);

    app.begin_add_playing_track_to_playlist_flow();
    let pending = app.pending_playlist_track_add.as_ref().unwrap();
    assert_eq!(pending.track_id, TUBE_SONG);
    assert_eq!(pending.track_name, "Song");
    assert_eq!(picker_names(&app), ["YouTube Music"]);
  }

  #[test]
  fn a_playlist_of_the_hidden_provider_can_leave_the_library() {
    let (mut app, rx) = app_with_two_libraries();
    app.user = None;
    app.unfollow_playlist("ytmusic:playlist:PL1".to_string());
    assert!(matches!(rx.try_recv(), Ok(IoEvent::YtMusic(event))
      if matches!(&*event, IoEvent::UserUnfollowPlaylist(user, _) if user == "ytmusic:me")));
  }

  #[test]
  fn a_song_can_leave_an_open_playlist_of_the_hidden_provider() {
    let (mut app, _rx) = app_with_two_libraries();
    app.reset_playlist_tracks_view(
      "ytmusic:playlist:PL1".to_string(),
      TrackTableContext::MyPlaylists,
    );
    let mut song = crate::core::app::test_support::queue_track(Some(TUBE_SONG), "Song");
    song.id = song.uri.clone();
    app.track_table.tracks = vec![song].into();
    app.playlist_track_positions = Some(vec![4]);
    app.begin_remove_track_from_playlist_flow();
    let pending = app.pending_playlist_track_removal.as_ref().unwrap();
    assert_eq!(pending.playlist_name, "YouTube Music");
    assert_eq!(pending.position, 4);
  }

  #[test]
  fn a_youtube_music_song_needs_the_sign_in_for_a_playlist() {
    let (mut app, rx) = app_with_two_libraries();
    app.youtube_music_account.signed_in = false;
    app.begin_add_track_to_playlist_flow(Some(TUBE_SONG.to_string()), "Song".to_string());
    assert_eq!(
      app.status_message(),
      Some("YouTube Music: sign in to use this")
    );
    assert!(app.pending_playlist_track_add.is_none());
    assert!(rx.try_recv().is_err());
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn add_playing_track_stages_the_queued_track_not_the_suspended_one() {
    use crate::core::app::test_support::*;
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.active_source = Source::YouTube;
    app.youtube_playlists = vec![PlaylistInfo {
      uri: "youtube:playlist:y1".to_string(),
      ..playlist_info("y1", "Local List", "owner", false)
    }];
    app.current_playback_context = Some(playing_track_context(full_track(
      "0000000000000000000001",
      "Suspended",
    )));
    app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Spotify {
      track: queue_track(Some("spotify:track:queued"), "Queued"),
    });

    app.begin_add_playing_track_to_playlist_flow();

    let pending = app
      .pending_playlist_track_add
      .as_ref()
      .expect("staged for the picker");
    assert_eq!(pending.track_id, "spotify:track:queued");
    assert_eq!(pending.track_name, "Queued");
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn playlist_picker_folds_lowercase_terms_and_preserves_literal_uppercase_terms() {
    let mut matches = playlist_name_matcher("  Mix    café τέλος  ");
    assert!(matches("CAFÉ ΤΈΛΟΣ Mix"));
    assert!(!matches("CAFÉ ΤΈΛΟΣ MIX"));
    assert!(!matches("Mix Cafe ΤΈΛΟΣ"));
    let mut matches = playlist_name_matcher("mix 2026");
    assert!(matches("2026 Samples MIX"));
    assert!(!matches("2026"));
    assert!(!matches("MiX"));
    assert!(matches("MIX 2026"));
  }

  #[test]
  fn editable_playlists_include_owned_and_collaborative_only() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.user = Some(user_info("spotatui-owner"));
    app.all_playlists = vec![
      playlist_info("37i9dQZF1DXcBWIGoYBM5M", "Owned", "spotatui-owner", false),
      playlist_info(
        "37i9dQZF1DX4WYpdgoIcn6",
        "Collaborative",
        "friend-owner",
        true,
      ),
      playlist_info("37i9dQZF1DWZqd5JICZI0u", "Followed", "friend-owner", false),
    ];

    let editable_names = app
      .editable_playlists()
      .into_iter()
      .map(|playlist| playlist.name.clone())
      .collect::<Vec<_>>();

    assert_eq!(editable_names, vec!["Owned", "Collaborative"]);
  }

  #[test]
  fn begin_add_track_to_playlist_flow_requires_editable_playlist() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.user = Some(user_info("spotatui-owner"));
    app.playlists = Some(Paged {
      total: 1,
      ..Default::default()
    });
    app.all_playlists = vec![playlist_info(
      "37i9dQZF1DWZqd5JICZI0u",
      "Followed",
      "friend-owner",
      false,
    )];

    app.begin_add_track_to_playlist_flow(
      Some("0000000000000000000001".to_string()),
      "Track".to_string(),
    );

    assert_eq!(
      app.status_message.as_deref(),
      Some("No editable playlists available")
    );
    assert!(app.pending_playlist_track_add.is_none());
  }

  /// A sidebar with the "+ Add Playlist" row, then one folder, then one
  /// playlist row (both visible at the root level).
  fn app_with_sidebar_playlist() -> App {
    // Read-only resolvers: no channel needed, nothing dispatches.
    let mut app = App::default();
    app.user_config.behavior.pin_community_playlist = false;
    app.all_playlists = vec![playlist_info(
      "37i9dQZF1DXcBWIGoYBM5M",
      "Owned",
      "spotatui-owner",
      false,
    )];
    app.playlist_folder_items = vec![
      PlaylistFolderItem::Folder(PlaylistFolder {
        generated_name: false,
        name: "Mixes".to_string(),
        current_id: 0,
        target_id: 1,
      }),
      PlaylistFolderItem::Playlist {
        index: 0,
        current_id: 0,
      },
    ];
    app
  }

  #[test]
  fn selected_sidebar_playlist_id_resolves_the_row_below_add_playlist() {
    let mut app = app_with_sidebar_playlist();
    app.user = Some(user_info("spotatui-owner"));
    // Row 0 is "+ Add Playlist", row 1 the folder, row 2 the playlist.
    app.view.selected_playlist_index = Some(2);

    assert_eq!(
      app.selected_sidebar_playlist_id().as_deref(),
      Some("37i9dQZF1DXcBWIGoYBM5M")
    );
  }

  #[test]
  fn selected_sidebar_playlist_id_skips_rows_that_are_not_playlists() {
    let mut app = app_with_sidebar_playlist();
    app.user = Some(user_info("spotatui-owner"));

    app.view.selected_playlist_index = Some(0);
    assert_eq!(app.selected_sidebar_playlist_id(), None, "+ Add Playlist");
    app.view.selected_playlist_index = Some(1);
    assert_eq!(app.selected_sidebar_playlist_id(), None, "a folder row");
    app.view.selected_playlist_index = None;
    assert_eq!(app.selected_sidebar_playlist_id(), None, "no selection");
  }

  #[test]
  fn selected_search_result_playlist_id_resolves_the_selection() {
    let mut app = App::default();
    app.search_results.playlists = Some(Paged {
      items: vec![
        playlist_info("37i9dQZF1DWZqd5JICZI0u", "First", "friend-owner", false),
        playlist_info("37i9dQZF1DXcBWIGoYBM5M", "Second", "friend-owner", false),
      ],
      total: 2,
      ..Default::default()
    });
    app.view.search_selected_playlists_index = Some(1);

    assert_eq!(
      app.selected_search_result_playlist_id().as_deref(),
      Some("37i9dQZF1DXcBWIGoYBM5M")
    );
  }

  #[test]
  fn reused_search_buffer_preserves_unicode_and_clears_previous_artists() {
    let terms = ["ος".to_owned(), "björk".to_owned()];
    let mut matches = playlist_track_matcher(&terms);
    let mut track = TrackInfo::from(&crate::core::test_helpers::full_track("t1", "ΟΣ"));
    track.artists = vec!["Guest".into(), "BJÖRK".into()];
    assert!(matches(&track));
    track.artists.clear();
    assert!(!matches(&track));
  }

  #[test]
  fn playlist_track_matcher_matches_case_insensitively_across_fields() {
    let track = TrackInfo {
      generated_name: None,
      name: "Never Gonna Give You Up".into(),
      artists: vec!["Rick Astley".into()],
      album: "Whenever You Need Somebody".into(),
      duration_ms: 213_000,
      id: Some("rick123".into()),
      uri: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 1,
      explicit: false,
      image_url: None,
      release_date: None,
    };

    // Match on track title
    let terms = vec!["never".to_string(), "gonna".to_string()];
    assert!(playlist_track_matcher(&terms)(&track));

    // Match across artist and album
    let terms = vec!["astley".to_string(), "whenever".to_string()];
    assert!(playlist_track_matcher(&terms)(&track));

    // Miss on nonexistent term
    let terms = vec!["astley".to_string(), "metallica".to_string()];
    assert!(!playlist_track_matcher(&terms)(&track));
  }

  #[test]
  fn try_search_and_sort_return_false_when_pages_are_incomplete() {
    let mut app = App::default();
    let playlist_id = "wifwifwifwifwfwif".to_string();

    // App is neither active for this playlist nor has pages
    assert!(!app.try_search_playlist_tracks_from_cached_pages(&playlist_id, "rickroll"));
    assert!(!app.try_sort_playlist_tracks_from_cached_pages(&playlist_id));
  }

  #[test]
  fn try_search_and_sort_succeed_when_pages_are_complete() {
    let mut app = App::default();
    let playlist_id = "OwO".to_string();

    // Set the context and the active playlist id
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id.clone());

    // Insert a complete page with 2 tracks (terminal page: next is None)
    let track1 = TrackInfo {
      generated_name: None,
      name: "Never Gonna Give You Up".into(),
      artists: vec!["Rick Astley".into()],
      album: "Whenever You Need Somebody".into(),
      duration_ms: 213_000,
      id: Some("1".into()),
      uri: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 1,
      explicit: false,
      image_url: None,
      release_date: None,
    };

    let track2 = TrackInfo {
      generated_name: None,
      name: "Together Forever".into(),
      artists: vec!["Rick Astley".into()],
      album: "Whenever You Need Somebody".into(),
      duration_ms: 200_000,
      id: Some("2".into()),
      uri: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 2,
      explicit: false,
      image_url: None,
      release_date: None,
    };

    app.playlist_track_pages.upsert_page_by_offset(Paged {
      items: vec![
        (0, PlayableInfo::Track(track1)),
        (1, PlayableInfo::Track(track2)),
      ],
      offset: 0,
      limit: 50,
      total: 2,
      next: None,
      previous: None,
    });

    // Test happy-path in-memory search
    assert!(app.try_search_playlist_tracks_from_cached_pages(&playlist_id, "Together"));
    assert_eq!(
      app.active_playlist_track_filter.as_deref(),
      Some("Together")
    );
    assert_eq!(app.track_table.tracks.len(), 1);

    // Test happy-path in-memory sort
    assert!(app.try_sort_playlist_tracks_from_cached_pages(&playlist_id));
    assert_eq!(app.track_table.tracks.len(), 2);
  }
}
