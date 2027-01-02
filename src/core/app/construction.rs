use super::*;

impl Default for App {
  fn default() -> Self {
    App {
      spectrum_data: None,
      audio_capture_active: false,
      audio_analysis: AnalysisState::Idle,
      spotify_track_playing: false,
      analysis_clock: None,
      pitch_levels: [0.0; 12],
      pitch_fall: [0.0; 12],
      view: ViewState {
        search_hovered_block: SearchResultBlock::SongSearch,
        ..ViewState::default()
      },
      album_table_context: AlbumTableContext::Full,
      discover_shelves: None,
      discover_loading: false,
      discover_view: DiscoverView::default(),
      browse_categories: None,
      browse_categories_loading: false,
      browse_page: None,
      browse_page_loading: None,
      browse_page_failed: None,
      browse_page_generation: 0,
      browse_view: BrowseView::default(),
      search_liked_view: Vec::new(),
      search_liked_inputs: None,
      #[cfg(feature = "gui")]
      liked_marks_view: Default::default(),
      #[cfg(feature = "gui")]
      liked_marks_added: Vec::new(),
      #[cfg(feature = "gui")]
      liked_marks_inputs: None,
      #[cfg(feature = "gui")]
      update_status: None,
      #[cfg(feature = "gui")]
      visualizer_look: Default::default(),
      source_table_uri: None,
      track_table_view: TrackTableView::default(),
      stats_period: RecapPeriod::ThirtyDays,
      stats_loading: false,
      stats_data: None,
      listening_streaks: None,
      session_plays: Vec::new(),
      recap_prompt: None,
      community_pin_item: PlaylistFolderItem::CommunityPin,
      local_playlists: Vec::new(),
      subsonic_playlists: Vec::new(),
      apple_music: Default::default(),
      #[cfg(all(feature = "macos-media", target_os = "macos"))]
      macos_media_manager: None,
      qobuz_playlists: Vec::new(),
      radio_stations: Vec::new(),
      youtube_playlists: Vec::new(),
      youtube_open_playlist: None,
      active_source: Source::default(),
      artists: vec![],
      artist: None,
      user_config: UserConfig::new(),
      strings: &crate::core::i18n::EN,
      system_language: crate::core::i18n::Language::En,
      localize_messages: true,
      runtime_state: RuntimeState::default(),
      state_path: None,
      recently_played: None,
      last_played_context: None,
      last_played_album: None,
      selected_album_simplified: None,
      selected_album_full: None,
      library: Library::default(),
      library_source: Source::Spotify,
      parked_library: ParkedLibrary::default(),
      youtube_music_account: YouTubeMusicAccount::default(),
      youtube_music_library_epoch: 0,
      #[cfg(feature = "youtube-music")]
      youtube_music: None,
      liked_song_ids_set: HashSet::new(),
      liked_lookup_pending: HashSet::new(),
      liked_lookup_worker_running: false,
      liked_state_epoch: 0,
      followed_artist_ids_set: HashSet::new(),
      saved_album_ids_set: HashSet::new(),
      saved_show_ids_set: HashSet::new(),
      navigation_stack: vec![DEFAULT_ROUTE],
      api_error: String::new(),
      api_error_expires_at: None,
      current_playback_context: None,
      spotify_context_name: None,
      last_track_id: None,
      pending_stop_after_track: false,
      devices: None,
      queue: None,
      native_queue: Arc::default(),
      pending_queue_resume: None,
      #[cfg(feature = "streaming")]
      loading_queue_resume: None,
      #[cfg(feature = "streaming")]
      native_account: String::new(),
      queue_suspended: None,
      #[cfg(feature = "queue")]
      queue_now: None,
      #[cfg(feature = "audio-decode-queue")]
      manual_queue_skip_origin: None,
      #[cfg(feature = "audio-decode-queue")]
      queue_output_epoch: 0,
      #[cfg(feature = "streaming")]
      spotify_queue_guard_reloads: 0,
      #[cfg(feature = "streaming")]
      queue_slot_epoch: 0,
      #[cfg(feature = "queue")]
      queue_slot_desired_playing: true,
      playlist_offset: 0,
      playlist_tracks: None,
      playlist_track_pages: ScrollableResultPages::new(),
      playlist_track_table_id: None,
      active_playlist_track_filter: None,
      pending_playlist_track_search: None,
      playlists: None,
      recommendations_context: None,
      recommendations_seed: "".to_string(),
      radio_seed_id: None,
      track_table_epoch: 0,
      radio_request: None,
      page_request: None,
      source_track_table_load_epoch: None,
      search_results: SearchResult::default(),
      song_progress_ms: 0,
      last_tick_at: Instant::now(),
      seek_ms: None,
      #[cfg(feature = "streaming")]
      last_native_seek: None,
      #[cfg(feature = "streaming")]
      pending_native_seek: None,
      last_api_seek: None,
      pending_api_seek: None,
      last_source_seek: None,
      pending_source_seek: None,
      track_table: Default::default(),
      episode_table_context: EpisodeTableContext::Full,
      selected_show_simplified: None,
      selected_show_full: None,
      user: None,
      instant_since_last_current_playback_poll: Instant::now(),
      track_end_polled_for: None,
      command_poll_at: None,
      clipboard: Clipboard::new().ok(),
      is_loading: false,
      io_tx: None,
      is_fetching_current_playback: false,
      spotify_connected: false,
      pending_keybinding_persist: None,
      up_next_pending: false,
      keybinding_runtime: KeybindingRuntimeState::default(),

      active_announcement: None,
      pending_announcements: Vec::new(),
      announcement_feed: Vec::new(),
      announcement_batch_dismissed: 0,
      lyrics: None,
      lyrics_status: LyricsStatus::default(),
      desired_lyrics_identity: None,
      lyrics_synced: false,
      global_song_count: None,
      global_song_count_failed: false,
      // Settings defaults
      settings_items: Vec::new(),
      settings_saved_items: Vec::new(),
      native_track_info: None,
      is_streaming_active: false,
      native_device_id: None,
      pending_play_file: None,
      native_is_playing: None,
      #[cfg(feature = "streaming")]
      native_clock: None,
      native_playback_origin: None,
      #[cfg(feature = "streaming")]
      native_spotify_shuffle: None,
      #[cfg(feature = "streaming")]
      native_shuffle_generation: 0,
      #[cfg(not(any(target_os = "android", target_os = "ios")))]
      keepawake: Default::default(),
      last_device_activation: None,
      native_activation_pending: false,
      #[cfg(feature = "streaming")]
      native_handed_off: false,
      #[cfg(feature = "streaming")]
      native_unavailable_halt: None,
      #[cfg(feature = "streaming")]
      native_handoff_resume_tried: false,
      // Sort menu defaults
      playlist_sort: SortState::new(),
      album_sort: SortState::new(),
      artist_sort: SortState::new(),
      recently_played_sort: SortState::new(),
      recently_played_reads: 0,
      recently_played_landed: 0,
      last_party_sync_at: Instant::now(),
      status_message: None,
      status_message_expires_at: None,
      status_message_is_error: false,
      party_status: PartyStatus::default(),
      party_session: None,
      pending_track_table_selection: None,
      playlist_track_positions: None,
      pending_playlist_track_add: None,
      pending_playlist_track_removal: None,
      pending_artist_selection: None,
      saved_artists_prefetch_in_flight: None,
      all_playlists: Vec::new(),
      _playlist_folder_nodes: None,
      playlist_folder_items: Vec::new(),
      playlist_display_order: Default::default(),
      playlist_last_listens: PlaylistLastListens::new(),
      current_playlist_folder_id: 0,
      playlist_refresh_generation: 0,
      saved_tracks_prefetch_generation: 0,
      #[cfg(feature = "gui")]
      saved_tracks_series: 0,
      saved_table_rows: std::sync::Weak::new(),
      saved_tracks_prefetch_in_flight: HashSet::new(),
      playlist_tracks_prefetch_generation: 0,
      pending_playlist_open: None,
      playlist_tracks_prefetch_in_flight: HashSet::new(),
      playlist_sort_fetch_in_flight: HashSet::new(),
      is_volume_change_in_flight: false,
      state_save_due: None,
      pending_state_save_patch: PersistedRuntimeState::default(),
      state_save_error_reported: false,
      pending_volume: None,
      last_dispatched_volume: None,
      #[cfg(feature = "streaming")]
      streaming_player: None,
      #[cfg(feature = "soloist")]
      soloist_link: None,
      #[cfg(feature = "soloist")]
      soloist_generation: 0,
      #[cfg(feature = "soloist")]
      soloist_engine_request: 0,
      #[cfg(feature = "soloist")]
      soloist_downloading: false,
      #[cfg(feature = "soloist")]
      librespot_standby: None,
      soloist_pairing: false,
      soloist_offer: false,
      #[cfg(feature = "soloist")]
      soloist_offered: false,
      decoded_repeat: RepeatMode::Off,
      decoded_shuffle: false,
      #[cfg(feature = "local-files")]
      local_playback: None,
      #[cfg(feature = "subsonic")]
      subsonic_playback: None,
      #[cfg(feature = "progressive-playback")]
      progressive_playback: None,
      #[cfg(feature = "internet-radio")]
      radio_playback: None,
      #[cfg(feature = "internet-radio")]
      radio_retuning: false,
      #[cfg(feature = "internet-radio")]
      playback_requests: 0,
      #[cfg(feature = "youtube")]
      youtube_playback: None,
      #[cfg(feature = "youtube")]
      youtube_search: None,
      #[cfg(feature = "youtube")]
      youtube_search_generation: 0,
      #[cfg(feature = "youtube-video")]
      video: video::VideoState::default(),
      #[cfg(any(test, feature = "audio-decode"))]
      decoded_sink_claim: None,
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      decoded_start_generation: 0,
      requested_starts: 0,
      #[cfg(feature = "streaming")]
      streaming_recovery_tx: None,
      #[cfg(feature = "streaming")]
      pending_start_playback: None,
      #[cfg(feature = "streaming")]
      native_backend_pending: false,
      #[cfg(feature = "streaming")]
      native_recovery_generation: 0,
      #[cfg(feature = "streaming")]
      native_rebuild_started_at: None,
      #[cfg(feature = "streaming")]
      native_parked: false,
      #[cfg(feature = "streaming")]
      native_load_watchdog: None,
      #[cfg(feature = "streaming")]
      native_playback_recovery: None,
      #[cfg(feature = "streaming")]
      native_restore_pending: None,
      #[cfg(feature = "streaming")]
      native_playback_generation: 0,
      #[cfg(all(feature = "mpris", target_os = "linux"))]
      mpris_manager: None,
      #[cfg(feature = "art-decode")]
      cover_art: crate::core::art::CoverArtStore::default(),
      #[cfg(feature = "art-decode")]
      desired_cover_art_key: None,
      #[cfg(feature = "art-decode")]
      cover_art_palette: None,
      #[cfg(feature = "art-decode")]
      cover_theme_state: crate::core::cover_theme::CoverThemeState::default(),
      #[cfg(feature = "art-decode")]
      theme_transition: None,
      #[cfg(feature = "dj-core")]
      dj: crate::infra::dj::DjState::default(),
      friends: Vec::new(),
      friends_loading: false,
      friend_code: None,
      friend_user_search_results: Vec::new(),
      last_friends_refresh_at: Instant::now(),
      create_playlist_tracks: Vec::new(),
      create_playlist_search_results: Vec::new(),
      playlist_sync_in_flight: false,
      playlist_sync_links: Vec::new(),
      playlist_sync_last_report: None,
      pending_playlist_sync_master: None,
      pending_playlist_sync_remove: None,
      pending_plugin_commands: Vec::new(),
      plugin_data_generations: PluginDataGenerations::default(),
      display_revisions: DisplayRevisions::default(),
      playback_view: (None, 0, None, false, None, None),
      queue_track_view: None,
      youtube_music_queue_view: None,
      plugin_screens: std::collections::BTreeMap::new(),
      pending_plugin_screen_keys: Vec::new(),
      plugin_playbar_segments: std::collections::BTreeMap::new(),
      plugin_popup: None,
      log_path: crate::core::paths::app_log_path().display().to_string(),
      active_saved_track_filter: None,
      saved_artists_prefetch_generation: 0,
    }
  }
}

