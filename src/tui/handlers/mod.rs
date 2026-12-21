#[cfg(feature = "ai-dj")]
mod ai_dj;
mod album_list;
mod album_tracks;
mod analysis;
mod announcement_prompt;
mod artist;
mod artists;
mod common_key_events;
mod community_pin_prompt;
#[cfg(feature = "cover-art")]
mod cover_art_view;
mod create_playlist;
mod dialog;
mod discover;
mod empty;
mod episode_table;
mod error_screen;
mod filter_input;
mod friends;
mod help_menu;
mod home;
mod input;
mod library;
mod local_browser;
mod lyrics_view;
mod miniplayer;
mod mouse;
mod panes;
mod party;
mod playbar;
mod playlist;
mod playlist_sync;
mod plugin_screen;
mod podcasts;
mod queue_menu;
mod recap_prompt;
mod recently_played;
pub mod resize;
mod search_results;
mod select_device;
mod settings;
mod sort_menu;
mod stats;
mod track_table;
#[cfg(feature = "youtube-video")]
mod video;

use crate::core::action::{Action, CopyTarget, NavTarget};
use crate::core::app::{
  ActiveBlock, App, ArtistBlock, InputContext, PlaybackOwner, RouteId, SearchResultBlock,
  TrackTableContext,
};
use crate::core::requirement::{Availability, Capability, Requirement};
use crate::core::source::Source;
use crate::infra::network::sync::PartyStatus;
use crate::tui::event::Key;

pub use announcement_prompt::dismiss as dismiss_announcement;
pub(crate) use dialog::playlist_picker_captures_key;
pub use input::handler as input_handler;
pub use mouse::handler as mouse_handler;
pub use panes::{leave_focused_pane, pane_arrows_apply, show_main_for_new_screen};

#[cfg(target_os = "macos")]
fn key_matches_open_settings_binding(key: Key, binding: Key) -> bool {
  key == binding
    || (binding == Key::Alt(',') && key == Key::Char('≤'))
    || (binding == Key::Ctrl(',')
      && (key == Key::Ctrl('l')
        || key == Key::Ctrl('L')
        || key == Key::Ctrl('4')
        || key == Key::Ctrl('<')))
}

#[cfg(not(target_os = "macos"))]
fn key_matches_open_settings_binding(key: Key, binding: Key) -> bool {
  key == binding
}

fn should_route_friends_before_globals(key: Key, app: &App) -> bool {
  if app.get_current_route().active_block != ActiveBlock::Friends {
    return false;
  }

  app.view.friend_add_dialog_visible
    || !app.view.friend_search_input.is_empty()
    || matches!(
      key,
      Key::Char('a') | Key::Char('c') | Key::Char('u') | Key::Tab
    )
}

