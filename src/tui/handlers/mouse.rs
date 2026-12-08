use super::{common_key_events, library, lyrics_view, playbar, playlist, settings};
use crate::core::action::{Action, NavTarget};
use crate::core::app::{
  ActiveBlock, App, RouteId, SearchResultBlock, SettingValue, SettingsCategory,
};
use crate::core::pane::Pane;
use crate::tui::event::Key;
use crate::tui::layout::{
  compute_main_layout, compute_pane_layout, fullscreen_view_layout, miniplayer_playbar_area,
  pane_close_mark, MainLayoutAreas,
};
use crate::tui::ui::player::{playbar_control_at, playbar_progress_line};
use crate::tui::ui::settings::{
  filtered_setting_indices, selected_setting_position, settings_layout,
};
use crate::tui::ui::tables::table_scroll_offset;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SETTINGS_UNSAVED_PROMPT_WIDTH: u16 = 58;
const SETTINGS_UNSAVED_PROMPT_HEIGHT: u16 = 9;

pub fn handler(mouse: MouseEvent, app: &mut App) {
  let current_route = app.get_current_route();
  let current_route_id = current_route.id.clone();
  let current_active_block = current_route.active_block;

  if current_active_block == ActiveBlock::Settings {
    handle_settings_screen_mouse(mouse, app);
    return;
  }

  if current_route_id == RouteId::LyricsView {
    let playbar_area = fullscreen_view_playbar_area(app);
    let over_playbar =
      playbar_area.is_some_and(|area| rect_contains(area, mouse.column, mouse.row));
    if !over_playbar {
      match mouse.kind {
        MouseEventKind::ScrollUp => {
          lyrics_view::scroll_by(app, -1);
          return;
        }
        MouseEventKind::ScrollDown => {
          lyrics_view::scroll_by(app, 1);
          return;
        }
        _ => {}
      }
    }
    handle_fullscreen_playbar_mouse(ActiveBlock::LyricsView, playbar_area, mouse, app);
    return;
  }

  if current_route_id == RouteId::CoverArtView {
    handle_fullscreen_playbar_mouse(
      ActiveBlock::CoverArtView,
      fullscreen_view_playbar_area(app),
      mouse,
      app,
    );
    return;
  }

  if current_route_id == RouteId::MiniPlayer {
    handle_fullscreen_playbar_mouse(
      ActiveBlock::MiniPlayer,
      miniplayer_view_playbar_area(app),
      mouse,
      app,
    );
    return;
  }

  if !is_main_layout_mouse_interactive(current_active_block) {
    return;
  }

  #[cfg(feature = "cover-art")]
  if mouse.kind == MouseEventKind::Moved {
    handle_hover_mouse(mouse, &current_route_id, app);
    return;
  }

  if handle_pane_mouse(mouse, app) {
    return;
  }

  let Some(areas) = main_layout_areas(app) else {
    return;
  };

  if let Some(input_area) = areas.input {
    if rect_contains(input_area, mouse.column, mouse.row) {
      handle_input_mouse(mouse, input_area, app);
      return;
    }
  }

  if let Some(help_area) = areas.help {
    if rect_contains(help_area, mouse.column, mouse.row) {
      handle_help_mouse(mouse, app);
      return;
    }
  }

  if let Some(settings_area) = areas.settings {
    if rect_contains(settings_area, mouse.column, mouse.row) {
      handle_settings_mouse(mouse, app);
      return;
    }
  }

  if rect_contains(areas.playbar, mouse.column, mouse.row) {
    handle_playbar_mouse(mouse, areas.playbar, Some(ActiveBlock::PlayBar), app);
    return;
  }

  if rect_contains(areas.library, mouse.column, mouse.row) {
    handle_library_mouse(mouse, areas.library, app);
    return;
  }

  if rect_contains(areas.playlists, mouse.column, mouse.row) {
    handle_playlist_mouse(mouse, areas.playlists, app);
    return;
  }

  if rect_contains(areas.content, mouse.column, mouse.row) {
    handle_content_table_mouse(mouse, areas.content, current_route_id, app);
  }
}

fn handle_library_mouse(mouse: MouseEvent, list_area: Rect, app: &mut App) {
  match mouse.kind {
    MouseEventKind::ScrollDown => {
      focus_library(app);
      library::select_next(app);
    }
    MouseEventKind::ScrollUp => {
      focus_library(app);
      library::select_previous(app);
    }
    MouseEventKind::Down(MouseButton::Left) => {
      focus_library(app);
      select_clicked_library_item(mouse.row, list_area, app);
    }
    _ => {}
  }
}

fn handle_playlist_mouse(mouse: MouseEvent, list_area: Rect, app: &mut App) {
  match mouse.kind {
    MouseEventKind::ScrollDown => {
      focus_playlists(app);
      playlist::select_next(app);
    }
    MouseEventKind::ScrollUp => {
      focus_playlists(app);
      playlist::select_previous(app);
    }
    MouseEventKind::Down(MouseButton::Left) => {
      focus_playlists(app);
      select_clicked_playlist(mouse.row, list_area, app);
    }
    _ => {}
  }
}

fn handle_content_table_mouse(
  mouse: MouseEvent,
  table_area: Rect,
  route_id: RouteId,
  app: &mut App,
) {
  let Some(active_block) = common_key_events::content_active_block_for_route(&route_id) else {
    return;
  };

  if !matches!(
    mouse.kind,
    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp | MouseEventKind::Down(MouseButton::Left)
  ) {
    return;
  }

  if route_id == RouteId::Search {
    handle_search_results_mouse(mouse, table_area, app);
    return;
  }

  let item_count = content_table_item_count(active_block, app);
  if item_count == 0 {
    return;
  }

  match mouse.kind {
    MouseEventKind::ScrollDown => {
      focus_content_table(active_block, app);
      super::handle_block_events(Key::Down, app);
    }
    MouseEventKind::ScrollUp => {
      focus_content_table(active_block, app);
      super::handle_block_events(Key::Up, app);
    }
    MouseEventKind::Down(MouseButton::Left) => {
      focus_content_table(active_block, app);
      select_clicked_content_table_item(active_block, mouse.row, table_area, item_count, app);
    }
    _ => {}
  }
}

#[cfg(feature = "cover-art")]
fn handle_hover_mouse(mouse: MouseEvent, route_id: &RouteId, app: &mut App) {
  use crate::core::app::BrowsePreviewItem;

  let Some(areas) = main_layout_areas(app) else {
    app.clear_hovered_preview_item();
    return;
  };
  app.clear_hovered_preview_item();

  if rect_contains(areas.library, mouse.column, mouse.row) {
    app.set_current_route_state(None, Some(ActiveBlock::Library));
    let item_count = app.library_rows().len();
    let selected_index = app.library_cursor();
    let Some(index) = list_item_index_from_click(
      areas.library,
      mouse.row,
      selected_index,
      Some(app.view.library_scroll_offset.get()),
      item_count,
    ) else {
      return;
    };
    library::select_row(app, index);
    return;
  }

  if rect_contains(areas.playlists, mouse.column, mouse.row) {
    app.set_current_route_state(None, Some(ActiveBlock::MyPlaylists));
    let item_count = playlist::total_display_count(app);
    let selected_index = app
      .view
      .selected_playlist_index
      .unwrap_or(0)
      .min(item_count.saturating_sub(1));
    let Some(index) = list_item_index_from_click(
      areas.playlists,
      mouse.row,
      selected_index,
      Some(app.view.playlist_scroll_offset.get()),
      item_count,
    ) else {
      return;
    };
    app.set_hovered_playlist_index(index);
    if let Some(playlist) = app.preview_playlist_at_index(index) {
      app.set_hovered_preview_item(
        route_id.clone(),
        ActiveBlock::MyPlaylists,
        BrowsePreviewItem::Playlist(playlist),
      );
    }
    return;
  }

  if !rect_contains(areas.content, mouse.column, mouse.row) {
    return;
  }

  if route_id == &RouteId::Search {
    app.set_current_route_state(None, Some(ActiveBlock::SearchResultBlock));
    if app.active_source == crate::core::source::Source::Radio {
      let block = SearchResultBlock::SongSearch;
      let item_count = search_result_row_count(&block, app);
      let selected_index = search_result_row_index(&block, app).min(item_count.saturating_sub(1));
      let Some(index) = list_item_index_from_click(
        areas.content,
        mouse.row,
        selected_index,
        Some(search_result_scroll_offset(&block, app)),
        item_count,
      ) else {
        return;
      };
      app.view.search_hovered_block = block;
      app.select_search_result_row(block, Some(index));
      if let Some(item) = app.search_preview_item_at_index(block, index) {
        app.set_hovered_preview_item(route_id.clone(), ActiveBlock::SearchResultBlock, item);
      }
      return;
    }
    for (block, panel_area) in crate::tui::ui::search::search_result_panel_areas(areas.content) {
      if !rect_contains(panel_area, mouse.column, mouse.row) {
        continue;
      }
      let item_count = search_result_row_count(&block, app);
      let selected_index = search_result_row_index(&block, app).min(item_count.saturating_sub(1));
      let Some(index) = list_item_index_from_click(
        panel_area,
        mouse.row,
        selected_index,
        Some(search_result_scroll_offset(&block, app)),
        item_count,
      ) else {
        return;
      };
      app.view.search_hovered_block = block;
      app.select_search_result_row(block, Some(index));
      if let Some(item) = app.search_preview_item_at_index(block, index) {
        app.set_hovered_preview_item(route_id.clone(), ActiveBlock::SearchResultBlock, item);
      }
      return;
    }
    return;
  }

  let Some(active_block) = common_key_events::content_active_block_for_route(route_id) else {
    return;
  };
  app.set_current_route_state(None, Some(active_block));
  let item_count = content_table_item_count(active_block, app);
  if item_count == 0 {
    return;
  }
  let selected_index =
    content_table_selected_index(active_block, app).min(item_count.saturating_sub(1));
  let anchored_offset = match active_block {
    ActiveBlock::TrackTable => Some(app.view.track_table_scroll_offset.get()),
    _ => None,
  };
  let Some(index) = table_item_index_from_click(
    areas.content,
    mouse.row,
    selected_index,
    anchored_offset,
    item_count,
  ) else {
    return;
  };
  set_content_table_selected_index(active_block, index, app);
  if let Some(track) = app.hover_preview_track_at_index(index) {
    app.set_hovered_preview_item(
      route_id.clone(),
      active_block,
      BrowsePreviewItem::Track(track),
    );
  }
}

fn search_result_row_count(block: &SearchResultBlock, app: &App) -> usize {
  let results = app.search_results();
  match block {
    SearchResultBlock::AlbumSearch => results
      .albums
      .as_ref()
      .map(|page| page.items.len())
      .unwrap_or(0),
    SearchResultBlock::SongSearch => results
      .tracks
      .as_ref()
      .map(|page| page.items.len())
      .unwrap_or(0),
    SearchResultBlock::ArtistSearch => results
      .artists
      .as_ref()
      .map(|page| page.items.len())
      .unwrap_or(0),
    SearchResultBlock::PlaylistSearch => results
      .playlists
      .as_ref()
      .map(|page| page.items.len())
      .unwrap_or(0),
    SearchResultBlock::ShowSearch => results
      .shows
      .as_ref()
      .map(|page| page.items.len())
      .unwrap_or(0),
    SearchResultBlock::Empty => 0,
  }
}

