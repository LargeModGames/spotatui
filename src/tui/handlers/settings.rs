use crate::core::action::{Action, ActionOutcome};
use crate::core::app::{App, SettingValue, SettingsCategory};
use crate::core::user_config::key_to_config_string;
use crate::tui::event::Key;
use crate::tui::handlers::common_key_events::{
  down_event, left_event, on_down_press_handler, on_up_press_handler, right_event, up_event,
};
use crate::tui::handlers::filter_input::{self, FilterEdit};
pub(super) use crate::tui::ui::settings::BUTTON_KEY;
use crate::tui::ui::settings::{filtered_setting_indices, selected_setting_position};

fn selected_row_id(app: &App) -> Option<&str> {
  app
    .settings_items
    .get(app.view.settings_selected_index)
    .map(|setting| setting.id.as_str())
}

pub(super) fn selected_row_has_button(app: &App) -> bool {
  selected_row_id(app).is_some_and(|id| app.setting_button_label(id).is_some())
}

pub fn handler(key: Key, app: &mut App) {
  if app.view.settings_unsaved_prompt_visible {
    handle_unsaved_changes_prompt(key, app);
    return;
  }

  if app.view.settings_edit_mode {
    handle_edit_mode(key, app);
  } else if app.view.settings_filter_editing {
    handle_filter_input(key, app);
  } else {
    handle_navigation(key, app);
  }
}

fn handle_navigation(key: Key, app: &mut App) {
  match key {
    // Start filtering. Checked first so the binding wins even if the user has
    // pointed `search` at a key another arm below would claim.
    key if key == app.user_config.keys.search => app.begin_settings_filter(),

    // Category switching with left/right (only when not in edit mode)
    key if left_event(key, &app.user_config.keys) => switch_category_left(app),
    key if right_event(key, &app.user_config.keys) => switch_category_right(app),

    // Item selection with up/down
    key if down_event(key, &app.user_config.keys) => select_next_item(app),
    key if up_event(key, &app.user_config.keys) => select_previous_item(app),

    // Enter edit mode
    Key::Enter => enter_edit_mode(app),

    BUTTON_KEY => {
      if let Some(id) = selected_row_id(app).map(str::to_string) {
        app.apply(Action::PressSettingButton { id });
      }
    }

    // Save settings
    key if key == app.effective_save_settings_key() => {
      let _ = save_settings(app);
    }

    // An applied filter is dropped before Esc means "leave the screen", so a
    // narrowed list is never mistaken for the whole of it.
    Key::Esc if !app.view.settings_filter.is_empty() => app.clear_settings_filter(),

    // Exit settings
    Key::Esc => request_exit_settings(app),
    key if key == app.user_config.keys.back => {
      request_exit_settings(app);
    }
    _ => {}
  }
}

fn handle_filter_input(key: Key, app: &mut App) {
  match filter_input::apply(key, &mut app.view.settings_filter) {
    FilterEdit::Cancel => app.clear_settings_filter(),
    FilterEdit::Confirm => {
      if app.view.settings_filter.split_whitespace().next().is_none() {
        app.clear_settings_filter();
      } else {
        app.apply_settings_filter();
      }
    }
    FilterEdit::Changed => snap_selection_to_filter(app),
    FilterEdit::Ignored => {}
  }
}

/// Move the highlight onto the best remaining match. The ranking changes with
/// every keystroke, so a selection left where it was would drift off the list.
fn snap_selection_to_filter(app: &mut App) {
  app.view.settings_selected_index = filtered_setting_indices(app).first().copied().unwrap_or(0);
}

/// Rebuild the current category's rows and put the highlight back on a row the
/// filter still shows. The filter deliberately survives a category switch, so
/// one query can be walked across tabs.
pub(super) fn reload_category(app: &mut App) {
  app.load_settings_for_category();
  snap_selection_to_filter(app);
}

fn handle_unsaved_changes_prompt(key: Key, app: &mut App) {
  match key {
    Key::Char('y') | Key::Char('Y') => save_and_close(app),
    Key::Char('n') | Key::Char('N') => close_settings(app),
    // The prompt's own Esc only hides it: the staged edit survives, like the
    // hint line promises. N stays the discard key.
    Key::Esc => {
      app.view.settings_unsaved_prompt_visible = false;
      app.view.settings_unsaved_prompt_save_selected = true;
    }
    Key::Enter => {
      if app.view.settings_unsaved_prompt_save_selected {
        save_and_close(app);
      } else {
        close_settings(app);
      }
    }
    key if left_event(key, &app.user_config.keys) || right_event(key, &app.user_config.keys) => {
      app.view.settings_unsaved_prompt_save_selected =
        !app.view.settings_unsaved_prompt_save_selected;
    }
    key if key == app.user_config.keys.back => {
      close_settings(app);
    }
    _ => {}
  }
}

