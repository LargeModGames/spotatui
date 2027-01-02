use super::*;

impl App {
  /// Commit `settings_items` and write `config.yml`; `false` when the write
  /// failed (the error frame is on top, do not close the screen over it).
  pub(crate) fn save_settings_from_items(&mut self) -> bool {
    #[cfg(feature = "telemetry")]
    let global_count_was_enabled = self.user_config.behavior.enable_global_song_count;
    // Apply settings to user_config and save to file
    self.apply_settings_changes();

    // If the user just turned the global counter on, fetch the current count now so
    // the home banner reflects it without waiting for the next launch.
    #[cfg(feature = "telemetry")]
    if !global_count_was_enabled && self.user_config.behavior.enable_global_song_count {
      self.dispatch(IoEvent::FetchGlobalSongCount);
    }
    #[cfg(target_os = "macos")]
    if self.user_config.keys.open_settings != Key::Ctrl(',') {
      self.keybinding_runtime.effective_open_settings = None;
      self.keybinding_runtime.fallback_reason = None;
    }
    if let Err(e) = self.user_config.save_config() {
      let message = self.strings().settings.save_failed(&e.to_string());
      self.handle_error_with_message(anyhow::anyhow!("Failed to save settings: {}", e), message);
      return false;
    }

    self.refresh_settings_items_from_config();
    self.settings_saved_items = self.settings_items.clone();
    true
  }

  /// Refresh values accepted by the config, preserving staged row identity and UI state.
  fn refresh_settings_items_from_config(&mut self) {
    let fresh = self.settings_items_for_category();
    for item in &mut self.settings_items {
      if let Some(saved) = fresh.iter().find(|saved| saved.id == item.id) {
        item.value = saved.value.clone();
      }
    }
  }

  /// Commit a single setting without disturbing the Settings screen's staged rows.
  pub(crate) fn set_setting(&mut self, id: &str, input: crate::core::action::SettingInput) -> bool {
    self.set_setting_for(id, input, crate::core::user_config::IS_PHONE)
  }

  fn set_setting_for(
    &mut self,
    id: &str,
    input: crate::core::action::SettingInput,
    phone: bool,
  ) -> bool {
    use crate::core::action::SettingInput;
    use crate::core::user_config::ThemePreset;
    let Some(mut item) = self
      .direct_setting_items(phone)
      .into_iter()
      .find(|item| item.id == id && self.setting_offered(item))
    else {
      return false;
    };
    item.value = match (item.value, input) {
      (SettingValue::Bool(_), SettingInput::Bool(v)) => SettingValue::Bool(v),
      (SettingValue::Number(_), SettingInput::Number(v)) => SettingValue::Number(v),
      // Match the settings editors' validation before accepting either value.
      (SettingValue::String(_), SettingInput::Text(v))
        if (id == "behavior.auto_update_delay"
          && crate::core::user_config::parse_update_delay_secs(&v).is_err())
          || (id == "behavior.streaming_audio_cache_limit"
            && crate::core::user_config::parse_audio_cache_limit(&v).is_err()) =>
      {
        return false;
      }
      (SettingValue::String(_), SettingInput::Text(v)) => SettingValue::String(v),
      (SettingValue::Cycle(_, options), SettingInput::Text(v)) if options.contains(&v.as_str()) => {
        SettingValue::Cycle(v, options)
      }
      (SettingValue::Secret(_), SettingInput::Text(v)) => SettingValue::Secret(v),
      (SettingValue::Preset(_), SettingInput::Text(v))
        if ThemePreset::standalone().any(|preset| preset.name() == v) =>
      {
        SettingValue::Preset(v)
      }
      _ => return false,
    };
    // The phone picker skips the selected value. Restore the previous choice
    // and colors on a failed write so the user can retry the same selection.
    let appearance = matches!(id, "behavior.mobile_look" | "theme.preset").then(|| {
      let config = &self.user_config;
      (
        config.behavior.mobile_look.clone(),
        config.current_preset,
        config.theme,
      )
    });
    #[cfg(feature = "art-decode")]
    let album_theme = (self.cover_theme_state, self.theme_transition);
    let staged = std::mem::replace(&mut self.settings_items, vec![item]);
    let staged_saved = std::mem::take(&mut self.settings_saved_items);
    let saved = self.save_settings_from_items();
    if let (false, Some((look, preset, theme))) = (saved, appearance) {
      self.user_config.behavior.mobile_look = look;
      self.user_config.current_preset = preset;
      self.user_config.theme = theme;
      #[cfg(feature = "art-decode")]
      {
        (self.cover_theme_state, self.theme_transition) = album_theme;
      }
    }
    self.settings_items = staged;
    self.settings_saved_items = staged_saved;
    self.refresh_settings_labels();
    // Publish the effective value even after a failed write.
    self.display_revisions.bump(DisplayDomain::Settings);
    saved
  }