fn search_result_row_index(block: &SearchResultBlock, app: &App) -> usize {
  match block {
    SearchResultBlock::AlbumSearch => app.view.search_selected_album_index.unwrap_or(0),
    SearchResultBlock::SongSearch => app.view.search_selected_tracks_index.unwrap_or(0),
    SearchResultBlock::ArtistSearch => app.view.search_selected_artists_index.unwrap_or(0),
    SearchResultBlock::PlaylistSearch => app.view.search_selected_playlists_index.unwrap_or(0),
    SearchResultBlock::ShowSearch => app.view.search_selected_shows_index.unwrap_or(0),
    SearchResultBlock::Empty => 0,
  }
}

fn search_result_scroll_offset(block: &SearchResultBlock, app: &App) -> usize {
  match block {
    SearchResultBlock::AlbumSearch => app.view.search_albums_scroll_offset.get(),
    SearchResultBlock::SongSearch => app.view.search_tracks_scroll_offset.get(),
    SearchResultBlock::ArtistSearch => app.view.search_artists_scroll_offset.get(),
    SearchResultBlock::PlaylistSearch => app.view.search_playlists_scroll_offset.get(),
    SearchResultBlock::ShowSearch => app.view.search_shows_scroll_offset.get(),
    SearchResultBlock::Empty => 0,
  }
}

fn search_panel_at_point(
  content_area: Rect,
  column: u16,
  row: u16,
) -> Option<(SearchResultBlock, Rect)> {
  crate::tui::ui::search::search_result_panel_areas(content_area)
    .into_iter()
    .find(|(_, panel)| rect_contains(*panel, column, row))
}

fn next_search_result_index(current: usize, count: usize, down: bool) -> usize {
  if count == 0 {
    return 0;
  }
  if down {
    (current + 1) % count
  } else if current == 0 {
    count - 1
  } else {
    current - 1
  }
}

fn handle_search_results_mouse(mouse: MouseEvent, content_area: Rect, app: &mut App) {
  if !matches!(
    mouse.kind,
    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp | MouseEventKind::Down(MouseButton::Left)
  ) {
    return;
  }
  focus_content_table(ActiveBlock::SearchResultBlock, app);

  if app.active_source == crate::core::source::Source::Radio {
    let block = SearchResultBlock::SongSearch;
    let item_count = search_result_row_count(&block, app);
    match mouse.kind {
      MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
        let current = search_result_row_index(&block, app);
        let index = next_search_result_index(
          current,
          item_count,
          mouse.kind == MouseEventKind::ScrollDown,
        );
        app.select_search_result_row(block, (item_count > 0).then_some(index));
      }
      MouseEventKind::Down(MouseButton::Left) => {
        if item_count == 0 {
          return;
        }
        let current = search_result_row_index(&block, app).min(item_count - 1);
        let Some(index) = list_item_index_from_click(
          content_area,
          mouse.row,
          current,
          Some(search_result_scroll_offset(&block, app)),
          item_count,
        ) else {
          return;
        };
        let was_selected =
          app.view.search_selected_block == block && search_result_row_index(&block, app) == index;
        app.select_search_result_row(block, Some(index));
        if was_selected {
          super::search_results::handle_enter_event_on_selected_block(app);
        }
      }
      _ => {}
    }
    return;
  }

  let Some((block, panel_area)) = search_panel_at_point(content_area, mouse.column, mouse.row)
  else {
    return;
  };
  let item_count = search_result_row_count(&block, app);
  match mouse.kind {
    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
      let current = search_result_row_index(&block, app);
      let index = next_search_result_index(
        current,
        item_count,
        mouse.kind == MouseEventKind::ScrollDown,
      );
      app.select_search_result_row(block, (item_count > 0).then_some(index));
    }
    MouseEventKind::Down(MouseButton::Left) => {
      if item_count == 0 {
        return;
      }
      let current = search_result_row_index(&block, app).min(item_count - 1);
      let Some(index) = list_item_index_from_click(
        panel_area,
        mouse.row,
        current,
        Some(search_result_scroll_offset(&block, app)),
        item_count,
      ) else {
        return;
      };
      let was_selected =
        app.view.search_selected_block == block && search_result_row_index(&block, app) == index;
      app.select_search_result_row(block, Some(index));
      if was_selected {
        super::search_results::handle_enter_event_on_selected_block(app);
      }
    }
    _ => {}
  }
}

fn handle_input_mouse(mouse: MouseEvent, input_area: Rect, app: &mut App) {
  if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
    return;
  }

  if super::open_global_search(app) {
    set_input_cursor_from_column(input_area, mouse.column, app);
  }
}

fn handle_help_mouse(mouse: MouseEvent, app: &mut App) {
  if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
    super::help_menu::open(app);
  }
}

fn handle_settings_mouse(mouse: MouseEvent, app: &mut App) {
  if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
    app.apply(Action::Navigate(NavTarget::Settings));
  }
}

fn handle_fullscreen_playbar_mouse(
  focus_block: ActiveBlock,
  playbar_area: Option<Rect>,
  mouse: MouseEvent,
  app: &mut App,
) {
  let Some(playbar_area) = playbar_area else {
    return;
  };

  if rect_contains(playbar_area, mouse.column, mouse.row) {
    handle_playbar_mouse(mouse, playbar_area, Some(focus_block), app);
  }
}

/// Close marks, border drags and clicks in a detached pane; false leaves the event to `Main`.
fn handle_pane_mouse(mouse: MouseEvent, app: &mut App) -> bool {
  let Some(layout) = compute_pane_layout(app) else {
    app.view.dragged_pane_split = None;
    return false;
  };
  let (column, row) = (mouse.column, mouse.row);
  match mouse.kind {
    MouseEventKind::Drag(MouseButton::Left) => {
      if let Some(index) = app.view.dragged_pane_split {
        match layout.borders.iter().find(|border| border.index == index) {
          Some(border) => {
            let percent = border.percent_at(column, row);
            app.change_pane_layout(|tree| tree.set_split_percent(index, percent));
          }
          None => app.view.dragged_pane_split = None,
        }
        return true;
      }
    }
    MouseEventKind::Up(MouseButton::Left) => {
      if app.view.dragged_pane_split.take().is_some() {
        return true;
      }
    }
    MouseEventKind::Down(MouseButton::Left) => {
      app.view.dragged_pane_split = None;
      let closed = layout.panes.iter().find(|(pane, area)| {
        *pane != Pane::Main
          && pane_close_mark(*area).is_some_and(|mark| rect_contains(mark, column, row))
      });
      if let Some((pane, _)) = closed {
        let pane = *pane;
        app.change_pane_layout(|tree| tree.close(pane));
        return true;
      }
      if let Some(border) = layout
        .borders
        .iter()
        .find(|border| border.is_hit(column, row))
      {
        app.view.dragged_pane_split = Some(border.index);
        return true;
      }
    }
    _ => {}
  }

  let Some((pane, area)) = layout
    .panes
    .into_iter()
    .find(|(_, area)| rect_contains(*area, column, row))
  else {
    return false;
  };
  if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
    app.view.focused_pane = pane;
  }
  match pane {
    Pane::Main | Pane::NowPlaying => return false,
    Pane::Lyrics => match mouse.kind {
      MouseEventKind::ScrollUp => lyrics_view::scroll_by(app, -1),
      MouseEventKind::ScrollDown => lyrics_view::scroll_by(app, 1),
      _ => {}
    },
    Pane::MiniPlayer => handle_playbar_mouse(mouse, area, None, app),
    Pane::Visualizer | Pane::CoverArt | Pane::Queue => {}
  }
  true
}

fn handle_playbar_mouse(
  mouse: MouseEvent,
  playbar_area: Rect,
  focus_block: Option<ActiveBlock>,
  app: &mut App,
) {
  match mouse.kind {
    MouseEventKind::Down(MouseButton::Left) => {
      // Control buttons take precedence; they sit on a different row than the gauge.
      if let Some(control) = playbar_control_at(app, playbar_area, mouse.column, mouse.row) {
        focus_playbar(focus_block, app);
        playbar::handle_control(control, app);
        return;
      }

      // Otherwise, a click on the progress line seeks to that position (#157).
      if let Some(line) = playbar_progress_line(app, playbar_area) {
        if line.contains(mouse.column, mouse.row) {
          focus_playbar(focus_block, app);
          app.apply(Action::SeekTo(line.position_at(mouse.column)));
        }
      }
    }
    // Dragging along the progress row scrubs; the column is clamped into the line.
    MouseEventKind::Drag(MouseButton::Left) => {
      if let Some(line) = playbar_progress_line(app, playbar_area) {
        if line.on_row(mouse.row) {
          focus_playbar(focus_block, app);
          app.apply(Action::SeekTo(line.position_at(mouse.column)));
        }
      }
    }
    _ => {}
  }
}

fn handle_settings_screen_mouse(mouse: MouseEvent, app: &mut App) {
  if app.view.settings_unsaved_prompt_visible {
    handle_unsaved_settings_prompt_mouse(mouse, app);
    return;
  }

  let Some(areas) = settings_layout_areas(app) else {
    return;
  };

  if rect_contains(areas.tabs, mouse.column, mouse.row) {
    handle_settings_tabs_mouse(mouse, areas.tabs, app);
    return;
  }

  if rect_contains(areas.list, mouse.column, mouse.row) {
    handle_settings_list_mouse(mouse, areas.list, app);
  }
}

fn handle_unsaved_settings_prompt_mouse(mouse: MouseEvent, app: &mut App) {
  if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
    return;
  }

  let Some(areas) = settings_unsaved_prompt_areas(app) else {
    return;
  };

  if rect_contains(areas.yes, mouse.column, mouse.row) {
    settings::save_and_close(app);
    return;
  }

  if rect_contains(areas.no, mouse.column, mouse.row) {
    settings::close_settings(app);
  }
}

fn handle_settings_tabs_mouse(mouse: MouseEvent, tabs_area: Rect, app: &mut App) {
  match mouse.kind {
    MouseEventKind::ScrollDown => switch_settings_category_right(app),
    MouseEventKind::ScrollUp => switch_settings_category_left(app),
    MouseEventKind::Down(MouseButton::Left) => {
      if let Some(clicked_tab_index) =
        settings_tab_index_from_click(tabs_area, mouse.column, mouse.row, app.strings())
      {
        switch_settings_category_to(clicked_tab_index, app);
      }
    }
    _ => {}
  }
}

fn handle_settings_list_mouse(mouse: MouseEvent, list_area: Rect, app: &mut App) {
  // Reaching for the list ends the query. Without this the row activation
  // below would be spent confirming the filter instead of activating the row
  // the click landed on, and a scroll would be swallowed as an unhandled
  // filter-input key.
  if app.view.settings_filter_editing
    && matches!(
      mouse.kind,
      MouseEventKind::ScrollUp
        | MouseEventKind::ScrollDown
        | MouseEventKind::Down(MouseButton::Left)
    )
  {
    app.apply_settings_filter();
  }

  match mouse.kind {
    MouseEventKind::ScrollDown if !selected_setting_expects_key_capture(app) => {
      settings::step_list(app, true);
    }
    MouseEventKind::ScrollUp if !selected_setting_expects_key_capture(app) => {
      settings::step_list(app, false);
    }
    MouseEventKind::Down(MouseButton::Left) => {
      select_clicked_setting(mouse.row, list_area, app);
    }
    _ => {}
  }
}

fn selected_setting_expects_key_capture(app: &App) -> bool {
  app.view.settings_edit_mode
    && app
      .settings_items
      .get(app.view.settings_selected_index)
      .map(|setting| matches!(setting.value, SettingValue::Key(_)))
      .unwrap_or(false)
}