/// A failing save leaves the prompt up under the error frame.
pub(super) fn save_and_close(app: &mut App) {
  if save_settings(app) {
    close_settings(app);
  }
}

/// The wheel's Down/Up: an open non-key edit gets the step (a Number edit
/// walks its value), otherwise the highlight moves.
pub(super) fn step_list(app: &mut App, forward: bool) {
  if app.view.settings_edit_mode {
    handle_edit_mode(if forward { Key::Down } else { Key::Up }, app);
  } else {
    step_selection(app, forward);
  }
}

pub(super) fn cancel_edit(app: &mut App) {
  handle_edit_mode(Key::Esc, app);
}

pub(super) fn confirm_edit(app: &mut App) {
  handle_edit_mode(Key::Enter, app);
}

fn request_exit_settings(app: &mut App) {
  if app.has_unsaved_settings_changes() {
    app.view.settings_unsaved_prompt_visible = true;
    app.view.settings_unsaved_prompt_save_selected = true;
    app.view.settings_edit_mode = false;
    app.view.settings_edit_buffer.clear();
  } else {
    close_settings(app);
  }
}

pub(super) fn close_settings(app: &mut App) {
  app.view.settings_unsaved_prompt_visible = false;
  app.view.settings_unsaved_prompt_save_selected = true;
  app.view.settings_edit_mode = false;
  app.view.settings_edit_buffer.clear();
  app.clear_settings_filter();
  app.pop_navigation_stack();
}

fn handle_edit_mode(key: Key, app: &mut App) {
  if let Some(setting) = app.settings_items.get(app.view.settings_selected_index) {
    match &setting.value {
      SettingValue::Bool(_) => handle_bool_edit(key, app),
      SettingValue::Number(_) => handle_number_edit(key, app),
      SettingValue::Preset(_) => handle_preset_edit(key, app),
      SettingValue::Cycle(_, _) => {} // enter_edit_mode handles Cycle without entering edit mode
      SettingValue::Key(_) => handle_key_edit(key, app),
      SettingValue::String(_) | SettingValue::Color(_) | SettingValue::Secret(_) => {
        handle_string_edit(key, app)
      }
    }
  }
}

fn handle_bool_edit(key: Key, app: &mut App) {
  match key {
    Key::Enter | Key::Char(' ') => {
      // Toggle the boolean value
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        if let SettingValue::Bool(v) = setting.value {
          setting.value = SettingValue::Bool(!v);
        }
      }
      app.view.settings_edit_mode = false;
    }
    Key::Esc => {
      app.view.settings_edit_mode = false;
    }
    key if left_event(key, &app.user_config.keys) || right_event(key, &app.user_config.keys) => {
      // Toggle on left/right as well for better UX
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        if let SettingValue::Bool(v) = setting.value {
          setting.value = SettingValue::Bool(!v);
        }
      }
    }
    _ => {}
  }
}

fn handle_number_edit(key: Key, app: &mut App) {
  match key {
    Key::Enter => {
      // Parse and apply the edited number
      if let Ok(num) = app.view.settings_edit_buffer.parse::<i64>() {
        if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
          setting.value = SettingValue::Number(normalize_number_setting(&setting.id, num));
        }
      }
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    Key::Esc => {
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    Key::Char(c) if c.is_ascii_digit() || c == '-' => {
      app.view.settings_edit_buffer.push(c);
    }
    Key::Backspace => {
      app.view.settings_edit_buffer.pop();
    }
    key if up_event(key, &app.user_config.keys) => {
      // Increment value
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        if let SettingValue::Number(v) = setting.value {
          let new_val = normalize_number_setting(&setting.id, v.saturating_add(1));
          setting.value = SettingValue::Number(new_val);
          app.view.settings_edit_buffer = new_val.to_string();
        }
      }
    }
    key if down_event(key, &app.user_config.keys) => {
      // Decrement value
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        if let SettingValue::Number(v) = setting.value {
          let new_val = normalize_number_setting(&setting.id, v.saturating_sub(1));
          setting.value = SettingValue::Number(new_val);
          app.view.settings_edit_buffer = new_val.to_string();
        }
      }
    }
    _ => {}
  }
}

fn normalize_number_setting(id: &str, value: i64) -> i64 {
  #[cfg(feature = "cover-art")]
  if id == "behavior.cover_art_dither_pixel_scale" {
    return i64::from(crate::core::user_config::normalize_cover_art_dither_pixel_scale(value));
  }
  #[cfg(not(feature = "cover-art"))]
  let _ = id;
  value
}