pub fn handle_app(key: Key, app: &mut App) {
  // Plugin popup is a modal: intercept all keys before anything else.
  if app.plugin_popup.is_some() {
    match key {
      Key::Esc | Key::Char('q') => {
        app.apply(Action::ClosePopup);
      }
      k if k == app.user_config.keys.back => {
        app.apply(Action::ClosePopup);
      }
      k if common_key_events::up_event(k, &app.user_config.keys) => {
        app.view.plugin_popup_scroll = app.view.plugin_popup_scroll.saturating_sub(1);
      }
      k if common_key_events::down_event(k, &app.user_config.keys) => {
        let max_scroll = app
          .plugin_popup
          .as_ref()
          .map(|p| p.lines.len().saturating_sub(1) as u16)
          .unwrap_or(0);
        app.view.plugin_popup_scroll = app
          .view
          .plugin_popup_scroll
          .saturating_add(1)
          .min(max_scroll);
      }
      _ => {} // swallow all other keys
    }
    return;
  }

  if app.soloist_offer_shows() {
    if key == Key::Enter {
      app.apply(Action::AnswerSoloistOffer { set_up: true });
    } else if matches!(key, Key::Esc | Key::Char('q')) || key == app.user_config.keys.back {
      app.apply(Action::AnswerSoloistOffer { set_up: false });
    }
    return;
  }

  // The Soloist pairing guide is a modal too, under the plugin popup.
  if app.soloist_pairing_device().is_some() {
    if matches!(key, Key::Esc | Key::Enter | Key::Char('q')) || key == app.user_config.keys.back {
      app.apply(Action::DismissSoloistPairing);
    }
    return;
  }

  // Help filtering is an inline modal input. Give it priority over global
  // bindings so queries can contain keys such as d, n, p, q, or ?.
  if app.get_current_route().active_block == ActiveBlock::HelpMenu
    && (app.view.help_filter_editing || key == app.user_config.keys.search)
  {
    help_menu::handler(key, app);
    return;
  }

  // The add-to-playlist picker's search is an inline input too: typed playlist
  // names must not trigger global bindings.
  if dialog::playlist_picker_captures_key(app, key) {
    handle_block_events(key, app);
    return;
  }

  // Settings has the same inline modal inputs: an open edit, the unsaved-changes
  // prompt, and the row filter. Each needs the raw key before global bindings
  // claim it, and the search binding is what opens the filter in the first place.
  if app.get_current_route().active_block == ActiveBlock::Settings
    && (app.view.settings_unsaved_prompt_visible
      || app.view.settings_edit_mode
      || app.view.settings_filter_editing
      || key == app.user_config.keys.search
      || (key == settings::BUTTON_KEY && settings::selected_row_has_button(app)))
  {
    settings::handler(key, app);
    return;
  }

  // When Party popup is open, all keys go to the party handler first (so 'c' and 'l' aren't stolen by global bindings).
  if app.get_current_route().active_block == ActiveBlock::Party {
    handle_block_events(key, app);
    return;
  }

  // The DJ prompt is a typing surface, so it needs first refusal on every key —
  // otherwise global bindings eat any character that happens to be a shortcut
  // ('d' for devices, space for play/pause, and so on).
  #[cfg(feature = "ai-dj")]
  if app.get_current_route().active_block == ActiveBlock::AiDj {
    handle_block_events(key, app);
    return;
  }

  // When Create Playlist form is open, all keys go directly to the form handler
  // (so typed characters aren't stolen by global bindings like 'd', space, etc.)
  if app.get_current_route().active_block == ActiveBlock::CreatePlaylistForm {
    handle_block_events(key, app);
    return;
  }

  // The sort menu is a popup whose shortcut letters ('n', 'd', 'a', ...)
  // collide with global bindings, so it needs the keys before they are claimed.
  if app.get_current_route().active_block == ActiveBlock::SortMenu {
    handle_block_events(key, app);
    return;
  }

  // The recap and announcement popups map keys ('d', 'o', space) that are also
  // global bindings, so they need the keys before the globals claim them.
  if matches!(
    app.get_current_route().active_block,
    ActiveBlock::RecapPrompt | ActiveBlock::AnnouncementPrompt
  ) {
    handle_block_events(key, app);
    return;
  }

  // Friends has a few local keys that conflict with globals, plus inline input modes
  // that need first chance to consume typed characters.
  if should_route_friends_before_globals(key, app) {
    handle_block_events(key, app);
    return;
  }

  if app.maybe_activate_open_settings_fallback(key) {
    app.open_settings_screen();
    if app.pending_keybinding_persist_key().is_some() {
      app.push_navigation_stack(
        RouteId::Dialog,
        ActiveBlock::Dialog(crate::core::app::DialogContext::PersistKeybindingFallback),
      );
    }
    return;
  }

  let effective_open_settings = app.effective_open_settings_key();
  if key_matches_open_settings_binding(key, app.user_config.keys.open_settings)
    || key_matches_open_settings_binding(key, effective_open_settings)
  {
    app.apply(Action::Navigate(NavTarget::Settings));
    return;
  }

  if !is_input_mode(app) && panes::handle_pane_key(key, app) {
    return;
  }

  // First handle any global event and then move to block event
  match key {
    Key::Esc => {
      if app.get_current_route().active_block == ActiveBlock::Settings {
        settings::handler(key, app);
      } else {
        handle_escape(app);
      }
    }
    _ if key == app.user_config.keys.jump_to_album => {
      app.apply(Action::JumpToAlbum);
    }
    _ if key == app.user_config.keys.jump_to_artist_album => {
      app.apply(Action::JumpToArtist);
    }
    _ if key == app.user_config.keys.jump_to_context => {
      app.apply(Action::JumpToContext);
    }
    // Reachable from anywhere, without a trip through the sidebar row.
    #[cfg(feature = "ai-dj")]
    _ if key == app.user_config.keys.dj_open => {
      ai_dj::open(app);
    }
    #[cfg(feature = "ai-dj")]
    _ if key == app.user_config.keys.dj_toggle_auto_queue => {
      app.apply(Action::ToggleDjAutoQueue);
    }
    #[cfg(feature = "ai-dj")]
    _ if key == app.user_config.keys.dj_vibe_shift => {
      app.apply(Action::DjVibeShift);
    }
    #[cfg(feature = "ai-dj")]
    _ if key == app.user_config.keys.dj_toggle_fresh_only => {
      app.apply(Action::ToggleDjFreshOnly);
    }
    #[cfg(feature = "ai-dj")]
    _ if key == app.user_config.keys.dj_pick_model => {
      app.apply(Action::OpenDjSetup);
    }
    _ if key == app.user_config.keys.manage_devices => {
      app.apply(Action::Navigate(NavTarget::Devices));
    }
    // Unknown is the disabled sentinel; unmapped keys also arrive as Unknown.
    _ if key != Key::Unknown && key == app.user_config.keys.reconnect_native_streaming => {
      app.apply(Action::ReconnectNativeStreaming);
    }
    _ if key == app.user_config.keys.decrease_volume => {
      app.apply(Action::VolumeDown);
    }
    _ if key == app.user_config.keys.increase_volume => {
      app.apply(Action::VolumeUp);
    }
    // Press space to toggle playback
    _ if key == app.user_config.keys.toggle_playback => {
      app.apply(Action::TogglePlayback);
    }
    _ if key == app.user_config.keys.seek_backwards => {
      app.apply(Action::SeekBackward);
    }
    _ if key == app.user_config.keys.seek_forwards => {
      app.apply(Action::SeekForward);
    }
    _ if key == app.user_config.keys.next_track => {
      app.apply(Action::NextTrack);
    }
    _ if key == app.user_config.keys.previous_track => {
      app.apply(Action::PreviousTrack);
    }
    _ if key == app.user_config.keys.force_previous_track => {
      app.apply(Action::ForcePreviousTrack);
    }
    _ if key == app.user_config.keys.help => {
      help_menu::open(app);
    }
    _ if key == app.user_config.keys.show_queue => {
      app.apply(Action::Navigate(NavTarget::Queue));
    }

    _ if key == app.user_config.keys.shuffle => {
      app.apply(Action::ToggleShuffle);
    }
    _ if key == app.user_config.keys.repeat => {
      app.apply(Action::CycleRepeat);
    }
    Key::Ctrl('f')
      if app.get_current_route().active_block == ActiveBlock::TrackTable
        && (app.is_playlist_track_table_context()
          || app.track_table.context == Some(TrackTableContext::SavedTracks)) =>
    {
      let input_context = if app.is_playlist_track_table_context() {
        InputContext::PlaylistTrackSearch
      } else {
        InputContext::SavedTrackSearch
      };

      app.view.input.clear();
      app.view.input_idx = 0;
      app.view.input_cursor_position = 0;
      app.view.input_context = input_context;
      app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));
    }
    _ if key == app.user_config.keys.search => {
      open_global_search(app);
    }
    _ if key == app.user_config.keys.copy_song_url => {
      copy_url(app, Action::CopyUrl(CopyTarget::CurrentSong));
    }
    _ if key == app.user_config.keys.copy_album_url => {
      copy_url(app, Action::CopyUrl(CopyTarget::CurrentAlbum));
    }
    _ if key == app.user_config.keys.audio_analysis => {
      #[cfg(feature = "milkdrop")]
      {
        app.view.milkdrop = false;
      }
      app.apply(Action::Navigate(NavTarget::Analysis));
    }
    #[cfg(feature = "milkdrop")]
    _ if key == app.user_config.keys.milkdrop => {
      app.view.milkdrop = true;
      app.apply(Action::Navigate(NavTarget::Analysis));
    }
    _ if key == app.user_config.keys.lyrics_view => {
      app.apply(Action::Navigate(NavTarget::Lyrics));
    }
    _ if key == app.user_config.keys.miniplayer_view => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        app.apply(Action::Navigate(NavTarget::MiniPlayer));
      }
    }
    #[cfg(feature = "cover-art")]
    _ if key == app.user_config.keys.cover_art_view => {
      app.push_navigation_stack(RouteId::CoverArtView, ActiveBlock::CoverArtView);
    }
    #[cfg(feature = "youtube-video")]
    _ if key == app.user_config.keys.video_view => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        video::open(app);
      }
    }
    _ if key == app.user_config.keys.listening_party => {
      // A running party stays reachable without a session, so it can be left.
      if app.availability(Requirement::SpotifySession) != Availability::Available
        && *app.party_status() == PartyStatus::Disconnected
      {
        app.set_status_message(app.strings().status.app.party_needs_spotify, 6);
      } else {
        app.apply(Action::Navigate(NavTarget::Party));
      }
    }
    _ if key == app.user_config.keys.like_track => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else if app.active_source == Source::Radio {
        if app.get_current_route().active_block == ActiveBlock::SearchResultBlock {
          handle_block_events(key, app);
        } else if !search_results::favorite_current_radio_station(app) {
          app.set_status_message(app.strings().status.app.no_radio_playing.to_string(), 4);
        }
      } else if app.active_source.supports_like() {
        app.apply(Action::ToggleSaveCurrentItem);
      } else {
        app.set_status_message(
          app
            .strings()
            .status
            .app
            .like_source_unavailable(app.strings().sidebar.source_label(app.active_source)),
          4,
        );
      }
    }
    #[cfg(feature = "scripting")]
    _ if app.user_config.plugin_command_keys.contains_key(&key) => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else if let Some(name) = app.user_config.plugin_command_keys.get(&key).cloned() {
        app.queue_plugin_command(name);
      }
    }
    _ if key == app.user_config.keys.generate_recap => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        app.apply(Action::GenerateRecap);
      }
    }
    // Resize sidebar: { decreases, } increases width
    Key::Char('{') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        resize::decrease_sidebar_width(app);
      }
    }
    Key::Char('}') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        resize::increase_sidebar_width(app);
      }
    }
    // Resize playbar or library/playlist split depending on hovered pane:
    // ( decreases height, ) increases height
    Key::Char('(') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        match app.get_current_route().hovered_block {
          ActiveBlock::Library | ActiveBlock::MyPlaylists => resize::decrease_library_height(app),
          _ => resize::decrease_playbar_height(app),
        }
      }
    }
    Key::Char(')') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        match app.get_current_route().hovered_block {
          ActiveBlock::Library | ActiveBlock::MyPlaylists => resize::increase_library_height(app),
          _ => resize::increase_playbar_height(app),
        }
      }
    }
    // Reset all pane sizes to defaults
    Key::Char('|') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        resize::reset_layout(app);
      }
    }
    Key::Char('W') => {
      if is_input_mode(app) {
        handle_block_events(key, app);
      } else {
        app.apply(Action::OpenAddPlayingTrackDialog);
      }
    }
    _ => {
      if !panes::handle_focused_pane_key(key, app) {
        handle_block_events(key, app);
      }
    }
  }
}