fn select_clicked_setting(mouse_row: u16, list_area: Rect, app: &mut App) {
  // Rows are drawn from the filtered view, so a click resolves to a position in
  // it before it means anything as an index into `settings_items`. Use the last
  // frame's offset because the selection can sit anywhere in the viewport.
  let visible = filtered_setting_indices(app);
  let selected_position = selected_setting_position(app).unwrap_or(0);
  let Some(clicked_row) = list_item_index_from_click(
    list_area,
    mouse_row,
    selected_position,
    Some(app.view.settings_scroll_offset.get()),
    visible.len(),
  ) else {
    return;
  };
  let clicked_index = visible[clicked_row];

  if app.view.settings_edit_mode {
    let clicked_selected_item = clicked_index == app.view.settings_selected_index;
    if clicked_selected_item {
      if selected_setting_expects_key_capture(app) {
        settings::cancel_edit(app);
      } else {
        settings::confirm_edit(app);
      }
    } else {
      app.view.settings_selected_index = clicked_index;
      app.view.settings_edit_mode = false;
      app.view.settings_edit_buffer.clear();
    }
    return;
  }

  let was_selected = app.view.settings_selected_index == clicked_index;
  app.view.settings_selected_index = clicked_index;
  if was_selected {
    settings::enter_edit_mode(app);
  }
}

fn switch_settings_category_left(app: &mut App) {
  let current_index = app.view.settings_category.index();
  let new_index = if current_index == 0 {
    SettingsCategory::all().len() - 1
  } else {
    current_index - 1
  };
  switch_settings_category_to(new_index, app);
}

fn switch_settings_category_right(app: &mut App) {
  let current_index = app.view.settings_category.index();
  let new_index = (current_index + 1) % SettingsCategory::all().len();
  switch_settings_category_to(new_index, app);
}

fn switch_settings_category_to(index: usize, app: &mut App) {
  let category = SettingsCategory::from_index(index);
  if app.view.settings_category != category || app.settings_items.is_empty() {
    app.view.settings_category = category;
    settings::reload_category(app);
  }

  if app.view.settings_edit_mode {
    app.view.settings_edit_mode = false;
    app.view.settings_edit_buffer.clear();
  }
}

fn is_main_layout_mouse_interactive(active_block: ActiveBlock) -> bool {
  !matches!(
    active_block,
    ActiveBlock::HelpMenu
      | ActiveBlock::Queue
      | ActiveBlock::Error
      | ActiveBlock::SelectDevice
      | ActiveBlock::Analysis
      | ActiveBlock::LyricsView
      | ActiveBlock::CoverArtView
      | ActiveBlock::MiniPlayer
      | ActiveBlock::AnnouncementPrompt
      | ActiveBlock::ExitPrompt
      | ActiveBlock::Settings
      | ActiveBlock::Dialog(_)
      | ActiveBlock::SortMenu
      | ActiveBlock::Party
      | ActiveBlock::RecapPrompt
      | ActiveBlock::CommunityPinPrompt
  )
}

fn focus_playlists(app: &mut App) {
  app.set_current_route_state(
    Some(ActiveBlock::MyPlaylists),
    Some(ActiveBlock::MyPlaylists),
  );
}

fn focus_library(app: &mut App) {
  app.set_current_route_state(Some(ActiveBlock::Library), Some(ActiveBlock::Library));
}

fn focus_content_table(active_block: ActiveBlock, app: &mut App) {
  app.set_current_route_state(Some(active_block), Some(active_block));
}

fn focus_playbar(block: Option<ActiveBlock>, app: &mut App) {
  let Some(block) = block else {
    return;
  };
  if block == ActiveBlock::PlayBar {
    common_key_events::remember_playbar_origin(app);
  }
  app.set_current_route_state(Some(block), Some(block));
}

fn set_input_cursor_from_column(input_area: Rect, mouse_column: u16, app: &mut App) {
  let inner_start = input_area.x.saturating_add(1);
  let target_col = mouse_column
    .saturating_sub(inner_start)
    .saturating_add(app.view.input_scroll_offset.get()) as usize;

  let mut width = 0usize;
  let mut idx = 0usize;
  for (i, ch) in app.view.input.iter().enumerate() {
    let ch_width = UnicodeWidthChar::width(*ch).unwrap_or(1);
    if width + ch_width > target_col {
      idx = i;
      break;
    }
    width += ch_width;
    idx = i + 1;
  }

  app.view.input_idx = idx;
  app.view.input_cursor_position = width as u16;
}

fn select_clicked_library_item(mouse_row: u16, list_area: Rect, app: &mut App) {
  let item_count = app.library_rows().len();
  let selected_index = app.library_cursor();

  let Some(clicked_index) = list_item_index_from_click(
    list_area,
    mouse_row,
    selected_index,
    Some(app.view.library_scroll_offset.get()),
    item_count,
  ) else {
    return;
  };

  let was_selected = selected_index == clicked_index;
  library::select_row(app, clicked_index);

  if was_selected {
    library::activate_selected(app);
  }
}

fn select_clicked_playlist(mouse_row: u16, list_area: Rect, app: &mut App) {
  // The rendered row count, including the leading "+ Add Playlist" row under
  // Spotify (and the trailing "+ New Playlist" row under YouTube).
  let item_count = playlist::total_display_count(app);
  if item_count == 0 {
    return;
  }

  let selected_index = app
    .view
    .selected_playlist_index
    .unwrap_or(0)
    .min(item_count.saturating_sub(1));

  let Some(clicked_index) = list_item_index_from_click(
    list_area,
    mouse_row,
    selected_index,
    Some(app.view.playlist_scroll_offset.get()),
    item_count,
  ) else {
    return;
  };

  let was_selected = app.view.selected_playlist_index == Some(clicked_index);
  app.view.selected_playlist_index = Some(clicked_index);

  // Open the selected item when clicking it again.
  if was_selected {
    #[cfg(feature = "cover-art")]
    {
      app.view.hovered_playlist_index = None;
    }
    playlist::activate_selected(app);
  }
}

fn select_clicked_content_table_item(
  active_block: ActiveBlock,
  mouse_row: u16,
  table_area: Rect,
  item_count: usize,
  app: &mut App,
) {
  let selected_index =
    content_table_selected_index(active_block, app).min(item_count.saturating_sub(1));

  // The track table anchors its view to a persisted scroll offset (the cursor
  // can sit anywhere in the window), so clicks must use that offset instead of
  // re-deriving one from the selection.
  let anchored_offset = match active_block {
    ActiveBlock::TrackTable => Some(app.view.track_table_scroll_offset.get()),
    _ => None,
  };

  let Some(clicked_index) = table_item_index_from_click(
    table_area,
    mouse_row,
    selected_index,
    anchored_offset,
    item_count,
  ) else {
    return;
  };

  let was_selected = content_table_selected_index(active_block, app) == clicked_index;
  set_content_table_selected_index(active_block, clicked_index, app);
  if was_selected {
    super::handle_block_events(Key::Enter, app);
  }
}

fn content_table_item_count(active_block: ActiveBlock, app: &App) -> usize {
  match active_block {
    ActiveBlock::AlbumList => app
      .library()
      .saved_albums
      .get_results(None)
      .map(|albums| albums.items.len())
      .unwrap_or(0),
    ActiveBlock::TrackTable => app.track_table.tracks.len(),
    ActiveBlock::AlbumTracks => match app.album_table_context {
      crate::core::app::AlbumTableContext::Full => app
        .selected_album_full
        .as_ref()
        .map(|album| album.album.tracks.len())
        .unwrap_or(0),
      crate::core::app::AlbumTableContext::Simplified => app
        .selected_album_simplified
        .as_ref()
        .map(|album| album.tracks.items.len())
        .unwrap_or(0),
    },
    ActiveBlock::RecentlyPlayed => app
      .recently_played
      .as_ref()
      .map(|recently_played| recently_played.items.len())
      .unwrap_or(0),
    ActiveBlock::Artists => app.artists.len(),
    ActiveBlock::Podcasts => app
      .library()
      .saved_shows
      .get_results(None)
      .map(|shows| shows.items.len())
      .unwrap_or(0),
    ActiveBlock::EpisodeTable => app
      .library()
      .show_episodes
      .get_results(None)
      .map(|episodes| episodes.items.len())
      .unwrap_or(0),
    ActiveBlock::SearchResultBlock
      if app.view.search_selected_block == SearchResultBlock::SongSearch =>
    {
      app
        .search_results()
        .tracks
        .as_ref()
        .map(|tracks| tracks.items.len())
        .unwrap_or(0)
    }
    _ => 0,
  }
}

fn content_table_selected_index(active_block: ActiveBlock, app: &App) -> usize {
  match active_block {
    ActiveBlock::AlbumList => app.view.album_list_index,
    ActiveBlock::TrackTable => app.view.track_table_index,
    ActiveBlock::AlbumTracks => match app.album_table_context {
      crate::core::app::AlbumTableContext::Full => app.view.saved_album_tracks_index,
      crate::core::app::AlbumTableContext::Simplified => app
        .selected_album_simplified
        .as_ref()
        .map(|album| album.selected_index)
        .unwrap_or(0),
    },
    ActiveBlock::RecentlyPlayed => app.view.recently_played_index,
    ActiveBlock::Artists => app.view.artists_list_index,
    ActiveBlock::Podcasts => app.view.shows_list_index,
    ActiveBlock::EpisodeTable => app.view.episode_list_index,
    ActiveBlock::SearchResultBlock
      if app.view.search_selected_block == SearchResultBlock::SongSearch =>
    {
      app.view.search_selected_tracks_index.unwrap_or(0)
    }
    _ => 0,
  }
}

fn set_content_table_selected_index(active_block: ActiveBlock, index: usize, app: &mut App) {
  match active_block {
    ActiveBlock::AlbumList => app.view.album_list_index = index,
    ActiveBlock::TrackTable => {
      app.forget_pending_row_selection();
      app.view.track_table_index = index;
    }
    ActiveBlock::AlbumTracks => match app.album_table_context {
      crate::core::app::AlbumTableContext::Full => app.view.saved_album_tracks_index = index,
      crate::core::app::AlbumTableContext::Simplified => {
        if let Some(album) = &mut app.selected_album_simplified {
          album.selected_index = index;
        }
      }
    },
    ActiveBlock::RecentlyPlayed => app.view.recently_played_index = index,
    ActiveBlock::Artists => {
      app.forget_pending_artist_selection();
      app.view.artists_list_index = index;
    }
    ActiveBlock::Podcasts => app.view.shows_list_index = index,
    ActiveBlock::EpisodeTable => app.view.episode_list_index = index,
    ActiveBlock::SearchResultBlock
      if app.view.search_selected_block == SearchResultBlock::SongSearch =>
    {
      app.view.search_selected_tracks_index = Some(index);
    }
    _ => {}
  }
}

fn list_item_index_from_click(
  list_area: Rect,
  mouse_row: u16,
  selected_index: usize,
  anchored_offset: Option<usize>,
  item_count: usize,
) -> Option<usize> {
  if item_count == 0 || list_area.height <= 2 {
    return None;
  }

  let viewport_height = list_area.height.saturating_sub(2) as usize;
  if viewport_height == 0 {
    return None;
  }

  let inner_top = list_area.y.saturating_add(1);
  let inner_bottom_exclusive = list_area
    .y
    .saturating_add(list_area.height)
    .saturating_sub(1);

  if mouse_row < inner_top || mouse_row >= inner_bottom_exclusive {
    return None;
  }

  let offset = anchored_offset.unwrap_or_else(|| {
    selected_index
      .saturating_add(1)
      .saturating_sub(viewport_height)
  });
  let row_index = (mouse_row - inner_top) as usize;
  let clicked_index = offset + row_index;

  (clicked_index < item_count).then_some(clicked_index)
}