impl App {
  /// `App::default()` with a Spotify session, for tests that need one without
  /// an `IoEvent` channel.
  #[cfg(test)]
  pub(crate) fn default_connected() -> App {
    App {
      spotify_connected: true,
      ..App::default()
    }
  }

  /// This app under a browse scope, for tests.
  #[cfg(all(test, feature = "tui"))]
  pub(crate) fn under_source(mut self, source: Source) -> App {
    self.active_source = source;
    self.show_library_of_source();
    self
  }

  /// This app with sidebar playlist row `index` highlighted, for tests.
  #[cfg(test)]
  pub(crate) fn with_sidebar_playlist(mut self, index: usize) -> App {
    self.view.selected_playlist_index = Some(index);
    self
  }

  /// This app with a Spotify playback context, for tests.
  #[cfg(all(test, feature = "tui"))]
  pub(crate) fn with_playback(mut self, context: CurrentPlaybackContext) -> App {
    self.current_playback_context = Some(context);
    self
  }

  /// This app without a system clipboard, for tests; `App::default()` opens
  /// one wherever the machine has it (macOS, a desktop session).
  #[cfg(all(test, feature = "tui"))]
  pub(crate) fn without_clipboard(mut self) -> App {
    self.clipboard = None;
    self
  }

  /// This app with song progress seeded, for tests.
  #[cfg(all(test, feature = "tui"))]
  pub(crate) fn with_song_progress(mut self, progress_ms: u128) -> App {
    self.song_progress_ms = progress_ms;
    self
  }

