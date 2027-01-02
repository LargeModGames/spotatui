use crate::core::app::{ActiveBlock, App};
use crate::core::source::Source;
use ratatui::{
  layout::{Constraint, Layout, Rect},
  style::{Modifier, Style},
  text::{Line, Span},
  widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
  Frame,
};

use super::util::{get_color, main_highlight_state};
use crate::tui::theme::EmphasisExt;

pub fn draw_discover(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let current_route = app.get_current_route();
  let highlight_state = main_highlight_state(
    app,
    (
      current_route.active_block == ActiveBlock::Discover,
      current_route.hovered_block == ActiveBlock::Discover,
    ),
  );
  let theme = app.user_config.theme;
  let screens = app.strings().screens;
  let (loading, info_title) = match app.active_source {
    Source::YouTubeMusic => (screens.loading, screens.discover),
    _ => (screens.made_for_you_loading, screens.made_for_you),
  };

  let [list_area, info_area] = layout_chunk.layout(&Layout::vertical([
    Constraint::Min(8),
    Constraint::Length(6),
  ]));

  // Shelf titles are rows too, so the selected playlist sits below them.
  let mut items: Vec<ListItem> = Vec::new();
  let mut selected_row = None;
  let mut playlist_index = 0;
  for shelf in app.discover_shelves() {
    items.push(ListItem::new(Line::from(Span::styled(
      shelf.title.clone(),
      Style::default()
        .fg(theme.hint.into())
        .add_modifier(app.user_config.behavior.emphasis(Modifier::BOLD)),
    ))));
    for playlist in &shelf.playlists {
      if playlist_index == app.view.discover_selected_index {
        selected_row = Some(items.len());
      }
      items.push(ListItem::new(Line::from(Span::styled(
        format!("  {}", playlist.name),
        Style::default().fg(theme.text.into()),
      ))));
      playlist_index += 1;
    }
  }
  if items.is_empty() {
    let message = if app.discover_loading() {
      loading
    } else {
      app.strings().screens.discover_empty
    };
    items.push(ListItem::new(Span::styled(
      message,
      Style::default().fg(theme.inactive.into()),
    )));
  }

  let title = if app.discover_loading() {
    app.strings().screens.discover_loading_title
  } else {
    app.strings().screens.discover
  };
  let mut state = ListState::default();
  state.select(selected_row);
  let list = List::new(items)
    .block(
      Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(title, get_color(highlight_state, theme)))
        .border_style(get_color(highlight_state, theme)),
    )
    .highlight_style(
      get_color(highlight_state, theme)
        .add_modifier(app.user_config.behavior.emphasis(Modifier::BOLD)),
    )
    .highlight_symbol(Line::from("▶ ").style(get_color(highlight_state, theme)));
  f.render_stateful_widget(list, list_area, &mut state);

  let key = |text: &'static str| Span::styled(text, Style::default().fg(theme.hint.into()));
  let label = |text: &'static str| Span::styled(text, Style::default().fg(theme.text.into()));
  let mut info_lines = vec![Line::from(vec![
    key("Enter "),
    label(app.strings().screens.discover_open),
    key("   e "),
    label(app.strings().screens.discover_play),
    key("   w "),
    label(app.strings().screens.discover_save),
  ])];
  if let Some(description) = app
    .discover_playlist(app.view.discover_selected_index)
    .and_then(|playlist| playlist.description.as_deref())
  {
    info_lines.push(Line::from(""));
    info_lines.push(Line::from(Span::styled(
      description.to_string(),
      Style::default().fg(theme.inactive.into()),
    )));
  }
  let info = Paragraph::new(info_lines)
    .block(
      Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
          info_title,
          Style::default().fg(theme.inactive.into()),
        ))
        .border_style(Style::default().fg(theme.inactive.into())),
    )
    .wrap(Wrap { trim: true });
  f.render_widget(info, info_area);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::RouteId;
  use crate::core::test_helpers::discover_shelves;
  use ratatui::{backend::TestBackend, Terminal};

  fn rendered(app: &App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(50, 16)).unwrap();
    terminal.draw(|f| draw_discover(f, app, f.area())).unwrap();
    terminal
      .backend()
      .buffer()
      .content()
      .chunks(50)
      .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
      .collect::<Vec<_>>()
      .join("\n")
  }

  #[test]
  fn made_for_you_keeps_external_names_and_renders_at_narrow_cell_widths() {
    use crate::core::i18n::Language;
    let mut app = App::default();
    app.push_navigation_stack(RouteId::Discover, ActiveBlock::Discover);
    let mut shelves = discover_shelves();
    shelves[0].title = "中文栏目 {title}".to_string();
    shelves[0].playlists[0].name = "每日精选 {name}".to_string();
    shelves[0].playlists[0].description = Some("来自用户的说明 {description}".to_string());
    app.end_discover_fetch(Some(shelves));
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      for width in [1, 2, 24, 40, 80] {
        let mut terminal = Terminal::new(TestBackend::new(width, 18)).unwrap();
        terminal.draw(|f| draw_discover(f, &app, f.area())).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer.area.width, width);
        use unicode_width::UnicodeWidthStr;
        let mut text = String::new();
        for y in 0..buffer.area.height {
          let mut x = 0;
          while x < width {
            let symbol = buffer.cell((x, y)).unwrap().symbol();
            let cells = symbol.width().max(1) as u16;
            assert!(x + cells <= width, "a wide glyph must fit within the row");
            text.push_str(symbol);
            x += cells;
          }
          text.push('\n');
        }
        if width == 80 {
          assert!(text.contains("中文栏目 {title}"));
          assert!(text.contains("每日精选 {name}"));
          assert!(text.contains("来自用户的说明 {description}"));
          assert!(text.contains(app.strings().screens.made_for_you));
        }
      }
    }
  }

  #[test]
  fn the_home_of_youtube_music_is_not_made_for_you() {
    let (mut app, _rx) = crate::core::test_helpers::app_on_youtube_music(false);
    app.fetch_discover();
    assert!(app.discover_loading());
    let screen = rendered(&app);
    assert!(screen.contains("│Loading…"), "{screen}");
    assert!(!screen.contains("Made For You"), "{screen}");
  }

  #[test]
  fn shelves_draw_as_headers_with_the_selected_description_below() {
    let mut app = App::default();
    app.push_navigation_stack(RouteId::Discover, ActiveBlock::Discover);
    app.end_discover_fetch(Some(discover_shelves()));
    app.view.discover_selected_index = 2;

    let screen = rendered(&app);

    assert!(screen.contains("Daily"));
    assert!(screen.contains("New"));
    assert!(screen.contains("▶   Release Radar"));
    assert!(screen.contains("Release Radar for you"));
  }
}