fn table_item_index_from_click(
  table_area: Rect,
  mouse_row: u16,
  selected_index: usize,
  anchored_offset: Option<usize>,
  item_count: usize,
) -> Option<usize> {
  if item_count == 0 || table_area.height <= 5 {
    return None;
  }

  let visible_rows = table_area.height.saturating_sub(5) as usize;
  if visible_rows == 0 {
    return None;
  }

  let first_data_row = table_area.y.saturating_add(2);
  let last_data_row_exclusive = first_data_row.saturating_add(visible_rows as u16);
  if mouse_row < first_data_row || mouse_row >= last_data_row_exclusive {
    return None;
  }

  let offset = anchored_offset.unwrap_or_else(|| table_scroll_offset(selected_index, visible_rows));

  let row_index = (mouse_row - first_data_row) as usize;
  if row_index >= visible_rows {
    return None;
  }
  let clicked_index = offset + row_index;
  (clicked_index < item_count).then_some(clicked_index)
}

fn settings_tab_index_from_click(
  tabs_area: Rect,
  mouse_column: u16,
  mouse_row: u16,
  strings: &crate::core::i18n::Strings,
) -> Option<usize> {
  if tabs_area.width <= 2 || tabs_area.height <= 2 {
    return None;
  }

  // `Tabs` renders a single row in the block's inner area.
  let tab_row = tabs_area.y.saturating_add(1);
  if mouse_row != tab_row {
    return None;
  }

  let inner_left = tabs_area.x.saturating_add(1);
  let inner_width = tabs_area.width.saturating_sub(2);
  if inner_width == 0 {
    return None;
  }

  if mouse_column < inner_left {
    return None;
  }

  let relative_column = (mouse_column - inner_left) as usize;
  if relative_column >= inner_width as usize {
    return None;
  }

  // Match ratatui's default Tabs layout in `render_tabs`: left padding + title + right padding,
  // then divider between tabs.
  let left_padding_width = 1usize;
  let right_padding_width = 1usize;
  let divider_width = 1usize;

  let mut cursor = 0usize;
  let categories = SettingsCategory::all();
  for (index, category) in categories.iter().enumerate() {
    let tab_start = cursor;
    let tab_width =
      left_padding_width + category.localized_name(strings).width() + right_padding_width;
    let tab_end = tab_start.saturating_add(tab_width);

    if relative_column >= tab_start && relative_column < tab_end {
      return Some(index);
    }

    cursor = tab_end;
    let is_last_tab = index + 1 == categories.len();
    if !is_last_tab {
      let divider_end = cursor.saturating_add(divider_width);

      // Divider clicks still map to a nearby tab for a forgiving UX.
      if relative_column >= cursor && relative_column < divider_end {
        return Some(index);
      }

      cursor = divider_end;
    }

    if cursor >= inner_width as usize {
      break;
    }
  }

  None
}

struct SettingsLayoutAreas {
  tabs: Rect,
  list: Rect,
}

struct SettingsUnsavedPromptAreas {
  yes: Rect,
  no: Rect,
}

fn settings_layout_areas(app: &App) -> Option<SettingsLayoutAreas> {
  if app.view.size.width == 0 || app.view.size.height == 0 {
    return None;
  }

  let root = Rect::new(0, 0, app.view.size.width, app.view.size.height);
  let [tabs_area, list_area, _help_area] = settings_layout(root);

  Some(SettingsLayoutAreas {
    tabs: tabs_area,
    list: list_area,
  })
}

fn settings_unsaved_prompt_areas(app: &App) -> Option<SettingsUnsavedPromptAreas> {
  if app.view.size.width == 0 || app.view.size.height == 0 {
    return None;
  }

  let bounds = Rect::new(0, 0, app.view.size.width, app.view.size.height);
  let width = std::cmp::min(
    bounds.width.saturating_sub(4),
    SETTINGS_UNSAVED_PROMPT_WIDTH,
  );
  if width == 0 {
    return None;
  }

  let height = SETTINGS_UNSAVED_PROMPT_HEIGHT.min(bounds.height.saturating_sub(2).max(1));
  let left = bounds.x + bounds.width.saturating_sub(width) / 2;
  let top = bounds.y + bounds.height.saturating_sub(height) / 2;
  let rect = Rect::new(left, top, width, height);

  let [_message_area, buttons_area, _hint_area] = rect.layout(
    &Layout::vertical([
      Constraint::Min(2),
      Constraint::Length(3),
      Constraint::Length(1),
    ])
    .margin(1),
  );

  let [yes_area, no_area] = buttons_area.layout(
    &Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).horizontal_margin(3),
  );

  Some(SettingsUnsavedPromptAreas {
    yes: yes_area,
    no: no_area,
  })
}

fn fullscreen_view_playbar_area(app: &App) -> Option<Rect> {
  if app.view.size.width == 0 || app.view.size.height == 0 {
    return None;
  }

  let root = Rect::new(0, 0, app.view.size.width, app.view.size.height);
  let (_, playbar_area) = fullscreen_view_layout(&app.runtime_state, root);
  playbar_area
}

fn miniplayer_view_playbar_area(app: &App) -> Option<Rect> {
  if app.view.size.width == 0 || app.view.size.height == 0 {
    return None;
  }

  Some(miniplayer_playbar_area(Rect::new(
    0,
    0,
    app.view.size.width,
    app.view.size.height,
  )))
}

fn main_layout_areas(app: &App) -> Option<MainLayoutAreas> {
  let mut areas = compute_main_layout(app)?;
  areas.content = crate::tui::ui::split_browse_preview(app, areas.content).0;
  Some(areas)
}