  /// Override live theme colors field by field, the runtime `set_theme` path.
  pub(crate) fn set_theme_colors(
    &mut self,
    pairs: Vec<(crate::core::theme::ThemeField, crate::core::theme::Color)>,
  ) {
    let before = self.user_config.theme;
    for (field, color) in pairs {
      self.user_config.theme.set(field, color);
    }
    if self.user_config.theme != before {
      self.display_revisions.bump(DisplayDomain::Theme);
    }
  }

  /// Cycles through every style in `VisualizerStyle::all()` order (Cava, Bar
  /// Graph, Head Unit, Analog VU, Winamp, Phosphor Scope, Outrun, Rack EQ,
  /// Cassette Deck), then the Spotify pitch view while a Spotify track plays.
  /// Both the style and the pitch view choice are saved.
  pub(crate) fn cycle_visualizer_style(&mut self) {
    let style = self.user_config.behavior.visualizer_style;
    let first = VisualizerStyle::all()[0];
    let next = if self.pitch_view_shows() {
      first
    } else if self.pitch_view_available() && style.next() == first {
      self.choose_pitch_view(true);
      return;
    } else {
      style.next()
    };
    self.choose_pitch_view(false);
    if next != style {
      self.user_config.behavior.visualizer_style = next;
      // Save the config so the preference persists
      let _ = self.user_config.save_config();
    }
  }