/// Open the global search box. Never rewrite the error frame in place to
/// `{Error, Input}`: push dedupes on the top frame's id, so a surviving Error
/// frame makes every later error silently fail to render. Dismiss the error
/// and open search on the screen below.
pub(super) fn focus_global_search(app: &mut App) {
  if app.get_current_route().id == RouteId::Error {
    app.clear_api_error();
  }
  app.view.input_context = InputContext::GlobalSearch;
  app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));
}

/// Focuses the search input, or reports why the key does nothing now.
pub(super) fn open_global_search(app: &mut App) -> bool {
  match app.availability(Requirement::Capability(Capability::Search)) {
    Availability::Available => {
      focus_global_search(app);
      true
    }
    Availability::NeedsSpotify => {
      app.set_status_message(app.strings().status.app.search_needs_spotify, 4);
      false
    }
    // YouTube Music searches with no sign-in.
    Availability::NeedsYouTubeMusic => false,
    Availability::NotForSource(_) | Availability::OnlyForSource(_) => {
      app.set_status_message(
        app
          .strings()
          .status
          .app
          .search_source_unavailable(app.strings().sidebar.source_label(app.active_source)),
        4,
      );
      false
    }
  }
}

/// Only a Spotify or a YouTube Music item has a link to copy.
fn copy_url(app: &mut App, copy: Action) {
  if app.playing_youtube_music_track().is_some() {
    app.apply(copy);
    return;
  }
  match app.playback_owner() {
    PlaybackOwner::Queue | PlaybackOwner::Decoded
      if crate::tui::ui::util::playing_youtube_music_uri(app).is_some() =>
    {
      app.apply(copy);
    }
    PlaybackOwner::Spotify | PlaybackOwner::NativeSpotify => {
      let has_item = app
        .current_playback_context
        .as_ref()
        .is_some_and(|context| context.item.is_some());
      if has_item {
        app.apply(copy);
      } else {
        app.set_status_message(app.strings().status.app.nothing_playing, 4);
      }
    }
    PlaybackOwner::None => app.set_status_message(app.strings().status.app.nothing_playing, 4),
    PlaybackOwner::AppleMusic | PlaybackOwner::Queue | PlaybackOwner::Decoded => {
      app.set_status_message(app.strings().status.app.copy_needs_spotify, 4)
    }
  }
}

fn is_input_mode(app: &App) -> bool {
  matches!(
    app.get_current_route().active_block,
    ActiveBlock::Input
      | ActiveBlock::Dialog(_)
      | ActiveBlock::AnnouncementPrompt
      | ActiveBlock::ExitPrompt
      | ActiveBlock::CreatePlaylistForm
      | ActiveBlock::RecapPrompt
      | ActiveBlock::CommunityPinPrompt
  ) || {
    #[cfg(feature = "ai-dj")]
    {
      app.get_current_route().active_block == ActiveBlock::AiDj
    }
    #[cfg(not(feature = "ai-dj"))]
    {
      false
    }
  }
}

// Handle event for the current active block
fn handle_block_events(key: Key, app: &mut App) {
  let current_route = app.get_current_route();
  match current_route.active_block {
    ActiveBlock::Analysis => {
      analysis::handler(key, app);
    }
    ActiveBlock::ArtistBlock => {
      artist::handler(key, app);
    }
    ActiveBlock::Input => {
      input::handler(key, app);
    }
    ActiveBlock::MyPlaylists => {
      playlist::handler(key, app);
    }
    ActiveBlock::TrackTable => {
      track_table::handler(key, app);
    }
    ActiveBlock::EpisodeTable => {
      episode_table::handler(key, app);
    }
    ActiveBlock::HelpMenu => {
      help_menu::handler(key, app);
    }
    ActiveBlock::Error => {
      error_screen::handler(key, app);
    }
    ActiveBlock::SelectDevice => {
      select_device::handler(key, app);
    }
    ActiveBlock::SearchResultBlock => {
      search_results::handler(key, app);
    }
    ActiveBlock::Home => {
      home::handler(key, app);
    }
    ActiveBlock::AlbumList => {
      album_list::handler(key, app);
    }
    ActiveBlock::AlbumTracks => {
      album_tracks::handler(key, app);
    }
    ActiveBlock::Library => {
      library::handler(key, app);
    }
    ActiveBlock::Empty => {
      empty::handler(key, app);
    }
    ActiveBlock::RecentlyPlayed => {
      recently_played::handler(key, app);
    }
    ActiveBlock::Artists => {
      artists::handler(key, app);
    }
    ActiveBlock::LocalBrowser => {
      local_browser::handler(key, app);
    }
    ActiveBlock::Discover => {
      discover::handler(key, app);
    }
    ActiveBlock::Podcasts => {
      podcasts::handler(key, app);
    }
    ActiveBlock::PlayBar => {
      playbar::handler(key, app);
    }
    ActiveBlock::LyricsView => {
      lyrics_view::handler(key, app);
    }
    ActiveBlock::MiniPlayer => {
      miniplayer::handler(key, app);
    }
    ActiveBlock::CoverArtView => {
      #[cfg(feature = "cover-art")]
      cover_art_view::handler(key, app);
    }
    ActiveBlock::Video => {
      #[cfg(feature = "youtube-video")]
      video::handler(key, app);
    }
    ActiveBlock::Dialog(_) => {
      dialog::handler(key, app);
    }

    ActiveBlock::AnnouncementPrompt => {
      announcement_prompt::handler(key, app);
    }
    ActiveBlock::ExitPrompt => {}
    ActiveBlock::Settings => {
      settings::handler(key, app);
    }
    ActiveBlock::SortMenu => {
      sort_menu::handler(key, app);
    }
    ActiveBlock::Queue => {
      queue_menu::handler(key, app);
    }
    ActiveBlock::Party => {
      party::handler(key, app);
    }
    ActiveBlock::CreatePlaylistForm => {
      create_playlist::handler(key, app);
    }
    ActiveBlock::Friends => {
      friends::handler(key, app);
    }
    ActiveBlock::Stats => {
      stats::handler(key, app);
    }
    ActiveBlock::PlaylistSync => {
      playlist_sync::handler(key, app);
    }
    #[cfg(feature = "ai-dj")]
    ActiveBlock::AiDj => {
      ai_dj::handler(key, app);
    }
    ActiveBlock::RecapPrompt => {
      recap_prompt::handler(key, app);
    }
    ActiveBlock::CommunityPinPrompt => {
      community_pin_prompt::handler(key, app);
    }
    ActiveBlock::PluginScreen => {
      plugin_screen::handler(key, app);
    }
  }
}