  /// Mark the native backend parked with no player, for tests.
  #[cfg(all(test, feature = "streaming"))]
  pub(crate) fn seed_native_parked(&mut self) {
    self.native_parked = true;
  }

  /// `spotify_session` is `Some` when the test has a Spotify login; the time
  /// itself is not read.
  #[cfg(test)]
  pub fn new(
    io_tx: Sender<IoEvent>,
    user_config: UserConfig,
    spotify_session: Option<SystemTime>,
  ) -> App {
    Self::new_with_state(
      io_tx,
      user_config,
      RuntimeState::default(),
      None,
      spotify_session.is_some(),
      crate::core::i18n::Language::En,
    )
  }

  pub fn new_with_state(
    io_tx: Sender<IoEvent>,
    user_config: UserConfig,
    mut runtime_state: RuntimeState,
    state_path: Option<PathBuf>,
    spotify_connected: bool,
    system_language: crate::core::i18n::Language,
  ) -> App {
    let strings = user_config
      .behavior
      .language
      .resolve(system_language)
      .strings();
    // A saved Apple Music scope can outlive the build that offered it. Restore
    // only a source the current picker can select, keeping both mirrors in sync.
    let sources = Source::picker_sources();
    if !sources.contains(&runtime_state.active_source) {
      runtime_state.active_source = sources[0];
    }
    let active_source = runtime_state.active_source;
    // Same reason: read before the move. The config only seeds the DJ's filter;
    // the toggle owns it from then on.
    #[cfg(feature = "ai-dj")]
    let dj_avoid_library = user_config.behavior.dj_avoid_library;
    // Resolve configurable per-context default sort states. Config validation
    // already rejected invalid specs at load time, so parse failure here is a
    // defensive fallback to the built-in default sort.
    let parse_sort = |spec: &str, ctx: SortContext| -> SortState {
      SortState::parse(spec, ctx).unwrap_or_default()
    };
    let playlist_sort = parse_sort(
      &user_config.behavior.default_sort_playlist_tracks,
      SortContext::PlaylistTracks,
    );
    let album_sort = parse_sort(
      &user_config.behavior.default_sort_saved_albums,
      SortContext::SavedAlbums,
    );
    let artist_sort = parse_sort(
      &user_config.behavior.default_sort_saved_artists,
      SortContext::SavedArtists,
    );
    let recently_played_sort = parse_sort(
      &user_config.behavior.default_sort_recently_played,
      SortContext::RecentlyPlayed,
    );
    // Resolve the configurable startup route. Unknown / non-context-free values
    // degrade to Home + warn (precedent: StartupBehavior::from_name).
    let startup_route_id = match RouteId::from_config_str(&user_config.behavior.startup_route) {
      Some(id) => id,
      None => {
        log::warn!(
          "[config] startup_route '{}' is not a valid context-free route (valid: {}); using Home",
          user_config.behavior.startup_route,
          RouteId::STARTUP_OPTIONS
            .iter()
            .map(|r| r.to_config_str())
            .collect::<Vec<_>>()
            .join(", ")
        );
        RouteId::Home
      }
    };
    let startup_route = Route {
      id: startup_route_id,
      active_block: ActiveBlock::Empty,
      hovered_block: ActiveBlock::Library,
    };
    App {
      io_tx: Some(io_tx),
      user_config,
      strings,
      system_language,
      runtime_state,
      state_path,
      spotify_connected,
      active_source,
      library_source: library_of(active_source),
      navigation_stack: vec![startup_route],
      playlist_sort,
      album_sort,
      artist_sort,
      recently_played_sort,
      #[cfg(feature = "ai-dj")]
      dj: crate::infra::dj::DjState {
        avoid_library: dj_avoid_library,
        ..crate::infra::dj::DjState::default()
      },
      ..App::default()
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn app_restoring(source: Source) -> App {
    let (tx, _rx) = std::sync::mpsc::channel();
    App::new_with_state(
      tx,
      UserConfig::new(),
      RuntimeState {
        active_source: source,
        ..RuntimeState::default()
      },
      None,
      false,
      crate::core::i18n::Language::En,
    )
  }

  #[test]
  fn fixtures_stay_english_beside_a_boot_using_chinese() {
    use crate::core::i18n::Language;
    for system in [Language::ZhHans, Language::ZhHant] {
      let (tx, _rx) = std::sync::mpsc::channel();
      let booted = App::new_with_state(
        tx.clone(),
        UserConfig::new(),
        RuntimeState::default(),
        None,
        false,
        system,
      );
      assert_eq!(booted.language(), system);
      let fixture = App::new(tx, UserConfig::new(), None);
      assert_eq!(fixture.language(), Language::En);
      assert_eq!(fixture.strings().sidebar.library, "Library");
      assert_eq!(App::default().language(), Language::En);
    }
  }

  #[test]
  fn saved_source_is_preserved_when_the_current_picker_offers_it() {
    for &source in Source::picker_sources() {
      let app = app_restoring(source);
      assert_eq!(app.active_source, source);
      assert_eq!(app.runtime_state.active_source, source);
    }
  }

  #[cfg(not(all(feature = "apple-music", target_os = "macos")))]
  #[test]
  fn saved_apple_music_source_falls_back_when_the_build_cannot_offer_it() {
    let mut app = app_restoring(Source::AppleMusic);
    let fallback = Source::picker_sources()[0];
    assert_eq!(app.active_source, fallback);
    assert_eq!(app.runtime_state.active_source, fallback);
    app.open_source_device_picker();
    assert_eq!(
      Source::picker_sources()[app.view.source_list_index],
      fallback
    );
  }
}