  // Apply changes from settings_items back to user_config
  pub fn apply_settings_changes(&mut self) {
    use crate::core::user_config::{parse_theme_item, ThemePreset};

    let mut settings_error: Option<String> = None;
    let sources_before = self.source_settings();
    #[cfg(feature = "soloist")]
    let engine_before = self.user_config.behavior.playback_engine;
    // What is actually on screen right now, put back by the reconciliation at
    // the end so an adaptive-theme fade continues from it.
    let theme_before = self.user_config.theme;
    let preset_before = self.user_config.current_preset;
    #[cfg(feature = "art-decode")]
    let cover_art_theme_before = self.user_config.behavior.cover_art_theme;
    // Run the arms against the user's own colors rather than the live blend:
    // settings_items holds only the current category's rows, so a save from
    // another category rewrites no theme field at all, and analysis_bar has no
    // row in any category. Whatever survives the arms IS the new base theme.
    #[cfg(feature = "art-decode")]
    {
      self.user_config.theme = self.user_theme();
    }
    for setting in &self.settings_items {
      match setting.id.as_str() {
        // Behavior settings
        "behavior.language" => {
          if let SettingValue::Cycle(value, _) = &setting.value {
            if let Some(language) = crate::core::i18n::Language::parse(value) {
              self.user_config.behavior.language = language;
            }
          }
        }
        "behavior.seek_milliseconds" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.seek_milliseconds = (*v).clamp(0, i64::from(u32::MAX)) as u32;
          }
        }
        "behavior.volume_increment" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.volume_increment = (*v).clamp(0, 100) as u8;
          }
        }
        "behavior.tick_rate_milliseconds" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.tick_rate_milliseconds = normalize_tick_rate_milliseconds(*v);
          }
        }
        "behavior.animation_tick_rate_milliseconds" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.animation_tick_rate_milliseconds =
              normalize_tick_rate_milliseconds(*v);
          }
        }
        "behavior.status_message_ttl_percent" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.status_message_ttl_percent = (*v).clamp(10, 1000) as u16;
          }
        }
        #[cfg(feature = "qobuz")]
        "behavior.qobuz_quality" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.qobuz_quality =
              crate::core::user_config::qobuz_quality_from_label(v);
          }
        }
        #[cfg(feature = "youtube-music")]
        "behavior.ytmusic_history" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.ytmusic_history = *v;
          }
        }
        "behavior.playback_poll_seconds" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.playback_poll_seconds = (*v).max(1) as u64;
          }
        }
        "behavior.table_scroll_padding" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.table_scroll_padding =
              (*v).clamp(0, i64::from(u16::MAX)) as u16;
          }
        }
        "behavior.like_animation_frames" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.like_animation_frames =
              (*v).clamp(1, i64::from(u8::MAX)) as u8;
          }
        }
        "behavior.enable_text_emphasis" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_text_emphasis = *v;
          }
        }
        "behavior.banner_gradient" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.banner_gradient = *v;
          }
        }
        "behavior.show_loading_indicator" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.show_loading_indicator = *v;
          }
        }
        "behavior.enforce_wide_search_bar" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enforce_wide_search_bar = *v;
          }
        }
        "behavior.group_folders_first" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.group_folders_first = *v;
          }
        }
        "behavior.disable_mouse_inputs" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.disable_mouse_inputs = *v;
          }
        }
        "behavior.set_window_title" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.set_window_title = *v;
          }
        }
        "behavior.enable_discord_rpc" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_discord_rpc = *v;
          }
        }
        "behavior.stop_after_current_track" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.stop_after_current_track = *v;
          }
        }
        "behavior.startup_behavior" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.startup_behavior =
              crate::core::user_config::StartupBehavior::from_name(v);
          }
        }
        "behavior.minimal_visualizer" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.minimal_visualizer = *v;
          }
        }
        "behavior.player_bar_visualizer" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.player_bar_visualizer =
              crate::core::user_config::PlayerBarVisualizer::from_name(v);
          }
        }
        "behavior.artwork_background" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.artwork_background =
              crate::core::user_config::ArtworkBackground::from_name(v);
          }
        }
        "behavior.artwork_background_intensity" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.artwork_background_intensity = (*v).clamp(0, 100) as u8;
          }
        }
        "behavior.artwork_background_audio" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.artwork_background_audio = *v;
          }
        }
        "behavior.startup_route" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.startup_route = v.clone();
          }
        }
        "behavior.default_sort_playlist_tracks" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.default_sort_playlist_tracks = v.clone();
          }
        }
        "behavior.default_sort_saved_albums" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.default_sort_saved_albums = v.clone();
          }
        }
        "behavior.default_sort_saved_artists" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.default_sort_saved_artists = v.clone();
          }
        }
        "behavior.default_sort_recently_played" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.default_sort_recently_played = v.clone();
          }
        }
        "behavior.sidebar_position" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.sidebar_position = v.clone();
          }
        }
        "behavior.playbar_position" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.playbar_position = v.clone();
          }
        }
        "behavior.mobile_look" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.mobile_look = v.clone();
          }
        }
        "behavior.small_terminal_width" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.small_terminal_width =
              (*v).clamp(1, i64::from(u16::MAX)) as u16;
          }
        }
        "behavior.small_terminal_height" => {
          if let SettingValue::Number(v) = &setting.value {
            self.user_config.behavior.small_terminal_height =
              (*v).clamp(1, i64::from(u16::MAX)) as u16;
          }
        }
        "behavior.keepawake_enabled" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.keepawake_enabled = *v;
          }
        }
        "behavior.enable_media_keys" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_media_keys = *v;
          }
        }
        "behavior.enable_streaming" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_streaming = *v;
          }
        }
        "behavior.streaming_device_name" => {
          if let SettingValue::String(v) = &setting.value {
            let name = v.trim();
            if !name.is_empty() {
              self.user_config.behavior.streaming_device_name = name.to_string();
            }
          }
        }
        "behavior.streaming_bitrate" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.streaming_bitrate =
              crate::core::user_config::streaming_bitrate_or_default(v.parse().unwrap_or(0));
          }
        }
        "behavior.streaming_audio_cache" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.streaming_audio_cache = *v;
          }
        }
        "behavior.streaming_audio_cache_limit" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.streaming_audio_cache_limit = v.clone();
          }
        }
        "behavior.streaming_autoplay" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.streaming_autoplay = *v;
          }
        }
        #[cfg(feature = "soloist")]
        "behavior.playback_engine" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.playback_engine =
              crate::core::user_config::PlaybackEngine::from_name(v);
          }
        }
        #[cfg(feature = "soloist")]
        "behavior.soloist_path" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.soloist_path = trimmed(v);
          }
        }
        #[cfg(feature = "soloist")]
        "behavior.soloist_audio_quality" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.soloist_audio_quality =
              crate::core::user_config::SoloistQuality::from_name(v);
          }
        }
        "behavior.enable_announcements" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_announcements = *v;
          }
        }
        "behavior.enable_lyrics" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_lyrics = *v;
          }
        }
        "behavior.enable_monthly_recap_prompt" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_monthly_recap_prompt = *v;
          }
        }
        "behavior.pin_community_playlist" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.pin_community_playlist = *v;
          }
        }
        #[cfg(feature = "telemetry")]
        "behavior.enable_global_song_count" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.enable_global_song_count = *v;
          }
        }
        #[cfg(feature = "self-update")]
        "behavior.disable_auto_update" => {
          if let SettingValue::Bool(v) = &setting.value {
            self.user_config.behavior.disable_auto_update = *v;
          }
        }
        #[cfg(feature = "self-update")]
        "behavior.auto_update_delay" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.auto_update_delay = v.clone();
          }
        }
        #[cfg(feature = "subsonic")]
        "behavior.subsonic_url" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.subsonic_url = trimmed(v);
          }
        }
        #[cfg(feature = "subsonic")]
        "behavior.subsonic_username" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.subsonic_username = trimmed(v);
          }
        }
        #[cfg(feature = "subsonic")]
        "behavior.subsonic_password" => {
          if let SettingValue::Secret(v) = &setting.value {
            self.user_config.behavior.subsonic_password = trimmed(v);
          }
        }
        #[cfg(feature = "local-files")]
        "behavior.local_music_path" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.local_music_path = trimmed(v);
          }
        }
        #[cfg(feature = "youtube")]
        "behavior.ytdlp_path" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.ytdlp_path = trimmed(v);
          }
        }
        "behavior.announcement_feed_url" => {
          if let SettingValue::String(v) = &setting.value {
            let trimmed = v.trim();
            self.user_config.behavior.announcement_feed_url = if trimmed.is_empty() {
              None
            } else {
              Some(trimmed.to_string())
            };
          }
        }
        "behavior.sync_token" => {
          if let SettingValue::String(v) = &setting.value {
            let trimmed = v.trim();
            self.user_config.behavior.sync_token = if trimmed.is_empty() {
              None
            } else {
              Some(trimmed.to_string())
            };
          }
        }
        "behavior.liked_icon" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.liked_icon = v.clone();
          }
        }
        "behavior.shuffle_icon" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.shuffle_icon = v.clone();
          }
        }
        "behavior.repeat_track_icon" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.repeat_track_icon = v.clone();
          }
        }
        "behavior.repeat_context_icon" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.repeat_context_icon = v.clone();
          }
        }
        "behavior.paused_icon" => {
          if let SettingValue::String(v) = &setting.value {
            self.user_config.behavior.paused_icon = v.clone();
          }
        }
        "behavior.playing_icon"
        | "behavior.gauge_filled_icon"
        | "behavior.gauge_unfilled_icon"
        | "behavior.episode_played_icon"
        | "behavior.sort_ascending_icon"
        | "behavior.sort_descending_icon" => {
          if let SettingValue::String(v) = &setting.value {
            let icon = v.trim();
            if UnicodeWidthStr::width(icon) == 1 {
              match setting.id.as_str() {
                "behavior.gauge_filled_icon" => {
                  self.user_config.behavior.gauge_filled_icon = icon.to_string()
                }
                "behavior.gauge_unfilled_icon" => {
                  self.user_config.behavior.gauge_unfilled_icon = icon.to_string()
                }
                "behavior.episode_played_icon" => {
                  self.user_config.behavior.episode_played_icon = icon.to_string()
                }
                "behavior.sort_ascending_icon" => {
                  self.user_config.behavior.sort_ascending_icon = icon.to_string()
                }
                "behavior.sort_descending_icon" => {
                  self.user_config.behavior.sort_descending_icon = icon.to_string()
                }
                "behavior.playing_icon" => {
                  self.user_config.behavior.playing_icon = icon.to_string()
                }
                _ => {}
              }
            } else {
              settings_error = Some(self.strings().settings.icon_width(&setting.name));
            }
          }
        }
        "behavior.active_source_icon" => {
          if let SettingValue::String(v) = &setting.value {
            let icon = v.trim();
            if !icon.is_empty() {
              self.user_config.behavior.active_source_icon = icon.to_string();
            }
          }
        }
        "behavior.list_highlight_icon" => {
          if let SettingValue::String(v) = &setting.value {
            let icon = v.trim();
            if !icon.is_empty() {
              self.user_config.behavior.list_highlight_icon = icon.to_string();
            }
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.draw_cover_art" => {
          if let SettingValue::Bool(v) = setting.value {
            self.user_config.behavior.draw_cover_art = v;
          }
        }
        #[cfg(feature = "art-decode")]
        "behavior.cover_art_theme" => {
          if let SettingValue::Bool(v) = setting.value {
            self.user_config.behavior.cover_art_theme = v;
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.draw_cover_art_forced" => {
          if let SettingValue::Bool(v) = setting.value {
            self.user_config.behavior.draw_cover_art_forced = v;
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.playbar_cover_art_size_percent" => {
          if let SettingValue::Number(v) = setting.value {
            self.user_config.behavior.playbar_cover_art_size_percent =
              crate::core::user_config::normalize_playbar_cover_art_size_percent(v);
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.cover_art_dither" => {
          if let SettingValue::Bool(v) = setting.value {
            self.user_config.behavior.cover_art_dither = v;
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.cover_art_dither_algorithm" => {
          if let SettingValue::Cycle(v, _) = &setting.value {
            self.user_config.behavior.cover_art_dither_algorithm =
              crate::core::user_config::normalize_cover_art_dither_algorithm(v).to_string();
          }
        }
        #[cfg(feature = "cover-art")]
        "behavior.cover_art_dither_pixel_scale" => {
          if let SettingValue::Number(v) = setting.value {
            self.user_config.behavior.cover_art_dither_pixel_scale =
              crate::core::user_config::normalize_cover_art_dither_pixel_scale(v);
          }
        }
        // Keybindings
        "keys.back" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.back = key;
            }
          }
        }
        "keys.move_up" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.move_up = key;
            }
          }
        }
        "keys.move_down" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.move_down = key;
            }
          }
        }
        "keys.move_left" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.move_left = key;
            }
          }
        }
        "keys.move_right" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.move_right = key;
            }
          }
        }
        "keys.next_page" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.next_page = key;
            }
          }
        }
        "keys.previous_page" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.previous_page = key;
            }
          }
        }
        "keys.jump_to_start" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.jump_to_start = key;
            }
          }
        }
        "keys.jump_to_end" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.jump_to_end = key;
            }
          }
        }
        "keys.toggle_playback" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.toggle_playback = key;
            }
          }
        }
        "keys.seek_backwards" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.seek_backwards = key;
            }
          }
        }
        "keys.seek_forwards" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.seek_forwards = key;
            }
          }
        }
        "keys.next_track" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.next_track = key;
            }
          }
        }
        "keys.previous_track" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.previous_track = key;
            }
          }
        }
        "keys.force_previous_track" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.force_previous_track = key;
            }
          }
        }
        "keys.shuffle" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.shuffle = key;
            }
          }
        }
        "keys.repeat" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.repeat = key;
            }
          }
        }
        "keys.search" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.search = key;
            }
          }
        }
        "keys.help" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.help = key;
            }
          }
        }
        "keys.open_settings" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.open_settings = key;
            }
          }
        }
        "keys.save_settings" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.save_settings = key;
            }
          }
        }
        "keys.jump_to_album" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.jump_to_album = key;
            }
          }
        }
        "keys.jump_to_artist_album" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.jump_to_artist_album = key;
            }
          }
        }
        "keys.jump_to_context" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.jump_to_context = key;
            }
          }
        }
        "keys.manage_devices" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.manage_devices = key;
            }
          }
        }
        "keys.reconnect_native_streaming" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.reconnect_native_streaming = key;
            }
          }
        }
        "keys.listening_party" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.listening_party = key;
            }
          }
        }
        "keys.decrease_volume" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.decrease_volume = key;
            }
          }
        }
        "keys.increase_volume" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.increase_volume = key;
            }
          }
        }
        "keys.add_item_to_queue" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.add_item_to_queue = key;
            }
          }
        }
        "keys.show_queue" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.show_queue = key;
            }
          }
        }
        "keys.remove_from_queue" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.remove_from_queue = key;
            }
          }
        }
        "keys.like_track" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.like_track = key;
            }
          }
        }
        "keys.pin_playlist" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.pin_playlist = key;
            }
          }
        }
        "keys.generate_recap" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.generate_recap = key;
            }
          }
        }
        "keys.copy_song_url" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.copy_song_url = key;
            }
          }
        }
        "keys.copy_album_url" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.copy_album_url = key;
            }
          }
        }
        "keys.audio_analysis" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.audio_analysis = key;
            }
          }
        }
        "keys.lyrics_view" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.lyrics_view = key;
            }
          }
        }
        "keys.miniplayer_view" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.miniplayer_view = key;
            }
          }
        }
        #[cfg(feature = "cover-art")]
        "keys.cover_art_view" => {
          if let SettingValue::Key(v) = &setting.value {
            if let Ok(key) = crate::core::user_config::parse_key_public(v.clone()) {
              self.user_config.keys.cover_art_view = key;
            }
          }
        }
        // Decides whether the per-color changes following will apply.
        // A named preset takes priority; the user's custom_theme is preserved
        // so they can return to it later by selecting Custom.
        "theme.preset" => {
          if let SettingValue::Preset(name) = &setting.value {
            let preset = ThemePreset::from_name(name);
            self.user_config.current_preset = preset;
            if preset != ThemePreset::Custom {
              self.user_config.theme = preset.to_theme();
            }
          }
        }
        // Individual theme color overrides only apply when on Custom; they
        // update both the active theme and the persisted custom_theme.
        "theme.active" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.active = c;
              self.user_config.custom_theme.active = c;
            }
          }
        }
        "theme.banner" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.banner = c;
              self.user_config.custom_theme.banner = c;
            }
          }
        }
        "theme.hint" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.hint = c;
              self.user_config.custom_theme.hint = c;
            }
          }
        }
        "theme.hovered" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.hovered = c;
              self.user_config.custom_theme.hovered = c;
            }
          }
        }
        "theme.selected" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.selected = c;
              self.user_config.custom_theme.selected = c;
            }
          }
        }
        "theme.inactive" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.inactive = c;
              self.user_config.custom_theme.inactive = c;
            }
          }
        }
        "theme.text" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.text = c;
              self.user_config.custom_theme.text = c;
            }
          }
        }
        "theme.error_text" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.error_text = c;
              self.user_config.custom_theme.error_text = c;
            }
          }
        }
        "theme.error_border" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.error_border = c;
              self.user_config.custom_theme.error_border = c;
            }
          }
        }
        "theme.playbar_background" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.playbar_background = c;
              self.user_config.custom_theme.playbar_background = c;
            }
          }
        }
        "theme.playbar_progress" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.playbar_progress = c;
              self.user_config.custom_theme.playbar_progress = c;
            }
          }
        }
        #[cfg(feature = "cover-art")]
        "theme.cover_art_dither_color" => {
          if let SettingValue::Color(v) = &setting.value {
            if v.trim().eq_ignore_ascii_case("auto") || v.trim().is_empty() {
              self.user_config.cover_art_dither_color = None;
            } else if let Ok(c) = parse_theme_item(v) {
              self.user_config.cover_art_dither_color = Some(c);
            }
          }
        }
        "theme.playbar_progress_text" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.playbar_progress_text = c;
              self.user_config.custom_theme.playbar_progress_text = c;
            }
          }
        }
        "theme.playbar_text" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.playbar_text = c;
              self.user_config.custom_theme.playbar_text = c;
            }
          }
        }
        "theme.highlighted_lyrics" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.highlighted_lyrics = c;
              self.user_config.custom_theme.highlighted_lyrics = c;
            }
          }
        }
        "theme.background" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.background = c;
              self.user_config.custom_theme.background = c;
            }
          }
        }
        "theme.header" if self.user_config.current_preset == ThemePreset::Custom => {
          if let SettingValue::Color(v) = &setting.value {
            if let Ok(c) = parse_theme_item(v) {
              self.user_config.theme.header = c;
              self.user_config.custom_theme.header = c;
            }
          }
        }
        _ => {}
      }
    }
    #[cfg(feature = "soloist")]
    if !self.save_soloist_key_row() && self.user_config.behavior.playback_engine != engine_before {
      self.playback_engine_changed();
    }
    self.refresh_language();
    self.refresh_settings_labels();
    #[cfg(feature = "art-decode")]
    self.reconcile_cover_theme_after_settings(theme_before, cover_art_theme_before);
    // On phones the preset supplies background colors left at Color::Reset.
    if self.user_config.theme != theme_before || self.user_config.current_preset != preset_before {
      self.display_revisions.bump(DisplayDomain::Theme);
    }
    if let Some(message) = settings_error {
      self.set_status_message(message, 4);
    }
    // The active source's sidebar was loaded with the old server or folder.
    let sources_after = self.source_settings();
    let reload = match self.active_source {
      Source::Subsonic => sources_after.0 != sources_before.0,
      Source::Local => sources_after.1 != sources_before.1,
      _ => false,
    };
    if reload {
      self.load_source_sidebar(self.active_source);
    }
  }

  /// The Subsonic login and the music folder, to tell when a save changed them.
  #[allow(clippy::type_complexity)]
  fn source_settings(&self) -> ([Option<String>; 3], Option<String>) {
    let behavior = &self.user_config.behavior;
    (
      [
        behavior.subsonic_url.clone(),
        behavior.subsonic_username.clone(),
        behavior.subsonic_password.clone(),
      ],
      behavior.local_music_path.clone(),
    )
  }

  /// Updates the colour RGB entries when switching through the presets in themes
  pub fn sync_theme_color_settings(&mut self, theme: &crate::core::user_config::Theme) {
    let mappings: [(&str, crate::core::theme::Color); 16] = [
      ("theme.active", theme.active),
      ("theme.banner", theme.banner),
      ("theme.hint", theme.hint),
      ("theme.hovered", theme.hovered),
      ("theme.selected", theme.selected),
      ("theme.inactive", theme.inactive),
      ("theme.text", theme.text),
      ("theme.error_text", theme.error_text),
      ("theme.error_border", theme.error_border),
      ("theme.playbar_background", theme.playbar_background),
      ("theme.playbar_progress", theme.playbar_progress),
      ("theme.playbar_progress_text", theme.playbar_progress_text),
      ("theme.playbar_text", theme.playbar_text),
      ("theme.highlighted_lyrics", theme.highlighted_lyrics),
      ("theme.background", theme.background),
      ("theme.header", theme.header),
    ];
    for setting in &mut self.settings_items {
      if let Some((_, color)) = mappings.iter().find(|(id, _)| *id == setting.id) {
        setting.value = SettingValue::Color(color_to_string(*color));
      }
    }
  }

  /// Sync the Banner Gradient toggle to a newly selected preset's default
  /// (Terminal defaults to off so the banner follows the terminal palette).
  /// Custom keeps whatever the user chose.
  pub fn sync_banner_gradient_setting(&mut self, preset: crate::core::user_config::ThemePreset) {
    if preset == crate::core::user_config::ThemePreset::Custom {
      return;
    }
    if let Some(setting) = self
      .settings_items
      .iter_mut()
      .find(|s| s.id == "behavior.banner_gradient")
    {
      setting.value = SettingValue::Bool(preset.default_banner_gradient());
    }
  }
}