fn rect_contains(rect: Rect, x: u16, y: u16) -> bool {
  let right = rect.x.saturating_add(rect.width);
  let bottom = rect.y.saturating_add(rect.height);
  x >= rect.x && x < right && y >= rect.y && y < bottom
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::{
    AlbumTableContext, PlaylistFolderItem, RouteId, SelectedAlbum, SettingValue, SettingsCategory,
    TrackTableContext,
  };
  use crate::core::geometry::Viewport;
  use crate::core::test_helpers::{app_with_playbar, full_track};
  use crate::tui::ui::player::PlaybarControl;
  use chrono::{Duration, Utc};
  use crossterm::event::{KeyModifiers, MouseEvent};
  use rspotify::model::context::{Actions, CurrentPlaybackContext};
  use rspotify::model::enums::{DeviceType, RepeatState};
  use rspotify::model::{
    AlbumId, AlbumType, CurrentlyPlayingType, DatePrecision, Device, FullAlbum, FullTrack, Page,
    PlayableItem, SavedAlbum, SimplifiedAlbum, SimplifiedArtist, SimplifiedTrack,
  };
  use std::collections::HashMap;

  fn mouse_event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
      kind,
      column,
      row,
      modifiers: KeyModifiers::NONE,
    }
  }

  fn with_playlist_items(app: &mut App) {
    // Keep these row-index assertions about real playlists; the community pin
    // is exercised in dedicated tests.
    app.user_config.behavior.pin_community_playlist = false;
    *app.playlist_folder_items_mut() = vec![
      PlaylistFolderItem::Playlist {
        index: 0,
        current_id: 0,
      },
      PlaylistFolderItem::Playlist {
        index: 1,
        current_id: 0,
      },
      PlaylistFolderItem::Playlist {
        index: 2,
        current_id: 0,
      },
    ];
  }

  #[allow(deprecated)]
  fn saved_album(index: usize) -> SavedAlbum {
    let id = format!("{index:0>22}");
    SavedAlbum {
      added_at: Utc::now(),
      album: FullAlbum {
        artists: vec![SimplifiedArtist {
          name: format!("Artist {index}"),
          ..Default::default()
        }],
        album_type: AlbumType::Album,
        available_markets: None,
        copyrights: vec![],
        external_ids: HashMap::new(),
        external_urls: HashMap::new(),
        genres: vec![],
        href: format!("https://example.com/albums/{id}"),
        id: AlbumId::from_id(&id).expect("valid album id").into_static(),
        images: vec![],
        name: format!("Album {index}"),
        popularity: 0,
        release_date: "2026-01-01".to_string(),
        release_date_precision: DatePrecision::Day,
        tracks: Page {
          href: format!("https://example.com/albums/{id}/tracks"),
          items: Vec::<SimplifiedTrack>::new(),
          limit: 0,
          next: None,
          offset: 0,
          previous: None,
          total: 0,
        },
        label: None,
      },
    }
  }

  fn with_saved_albums(app: &mut App, count: usize) {
    let page = Page {
      href: "https://example.com/me/albums".to_string(),
      items: (0..count).map(saved_album).collect(),
      limit: count as u32,
      next: None,
      offset: 0,
      previous: None,
      total: count as u32,
    };
    let domain_page = crate::infra::network::mapping::map_page(
      &page,
      crate::infra::network::mapping::saved_album_info,
    );
    app.library_mut().saved_albums.add_pages(domain_page);
  }

  fn open_settings(app: &mut App) {
    app.view.settings_category = SettingsCategory::Behavior;
    app.load_settings_for_category();
    app.push_navigation_stack(RouteId::Settings, ActiveBlock::Settings);
  }

  /// Settings, sized for the mouse tests, with `query` typed into the row
  /// filter through the real key path and the input still open.
  fn filtered_settings_app(query: &str) -> App {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);

    crate::tui::handlers::handle_app(app.user_config.keys.search, &mut app);
    for character in query.chars() {
      crate::tui::handlers::handle_app(Key::Char(character), &mut app);
    }
    app
  }

  #[allow(deprecated)]
  fn with_playbar_context(app: &mut App) {
    let item = PlayableItem::Track(FullTrack {
      album: SimplifiedAlbum {
        name: "Test Album".to_string(),
        ..Default::default()
      },
      artists: vec![SimplifiedArtist {
        name: "Test Artist".to_string(),
        ..Default::default()
      }],
      available_markets: Vec::new(),
      disc_number: 1,
      duration: Duration::milliseconds(180_000),
      explicit: false,
      external_ids: HashMap::new(),
      external_urls: HashMap::new(),
      href: None,
      id: None,
      is_local: false,
      is_playable: Some(true),
      linked_from: None,
      restrictions: None,
      name: "Test Track".to_string(),
      popularity: 50,
      preview_url: None,
      track_number: 1,
      r#type: rspotify::model::Type::Track,
    });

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
      item: Some(item),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    });
  }

  fn find_playbar_control_click(
    app: &App,
    playbar_area: Rect,
    target: PlaybarControl,
  ) -> (u16, u16) {
    let max_x = playbar_area.x.saturating_add(playbar_area.width);
    let max_y = playbar_area.y.saturating_add(playbar_area.height);

    for y in playbar_area.y..max_y {
      for x in playbar_area.x..max_x {
        if playbar_control_at(app, playbar_area, x, y) == Some(target) {
          return (x, y);
        }
      }
    }

    panic!("expected to find click point for {:?}", target);
  }

  fn find_non_control_playbar_click(app: &App, playbar_area: Rect) -> (u16, u16) {
    let max_x = playbar_area.x.saturating_add(playbar_area.width);
    let max_y = playbar_area.y.saturating_add(playbar_area.height);

    for y in playbar_area.y..max_y {
      for x in playbar_area.x..max_x {
        if playbar_control_at(app, playbar_area, x, y).is_none() {
          return (x, y);
        }
      }
    }

    panic!("expected to find non-control click point in playbar");
  }

  #[test]
  fn scroll_over_playlists_changes_selection() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playlist_items(&mut app);
    app.view.selected_playlist_index = Some(0);

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.playlists.x + 1;
    let y = areas.playlists.y + 1;

    handler(mouse_event(MouseEventKind::ScrollDown, x, y), &mut app);
    assert_eq!(app.view.selected_playlist_index, Some(1));

    handler(mouse_event(MouseEventKind::ScrollUp, x, y), &mut app);
    assert_eq!(app.view.selected_playlist_index, Some(0));

    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::MyPlaylists);
    assert_eq!(current_route.hovered_block, ActiveBlock::MyPlaylists);
  }

  #[test]
  fn click_search_input_focuses_input() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.view.input = "hello".chars().collect();
    app.view.input_idx = 0;
    app.view.input_cursor_position = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let input = areas.input.expect("input area");

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        input.x + 2,
        input.y + 1,
      ),
      &mut app,
    );

    let route = app.get_current_route();
    assert_eq!(route.active_block, ActiveBlock::Input);
    assert_eq!(route.hovered_block, ActiveBlock::Input);
  }

  #[test]
  fn click_settings_opens_settings_screen() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };

    let areas = main_layout_areas(&app).expect("layout areas");
    let settings = areas.settings.expect("settings area");

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        settings.x + 1,
        settings.y + 1,
      ),
      &mut app,
    );

    let route = app.get_current_route();
    assert_eq!(route.id, RouteId::Settings);
    assert_eq!(route.active_block, ActiveBlock::Settings);
    assert!(!app.settings_items.is_empty());
  }

  #[test]
  fn click_main_layout_playbar_control_triggers_action() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    app.set_current_route_state(Some(ActiveBlock::Home), Some(ActiveBlock::Home));
    with_playbar_context(&mut app);

    let areas = main_layout_areas(&app).expect("layout areas");
    let (x, y) = find_playbar_control_click(&app, areas.playbar, PlaybarControl::PlayPause);
    assert!(!app.is_loading);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(app.is_loading);
    let route = app.get_current_route();
    assert_eq!(route.active_block, ActiveBlock::PlayBar);
    assert_eq!(route.hovered_block, ActiveBlock::PlayBar);
    assert_eq!(
      app.view.last_playbar_origin,
      Some(crate::core::app::PlaybarOrigin {
        route: RouteId::Home,
        block: ActiveBlock::Home,
        was_focused: true,
      })
    );

    common_key_events::leave_playbar(&mut app);
    let route = app.get_current_route();
    assert_eq!(route.active_block, ActiveBlock::Home);
    assert_eq!(route.hovered_block, ActiveBlock::Home);
  }

  #[test]
  fn leaving_the_playbar_from_a_sidebar_uses_the_adjacent_panel() {
    for (position, origin, away, expected) in [
      (
        "top",
        ActiveBlock::MyPlaylists,
        Key::Down,
        ActiveBlock::Library,
      ),
      (
        "bottom",
        ActiveBlock::Library,
        Key::Up,
        ActiveBlock::MyPlaylists,
      ),
    ] {
      for was_focused in [false, true] {
        let mut app = app_with_playbar(position);
        let active = if was_focused {
          origin
        } else {
          ActiveBlock::Empty
        };
        app.set_current_route_state(Some(active), Some(origin));

        focus_playbar(Some(ActiveBlock::PlayBar), &mut app);
        playbar::handler(away, &mut app);

        let route = app.get_current_route();
        assert_eq!(
          route.active_block,
          if was_focused {
            expected
          } else {
            ActiveBlock::Empty
          }
        );
        assert_eq!(route.hovered_block, expected);
      }
    }
  }

  #[test]
  fn click_main_layout_playbar_progress_seeks() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app); // 180_000 ms track
    app.song_progress_ms = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let line = playbar_progress_line(&app, areas.playbar).expect("progress line");

    // A click a quarter of the way along the gauge seeks to ~25% of the track.
    let quarter_x = line.start + line.width / 4;
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), quarter_x, line.row),
      &mut app,
    );
    let after_quarter = app.song_progress_ms;
    assert!(
      (35_000..=60_000).contains(&after_quarter),
      "quarter click gave {after_quarter}"
    );

    // A click three quarters along seeks further into the track.
    let three_quarter_x = line.start + (line.width * 3) / 4;
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        three_quarter_x,
        line.row,
      ),
      &mut app,
    );
    assert!(
      (120_000..=150_000).contains(&app.song_progress_ms),
      "three-quarter click gave {}",
      app.song_progress_ms
    );
    assert!(app.song_progress_ms > after_quarter);

    assert_eq!(app.get_current_route().active_block, ActiveBlock::PlayBar);
  }

  #[test]
  fn click_playbar_time_label_does_not_seek() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);
    app.song_progress_ms = 12_345;

    let areas = main_layout_areas(&app).expect("layout areas");
    let line = playbar_progress_line(&app, areas.playbar).expect("progress line");

    // Clicking the time label (left of the gauge line) must not seek.
    let label_x = line.start - 2;
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), label_x, line.row),
      &mut app,
    );
    assert_eq!(app.song_progress_ms, 12_345);
  }

  #[test]
  fn drag_playbar_progress_seeks() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);
    app.song_progress_ms = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let line = playbar_progress_line(&app, areas.playbar).expect("progress line");

    let mid_x = line.start + line.width / 2;
    handler(
      mouse_event(MouseEventKind::Drag(MouseButton::Left), mid_x, line.row),
      &mut app,
    );
    assert!(
      (80_000..=100_000).contains(&app.song_progress_ms),
      "drag to midpoint gave {}",
      app.song_progress_ms
    );
  }

  // Non-circular geometry check: the seek tests above derive their click column
  // from `playbar_progress_line`, so a wrong `start`/`width` would cancel out. This
  // renders the real playbar and asserts the computed line start matches the column
  // where the actual gauge symbols begin in the rendered buffer.
  #[test]
  fn playbar_progress_line_start_matches_rendered_gauge() {
    use crate::tui::ui::player::draw_playbar;
    use ratatui::{backend::TestBackend, Terminal};

    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);
    app.song_progress_ms = 60_000; // 1/3 of the 180s track -> a partly-filled gauge

    let areas = main_layout_areas(&app).expect("layout areas");
    let line = playbar_progress_line(&app, areas.playbar).expect("progress line");

    let mut terminal = Terminal::new(TestBackend::new(160, 50)).unwrap();
    terminal
      .draw(|f| draw_playbar(f, &app, areas.playbar))
      .unwrap();
    let buffer = terminal.backend().buffer();

    // The LineGauge fills with the configured filled/unfilled symbols; neither
    // appears in the time label, so the first such cell on the progress row is
    // the true gauge start column. Parameterized on the config fields so an
    // overridden gauge glyph can't silently break the alignment guard.
    let filled = app.user_config.behavior.gauge_filled_icon.as_str();
    let unfilled = app.user_config.behavior.gauge_unfilled_icon.as_str();
    let rendered_start = (areas.playbar.x..areas.playbar.x + areas.playbar.width)
      .find(|&x| {
        matches!(
          buffer.cell((x, line.row)).map(|c| c.symbol()),
          Some(s) if s == filled || s == unfilled
        )
      })
      .expect("expected rendered gauge cells on the progress row");

    assert_eq!(
      rendered_start, line.start,
      "computed gauge start must match the rendered bar"
    );
  }

  #[test]
  fn click_lyrics_view_playbar_control_triggers_action() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::LyricsView, ActiveBlock::LyricsView);
    with_playbar_context(&mut app);

    let playbar_area = fullscreen_view_playbar_area(&app).expect("lyrics view playbar area");
    let (x, y) = find_playbar_control_click(&app, playbar_area, PlaybarControl::PlayPause);
    assert!(!app.is_loading);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(app.is_loading);
    let route = app.get_current_route();
    assert_eq!(route.id, RouteId::LyricsView);
    assert_eq!(route.active_block, ActiveBlock::LyricsView);
    assert_eq!(route.hovered_block, ActiveBlock::LyricsView);
  }

  #[test]
  fn click_miniplayer_control_triggers_action_and_keeps_miniplayer_focus() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::MiniPlayer, ActiveBlock::MiniPlayer);
    with_playbar_context(&mut app);

    let playbar_area =
      miniplayer_playbar_area(Rect::new(0, 0, app.view.size.width, app.view.size.height));
    let (x, y) = find_playbar_control_click(&app, playbar_area, PlaybarControl::PlayPause);
    assert!(!app.is_loading);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(app.is_loading);
    let route = app.get_current_route();
    assert_eq!(route.id, RouteId::MiniPlayer);
    assert_eq!(route.active_block, ActiveBlock::MiniPlayer);
    assert_eq!(route.hovered_block, ActiveBlock::MiniPlayer);
  }

  #[test]
  fn miniplayer_playbar_click_preserves_the_main_layout_origin() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.set_current_route_state(Some(ActiveBlock::Home), Some(ActiveBlock::Home));
    with_playbar_context(&mut app);

    let areas = main_layout_areas(&app).expect("layout areas");
    let (main_x, main_y) =
      find_playbar_control_click(&app, areas.playbar, PlaybarControl::PlayPause);
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), main_x, main_y),
      &mut app,
    );
    assert_eq!(
      app.view.last_playbar_origin,
      Some(crate::core::app::PlaybarOrigin {
        route: RouteId::Home,
        block: ActiveBlock::Home,
        was_focused: true,
      })
    );

    app.push_navigation_stack(RouteId::MiniPlayer, ActiveBlock::MiniPlayer);
    let miniplayer_area =
      miniplayer_playbar_area(Rect::new(0, 0, app.view.size.width, app.view.size.height));
    let (mini_x, mini_y) =
      find_playbar_control_click(&app, miniplayer_area, PlaybarControl::PlayPause);
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), mini_x, mini_y),
      &mut app,
    );

    app.pop_navigation_stack();
    common_key_events::leave_playbar(&mut app);

    let route = app.get_current_route();
    assert_eq!(route.id, RouteId::Home);
    assert_eq!(route.active_block, ActiveBlock::Home);
    assert_eq!(route.hovered_block, ActiveBlock::Home);
  }

  #[test]
  fn fullscreen_view_playbar_area_uses_runtime_state_height() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.runtime_state.playbar_height_rows = 8;

    let playbar_area = fullscreen_view_playbar_area(&app).expect("fullscreen playbar area");

    assert_eq!(playbar_area, Rect::new(0, 42, 160, 8));
  }

  #[test]
  fn fullscreen_view_playbar_area_is_hidden_when_height_is_zero() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.runtime_state.playbar_height_rows = 0;

    assert!(fullscreen_view_playbar_area(&app).is_none());
  }

  #[test]
  fn click_hidden_lyrics_view_playbar_area_does_nothing() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.runtime_state.playbar_height_rows = 0;
    app.push_navigation_stack(RouteId::LyricsView, ActiveBlock::LyricsView);
    with_playbar_context(&mut app);

    let (initial_route_id, initial_active_block, initial_hovered_block) = {
      let route = app.get_current_route();
      (route.id.clone(), route.active_block, route.hovered_block)
    };

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), 80, 49),
      &mut app,
    );

    assert!(!app.is_loading);
    let route = app.get_current_route();
    assert_eq!(route.id, initial_route_id);
    assert_eq!(route.active_block, initial_active_block);
    assert_eq!(route.hovered_block, initial_hovered_block);
  }

  #[test]
  fn resized_playbar_control_click_still_maps_correctly() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.runtime_state.playbar_height_rows = 8;
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);

    let areas = main_layout_areas(&app).expect("layout areas");
    assert_eq!(areas.playbar.height, 8);
    let (x, y) = find_playbar_control_click(&app, areas.playbar, PlaybarControl::PlayPause);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(app.is_loading);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::PlayBar);
  }

  #[test]
  fn smaller_resized_playbar_control_click_still_maps_correctly() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.runtime_state.playbar_height_rows = 3;
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);

    let areas = main_layout_areas(&app).expect("layout areas");
    assert_eq!(areas.playbar.height, 3);
    let (x, y) = find_playbar_control_click(&app, areas.playbar, PlaybarControl::PlayPause);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(app.is_loading);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::PlayBar);
  }

  #[test]
  fn click_playbar_outside_controls_does_nothing() {
    let mut app = App::default_connected();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playbar_context(&mut app);

    let areas = main_layout_areas(&app).expect("layout areas");
    let (x, y) = find_non_control_playbar_click(&app, areas.playbar);
    let initial_active = app.get_current_route().active_block;
    let initial_hovered = app.get_current_route().hovered_block;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert!(!app.is_loading);
    let route = app.get_current_route();
    assert_eq!(route.active_block, initial_active);
    assert_eq!(route.hovered_block, initial_hovered);
  }

  #[test]
  fn click_settings_tab_switches_category() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let inner_left = areas.tabs.x + 1;
    let left_padding = 1u16;
    let right_padding = 1u16;
    let divider = 1u16;
    let behavior_tab_width = left_padding
      + SettingsCategory::Behavior
        .localized_name(&crate::core::i18n::EN)
        .len() as u16
      + right_padding;
    let icons_tab_width = left_padding
      + SettingsCategory::Icons
        .localized_name(&crate::core::i18n::EN)
        .len() as u16
      + right_padding;
    let keybindings_tab_width = left_padding
      + SettingsCategory::Keybindings
        .localized_name(&crate::core::i18n::EN)
        .len() as u16
      + right_padding;
    let theme_title_start = inner_left
      + behavior_tab_width
      + divider
      + icons_tab_width
      + divider
      + keybindings_tab_width
      + divider
      + left_padding;
    let theme_tab_x = theme_title_start + 1;
    let tab_y = areas.tabs.y + 1;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), theme_tab_x, tab_y),
      &mut app,
    );

    assert_eq!(app.view.settings_category, SettingsCategory::Theme);
    assert_eq!(app.view.settings_selected_index, 0);
    assert!(!app.settings_items.is_empty());
  }

  #[test]
  fn chinese_settings_tabs_use_the_same_cell_width_for_drawing_and_clicks() {
    use crate::core::i18n::{ZH_HANS, ZH_HANT};
    for strings in [&ZH_HANS, &ZH_HANT] {
      let area = Rect::new(3, 2, 80, 3);
      let mut column = area.x + 1;
      for (index, category) in SettingsCategory::all().iter().enumerate() {
        let width = category.localized_name(strings).width() as u16 + 2;
        for x in column..column + width {
          assert_eq!(
            settings_tab_index_from_click(area, x, area.y + 1, strings),
            Some(index)
          );
        }
        column += width + 1;
      }
      assert_eq!(
        settings_tab_index_from_click(area, column, area.y + 1, strings),
        None
      );
    }
  }

  #[test]
  fn scroll_in_settings_list_changes_selected_item() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let x = areas.list.x + 2;
    let y = areas.list.y + 2;

    assert_eq!(app.view.settings_selected_index, 0);
    handler(mouse_event(MouseEventKind::ScrollDown, x, y), &mut app);
    assert_eq!(app.view.settings_selected_index, 1);

    handler(mouse_event(MouseEventKind::ScrollUp, x, y), &mut app);
    assert_eq!(app.view.settings_selected_index, 0);
  }

  #[test]
  fn clicking_selected_bool_setting_toggles_value() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);

    let bool_index = app
      .settings_items
      .iter()
      .position(|setting| matches!(setting.value, SettingValue::Bool(_)))
      .expect("expected a boolean setting");
    app.view.settings_selected_index = bool_index;

    let initial_value = app
      .settings_items
      .get(bool_index)
      .and_then(|setting| match setting.value {
        SettingValue::Bool(value) => Some(value),
        _ => None,
      })
      .expect("selected setting should be boolean");

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let drawn_row = filtered_setting_indices(&app)
      .iter()
      .position(|index| *index == bool_index)
      .expect("the boolean row is drawn");
    let y = areas.list.y + 1 + drawn_row as u16;
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), areas.list.x + 2, y),
      &mut app,
    );

    let updated_value = app
      .settings_items
      .get(bool_index)
      .and_then(|setting| match setting.value {
        SettingValue::Bool(value) => Some(value),
        _ => None,
      })
      .expect("selected setting should stay boolean");
    assert_ne!(updated_value, initial_value);
    assert!(!app.view.settings_edit_mode);
  }

  #[test]
  fn clicking_a_filtered_row_closes_the_filter_and_selects_the_row_that_was_drawn() {
    // No Enter: the filter input is still open when the click lands.
    let mut app = filtered_settings_app("sort");
    let visible = filtered_setting_indices(&app);
    assert!(visible.len() > 1, "expected several sort rows");

    // Second drawn row, which is not the second row of `settings_items`.
    let areas = settings_layout_areas(&app).expect("settings layout areas");
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        areas.list.x + 2,
        areas.list.y + 2,
      ),
      &mut app,
    );

    assert!(!app.view.settings_filter_editing);
    // Applying is not clearing: the rows stay filtered after the click.
    assert_eq!(app.view.settings_filter, "sort");
    assert_eq!(app.view.settings_selected_index, visible[1]);
    assert_ne!(visible[1], 1);
  }

  #[test]
  fn clicking_the_top_row_of_a_scrolled_settings_list_selects_the_row_that_was_drawn() {
    use crate::tui::ui::settings::draw_settings;
    use ratatui::{backend::TestBackend, Terminal};

    let mut app = App::default();
    app.view.size = Viewport {
      width: 100,
      height: 20,
    };
    open_settings(&mut app);
    let visible = filtered_setting_indices(&app);
    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let inner_height = (areas.list.height - 2) as usize;
    assert!(
      visible.len() > inner_height + 2,
      "the list must overflow its box to scroll"
    );

    let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
    app.view.settings_selected_index = *visible.last().unwrap();
    terminal.draw(|f| draw_settings(f, &app)).unwrap();
    crate::tui::handlers::handle_app(Key::Up, &mut app);
    crate::tui::handlers::handle_app(Key::Up, &mut app);
    terminal.draw(|f| draw_settings(f, &app)).unwrap();

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        areas.list.x + 2,
        areas.list.y + 1,
      ),
      &mut app,
    );

    assert_eq!(
      app.view.settings_selected_index,
      visible[app.view.settings_scroll_offset.get()]
    );
    assert!(!app.view.settings_edit_mode);
  }

  #[test]
  fn clicking_a_settings_row_before_the_list_scrolls_selects_the_row_under_the_pointer() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 100,
      height: 20,
    };
    open_settings(&mut app);
    let visible = filtered_setting_indices(&app);
    assert!(visible.len() > 2, "expected several Behavior rows");
    app.view.settings_selected_index = visible[0];

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        areas.list.x + 2,
        areas.list.y + 3,
      ),
      &mut app,
    );

    assert_eq!(app.view.settings_selected_index, visible[2]);
  }

  #[test]
  fn keybinding_capture_can_be_cancelled_with_mouse_click() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);
    app.view.settings_category = SettingsCategory::Keybindings;
    app.load_settings_for_category();
    app.view.settings_selected_index = 0;

    let original_value = app
      .settings_items
      .first()
      .and_then(|setting| match &setting.value {
        SettingValue::Key(value) => Some(value.clone()),
        _ => None,
      })
      .expect("first keybinding should be a key setting");

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let x = areas.list.x + 2;
    let y = areas.list.y + 1;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );
    assert!(app.view.settings_edit_mode);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    let current_value = app
      .settings_items
      .first()
      .and_then(|setting| match &setting.value {
        SettingValue::Key(value) => Some(value.clone()),
        _ => None,
      })
      .expect("first keybinding should still be a key setting");

    assert!(!app.view.settings_edit_mode);
    assert_eq!(current_value, original_value);
  }

  #[test]
  fn click_no_on_unsaved_prompt_discards_changes_and_exits() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);

    let bool_index = app
      .settings_items
      .iter()
      .position(|setting| matches!(setting.value, SettingValue::Bool(_)))
      .expect("expected a boolean setting");
    app.view.settings_selected_index = bool_index;
    crate::tui::handlers::handle_app(Key::Enter, &mut app);

    crate::tui::handlers::handle_app(Key::Esc, &mut app);
    assert!(app.view.settings_unsaved_prompt_visible);

    let prompt_areas = settings_unsaved_prompt_areas(&app).expect("unsaved prompt areas");
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        prompt_areas.no.x + 1,
        prompt_areas.no.y,
      ),
      &mut app,
    );

    assert!(!app.view.settings_unsaved_prompt_visible);
    assert_ne!(app.get_current_route().active_block, ActiveBlock::Settings);
  }

  #[test]
  fn click_in_playlist_selects_row() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playlist_items(&mut app);
    app.view.selected_playlist_index = Some(0);

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.playlists.x + 1;
    let y = areas.playlists.y + 2;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.view.selected_playlist_index, Some(1));
    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::MyPlaylists);
  }

  #[test]
  fn click_reaches_last_playlist_row() {
    // Rows: [+ Add Playlist, P0, P1, P2]. The last playlist (row 3) is only
    // reachable because the click count includes every rendered row.
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playlist_items(&mut app);
    app.view.selected_playlist_index = Some(0);

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.playlists.x + 1;
    let y = areas.playlists.y + 4; // title border + row index 3

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.view.selected_playlist_index, Some(3));
  }

  #[test]
  fn double_click_add_row_opens_create_form() {
    // Row 0 is "+ Add Playlist"; clicking an already-selected row opens it.
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    with_playlist_items(&mut app);
    app.view.selected_playlist_index = Some(0);

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.playlists.x + 1;
    let y = areas.playlists.y + 1; // title border + row index 0

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.get_current_route().id, RouteId::CreatePlaylist);
  }

  #[test]
  fn click_in_saved_albums_selects_row() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::AlbumList, ActiveBlock::AlbumList);
    with_saved_albums(&mut app, 3);
    app.view.album_list_index = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.content.x + 1;
    let y = areas.content.y + 3;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.view.album_list_index, 1);
    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::AlbumList);
  }

  #[test]
  fn click_in_song_table_first_highlights_second_plays() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.track_table.context = Some(TrackTableContext::RecommendedTracks);
    app.track_table.tracks = vec![
      crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ];
    app.view.track_table_index = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.content.x + 1;
    let y = areas.content.y + 3;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.view.track_table_index, 1);
    assert!(!app.is_loading);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );

    assert_eq!(app.view.track_table_index, 1);
    assert!(app.is_loading);
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn clicks_over_browse_preview_do_not_select_hidden_track_rows() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_track_table(
      vec![
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
      ],
      TrackTableContext::RecommendedTracks,
    );

    let full = compute_main_layout(&app).expect("layout areas");
    assert!(
      crate::tui::ui::search::browse_preview_height(&app, full.content) > 0,
      "the test viewport should reserve a preview"
    );
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        full.content.x + 1,
        full.content.y + full.content.height - 1,
      ),
      &mut app,
    );
    assert_eq!(app.view.track_table_index, 0);

    let visible = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        visible.content.x + 1,
        visible.content.y + 3,
      ),
      &mut app,
    );
    assert_eq!(app.view.track_table_index, 1);
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn moving_over_a_song_moves_selection_and_shows_it_in_the_preview() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_track_table(
      vec![
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
      ],
      TrackTableContext::RecommendedTracks,
    );
    app.note_mouse_input();

    let areas = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::Moved,
        areas.content.x + 1,
        areas.content.y + 3,
      ),
      &mut app,
    );

    assert_eq!(app.view.track_table_index, 1);
    assert_eq!(app.preview_track_name(), Some("Track 2".to_string()));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovering_a_song_works_while_the_sidebar_has_keyboard_focus() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_track_table(
      vec![
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
        crate::core::plugin_api::TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
      ],
      TrackTableContext::RecommendedTracks,
    );
    app.set_current_route_state(Some(ActiveBlock::MyPlaylists), None);
    app.note_mouse_input();

    let areas = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::Moved,
        areas.content.x + 1,
        areas.content.y + 3,
      ),
      &mut app,
    );

    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::MyPlaylists
    );
    assert_eq!(app.view.track_table_index, 1);
    assert_eq!(app.preview_track_name(), Some("Track 2".to_string()));
  }

  #[cfg(feature = "cover-art")]
  fn app_with_all_search_results() -> App {
    use crate::core::plugin_api::{AlbumInfo, ArtistInfo, ShowInfo};
    use crate::core::test_helpers::playlist_info;

    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.set_search_results(crate::core::app::SearchResult {
      albums: Some(crate::core::pagination::Paged {
        items: vec![AlbumInfo {
          name: "Search Album".to_string(),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      artists: Some(crate::core::pagination::Paged {
        items: vec![ArtistInfo {
          name: "Search Artist".to_string(),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      playlists: Some(crate::core::pagination::Paged {
        items: vec![playlist_info(
          "search-playlist",
          "Search Playlist",
          "Owner",
          false,
        )],
        total: 1,
        ..Default::default()
      }),
      shows: Some(crate::core::pagination::Paged {
        items: vec![ShowInfo {
          name: "Search Show".to_string(),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      tracks: Some(crate::core::pagination::Paged {
        items: vec![crate::core::plugin_api::TrackInfo::from(&full_track(
          "0000000000000000000001",
          "Search Song",
        ))],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.select_search_result_row(SearchResultBlock::Empty, None);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app
  }

  #[cfg(feature = "cover-art")]
  fn app_with_search_songs(selected_block: SearchResultBlock) -> App {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(crate::core::pagination::Paged {
        items: vec![
          crate::core::plugin_api::TrackInfo::from(&full_track(
            "0000000000000000000001",
            "Search Song 1",
          )),
          crate::core::plugin_api::TrackInfo::from(&full_track(
            "0000000000000000000002",
            "Search Song 2",
          )),
        ],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.select_search_result_row(selected_block, Some(0));
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovering_a_search_song_row_shows_it_in_the_preview() {
    let mut app = app_with_search_songs(SearchResultBlock::SongSearch);
    app.note_mouse_input();

    let areas = main_layout_areas(&app).expect("layout areas");
    let panel = crate::tui::ui::search::search_result_panel_areas(areas.content)
      .into_iter()
      .find(|(block, _)| *block == SearchResultBlock::SongSearch)
      .map(|(_, area)| area)
      .expect("song panel");
    handler(
      mouse_event(MouseEventKind::Moved, panel.x + 1, panel.y + 2),
      &mut app,
    );

    assert_eq!(app.view.search_selected_tracks_index, Some(1));
    assert_eq!(
      app.view.search_selected_block,
      SearchResultBlock::SongSearch
    );
    assert_eq!(app.view.search_hovered_block, SearchResultBlock::SongSearch);
    assert_eq!(app.preview_track_name(), Some("Search Song 2".to_string()));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovering_any_search_result_block_shows_that_item_in_the_preview() {
    let mut app = app_with_all_search_results();
    app.note_mouse_input();

    for (block, expected) in [
      (SearchResultBlock::SongSearch, "Search Song"),
      (SearchResultBlock::ArtistSearch, "Search Artist"),
      (SearchResultBlock::AlbumSearch, "Search Album"),
      (SearchResultBlock::PlaylistSearch, "Search Playlist"),
      (SearchResultBlock::ShowSearch, "Search Show"),
    ] {
      let areas = main_layout_areas(&app).expect("layout areas");
      let panel = crate::tui::ui::search::search_result_panel_areas(areas.content)
        .into_iter()
        .find(|(panel_block, _)| *panel_block == block)
        .map(|(_, area)| area)
        .expect("search panel");
      handler(
        mouse_event(MouseEventKind::Moved, panel.x + 1, panel.y + 1),
        &mut app,
      );
      assert_eq!(app.view.search_selected_block, block);
      assert_eq!(app.view.search_hovered_block, block);
      assert_eq!(
        app.preview_item().map(|item| item.title(app.strings())),
        Some(expected.to_string()),
        "hovering {block:?} should preview its row"
      );
    }
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn clicking_a_search_panel_selects_that_panels_row() {
    let mut app = app_with_all_search_results();
    let areas = main_layout_areas(&app).expect("layout areas");
    let panel = crate::tui::ui::search::search_result_panel_areas(areas.content)
      .into_iter()
      .find(|(block, _)| *block == SearchResultBlock::AlbumSearch)
      .map(|(_, area)| area)
      .expect("album panel");

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        panel.x + 1,
        panel.y + 1,
      ),
      &mut app,
    );

    assert_eq!(
      app.view.search_selected_block,
      SearchResultBlock::AlbumSearch
    );
    assert_eq!(app.view.search_selected_album_index, Some(0));
  }

  #[test]
  fn scrolling_and_clicking_radio_results_use_the_full_list() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.set_active_source(crate::core::source::Source::Radio);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(crate::core::pagination::Paged {
        items: vec![
          crate::core::plugin_api::TrackInfo::from(&full_track(
            "0000000000000000000001",
            "Station 1",
          )),
          crate::core::plugin_api::TrackInfo::from(&full_track(
            "0000000000000000000002",
            "Station 2",
          )),
        ],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app.view.search_selected_tracks_index = Some(0);

    let areas = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::ScrollDown,
        areas.content.x + 1,
        areas.content.y + 3,
      ),
      &mut app,
    );
    assert_eq!(app.view.search_selected_tracks_index, Some(1));

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        areas.content.x + 1,
        areas.content.y + 1,
      ),
      &mut app,
    );
    assert_eq!(app.view.search_selected_tracks_index, Some(0));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn playlist_preview_follows_the_pointer_until_it_leaves_for_the_playbar() {
    use crate::core::test_helpers::playlist_info;

    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Library);
    app.set_current_route_state(Some(ActiveBlock::Library), None);
    let mut playlist = playlist_info("road-trip", "Road Trip", "Alice", false);
    playlist.description = Some("Songs for the road".to_string());
    *app.all_playlists_mut() = vec![playlist];
    *app.playlist_folder_items_mut() = vec![PlaylistFolderItem::Playlist {
      index: 0,
      current_id: 0,
    }];
    app.note_mouse_input();

    let areas = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::Moved,
        areas.playlists.x + 1,
        areas.playlists.y + 3,
      ),
      &mut app,
    );

    assert_eq!(app.view.selected_playlist_index, None);
    assert_eq!(app.view.hovered_playlist_index, Some(2));
    assert_eq!(app.highlighted_playlist_index(), Some(2));
    assert_eq!(
      app.preview_item().map(|item| item.title(app.strings())),
      Some("Road Trip".to_string())
    );

    app.view.selected_playlist_index = Some(2);
    handler(
      mouse_event(
        MouseEventKind::Moved,
        areas.playbar.x + 1,
        areas.playbar.y + 1,
      ),
      &mut app,
    );

    assert_eq!(app.view.hovered_playlist_index, None);
    assert_eq!(app.highlighted_playlist_index(), Some(2));
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Library);
    assert!(app.preview_playlist().is_none());
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovering_a_library_row_moves_the_selection() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Library);
    app.note_mouse_input();

    let rows = app.library_rows();
    assert!(rows.len() > 1);
    let target_index = 1;
    let target = rows[target_index];

    let areas = main_layout_areas(&app).expect("layout areas");
    handler(
      mouse_event(
        MouseEventKind::Moved,
        areas.library.x + 1,
        areas.library.y + 1 + target_index as u16,
      ),
      &mut app,
    );

    assert_eq!(app.view.library_selected, target);
    assert_eq!(app.library_cursor(), target_index);
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn hovering_a_non_song_search_block_does_not_preview_a_song() {
    let mut app = app_with_search_songs(SearchResultBlock::AlbumSearch);
    app.note_mouse_input();

    assert_eq!(
      content_table_item_count(ActiveBlock::SearchResultBlock, &app),
      0
    );

    let areas = main_layout_areas(&app).expect("layout areas");
    let panel = crate::tui::ui::search::search_result_panel_areas(areas.content)
      .into_iter()
      .find(|(block, _)| *block == SearchResultBlock::AlbumSearch)
      .map(|(_, area)| area)
      .expect("album panel");
    handler(
      mouse_event(MouseEventKind::Moved, panel.x + 1, panel.y + 2),
      &mut app,
    );

    assert_eq!(app.view.search_selected_album_index, Some(0));
    assert!(app.preview_track_name().is_none());
  }

  #[test]
  fn scroll_over_saved_albums_changes_selection() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::AlbumList, ActiveBlock::AlbumList);
    with_saved_albums(&mut app, 3);
    app.view.album_list_index = 0;

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.content.x + 1;
    let y = areas.content.y + 2;

    handler(mouse_event(MouseEventKind::ScrollDown, x, y), &mut app);
    assert_eq!(app.view.album_list_index, 1);

    handler(mouse_event(MouseEventKind::ScrollUp, x, y), &mut app);
    assert_eq!(app.view.album_list_index, 0);

    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::AlbumList);
  }

  #[test]
  fn content_table_selection_helpers_cover_supported_blocks() {
    let mut app = App::default();
    app.view.album_list_index = 2;
    app.view.saved_album_tracks_index = 3;
    app.view.recently_played_index = 4;
    app.view.artists_list_index = 5;
    app.view.shows_list_index = 6;
    app.view.episode_list_index = 7;

    assert_eq!(
      content_table_selected_index(ActiveBlock::AlbumList, &app),
      2
    );
    assert_eq!(
      content_table_selected_index(ActiveBlock::AlbumTracks, &app),
      3
    );
    assert_eq!(
      content_table_selected_index(ActiveBlock::RecentlyPlayed, &app),
      4
    );
    assert_eq!(content_table_selected_index(ActiveBlock::Artists, &app), 5);
    assert_eq!(content_table_selected_index(ActiveBlock::Podcasts, &app), 6);
    assert_eq!(
      content_table_selected_index(ActiveBlock::EpisodeTable, &app),
      7
    );

    set_content_table_selected_index(ActiveBlock::AlbumList, 8, &mut app);
    set_content_table_selected_index(ActiveBlock::AlbumTracks, 9, &mut app);
    set_content_table_selected_index(ActiveBlock::RecentlyPlayed, 10, &mut app);
    set_content_table_selected_index(ActiveBlock::Artists, 11, &mut app);
    set_content_table_selected_index(ActiveBlock::Podcasts, 12, &mut app);
    set_content_table_selected_index(ActiveBlock::EpisodeTable, 13, &mut app);

    assert_eq!(app.view.album_list_index, 8);
    assert_eq!(app.view.saved_album_tracks_index, 9);
    assert_eq!(app.view.recently_played_index, 10);
    assert_eq!(app.view.artists_list_index, 11);
    assert_eq!(app.view.shows_list_index, 12);
    assert_eq!(app.view.episode_list_index, 13);
  }

  #[test]
  fn clicking_a_track_row_cancels_a_row_parked_for_a_loading_page() {
    let mut app = App::default();
    app.select_row_when_next_page_lands(10);

    set_content_table_selected_index(ActiveBlock::TrackTable, 1, &mut app);

    assert_eq!(app.view.track_table_index, 1);
    assert_eq!(app.pending_track_table_selection(), None);
  }

  #[test]
  fn content_table_selection_helpers_update_simplified_album_tracks() {
    let mut app = App::default();
    app.album_table_context = AlbumTableContext::Simplified;
    app.selected_album_simplified = Some(SelectedAlbum {
      album: crate::core::plugin_api::AlbumInfo {
        name: "Album".to_string(),
        ..Default::default()
      },
      tracks: crate::core::pagination::Paged::default(),
      selected_index: 1,
    });

    assert_eq!(
      content_table_selected_index(ActiveBlock::AlbumTracks, &app),
      1
    );

    set_content_table_selected_index(ActiveBlock::AlbumTracks, 2, &mut app);

    assert_eq!(
      app
        .selected_album_simplified
        .as_ref()
        .map(|album| album.selected_index),
      Some(2)
    );
  }

  #[test]
  fn click_outside_playlist_is_ignored() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    with_playlist_items(&mut app);
    app.view.selected_playlist_index = Some(1);

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), 0, 0),
      &mut app,
    );

    assert_eq!(app.view.selected_playlist_index, Some(1));
  }

  #[test]
  fn clicked_index_respects_list_scroll_offset() {
    let area = Rect::new(0, 0, 20, 8); // Inner height = 6 rows
    let selected_index = 8;
    let total_items = 20;

    // Derived fallback
    let first_visible = list_item_index_from_click(area, 1, selected_index, None, total_items);
    let second_visible = list_item_index_from_click(area, 2, selected_index, None, total_items);
    assert_eq!(first_visible, Some(3));
    assert_eq!(second_visible, Some(4));

    // Anchored offset
    let anchored_first = list_item_index_from_click(area, 1, selected_index, Some(5), total_items);
    assert_eq!(anchored_first, Some(5));
  }

  #[test]
  fn scroll_over_library_changes_selection() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    assert_eq!(app.library_cursor(), 0);

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.library.x + 1;
    let y = areas.library.y + 1;

    handler(mouse_event(MouseEventKind::ScrollDown, x, y), &mut app);
    assert_eq!(app.library_cursor(), 1);

    handler(mouse_event(MouseEventKind::ScrollUp, x, y), &mut app);
    assert_eq!(app.library_cursor(), 0);

    let current_route = app.get_current_route();
    assert_eq!(current_route.active_block, ActiveBlock::Library);
  }

  #[test]
  fn double_click_on_a_library_row_opens_its_section() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);
    let stats_index = app
      .library_rows()
      .iter()
      .position(|row| *row == crate::core::action::LibraryTarget::Stats)
      .expect("a Stats row");

    let areas = main_layout_areas(&app).expect("layout areas");
    let x = areas.library.x + 1;
    let y = areas.library.y + 1 + stats_index as u16;

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );
    assert_eq!(app.library_cursor(), stats_index);
    assert_eq!(
      app.get_current_route().id,
      RouteId::Home,
      "the first click only moves the highlight"
    );

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );
    assert_eq!(app.get_current_route().id, RouteId::Stats);
  }

  #[test]
  fn click_on_the_search_input_from_the_error_page_is_ignored() {
    // The error screen is not mouse-interactive, so the click never reaches `focus_global_search`.
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    app.handle_error(anyhow::anyhow!("boom"));
    let areas = main_layout_areas(&app).expect("layout areas");
    let input = areas.input.expect("input area");

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        input.x + 2,
        input.y + 1,
      ),
      &mut app,
    );

    let route = app.get_current_route();
    assert_eq!(route.id, RouteId::Error);
    assert_eq!(route.active_block, ActiveBlock::Error);
  }

  #[test]
  fn focus_global_search_dismisses_a_live_error_before_taking_focus() {
    let mut app = App::default();
    app.handle_error(anyhow::anyhow!("boom"));

    crate::tui::handlers::focus_global_search(&mut app);

    assert!(app.api_error().is_empty());
    let route = app.get_current_route();
    assert_ne!(route.id, RouteId::Error);
    assert_eq!(route.active_block, ActiveBlock::Input);
  }

  fn number_value(app: &App, index: usize) -> i64 {
    match app.settings_items.get(index).map(|setting| &setting.value) {
      Some(SettingValue::Number(value)) => *value,
      _ => panic!("expected a number setting"),
    }
  }

  #[test]
  fn scrolling_while_editing_a_number_setting_steps_its_value() {
    let mut app = App::default();
    app.view.size = Viewport {
      width: 160,
      height: 50,
    };
    open_settings(&mut app);
    let number_index = app
      .settings_items
      .iter()
      .position(|setting| matches!(setting.value, SettingValue::Number(_)))
      .expect("expected a number setting");
    app.view.settings_selected_index = number_index;
    let initial = number_value(&app, number_index);

    let areas = settings_layout_areas(&app).expect("settings layout areas");
    let x = areas.list.x + 2;
    let y = areas.list.y + 1 + number_index as u16;
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
      &mut app,
    );
    assert!(app.view.settings_edit_mode);

    handler(mouse_event(MouseEventKind::ScrollDown, x, y), &mut app);

    assert_eq!(number_value(&app, number_index), initial - 1);
    assert_eq!(app.view.settings_edit_buffer, (initial - 1).to_string());
    assert!(
      app.view.settings_edit_mode,
      "the wheel steps the value; it does not leave the edit"
    );
  }

  #[test]
  fn table_click_mapping_respects_table_offset() {
    let area = Rect::new(0, 0, 80, 12);
    let selected_index = 15;
    let item_count = 40;

    let first = table_item_index_from_click(area, 2, selected_index, None, item_count);
    let second = table_item_index_from_click(area, 3, selected_index, None, item_count);

    assert_eq!(first, Some(9));
    assert_eq!(second, Some(10));
  }

  #[test]
  fn table_click_mapping_uses_anchored_offset_when_present() {
    let area = Rect::new(0, 0, 80, 12);
    let item_count = 40;

    // Cursor sits mid-window (selection 12) while the view is anchored at
    // row 9; the first data row must map to the anchor, not the selection.
    let first = table_item_index_from_click(area, 2, 12, Some(9), item_count);
    let second = table_item_index_from_click(area, 3, 12, Some(9), item_count);

    assert_eq!(first, Some(9));
    assert_eq!(second, Some(10));
  }

  #[test]
  fn click_after_scrolling_back_up_resolves_correct_row() {
    use crate::core::source::Source;
    use crate::tui::ui::draw_user_block;
    use ratatui::{backend::TestBackend, Terminal};

    let mut app = App::default_connected();
    app.set_active_source(Source::Local);
    app.view.size = Viewport {
      width: 80,
      height: 20,
    };
    app.push_navigation_stack(RouteId::Home, ActiveBlock::Home);

    // Populate with 50 folders
    *app.local_playlists_mut() = (0..50)
      .map(|i| crate::core::plugin_api::PlaylistInfo {
        uri: format!("file:///music/folder_{i}"),
        name: format!("Folder {i}"),
        owner: "local".to_string(),
        track_count: 0,
        id: None,
        owner_id: None,
        collaborative: false,
        public: None,
        image_url: None,
        generated_name: None,
        description: None,
      })
      .collect();

    let areas = main_layout_areas(&app).expect("layout areas");
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();

    // Move selection down deep so the list scrolls down
    app.view.selected_playlist_index = Some(35);
    terminal
      .draw(|f| draw_user_block(f, &app, areas.sidebar))
      .unwrap();
    let scrolled_offset = app.view.playlist_scroll_offset.get();
    assert!(
      scrolled_offset > 0,
      "list must have scrolled down (got offset {scrolled_offset})"
    );

    // Move selection back UP (sticky scrolling retains the offset)
    app.view.selected_playlist_index = Some(scrolled_offset + 1);
    terminal
      .draw(|f| draw_user_block(f, &app, areas.sidebar))
      .unwrap();
    assert_eq!(
      app.view.playlist_scroll_offset.get(),
      scrolled_offset,
      "viewport offset must remain sticky when moving selection up"
    );

    // Click the first visible inner row in the playlists panel
    let click_x = areas.playlists.x + 1;
    let click_y = areas.playlists.y + 1;
    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), click_x, click_y),
      &mut app,
    );

    // The clicked row must resolve to the visible item at `scrolled_offset`,
    // NOT an offset re-derived from the selection!
    assert_eq!(
      app.view.selected_playlist_index,
      Some(scrolled_offset),
      "click must resolve to the visible row anchored by scroll offset"
    );
  }

  fn pane_rect(app: &App, pane: Pane) -> Rect {
    crate::tui::layout::pane_area(app, pane).unwrap()
  }

  #[test]
  fn a_click_in_a_detached_pane_focuses_it() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    let lyrics = pane_rect(&app, Pane::Lyrics);

    handler(
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        lyrics.x + 5,
        lyrics.y + 5,
      ),
      &mut app,
    );

    assert_eq!(app.view.focused_pane, Pane::Lyrics);
  }

  #[test]
  fn a_click_on_the_close_mark_closes_the_pane() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    let mark = pane_close_mark(pane_rect(&app, Pane::Visualizer)).unwrap();

    handler(
      mouse_event(MouseEventKind::Down(MouseButton::Left), mark.x + 1, mark.y),
      &mut app,
    );

    assert!(!app.pane_open(Pane::Visualizer));
    assert!(app.pane_open(Pane::Lyrics));
  }

  #[test]
  fn a_drag_on_a_split_border_resizes_the_split() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    let main = pane_rect(&app, Pane::Main);
    let border_column = main.x + main.width - 1;

    for event in [
      mouse_event(MouseEventKind::Down(MouseButton::Left), border_column, 20),
      mouse_event(MouseEventKind::Drag(MouseButton::Left), 79, 20),
      mouse_event(MouseEventKind::Up(MouseButton::Left), 79, 20),
    ] {
      handler(event, &mut app);
    }

    assert_eq!(pane_rect(&app, Pane::Main).width, 79);
    assert_eq!(app.view.dragged_pane_split, None);
  }

  #[test]
  fn a_click_away_from_a_border_ends_a_drag_that_lost_its_release() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    let main = pane_rect(&app, Pane::Main);
    let lyrics = pane_rect(&app, Pane::Lyrics);

    for event in [
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        main.x + main.width - 1,
        20,
      ),
      mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        lyrics.x + 5,
        lyrics.y + 5,
      ),
      mouse_event(MouseEventKind::Drag(MouseButton::Left), 79, 20),
    ] {
      handler(event, &mut app);
    }

    assert_eq!(pane_rect(&app, Pane::Main), main);
    assert_eq!(app.view.dragged_pane_split, None);
  }
}