fn handle_string_edit(key: Key, app: &mut App) {
  let strings = &app.strings().settings;
  match key {
    Key::Enter => {
      // Apply the edited string
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        let new_value = app.view.settings_edit_buffer.clone();

        #[cfg(feature = "self-update")]
        if let Some(error) = (setting.id == "behavior.auto_update_delay")
          .then(|| crate::core::user_config::parse_update_delay_secs(&new_value))
          .and_then(Result::err)
        {
          let detail = match new_value.trim().chars().last() {
            Some('d') => strings.delay_days,
            Some('h') => strings.delay_hours,
            Some('m') => strings.delay_minutes,
            Some('s') => strings.delay_seconds,
            _ => strings.delay_number,
          };
          app.handle_error_with_message(
            anyhow::anyhow!("Invalid delay format: {}", error),
            strings.invalid_delay(detail),
          );
          return;
        }

        if let Some(error) = (setting.id == "behavior.streaming_audio_cache_limit")
          .then(|| crate::core::user_config::parse_audio_cache_limit(&new_value))
          .and_then(Result::err)
        {
          app.handle_error_with_message(
            anyhow::anyhow!("Invalid audio cache limit: {error}"),
            strings.invalid_audio_cache_limit.to_string(),
          );
          return;
        }

        let automatic_dither = setting.id == "theme.cover_art_dither_color"
          && (new_value.trim().is_empty() || new_value.trim().eq_ignore_ascii_case("auto"));
        if matches!(setting.value, SettingValue::Color(_)) && !automatic_dither {
          if let Err(e) = crate::core::user_config::parse_theme_item(&new_value) {
            let detail = if let Some(error) = e.downcast_ref::<std::num::ParseIntError>() {
              match error.kind() {
                std::num::IntErrorKind::Empty => strings.color_empty.to_string(),
                std::num::IntErrorKind::InvalidDigit => strings.color_invalid_digit.to_string(),
                std::num::IntErrorKind::PosOverflow => strings.color_too_large.to_string(),
                std::num::IntErrorKind::NegOverflow => strings.color_too_small.to_string(),
                _ => e.to_string(),
              }
            } else {
              strings.color_unknown(&format!("{new_value:?}"))
            };
            app.handle_error_with_message(
              anyhow::anyhow!("Invalid color: {}", e),
              strings.invalid_color(&detail),
            );
            return;
          }
        }

        let is_color_edit = matches!(setting.value, SettingValue::Color(_))
          && setting.id != "theme.cover_art_dither_color";
        match &setting.value {
          SettingValue::String(_) => {
            setting.value = SettingValue::String(new_value);
          }
          SettingValue::Color(_) => {
            setting.value = SettingValue::Color(new_value);
          }
          // The field opens empty, so Enter without typing keeps the saved password.
          SettingValue::Secret(_) if !new_value.is_empty() => {
            setting.value = SettingValue::Secret(new_value);
          }
          _ => {}
        }
        // Editing an individual color switches the theme to Custom
        if is_color_edit {
          if let Some(preset_setting) = app
            .settings_items
            .iter_mut()
            .find(|s| s.id == "theme.preset")
          {
            if let SettingValue::Preset(name) = &mut preset_setting.value {
              *name = "Custom".to_string();
            }
          }
        }
      }
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    Key::Esc => {
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    Key::Char(c) => {
      app.view.settings_edit_buffer.push(c);
    }
    Key::Backspace => {
      app.view.settings_edit_buffer.pop();
    }
    _ => {}
  }
}

/// Check if a keybinding conflicts with another action
/// Return the English diagnostic name and localized display name on a conflict.
fn check_keybinding_conflict(
  app: &App,
  new_key: Key,
  current_setting_id: &str,
) -> Option<(String, String)> {
  // Iterate through all settings items
  for setting in &app.settings_items {
    // Skip if it's the same setting we're editing
    if setting.id == current_setting_id {
      continue;
    }

    // Only check keybinding settings
    if !setting.id.starts_with("keys.") {
      continue;
    }

    // Get the key value from this setting
    if let SettingValue::Key(key_string) = &setting.value {
      // Parse the key string to compare
      if let Ok(existing_key) = crate::core::user_config::parse_key_public(key_string.clone()) {
        // Check if keys match (case-sensitive comparison)
        if existing_key == new_key {
          // Resolve by stable id: a localized row name must never enter the log.
          let diagnostic_name = crate::core::i18n::settings::EN
            .row_text(&setting.id)
            .map_or(setting.name.as_str(), |(name, _)| name);
          let display_name = app
            .strings()
            .settings
            .row_text(&setting.id)
            .map_or(setting.name.as_str(), |(name, _)| name);
          return Some((diagnostic_name.to_string(), display_name.to_string()));
        }
      }
    }
  }

  None
}

fn handle_key_edit(key: Key, app: &mut App) {
  match key {
    // Escape cancels the key binding edit
    Key::Esc => {
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    // Ignore standalone modifier key presses (e.g. pressing Shift alone)
    Key::Unknown => {}
    // Any other key press is captured as the new keybinding
    _ => {
      // Check if this is a reserved key
      if let Err(e) = crate::core::user_config::check_reserved_keys_public(key) {
        // Show error but don't apply the reserved key
        let message = app
          .strings()
          .settings
          .reserved_key(&key_to_config_string(&key));
        app.handle_error_with_message(anyhow::anyhow!("{}", e), message);
        app.view.settings_edit_mode = false;
        app.view.settings_edit_buffer.clear();
        return;
      }

      // Check for keybinding conflicts
      if let Some(setting) = app.settings_items.get(app.view.settings_selected_index) {
        if let Some((diagnostic_name, conflict_name)) =
          check_keybinding_conflict(app, key, &setting.id)
        {
          // Show error and don't apply the conflicting key
          let key_display = key_to_config_string(&key);
          let message = app
            .strings()
            .settings
            .key_conflict(&key_display, &conflict_name);
          app.handle_error_with_message(
            anyhow::anyhow!(
              "Key {} is already assigned to {}",
              key_display,
              diagnostic_name
            ),
            message,
          );
          app.view.settings_edit_mode = false;
          app.view.settings_edit_buffer.clear();
          return;
        }
      }

      // Convert the key to string representation
      let key_string = key_to_config_string(&key);

      // Apply the new keybinding
      if let Some(setting) = app.settings_items.get_mut(app.view.settings_selected_index) {
        setting.value = SettingValue::Key(key_string);
      }

      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
  }
}

fn switch_category_left(app: &mut App) {
  let current_index = app.view.settings_category.index();
  let new_index = if current_index == 0 {
    SettingsCategory::all().len() - 1
  } else {
    current_index - 1
  };
  app.view.settings_category = SettingsCategory::from_index(new_index);
  reload_category(app);
}

fn switch_category_right(app: &mut App) {
  let current_index = app.view.settings_category.index();
  let new_index = (current_index + 1) % SettingsCategory::all().len();
  app.view.settings_category = SettingsCategory::from_index(new_index);
  reload_category(app);
}

/// Step the highlight through the rows the filter shows, in the order they are
/// drawn, wrapping at both ends.
fn step_selection(app: &mut App, forward: bool) {
  let visible = filtered_setting_indices(app);
  let position = selected_setting_position(app);
  let next = if forward {
    on_down_press_handler(&visible, position)
  } else {
    on_up_press_handler(&visible, position)
  };
  if let Some(index) = visible.get(next) {
    app.view.settings_selected_index = *index;
  }
}

fn select_next_item(app: &mut App) {
  step_selection(app, true);
}

fn select_previous_item(app: &mut App) {
  step_selection(app, false);
}

pub(super) fn enter_edit_mode(app: &mut App) {
  // A filter that matches nothing leaves no row under the highlight, so Enter
  // must not edit whatever index the selection happened to keep.
  if selected_setting_position(app).is_none() {
    return;
  }

  if let Some(setting) = app.settings_items.get(app.view.settings_selected_index) {
    // For booleans, toggle directly without entering edit mode
    if let SettingValue::Bool(v) = setting.value {
      // Need to get mutable reference
      if let Some(setting_mut) = app.settings_items.get_mut(app.view.settings_selected_index) {
        setting_mut.value = SettingValue::Bool(!v);
      }
      return;
    }

    // For presets, cycle to next preset directly
    if let SettingValue::Preset(ref preset_name) = setting.value {
      use crate::core::user_config::ThemePreset;
      let current = ThemePreset::from_name(preset_name);
      let next = current.next();
      if let Some(setting_mut) = app.settings_items.get_mut(app.view.settings_selected_index) {
        setting_mut.value = SettingValue::Preset(next.name().to_string());
      }
      let preview_theme = match next {
        ThemePreset::Custom => app.user_config.custom_theme,
        p => p.to_theme(),
      };
      app.sync_theme_color_settings(&preview_theme);
      app.sync_banner_gradient_setting(next);
      return;
    }

    // For cycle values, advance to next option directly
    if let SettingValue::Cycle(ref current, options) = setting.value {
      let next = cycle_next(current, options);
      if let Some(setting_mut) = app.settings_items.get_mut(app.view.settings_selected_index) {
        if let SettingValue::Cycle(ref mut cur, _) = setting_mut.value {
          *cur = next;
        }
      }
      return;
    }

    // For other types, enter edit mode
    app.view.settings_edit_mode = true;
    // Pre-populate the edit buffer with current value
    app.view.settings_edit_buffer = match &setting.value {
      SettingValue::Number(v) => v.to_string(),
      SettingValue::String(v) => v.clone(),
      SettingValue::Key(v) => v.clone(),
      SettingValue::Color(v) => v.clone(),
      _ => String::new(),
    };
  }
}

/// Returns the next option after `current` in `options`, wrapping around.
fn cycle_next(current: &str, options: &[&str]) -> String {
  let idx = options.iter().position(|o| *o == current).unwrap_or(0);
  options[(idx + 1) % options.len()].to_string()
}

fn handle_preset_edit(key: Key, app: &mut App) {
  use crate::core::user_config::ThemePreset;

  fn cycle(app: &mut App, forward: bool) {
    if let Some(setting) = app.settings_items.get(app.view.settings_selected_index) {
      if let SettingValue::Preset(ref preset_name) = setting.value {
        let current = ThemePreset::from_name(preset_name);
        let next = if forward {
          current.next()
        } else {
          current.prev()
        };
        if let Some(setting_mut) = app.settings_items.get_mut(app.view.settings_selected_index) {
          setting_mut.value = SettingValue::Preset(next.name().to_string());
        }
        // Update theme item values when cycling through presets so that
        // values can be previewed in real time
        let preview_theme = match next {
          ThemePreset::Custom => app.user_config.custom_theme,
          p => p.to_theme(),
        };
        app.sync_theme_color_settings(&preview_theme);
        app.sync_banner_gradient_setting(next);
      }
    }
  }

  match key {
    Key::Enter | Key::Char(' ') => {
      cycle(app, true);
      app.view.settings_edit_mode = false;
    }
    Key::Esc => {
      app.view.settings_edit_mode = false;
    }
    key if right_event(key, &app.user_config.keys) => cycle(app, true),
    key if left_event(key, &app.user_config.keys) => cycle(app, false),
    _ => {}
  }
}

fn save_settings(app: &mut App) -> bool {
  matches!(
    app.apply(Action::SaveSettings),
    ActionOutcome::SettingsSaved { saved: true }
  )
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::{ActiveBlock, RouteId};
  use crate::tui::handlers::handle_app;

  fn open_settings(app: &mut App) -> RouteId {
    let previous_route = app.get_current_route().id.clone();
    app.open_settings_screen();
    previous_route
  }

  /// Open the filter through the global key path, then type it, so the tests
  /// also cover the routing that keeps global bindings off the query.
  fn type_filter(app: &mut App, query: &str) {
    handle_app(app.user_config.keys.search, app);
    for character in query.chars() {
      handle_app(Key::Char(character), app);
    }
  }

  fn setting_index(app: &App, id: &str) -> usize {
    app
      .settings_items
      .iter()
      .position(|setting| setting.id == id)
      .unwrap_or_else(|| panic!("expected a {id} setting"))
  }

  #[cfg(feature = "streaming")]
  #[test]
  fn audio_cache_limit_edit_rejects_invalid_sizes_and_keeps_the_previous_value() {
    let mut app = App::default_connected();
    open_settings(&mut app);
    let index = setting_index(&app, "behavior.streaming_audio_cache_limit");
    app.view.settings_selected_index = index;

    handler(Key::Enter, &mut app);
    app.view.settings_edit_buffer = "1G".to_string();
    handler(Key::Enter, &mut app);
    assert_eq!(
      app.settings_items[index].value,
      SettingValue::String("1G".to_string())
    );
    app.apply_settings_changes();
    assert_eq!(app.user_config.behavior.streaming_audio_cache_limit, "1G");

    handler(Key::Enter, &mut app);
    app.view.settings_edit_buffer = "abc".to_string();
    handler(Key::Enter, &mut app);

    assert_eq!(app.get_current_route().id, RouteId::Error);
    assert_eq!(
      app.api_error(),
      app.strings().settings.invalid_audio_cache_limit
    );
    assert_eq!(
      app.settings_items[index].value,
      SettingValue::String("1G".to_string())
    );
    assert_eq!(app.user_config.behavior.streaming_audio_cache_limit, "1G");
    assert!(app.view.settings_edit_mode);
    assert_eq!(app.view.settings_edit_buffer, "abc");
  }

  #[cfg(feature = "soloist")]
  #[test]
  fn o_presses_the_selected_row_button_past_the_global_jump_key() {
    let mut app = App::default();
    assert_eq!(app.user_config.keys.jump_to_context, BUTTON_KEY);
    open_settings(&mut app);
    app.view.settings_selected_index = setting_index(&app, "behavior.soloist_path");

    handle_app(BUTTON_KEY, &mut app);

    assert_eq!(
      app
        .setting_button_label("behavior.soloist_path")
        .map(|(_, busy)| busy),
      Some(true)
    );
    assert_eq!(app.get_current_route().id, RouteId::Settings);
  }

  fn first_bool_setting_index(app: &App) -> usize {
    app
      .settings_items
      .iter()
      .position(|setting| matches!(setting.value, SettingValue::Bool(_)))
      .expect("expected a boolean setting")
  }

  #[test]
  fn key_conflicts_keep_english_diagnostics_and_localized_ui_names() {
    let mut config = crate::core::user_config::UserConfig::new();
    config.behavior.language = crate::core::i18n::Language::ZhHans;
    config.keys.help = Key::F5;
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, config, None);
    app.view.settings_category = SettingsCategory::Keybindings;
    open_settings(&mut app);
    app.view.settings_selected_index = setting_index(&app, "keys.search");
    assert_eq!(
      check_keybinding_conflict(&app, Key::F5, "keys.search"),
      Some(("Help".to_string(), "帮助".to_string()))
    );
    handle_key_edit(Key::F5, &mut app);
    assert_eq!(app.api_error(), "按键 f5 已分配给帮助");

    // The CLI override must use English even while staged rows still have Chinese names.
    app.use_english_messages();
    assert_eq!(
      check_keybinding_conflict(&app, Key::F5, "keys.search"),
      Some(("Help".to_string(), "Help".to_string()))
    );
    handle_key_edit(Key::F5, &mut app);
    assert_eq!(app.api_error(), "Key f5 is already assigned to Help");
  }

  #[test]
  fn capturing_a_key_already_bound_elsewhere_is_refused_after_a_reload() {
    let mut app = App::default();
    app.view.settings_category = SettingsCategory::Keybindings;
    open_settings(&mut app);

    app.view.settings_selected_index = setting_index(&app, "keys.help");
    handler(Key::Enter, &mut app);
    handler(Key::F5, &mut app);
    app.apply_settings_changes();
    reload_category(&mut app);

    let search = setting_index(&app, "keys.search");
    app.view.settings_selected_index = search;
    handler(Key::Enter, &mut app);
    handler(Key::F5, &mut app);

    assert_eq!(
      app.settings_items[search].value,
      SettingValue::Key("/".to_string())
    );
    assert!(
      app.api_error().contains("already assigned to Help"),
      "{}",
      app.api_error()
    );
  }

  #[test]
  fn binding_a_reserved_key_reports_it_by_its_config_name() {
    let mut app = App::default();
    app.view.settings_category = SettingsCategory::Keybindings;
    open_settings(&mut app);

    let help = setting_index(&app, "keys.help");
    app.view.settings_selected_index = help;
    handler(Key::Enter, &mut app);
    handler(Key::Char('H'), &mut app);

    assert!(
      app.api_error().contains("The key H is reserved"),
      "{}",
      app.api_error()
    );
    assert_eq!(
      app.settings_items[help].value,
      SettingValue::Key("?".to_string())
    );
  }

  #[test]
  fn cycling_preset_to_terminal_turns_banner_gradient_setting_off() {
    let mut app = App::default();
    app.view.settings_category = SettingsCategory::Theme;
    open_settings(&mut app);

    app.view.settings_selected_index = app
      .settings_items
      .iter()
      .position(|s| s.id == "theme.preset")
      .expect("expected the preset setting");

    fn banner_gradient(app: &App) -> bool {
      match &app
        .settings_items
        .iter()
        .find(|s| s.id == "behavior.banner_gradient")
        .expect("expected the banner gradient setting")
        .value
      {
        SettingValue::Bool(v) => *v,
        other => panic!("expected a bool setting, got {other:?}"),
      }
    }
    assert!(banner_gradient(&app));

    // Default (Cyan) -> Terminal (ANSI): gradient defaults off
    handler(Key::Enter, &mut app);
    assert!(!banner_gradient(&app));

    // Terminal (ANSI) -> Pookie Pink: gradient default restored
    handler(Key::Enter, &mut app);
    assert!(banner_gradient(&app));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn dither_color_edit_keeps_preset_and_auto_clears_override() {
    use crate::core::theme::Color;
    use crate::core::user_config::ThemePreset;
    let mut app = App::default();
    app.view.settings_category = SettingsCategory::Theme;
    open_settings(&mut app);
    app.view.settings_selected_index = setting_index(&app, "theme.cover_art_dither_color");
    handler(Key::Enter, &mut app);
    app.view.settings_edit_buffer = "1, 2, 3".to_string();
    handler(Key::Enter, &mut app);
    assert_eq!(
      app.settings_items[setting_index(&app, "theme.preset")].value,
      SettingValue::Preset(ThemePreset::Default.name().to_string())
    );
    app.apply_settings_changes();
    assert_eq!(app.user_config.current_preset, ThemePreset::Default);
    assert_eq!(
      app.user_config.cover_art_dither_color,
      Some(Color::Rgb(1, 2, 3))
    );
    app.view.settings_selected_index = setting_index(&app, "theme.cover_art_dither_color");
    handler(Key::Enter, &mut app);
    app.view.settings_edit_buffer = " AUTO ".to_string();
    handler(Key::Enter, &mut app);
    app.apply_settings_changes();
    assert_eq!(app.user_config.cover_art_dither_color, None);
  }

  #[test]
  fn an_unknown_color_name_is_refused_and_keeps_the_preset() {
    use crate::core::user_config::ThemePreset;

    for invalid in ["blue", "#1e1e2e", "255, 0", "1, 2, 3, 4", ""] {
      let mut app = App::default();
      app.view.settings_category = SettingsCategory::Theme;
      open_settings(&mut app);
      let hint = setting_index(&app, "theme.hint");
      let original = app.settings_items[hint].value.clone();
      app.view.settings_selected_index = hint;
      handler(Key::Enter, &mut app);
      app.view.settings_edit_buffer = invalid.into();
      handler(Key::Enter, &mut app);

      assert_eq!(app.settings_items[hint].value, original, "{invalid:?}");
      assert_eq!(
        app.settings_items[setting_index(&app, "theme.preset")].value,
        SettingValue::Preset(ThemePreset::Default.name().into())
      );
      assert_eq!(app.get_current_route().id, RouteId::Error);
      assert!(app.api_error().contains("Invalid color"));
    }
  }

  #[test]
  fn a_valid_color_edit_switches_to_custom_and_applies_the_color() {
    use crate::core::theme::Color;
    use crate::core::user_config::ThemePreset;

    let mut app = App::default();
    app.view.settings_category = SettingsCategory::Theme;
    open_settings(&mut app);
    app.view.settings_selected_index = setting_index(&app, "theme.hint");
    handler(Key::Enter, &mut app);
    app.view.settings_edit_buffer = "1, 2, 3".into();
    handler(Key::Enter, &mut app);
    app.apply_settings_changes();

    assert_eq!(app.user_config.current_preset, ThemePreset::Custom);
    assert_eq!(app.user_config.theme.hint, Color::Rgb(1, 2, 3));
    assert_eq!(app.get_current_route().id, RouteId::Settings);
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn browse_preview_and_dither_behavior_rows_apply_and_clamp_on_save() {
    let mut app = App::default();
    open_settings(&mut app);
    let visible = setting_index(&app, "behavior.show_song_selection_details");
    app.settings_items[visible].value = SettingValue::Bool(false);
    let fade = setting_index(&app, "behavior.fade_song_selection_cover_art");
    app.settings_items[fade].value = SettingValue::Bool(false);
    let enabled = setting_index(&app, "behavior.cover_art_dither");
    app.settings_items[enabled].value = SettingValue::Bool(true);
    let algorithm = setting_index(&app, "behavior.cover_art_dither_algorithm");
    app.settings_items[algorithm].value =
      SettingValue::Cycle("atkinson".into(), &["stucki", "bayer8x8", "atkinson"]);
    let scale = setting_index(&app, "behavior.cover_art_dither_pixel_scale");
    app.view.settings_selected_index = scale;
    app.settings_items[scale].value = SettingValue::Number(3);
    handle_number_edit(Key::Char('k'), &mut app);
    assert_eq!(app.settings_items[scale].value, SettingValue::Number(3));
    app.view.settings_edit_buffer = "4".to_string();
    handle_number_edit(Key::Enter, &mut app);
    assert_eq!(app.settings_items[scale].value, SettingValue::Number(3));
    app.settings_items[scale].value = SettingValue::Number(100);
    app.apply_settings_changes();
    assert!(!app.user_config.behavior.show_song_selection_details);
    assert!(!app.user_config.behavior.fade_song_selection_cover_art);
    assert!(app.user_config.behavior.cover_art_dither);
    assert_eq!(
      app.user_config.behavior.cover_art_dither_algorithm,
      "atkinson"
    );
    assert_eq!(app.user_config.behavior.cover_art_dither_pixel_scale, 3);
  }

  #[test]
  fn esc_without_changes_exits_settings_without_prompt() {
    let mut app = App::default();
    let previous_route = open_settings(&mut app);

    handler(Key::Esc, &mut app);

    assert_eq!(app.get_current_route().id, previous_route);
    assert!(!app.view.settings_unsaved_prompt_visible);
  }

  #[test]
  fn esc_with_changes_opens_unsaved_prompt() {
    let mut app = App::default();
    open_settings(&mut app);

    app.view.settings_selected_index = first_bool_setting_index(&app);
    handler(Key::Enter, &mut app);
    handler(Key::Esc, &mut app);

    assert!(app.view.settings_unsaved_prompt_visible);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Settings);
  }

  #[test]
  fn esc_on_the_unsaved_prompt_returns_to_settings_with_the_edit_kept() {
    let mut app = App::default();
    open_settings(&mut app);

    app.view.settings_selected_index = first_bool_setting_index(&app);
    handler(Key::Enter, &mut app);
    handler(Key::Esc, &mut app);
    assert!(app.view.settings_unsaved_prompt_visible);

    handler(Key::Esc, &mut app);

    assert!(!app.view.settings_unsaved_prompt_visible);
    assert_eq!(app.get_current_route().id, RouteId::Settings);
    assert!(app.has_unsaved_settings_changes());
  }

  #[test]
  fn n_dismisses_unsaved_prompt_and_discards_changes() {
    let mut app = App::default();
    let previous_route = open_settings(&mut app);

    app.view.settings_selected_index = first_bool_setting_index(&app);
    handler(Key::Enter, &mut app);
    handler(Key::Esc, &mut app);
    assert!(app.view.settings_unsaved_prompt_visible);

    handler(Key::Char('n'), &mut app);

    assert!(!app.view.settings_unsaved_prompt_visible);
    assert_eq!(app.get_current_route().id, previous_route);
  }

  #[test]
  fn the_search_key_opens_the_row_filter_and_captures_global_keys() {
    let mut app = App::default();
    open_settings(&mut app);

    // Left to the global bindings, `d` would open devices and `q` would quit.
    type_filter(&mut app, "dq");

    assert_eq!(app.get_current_route().id, RouteId::Settings);
    assert!(app.view.settings_filter_editing);
    assert_eq!(app.view.settings_filter, "dq");
  }

  #[test]
  fn the_filter_uses_the_configured_search_binding() {
    use crate::core::user_config::UserConfig;
    use std::sync::mpsc::channel;
    use std::time::SystemTime;

    let (tx, _rx) = channel();
    let mut config = UserConfig::new();
    config.keys.search = Key::Char('f');
    let mut app = App::new(tx, config, Some(SystemTime::now()));
    open_settings(&mut app);

    handle_app(Key::Char('f'), &mut app);

    assert!(app.view.settings_filter_editing);
    assert!(app.view.settings_filter.is_empty());
  }

  #[test]
  fn y_on_the_unsaved_prompt_keeps_the_screen_open_when_the_save_fails() {
    // No config path: the write fails and the error frame lands on top.
    let mut app = App::default();
    open_settings(&mut app);
    app.view.settings_unsaved_prompt_visible = true;

    handler(Key::Char('y'), &mut app);

    assert_eq!(app.get_current_route().id, RouteId::Error);
    assert!(app.view.settings_unsaved_prompt_visible);
  }

  #[test]
  fn selection_walks_only_the_rows_the_filter_left() {
    let mut app = App::default();
    open_settings(&mut app);
    type_filter(&mut app, "sort");
    handler(Key::Enter, &mut app);

    let visible = filtered_setting_indices(&app);
    assert!(visible.len() > 1, "expected several sort rows");
    assert_eq!(app.view.settings_selected_index, visible[0]);

    handler(Key::Down, &mut app);
    assert_eq!(app.view.settings_selected_index, visible[1]);

    handler(Key::Up, &mut app);
    assert_eq!(app.view.settings_selected_index, visible[0]);

    // Wrapping off the top lands on the last visible row, never a hidden one.
    handler(Key::Up, &mut app);
    assert_eq!(
      app.view.settings_selected_index,
      *visible.last().expect("visible rows")
    );
  }

  #[test]
  fn enter_edits_the_row_the_filter_selected() {
    let mut app = App::default();
    open_settings(&mut app);
    type_filter(&mut app, "loading indicator");
    handler(Key::Enter, &mut app);

    let index = setting_index(&app, "behavior.show_loading_indicator");
    assert_eq!(app.view.settings_selected_index, index);
    let before = app.settings_items[index].value.clone();

    handler(Key::Enter, &mut app);

    assert_ne!(app.settings_items[index].value, before);
  }

  #[test]
  fn a_filter_that_matches_nothing_leaves_no_row_to_edit() {
    let mut app = App::default();
    open_settings(&mut app);
    let before = app.settings_items.clone();

    type_filter(&mut app, "zzzzzzzz");
    assert!(filtered_setting_indices(&app).is_empty());

    handler(Key::Enter, &mut app); // applies the filter
    handler(Key::Enter, &mut app); // would toggle a row, if one were selected

    assert_eq!(app.settings_items, before);
  }

  #[test]
  fn the_filter_survives_a_category_switch() {
    let mut app = App::default();
    open_settings(&mut app);
    type_filter(&mut app, "icon");
    handler(Key::Enter, &mut app);

    handler(Key::Right, &mut app);

    assert_eq!(app.view.settings_category, SettingsCategory::Icons);
    assert_eq!(app.view.settings_filter, "icon");
    let visible = filtered_setting_indices(&app);
    assert!(!visible.is_empty());
    assert_eq!(app.view.settings_selected_index, visible[0]);
  }

  #[test]
  fn escape_drops_the_filter_before_it_leaves_the_screen() {
    let mut app = App::default();
    let previous_route = open_settings(&mut app);
    type_filter(&mut app, "volume");
    handler(Key::Enter, &mut app);
    assert_eq!(app.view.settings_filter, "volume");

    handler(Key::Esc, &mut app);
    assert!(app.view.settings_filter.is_empty());
    assert_eq!(app.get_current_route().id, RouteId::Settings);

    handler(Key::Esc, &mut app);
    assert_eq!(app.get_current_route().id, previous_route);

    // The back key leaves in one step and still drops the filter with it.
    open_settings(&mut app);
    type_filter(&mut app, "volume");
    handler(Key::Enter, &mut app);
    handler(app.user_config.keys.back, &mut app);
    assert_eq!(app.get_current_route().id, previous_route);
    assert!(app.view.settings_filter.is_empty());
  }
}