/// A text setting without its padding; empty means unset.
#[cfg(any(
  feature = "subsonic",
  feature = "local-files",
  feature = "youtube",
  feature = "soloist"
))]
fn trimmed(value: &str) -> Option<String> {
  Some(value.trim().to_string()).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::test_support::*;

  #[test]
  fn settings_rows_show_the_clamped_value_after_save() {
    let mut app = make_app_simple();
    app.view.settings_category = SettingsCategory::Behavior;
    app.settings_items = vec![
      setting("behavior.volume_increment", SettingValue::Number(500)),
      setting("behavior.seek_milliseconds", SettingValue::Number(-1)),
    ];
    app.view.settings_selected_index = 1;
    app.view.settings_scroll_offset.set(1);
    app.view.settings_unsaved_prompt_visible = true;
    app.view.settings_unsaved_prompt_save_selected = false;

    app.apply_settings_changes();
    app.settings_items[0].name = "Volume row".into();
    app.settings_items[0].description = "Keep this description".into();
    app.refresh_settings_items_from_config();

    assert_eq!(app.settings_items.len(), 2);
    assert_eq!(app.settings_items[0].id, "behavior.volume_increment");
    assert_eq!(app.settings_items[0].value, SettingValue::Number(100));
    assert_eq!(app.settings_items[1].id, "behavior.seek_milliseconds");
    assert_eq!(app.settings_items[1].value, SettingValue::Number(0));
    assert_eq!(app.settings_items[0].name, "Volume row");
    assert_eq!(app.settings_items[0].description, "Keep this description");
    assert_eq!(app.view.settings_selected_index, 1);
    assert_eq!(app.view.settings_scroll_offset.get(), 1);
    assert!(app.view.settings_unsaved_prompt_visible);
    assert!(!app.view.settings_unsaved_prompt_save_selected);
  }

  #[test]
  fn settings_rows_show_the_kept_icon_after_a_rejected_wide_icon() {
    let mut app = make_app_simple();
    app.view.settings_category = SettingsCategory::Icons;
    let kept = app.user_config.behavior.playing_icon.clone();
    app.settings_items = vec![setting(
      "behavior.playing_icon",
      SettingValue::String(">>".into()),
    )];

    app.apply_settings_changes();
    app.refresh_settings_items_from_config();

    assert_eq!(app.settings_items.len(), 1);
    assert_eq!(app.settings_items[0].value, SettingValue::String(kept));
    assert!(app
      .status_message()
      .is_some_and(|message| message.contains("one terminal cell")));
  }

  #[test]
  fn settings_rows_show_leaves_rows_without_a_match_alone() {
    let mut app = make_app_simple();
    app.view.settings_category = SettingsCategory::Icons;
    // The GUI saves one Behavior row even when the TUI has another category open.
    app.settings_items = vec![setting(
      "behavior.volume_increment",
      SettingValue::Number(500),
    )];

    app.apply_settings_changes();
    let row = app.settings_items[0].clone();
    app.refresh_settings_items_from_config();

    assert_eq!(app.user_config.behavior.volume_increment, 100);
    assert_eq!(app.settings_items, vec![row]);
  }

  #[test]
  fn saving_a_theme_preset_bumps_the_theme_revision_and_an_unrelated_save_does_not() {
    let mut app = make_app_simple();
    // A runtime color override can already match the next preset.
    app.user_config.theme = crate::core::user_config::ThemePreset::Dracula.to_theme();
    app.settings_items = vec![setting(
      "theme.preset",
      SettingValue::Preset("Dracula".into()),
    )];
    let rev = app.display_revisions().get(DisplayDomain::Theme);

    app.apply_settings_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Theme), rev + 1);

    app.settings_items = vec![setting(
      "behavior.seek_milliseconds",
      SettingValue::Number(5000),
    )];
    app.apply_settings_changes();
    assert_eq!(app.display_revisions().get(DisplayDomain::Theme), rev + 1);
  }

  #[test]
  fn artwork_background_settings_apply_and_the_intensity_stays_a_percentage() {
    use crate::core::user_config::ArtworkBackground;

    let mut app = make_app_simple();
    let mut apply = |id: &str, value: SettingValue| {
      app.settings_items = vec![setting(id, value)];
      app.apply_settings_changes();
      app.user_config.behavior.clone()
    };

    let still = SettingValue::Cycle("Static".to_string(), ArtworkBackground::options());
    assert_eq!(
      apply("behavior.artwork_background", still).artwork_background,
      ArtworkBackground::Static
    );
    for (typed, kept) in [(130, 100), (-5, 0), (45, 45)] {
      let behavior = apply(
        "behavior.artwork_background_intensity",
        SettingValue::Number(typed),
      );
      assert_eq!(behavior.artwork_background_intensity, kept);
    }
    assert!(
      apply(
        "behavior.artwork_background_audio",
        SettingValue::Bool(true)
      )
      .artwork_background_audio
    );
  }

  #[test]
  fn phone_appearance_choices_are_validated_and_can_be_retried_after_a_failed_save() {
    use crate::core::action::SettingInput;
    use crate::core::user_config::{ThemePreset, UserConfigPaths};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let mut app = make_app_simple();
    app.user_config.path_to_config = Some(UserConfigPaths {
      config_file_path: path.clone(),
    });
    let text = |value: &str| SettingInput::Text(value.to_string());

    assert!(!app.set_setting_for("behavior.mobile_look", text("terminal"), false));
    assert!(!app.set_setting_for("theme.preset", text("Dracula"), false));
    assert!(!app.set_setting_for("behavior.mobile_look", text("paper"), true));
    assert!(!app.set_setting_for("theme.preset", text("Terminal (ANSI)"), true));
    assert!(!app.set_setting_for("theme.preset", text("Custom"), true));
    assert!(app.api_error().is_empty());

    // A directory in place of config.yml makes the save fail on any platform.
    std::fs::create_dir(&path).unwrap();
    let original = (app.user_config.current_preset, app.user_config.theme);
    assert!(!app.set_setting_for("behavior.mobile_look", text("terminal"), true));
    assert!(!app.set_setting_for("theme.preset", text("Dracula"), true));
    assert!(!app.api_error().is_empty());
    assert_eq!(app.user_config.behavior.mobile_look, "glass");
    assert_eq!(
      (app.user_config.current_preset, app.user_config.theme),
      original
    );

    std::fs::remove_dir(&path).unwrap();
    app.clear_api_error();
    assert!(app.set_setting_for("behavior.mobile_look", text("terminal"), true));
    assert_eq!(app.user_config.behavior.mobile_look, "terminal");
    let rev = app.display_revisions().get(DisplayDomain::Theme);
    assert!(app.set_setting_for("theme.preset", text("Dracula"), true));
    assert_eq!(app.user_config.current_preset, ThemePreset::Dracula);
    assert_eq!(app.display_revisions().get(DisplayDomain::Theme), rev + 1);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("mobile_look: terminal"));
    assert!(saved.contains("preset: Dracula"));

    assert!(app.set_setting_for("theme.preset", text("Amber"), true));
    assert!(app.set_setting_for("behavior.mobile_look", text("glass"), true));
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("mobile_look"));
    assert!(saved.contains("preset: Amber"));
    assert_eq!(app.user_config.theme, ThemePreset::Amber.to_theme());
  }

  #[test]
  fn like_animation_frames_above_255_saves_as_255_not_zero() {
    let mut app = make_app_simple();
    app.settings_items = vec![setting(
      "behavior.like_animation_frames",
      SettingValue::Number(256),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.like_animation_frames, 255);

    app.settings_items = vec![setting(
      "behavior.like_animation_frames",
      SettingValue::Number(0),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.like_animation_frames, 1);
  }

  #[test]
  fn negative_seek_duration_saves_as_zero() {
    let mut app = make_app_simple();
    app.settings_items = vec![setting(
      "behavior.seek_milliseconds",
      SettingValue::Number(-1),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.seek_milliseconds, 0);
  }

  #[test]
  fn u16_settings_above_their_range_save_as_the_maximum() {
    let mut app = make_app_simple();
    app.settings_items = vec![
      setting("behavior.small_terminal_width", SettingValue::Number(65536)),
      setting("behavior.table_scroll_padding", SettingValue::Number(65536)),
    ];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.small_terminal_width, u16::MAX);
    assert_eq!(app.user_config.behavior.table_scroll_padding, u16::MAX);
  }

  #[test]
  fn saving_a_two_cell_playing_icon_keeps_the_default_and_reports_it() {
    let mut app = make_app_simple();
    app.settings_items = vec![setting(
      "behavior.playing_icon",
      SettingValue::String(">>".into()),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.playing_icon, "▶");
    assert!(app
      .status_message()
      .is_some_and(|message| message.contains("one terminal cell")));

    app.settings_items = vec![setting(
      "behavior.playing_icon",
      SettingValue::String(String::new()),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.playing_icon, "▶");
  }

  #[test]
  fn clearing_the_active_source_or_list_highlight_icon_keeps_the_current_icon() {
    let mut app = make_app_simple();
    for value in ["", "   "] {
      app.settings_items = vec![
        setting(
          "behavior.active_source_icon",
          SettingValue::String(value.into()),
        ),
        setting(
          "behavior.list_highlight_icon",
          SettingValue::String(value.into()),
        ),
      ];
      app.apply_settings_changes();
      assert_eq!(app.user_config.behavior.active_source_icon, "●");
      assert_eq!(app.user_config.behavior.list_highlight_icon, "▶");
    }

    app.settings_items = vec![
      setting(
        "behavior.active_source_icon",
        SettingValue::String("  ◆ ".into()),
      ),
      setting(
        "behavior.list_highlight_icon",
        SettingValue::String("  ◆ ".into()),
      ),
    ];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.active_source_icon, "◆");
    assert_eq!(app.user_config.behavior.list_highlight_icon, "◆");
  }

  #[test]
  fn a_padded_one_cell_icon_is_saved_trimmed() {
    let mut app = make_app_simple();
    app.settings_items = vec![setting(
      "behavior.playing_icon",
      SettingValue::String(" » ".into()),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.playing_icon, "»");
    assert_eq!(app.status_message(), None);
  }

  #[test]
  fn saving_a_one_cell_playing_icon_applies_it() {
    let mut app = make_app_simple();
    app.settings_items = vec![setting(
      "behavior.playing_icon",
      SettingValue::String("»".into()),
    )];
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.playing_icon, "»");
    assert_eq!(app.status_message(), None);
  }
}