/// Unified Back/Esc handler to clear active track filters before exiting.
///
/// Handles playlist filters first (saved tracks are subsumed).
/// Returns `true` if a filter was cleared.
pub(crate) fn clear_active_track_filter(app: &mut App) -> bool {
  if app.is_playlist_track_filter_active() {
    app.clear_playlist_track_filter();
    true
  } else if app.is_saved_track_filter_active() {
    app.clear_saved_track_filter();
    true
  } else {
    false
  }
}

/// Closes the open dialog without acting on it: Esc and the runner's back key
/// both end here, so the two keys clear the same state.
pub(crate) fn dismiss_dialog(app: &mut App, dialog_context: crate::core::app::DialogContext) {
  if dialog_context == crate::core::app::DialogContext::PersistKeybindingFallback {
    app.set_status_message(app.strings().status.app.shortcut_session_only, 4);
  }
  app.pop_navigation_stack();
  app.clear_dialog_state();
  if dialog_context == crate::core::app::DialogContext::YouTubeMusicSignIn
    && app.youtube_music_account().signing_in
  {
    app.apply(Action::YouTubeMusic(
      crate::core::app::YouTubeMusicRequest::CancelSignIn,
    ));
  }
}

pub(crate) fn handle_escape(app: &mut App) {
  match app.get_current_route().active_block {
    // Delegated rather than duplicated, the way `ActiveBlock::Friends` is below.
    // The DJ's Esc is now three-state (step back through the picker, clear a
    // half-typed prompt, leave the screen), so a second copy of the rule here would
    // go stale the moment either side changed.
    #[cfg(feature = "ai-dj")]
    ActiveBlock::AiDj => ai_dj::handler(Key::Esc, app),
    ActiveBlock::SearchResultBlock => {
      app.view.search_selected_block = SearchResultBlock::Empty;
    }
    ActiveBlock::ArtistBlock => {
      if let Some(artist) = &mut app.artist {
        artist.artist_selected_block = ArtistBlock::Empty;
      }
    }
    ActiveBlock::Error => {
      app.pop_navigation_stack();
    }
    ActiveBlock::Dialog(dialog_context) => dismiss_dialog(app, dialog_context),
    ActiveBlock::HelpMenu => {
      if app.view.help_filter_editing || !app.view.help_filter.is_empty() {
        help_menu::clear_filter(app);
      } else {
        app.pop_navigation_stack();
      }
    }
    ActiveBlock::TrackTable => {
      if !clear_active_track_filter(app) {
        app.set_current_route_state(Some(ActiveBlock::Empty), None);
      }
    }
    ActiveBlock::Queue => {
      app.pop_navigation_stack();
    }
    ActiveBlock::Party => {
      app.pop_navigation_stack();
    }
    ActiveBlock::LyricsView => {
      // Esc first leaves lyrics browsing mode; a second Esc closes the view.
      if app.view.lyrics_view.manual_index.is_some() {
        app.view.lyrics_view.manual_index = None;
      } else {
        app.pop_navigation_stack();
      }
    }
    ActiveBlock::SelectDevice
    | ActiveBlock::CoverArtView
    | ActiveBlock::MiniPlayer
    | ActiveBlock::PluginScreen
    | ActiveBlock::Analysis => {
      app.pop_navigation_stack();
    }
    ActiveBlock::Video => {
      #[cfg(feature = "youtube-video")]
      video::handle_escape(app);
      #[cfg(not(feature = "youtube-video"))]
      {
        app.pop_navigation_stack();
      }
    }

    // Esc hands the popup its own dismissal, like Enter does
    ActiveBlock::AnnouncementPrompt => {
      announcement_prompt::handler(Key::Esc, app);
    }
    ActiveBlock::ExitPrompt => {}
    // Sort menu closes on escape
    ActiveBlock::SortMenu => {
      app.view.sort_menu_visible = false;
      app.view.sort_context = None;
      app.set_current_route_state(Some(ActiveBlock::Empty), None);
    }
    ActiveBlock::CreatePlaylistForm => {
      create_playlist::handler(Key::Esc, app);
    }
    ActiveBlock::Friends => {
      friends::handler(Key::Esc, app);
    }
    // "[ESC] Later" on the recap popup: dismiss without opening.
    ActiveBlock::RecapPrompt => {
      app.apply(Action::DismissRecapPrompt);
    }
    // Esc keeps the pin but still marks the prompt shown so it never re-nags.
    ActiveBlock::CommunityPinPrompt => {
      community_pin_prompt::handler(Key::Esc, app);
    }
    _ => {
      app.set_current_route_state(Some(ActiveBlock::Empty), None);
    }
  }
}

/// Test fixture: a track table for an open playlist with its sort menu open.
/// Shared by the issue #660 routing tests below.
#[cfg(test)]
fn app_with_open_playlist_sort_menu() -> App {
  use crate::core::app::TrackTableContext;
  use crate::core::sort::SortContext;

  let mut app = App::default();
  app.set_track_table(Vec::new(), TrackTableContext::MyPlaylists);
  app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
  sort_menu::open_sort_menu(&mut app, SortContext::PlaylistTracks);
  app
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::TrackTableContext;
  use crate::core::sort::{SortContext, SortField, SortOrder};
  use crate::core::test_helpers::full_track;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use chrono::Utc;
  use rspotify::model::{
    context::{Actions, CurrentPlaybackContext},
    device::DevicePayload,
    enums::{DeviceType, RepeatState},
    CurrentlyPlayingType, Device, PlayableItem,
  };
  use rspotify::prelude::Id;
  use std::{
    sync::mpsc::{channel, TryRecvError},
    time::SystemTime,
  };

  // --- Sort menu shortcut routing (issue #660) ---

  #[test]
  fn sidebar_playlist_sort_key_menu_and_shortcuts_use_three_fixed_orders() {
    // macOS must let comma reach sorting rather than its settings fallback.
    let mut user_config = crate::core::user_config::UserConfig::new();
    user_config.keys.open_settings = Key::Ctrl(',');
    let (tx, _rx) = channel();
    let mut app = App::new(tx, user_config, Some(SystemTime::now()));
    app.set_current_route_state(
      Some(ActiveBlock::MyPlaylists),
      Some(ActiveBlock::MyPlaylists),
    );
    for (key, field) in [
      ('r', SortField::RecentlyPlayed),
      ('n', SortField::Name),
      ('N', SortField::Name),
      ('d', SortField::Default),
    ] {
      handle_app(Key::Char(','), &mut app);
      assert_eq!(app.get_current_route().active_block, ActiveBlock::SortMenu);
      assert_eq!(app.view.sort_context, Some(SortContext::SidebarPlaylists));
      handle_app(Key::Char(key), &mut app);
      assert!(!app.view.sort_menu_visible);
      assert_eq!(
        app.get_current_route().active_block,
        ActiveBlock::MyPlaylists
      );
      assert_eq!(app.sort_state(SortContext::SidebarPlaylists).field, field);
      assert_eq!(
        app.sort_state(SortContext::SidebarPlaylists).order,
        SortOrder::Ascending
      );
    }
    handle_app(Key::Char(','), &mut app);
    app.view.sort_menu_selected = 1;
    handle_app(Key::Enter, &mut app);
    assert_eq!(
      app.sort_state(SortContext::SidebarPlaylists).field,
      SortField::RecentlyPlayed
    );
    handle_app(Key::Char(','), &mut app);
    assert_eq!(app.view.sort_menu_selected, 1);
    handle_app(Key::Esc, &mut app);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::MyPlaylists
    );
  }

  #[test]
  fn sidebar_playlist_sort_menu_requires_the_spotify_source_and_session() {
    for (source, connected) in [
      (Source::Spotify, false),
      (Source::Local, false),
      (Source::Local, true),
    ] {
      let mut user_config = crate::core::user_config::UserConfig::new();
      user_config.keys.open_settings = Key::Alt(',');
      let (tx, _rx) = channel();
      let mut app =
        App::new(tx, user_config, connected.then_some(SystemTime::now())).under_source(source);
      app.set_current_route_state(
        Some(ActiveBlock::MyPlaylists),
        Some(ActiveBlock::MyPlaylists),
      );
      handle_app(Key::Char(','), &mut app);
      assert!(!app.view.sort_menu_visible);
    }
  }

  #[test]
  fn sort_menu_shortcut_letters_reach_the_menu_instead_of_global_bindings() {
    // 'n' is next_track, 'd' is manage_devices and 'a' is jump_to_album
    // globally; inside the open sort menu each must sort instead.
    for (key, field) in [
      (Key::Char('n'), SortField::Name),
      (Key::Char('d'), SortField::Default),
      (Key::Char('a'), SortField::DateAdded),
    ] {
      let mut app = app_with_open_playlist_sort_menu();

      handle_app(key, &mut app);

      assert_eq!(app.sort_state(SortContext::PlaylistTracks).field, field);
      assert!(!app.view.sort_menu_visible);
    }
  }

  #[test]
  fn uppercase_sort_menu_shortcuts_reach_the_menu_too() {
    // 'R' is generate_recap globally, and the sort shortcut 'r' sorts by
    // artist: the uppercase letter must reach the menu, not the binding.
    let mut app = app_with_open_playlist_sort_menu();

    handle_app(Key::Char('R'), &mut app);

    let sort = app.sort_state(SortContext::PlaylistTracks);
    assert_eq!(sort.field, SortField::Artist);
    assert_eq!(sort.order, SortOrder::Descending);
    assert!(!app.view.sort_menu_visible);
  }

  #[test]
  fn sort_menu_letters_without_a_shortcut_keep_the_menu_open() {
    // 'x' is not a sort shortcut; the menu must stay open and not trigger
    // any global binding either.
    let mut app = app_with_open_playlist_sort_menu();

    handle_app(Key::Char('x'), &mut app);

    assert!(app.view.sort_menu_visible);
    assert_eq!(
      app.sort_state(SortContext::PlaylistTracks).field,
      SortField::Default
    );
  }

  fn friends_app() -> App {
    let mut app = App::default();
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);
    app
  }

  fn seed_desk_speaker(app: &mut App) {
    app.set_devices(DevicePayload {
      devices: vec![Device {
        id: Some("device-1".to_string()),
        is_active: false,
        is_private_session: false,
        is_restricted: false,
        name: "Desk Speaker".to_string(),
        _type: DeviceType::Computer,
        volume_percent: Some(42),
      }],
    });
    app.view.selected_device_index = Some(0);
    app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
  }

  #[test]
  fn keys_on_the_playlist_sync_block_reach_its_handler() {
    use crate::core::playlist_sync::{Endpoint, Link};
    let mut app = App::default_connected();
    app.set_playlist_sync_links(vec![Link {
      id: "aaaaaaaaaaaa".to_string(),
      master: Endpoint {
        source: crate::core::source::Source::Spotify,
        playlist_uri: "spotify:playlist:1".to_string(),
        name: "Road Trip".to_string(),
      },
      mirrors: Vec::new(),
    }]);
    app.push_navigation_stack(RouteId::PlaylistSync, ActiveBlock::PlaylistSync);

    handle_block_events(Key::Char('D'), &mut app);

    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::Dialog(crate::core::app::DialogContext::RemovePlaylistSyncLinkConfirm)
    );
  }

  #[test]
  fn search_key_on_the_error_page_dismisses_the_error_first() {
    let mut app = App::default_connected();
    app.handle_error(anyhow::anyhow!("boom"));
    assert_eq!(app.get_current_route().id, RouteId::Error);

    handle_app(app.user_config.keys.search, &mut app);

    let route = app.get_current_route();
    assert_ne!(route.id, RouteId::Error, "the error frame must not survive");
    assert_eq!(route.active_block, ActiveBlock::Input);
    assert!(
      app.api_error().is_empty(),
      "the dismissal drops the message with the frame"
    );

    // A later error must still render: the dismissal above is what keeps the
    // navigation stack free of a deduping `{Error, ...}` frame.
    handle_app(Key::Esc, &mut app);
    app.handle_error(anyhow::anyhow!("again"));
    assert_eq!(app.get_current_route().id, RouteId::Error);
  }

  #[test]
  fn global_shift_w_adds_current_track_from_anywhere() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(Key::Char('W'), &mut app);

    assert_eq!(app.status_message(), Some("No track currently playing"));
  }

  #[test]
  fn global_shift_w_is_not_intercepted_in_input_mode() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));

    handle_app(Key::Char('W'), &mut app);

    assert_eq!(app.view.input, vec!['W']);
    assert!(app.status_message().is_none());
  }

  #[test]
  fn force_previous_track_dispatches_from_anywhere() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    // Default force_previous_track is Key::Char('P')
    handle_app(Key::Char('P'), &mut app);

    // force_previous_track dispatches through App which requires no io_tx in tests,
    // so just confirm the route didn't change (it shouldn't navigate anywhere)
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
  }

  #[test]
  fn f8_reconnects_native_streaming_from_anywhere() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(Key::F8, &mut app);

    // No recovery supervisor in this app: the action explains instead of waiting.
    assert_eq!(
      app.status_message(),
      Some("Native streaming isn't running in this session, so there is nothing to reconnect.")
    );
  }

  #[test]
  fn a_disabled_reconnect_binding_never_fires_on_unknown_keys() {
    use crate::core::user_config::KeyBindingsString;

    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));
    // Exhaust every fallback key so the binding is disabled.
    let keybindings: KeyBindingsString = serde_yaml::from_str(
      "help: f8\naudio_analysis: f9\nlyrics_view: f10\nminiplayer_view: f11\n\
       cover_art_view: f12\nadd_item_to_queue: f7\nshow_queue: f6\n\
       remove_from_queue: f5\nopen_settings: f4\nsave_settings: f3\n\
       listening_party: f2\nlike_track: f1\n",
    )
    .unwrap();
    app.user_config.load_keybindings(keybindings).unwrap();
    assert_eq!(
      app.user_config.keys.reconnect_native_streaming,
      Key::Unknown
    );

    handle_app(Key::Unknown, &mut app);

    assert!(app.status_message().is_none());
  }

  #[test]
  fn escape_exits_device_selector() {
    let mut app = App::default();
    app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);

    handle_app(Key::Esc, &mut app);

    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::SelectDevice
    );
  }

  #[test]
  fn enter_on_device_selector_dispatches_transfer_and_exits() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    seed_desk_speaker(&mut app);

    handle_app(Key::Enter, &mut app);

    match rx.recv().unwrap() {
      IoEvent::TransferPlaybackToDevice(device_id, persist_device_id) => {
        assert_eq!(device_id, "device-1");
        assert!(persist_device_id);
      }
      _ => panic!("unexpected event"),
    }
    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::SelectDevice
    );
    assert_eq!(
      app.status_message(),
      Some("Switching playback to Desk Speaker")
    );
  }

  #[test]
  fn enter_on_device_selector_under_a_decoded_owner_refuses_the_transfer() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    seed_desk_speaker(&mut app);
    app.claim_decoded_sink(crate::core::source::Source::YouTube);

    handle_app(Key::Enter, &mut app);

    assert!(rx.try_recv().is_err());
    assert_eq!(app.status_message(), Some("Another source owns playback"));
  }

  #[test]
  fn global_shift_f_likes_current_track_from_anywhere() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let track = full_track("0000000000000000000001", "Track 1");
    let expected_track_id = track.id.clone().unwrap();

    app.current_playback_context = Some(CurrentPlaybackContext {
      device: Device {
        id: Some("device-1".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Desk Speaker".to_string(),
        _type: DeviceType::Computer,
        volume_percent: Some(42),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: false,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing: false,
      item: Some(PlayableItem::Track(track)),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    });
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    // Default like_track is Key::Char('F')
    handle_app(Key::Char('F'), &mut app);

    match rx.recv().unwrap() {
      IoEvent::ToggleSaveTrack(track_id) => {
        assert_eq!(track_id, expected_track_id.uri());
      }
      _ => panic!("unexpected event"),
    }
  }

  #[test]
  fn global_shift_f_is_not_intercepted_in_input_mode() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));

    handle_app(Key::Char('F'), &mut app);

    // In input mode, 'F' should be added to the input buffer
    assert_eq!(app.view.input, vec!['F']);
  }

  #[test]
  fn friends_a_opens_add_dialog_before_global_album_jump() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    let track = full_track("0000000000000000000001", "Track 1");
    app.current_playback_context = Some(CurrentPlaybackContext {
      device: Device {
        id: Some("device-1".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Desk Speaker".to_string(),
        _type: DeviceType::Computer,
        volume_percent: Some(42),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: false,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing: false,
      item: Some(PlayableItem::Track(track)),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    });
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);

    handle_app(Key::Char('a'), &mut app);

    assert!(app.view.friend_add_dialog_visible);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Friends);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
  }

  #[test]
  fn friends_c_prefers_friend_code_copy_over_global_song_copy() {
    let mut app = friends_app();
    app.friend_code = Some("jay-1234".to_string());
    app.clipboard = None;

    handle_app(Key::Char('c'), &mut app);

    assert_eq!(app.status_message(), Some("Clipboard not available"));
    assert!(!app.view.friend_add_dialog_visible);
  }

  #[test]
  fn friends_search_buffer_keeps_globally_bound_characters_local() {
    let mut app = friends_app();
    app.view.friend_search_input = vec!['j'];

    handle_app(Key::Char('a'), &mut app);
    handle_app(Key::Char('c'), &mut app);

    assert_eq!(app.view.friend_search_input, vec!['j', 'a', 'c']);
    assert!(!app.view.friend_add_dialog_visible);
    assert!(app.status_message().is_none());
  }

  #[test]
  fn friends_without_local_state_still_allows_non_conflicting_globals() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);

    handle_app(app.user_config.keys.next_track, &mut app);

    match rx.recv().unwrap() {
      IoEvent::NextTrack => {}
      _ => panic!("unexpected event"),
    }
    assert!(app.view.friend_search_input.is_empty());
    assert!(!app.view.friend_add_dialog_visible);
  }

  #[test]
  fn friends_add_dialog_keeps_priority_for_conflicting_keys() {
    let mut app = friends_app();
    app.open_friend_add_dialog();

    handle_app(Key::Char('c'), &mut app);

    assert!(app.view.friend_add_dialog_visible);
    assert_eq!(app.view.friend_add_input, vec!['c']);
    assert!(app.status_message().is_none());
  }

  #[test]
  fn ctrl_f_in_playlist_track_table_opens_playlist_search_input() {
    let mut app = App::default();
    let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(Key::Ctrl('f'), &mut app);

    assert_eq!(app.view.input_context, InputContext::PlaylistTrackSearch);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
  }

  #[test]
  fn ctrl_f_in_saved_track_table_opens_saved_track_search_input() {
    let mut app = App::default();
    // The continuous saved-tracks table is what names the context.
    app.set_saved_tracks_to_table_continuous();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(Key::Ctrl('f'), &mut app);

    assert_eq!(app.view.input_context, InputContext::SavedTrackSearch);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
  }

  #[test]
  fn ctrl_f_off_a_track_table_leaves_the_input_context_alone() {
    let mut app = App::default();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(Key::Ctrl('f'), &mut app);

    assert_eq!(app.view.input_context, InputContext::GlobalSearch);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::TrackTable
    );
  }

  #[test]
  fn search_key_in_playlist_track_table_opens_global_search_input() {
    let mut app = App::default_connected();
    let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some(playlist_id);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(app.user_config.keys.search, &mut app);

    assert_eq!(app.view.input_context, InputContext::GlobalSearch);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
  }

  #[test]
  fn search_key_outside_playlist_track_table_opens_global_search_input() {
    let mut app = App::default_connected();
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(app.user_config.keys.search, &mut app);

    assert_eq!(app.view.input_context, InputContext::GlobalSearch);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
  }

  #[cfg(target_os = "macos")]
  #[test]
  fn plain_comma_fallback_opens_settings_and_prompts_to_persist() {
    let mut app = App::default();
    app.user_config.keys.open_settings = Key::Ctrl(',');
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(Key::Char(','), &mut app);

    assert_eq!(
      app.keybinding_runtime.effective_open_settings,
      Some(Key::Alt(','))
    );
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::Dialog(crate::core::app::DialogContext::PersistKeybindingFallback)
    );
    assert!(app.status_message().is_some());
  }

  #[cfg(target_os = "macos")]
  #[test]
  fn plain_comma_does_not_override_track_table_sort_menu() {
    let mut app = App::default();
    app.user_config.keys.open_settings = Key::Ctrl(',');
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    handle_app(Key::Char(','), &mut app);

    assert_eq!(app.get_current_route().active_block, ActiveBlock::SortMenu);
  }

  // --- U5: source-gate tests ---

  #[test]
  fn like_track_shows_hint_when_local_source() {
    let mut app = App::default();
    app.active_source = Source::Local;
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    // Default like_track key is 'F' (Shift+F)
    handle_app(app.user_config.keys.like_track, &mut app);

    assert_eq!(
      app.status_message(),
      Some("Like isn't available for Local Files")
    );
  }

  #[test]
  fn like_track_does_not_show_hint_when_spotify_source() {
    // No io_tx here so dispatch is a no-op; we just verify no status is set.
    let mut app = App::default();
    app.active_source = Source::Spotify;
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.like_track, &mut app);

    // No playback context, so toggle_like returns early with a different message
    // (or nothing). The important thing is it's NOT the Local-gate message.
    assert_ne!(
      app.status_message(),
      Some("Like isn't available for Local Files")
    );
  }

  #[test]
  fn global_like_key_favorites_radio_search_station() {
    use crate::core::pagination::Paged;
    use crate::core::plugin_api::TrackInfo;
    use crate::core::user_config::UserConfigPaths;

    let dir = tempfile::tempdir().unwrap();
    let mut app = App::default();
    app.active_source = Source::Radio;
    app.user_config.path_to_config = Some(UserConfigPaths {
      config_file_path: dir.path().join("config.yml"),
    });
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![TrackInfo {
          generated_name: None,
          uri: Some("radio:https://example.com/stream".to_string()),
          name: "Example FM".to_string(),
          artists: vec![],
          album: String::new(),
          duration_ms: 0,
          id: None,
          album_id: None,
          artist_refs: vec![],
          is_playable: true,
          is_local: false,
          track_number: 0,
          explicit: false,
          image_url: None,
          release_date: None,
        }],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.view.search_selected_tracks_index = Some(0);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    let favorite_key = app.user_config.keys.like_track;
    handle_app(favorite_key, &mut app);

    assert_eq!(app.runtime_state.radio_stations.len(), 1);
    assert_eq!(
      app.runtime_state.radio_stations[0].url,
      "https://example.com/stream"
    );
    assert_eq!(
      app.status_message(),
      Some("Favorited radio station: Example FM")
    );
  }

  fn spotify_track_context() -> CurrentPlaybackContext {
    CurrentPlaybackContext {
      device: Device {
        id: Some("device-1".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Desk Speaker".to_string(),
        _type: DeviceType::Computer,
        volume_percent: Some(42),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: false,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing: true,
      item: Some(PlayableItem::Track(full_track(
        "0000000000000000000001",
        "Track 1",
      ))),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    }
  }

  #[test]
  fn copy_url_keys_follow_the_playback_owner_not_the_browse_scope() {
    let mut app = App::default().under_source(Source::Local);
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.copy_song_url, &mut app);
    assert_eq!(app.status_message(), Some("Nothing is playing"));

    app.set_status_message("cleared", 1);
    handle_app(app.user_config.keys.copy_album_url, &mut app);
    assert_eq!(app.status_message(), Some("Nothing is playing"));

    // An idle session is not a playing track.
    let mut app = App::default_connected().under_source(Source::Local);
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));
    handle_app(app.user_config.keys.copy_album_url, &mut app);
    assert_eq!(app.status_message(), Some("Nothing is playing"));

    // A Spotify track playing under the Local scope still copies; with no
    // clipboard the copy says the clipboard is not available.
    let mut app = App::default_connected()
      .under_source(Source::Local)
      .with_playback(spotify_track_context())
      .without_clipboard();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));
    handle_app(app.user_config.keys.copy_album_url, &mut app);
    assert_eq!(app.status_message(), Some("Clipboard not available"));
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn copy_url_keys_work_for_a_youtube_music_track_and_not_for_another_queued_one() {
    use crate::core::test_helpers::{play_on_youtube_music, youtube_music_track};
    let song = youtube_music_track("song1", "Song One");
    let local = crate::core::plugin_api::TrackInfo {
      uri: Some("file:///music/song.flac".to_string()),
      ..song.clone()
    };
    // With no clipboard, the copy itself says so.
    for (track, status) in [
      (song, "Clipboard not available"),
      (local, "Copy URL needs a Spotify track playing"),
    ] {
      let mut app = App::default().without_clipboard();
      play_on_youtube_music(&mut app, track);
      for key in [
        app.user_config.keys.copy_song_url,
        app.user_config.keys.copy_album_url,
      ] {
        app.set_status_message("cleared", 1);
        handle_app(key, &mut app);
        assert_eq!(app.status_message(), Some(status));
      }
    }
  }

  #[test]
  fn copy_url_keys_without_a_clipboard_say_the_clipboard_is_not_available() {
    let mut app = App::default_connected()
      .under_source(Source::Local)
      .with_playback(spotify_track_context())
      .without_clipboard();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.copy_song_url, &mut app);
    assert_eq!(app.status_message(), Some("Clipboard not available"));

    app.set_status_message("cleared", 1);
    handle_app(app.user_config.keys.copy_album_url, &mut app);
    assert_eq!(app.status_message(), Some("Clipboard not available"));
  }

  #[test]
  fn the_search_key_without_a_session_says_so_instead_of_opening_the_input() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.search, &mut app);

    assert_ne!(app.get_current_route().active_block, ActiveBlock::Input);
    assert_eq!(app.status_message(), Some("Search needs a Spotify session"));
  }

  #[test]
  fn party_key_without_a_spotify_session_shows_a_hint_instead_of_the_popup() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.listening_party, &mut app);

    assert_ne!(app.get_current_route().id, RouteId::Party);
    assert_eq!(
      app.status_message(),
      Some(app.strings().status.app.party_needs_spotify)
    );
  }

  #[test]
  fn party_key_with_a_spotify_session_opens_the_popup() {
    let mut app = App::default_connected();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.listening_party, &mut app);

    assert_eq!(app.get_current_route().id, RouteId::Party);
    assert!(app.status_message().is_none());
  }

  #[test]
  fn party_key_opens_a_running_party_without_a_session() {
    for status in [
      PartyStatus::Connecting,
      PartyStatus::Hosting,
      PartyStatus::Joined,
    ] {
      let mut app = App::default();
      app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));
      app.set_party_status(status);

      handle_app(app.user_config.keys.listening_party, &mut app);

      assert_eq!(app.get_current_route().id, RouteId::Party);
      assert!(app.status_message().is_none());
    }
  }

  /// The DJ's own tests all call `ai_dj::handler` directly, which is the branch
  /// taken once the DJ screen already has focus (`handle_app` returns early for
  /// `ActiveBlock::AiDj`). That leaves the `dj_pick_model` arm of the global match
  /// untested, and it is the arm that makes the key work from Home, Search, Library
  /// or anywhere else — which is the only reason a global binding exists rather
  /// than a DJ-screen-local one.
  #[cfg(feature = "ai-dj")]
  #[test]
  fn the_reopen_binding_opens_the_dj_with_the_picker_from_another_screen() {
    let mut app = App::default();
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.dj_pick_model, &mut app);

    assert_eq!(app.get_current_route().id, RouteId::AiDj);
    assert!(
      app.dj.setup.is_some(),
      "and it arrives with the picker already up, not on an empty prompt"
    );
  }

  #[test]
  fn copy_song_url_proceeds_when_spotify_source() {
    // No clipboard in default App, so copy_song_url exits early; but no Local gate message.
    let mut app = App::default();
    app.active_source = Source::Spotify;
    app.set_current_route_state(Some(ActiveBlock::Empty), Some(ActiveBlock::Library));

    handle_app(app.user_config.keys.copy_song_url, &mut app);

    assert_ne!(
      app.status_message(),
      Some("Copy URL isn't available for Local Files")
    );
  }

  fn app_with_recap_prompt() -> App {
    let mut app = App::default();
    app.show_recap_prompt(crate::core::app::RecapPromptState {
      path: std::path::PathBuf::from("recap.html"),
      listens: 42,
      year: None,
    });
    app
  }

  #[test]
  fn d_on_the_recap_prompt_disables_it_instead_of_opening_devices() {
    let mut app = app_with_recap_prompt();

    handle_app(Key::Char('d'), &mut app);

    assert!(!app.user_config.behavior.enable_monthly_recap_prompt);
    assert!(app.recap_prompt().is_none());
    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::RecapPrompt
    );
  }

  #[test]
  fn esc_on_the_recap_prompt_dismisses_it() {
    let mut app = app_with_recap_prompt();

    handle_app(Key::Esc, &mut app);

    assert!(app.recap_prompt().is_none());
    assert!(app.user_config.behavior.enable_monthly_recap_prompt);
    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::RecapPrompt
    );
  }

  #[test]
  fn space_on_the_announcement_prompt_dismisses_it() {
    use crate::core::app::{Announcement, AnnouncementLevel};

    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new_with_state(
      std::sync::mpsc::channel().0,
      crate::core::user_config::UserConfig::new(),
      crate::core::state::RuntimeState::default(),
      Some(dir.path().join("state.yml")),
      false,
      crate::core::i18n::Language::En,
    );
    app.enqueue_announcements(vec![Announcement {
      id: "only".to_string(),
      title: "only".to_string(),
      body: "only body".to_string(),
      level: AnnouncementLevel::Info,
      url: None,
      received_at: std::time::Instant::now(),
    }]);
    app.push_navigation_stack(RouteId::AnnouncementPrompt, ActiveBlock::AnnouncementPrompt);

    handle_app(Key::Char(' '), &mut app);

    assert!(app.active_announcement.is_none());
    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::AnnouncementPrompt
    );
  }

  #[test]
  fn esc_dismisses_the_announcement_prompt() {
    use crate::core::app::{Announcement, AnnouncementLevel, RouteId};

    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new_with_state(
      std::sync::mpsc::channel().0,
      crate::core::user_config::UserConfig::new(),
      crate::core::state::RuntimeState::default(),
      Some(dir.path().join("state.yml")),
      false,
      crate::core::i18n::Language::En,
    );
    let announcement = |id: &str| Announcement {
      id: id.to_string(),
      title: id.to_string(),
      body: format!("{id} body"),
      level: AnnouncementLevel::Info,
      url: None,
      received_at: std::time::Instant::now(),
    };
    app.enqueue_announcements(vec![announcement("first"), announcement("second")]);
    app.push_navigation_stack(RouteId::AnnouncementPrompt, ActiveBlock::AnnouncementPrompt);

    handle_app(Key::Esc, &mut app);
    let active = app.active_announcement.as_ref().map(|a| a.id.as_str());
    assert_eq!(active, Some("second"));
    assert_eq!(app.get_current_route().id, RouteId::AnnouncementPrompt);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::AnnouncementPrompt
    );

    handle_app(Key::Esc, &mut app);
    assert!(app.active_announcement.is_none());
    assert_ne!(app.get_current_route().id, RouteId::AnnouncementPrompt);
    assert_ne!(
      app.get_current_route().active_block,
      ActiveBlock::AnnouncementPrompt
    );
  }

  #[test]
  fn esc_closes_the_audio_analysis_screen() {
    let mut app = App::default();
    app.get_audio_analysis();
    assert_eq!(app.get_current_route().id, RouteId::Analysis);

    handle_app(Key::Esc, &mut app);

    assert_eq!(app.get_current_route().id, RouteId::Home);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
  }

  #[cfg(feature = "milkdrop")]
  #[test]
  fn m_shows_milkdrop_and_v_the_visualizer_style() {
    let mut app = App::default();

    handle_app(Key::Char('m'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Analysis);
    assert!(app.view.milkdrop);

    handle_app(Key::Char('v'), &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Analysis);
    assert!(!app.view.milkdrop);
  }
}
