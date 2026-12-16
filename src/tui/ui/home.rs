use crate::core::app::{ActiveBlock, App};
use crate::core::banner::BANNER;
use colorgrad::{self, Gradient};
use ratatui::{
  layout::{Constraint, Layout, Rect},
  style::{Color, Modifier, Style},
  text::{Line, Span, Text},
  widgets::{Block, BorderType, Borders, Paragraph, Wrap},
  Frame,
};
use std::sync::{Arc, Mutex, OnceLock};
use unicode_width::UnicodeWidthStr;

use super::util::get_color;
use crate::tui::theme::ThemeExt;

#[derive(Clone, PartialEq)]
struct ChangelogCacheKey {
  text: Color,
  hint: Color,
  inactive: Color,
  banner: Color,
  active: Color,
  changelog_width: u16,
  log_location: &'static str,
  report_bugs: &'static str,
}

impl ChangelogCacheKey {
  fn from_theme(
    theme: &crate::core::user_config::Theme,
    changelog_width: u16,
    strings: &crate::core::i18n::screens::ScreenStrings,
  ) -> Self {
    Self {
      text: theme.text.into(),
      hint: theme.hint.into(),
      inactive: theme.inactive.into(),
      banner: theme.banner.into(),
      active: theme.active.into(),
      changelog_width,
      log_location: strings.log_location,
      report_bugs: strings.report_bugs,
    }
  }
}

struct ChangelogCache {
  key: ChangelogCacheKey,
  changelog_lines: Arc<Vec<Line<'static>>>,
}

static CHANGELOG_CACHE: OnceLock<Mutex<ChangelogCache>> = OnceLock::new();

pub fn draw_home(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let [banner_area, changelog_area] = layout_chunk
    .layout(&Layout::vertical([Constraint::Length(7), Constraint::Length(93)]).margin(2));

  let current_route = app.get_current_route();
  let highlight_state = (
    current_route.active_block == ActiveBlock::Home,
    current_route.hovered_block == ActiveBlock::Home,
  );

  let welcome = Block::default()
    .title(Span::styled(
      app.strings().screens.welcome,
      get_color(highlight_state, app.user_config.theme),
    ))
    .style(app.user_config.theme.base_style())
    .borders(Borders::ALL)
    .border_type(BorderType::Rounded)
    .border_style(get_color(highlight_state, app.user_config.theme));
  f.render_widget(welcome, layout_chunk);

  // Banner gradient is recomputed each frame for animation. When disabled,
  // the banner uses the theme's banner color directly so ANSI palettes
  // (e.g. pywal with the Terminal preset) restyle it live (#336).
  if app.user_config.behavior.banner_gradient {
    draw_banner_gradient(
      f.buffer_mut(),
      banner_area,
      &app.user_config.theme,
      app.view.animation_tick,
    );
  } else {
    let banner = Text::styled(
      BANNER,
      Style::default().fg(app.user_config.theme.banner.into()),
    );
    f.render_widget(
      Paragraph::new(banner).style(app.user_config.theme.base_style()),
      banner_area,
    );
  }
  let base_changelog_lines = get_changelog_cache(
    &app.user_config.theme,
    changelog_area.width,
    &app.log_path,
    &app.strings().screens,
  );

  // Prepend global counter status to the changelog view
  let mut changelog_lines = Vec::with_capacity(4);

  // Listening streak strip (cache read only; populated by the history collector)
  if let Some((streak, note)) = app.welcome_streak() {
    changelog_lines.push(Line::from(vec![
      Span::styled(
        streak,
        Style::default().fg(app.user_config.theme.active.into()),
      ),
      Span::styled(note, Style::default().fg(app.user_config.theme.hint.into())),
    ]));
  }
  let counter_message = app.global_counter_line();

  let counter_style = Style::default().fg(app.user_config.theme.hint.into());
  changelog_lines.push(Line::from(vec![Span::styled(
    counter_message,
    counter_style,
  )]));
  changelog_lines.push(Line::from(vec![Span::styled(
    app.strings().screens.discord_community,
    Style::default().fg(app.user_config.theme.active.into()),
  )]));
  changelog_lines.push(Line::from(""));

  // The cached changelog lines are pre-wrapped to the area width (one line ==
  // one row), so slice out the visible window ourselves instead of using
  // Paragraph::scroll, which re-composes every line above the offset each
  // frame. Only the visible cached lines get re-spanned (borrow_line).
  let scroll = usize::from(app.view.home_scroll);
  let height = usize::from(changelog_area.height);
  let prefix_len = changelog_lines.len();
  let mut visible: Vec<Line> = Vec::with_capacity(height);
  visible.extend(changelog_lines.drain(..).skip(scroll).take(height));
  let base_start = scroll.saturating_sub(prefix_len);
  let remaining = height.saturating_sub(visible.len());
  if remaining > 0 {
    if let Some(slice) = base_changelog_lines.get(base_start..) {
      visible.extend(slice.iter().take(remaining).map(borrow_line));
    }
  }

  // CHANGELOG
  let bottom_text = Paragraph::new(Text::from(visible))
    .block(Block::default())
    .style(app.user_config.theme.base_style())
    .wrap(Wrap { trim: false });
  f.render_widget(bottom_text, changelog_area);
}

fn get_changelog_cache(
  theme: &crate::core::user_config::Theme,
  changelog_width: u16,
  log_path: &str,
  strings: &crate::core::i18n::screens::ScreenStrings,
) -> Arc<Vec<Line<'static>>> {
  let cache = CHANGELOG_CACHE.get_or_init(|| {
    let changelog = crate::core::changelog::changelog();
    let key = ChangelogCacheKey::from_theme(theme, changelog_width, strings);
    Mutex::new(ChangelogCache {
      changelog_lines: Arc::new(build_changelog_lines(
        changelog,
        theme,
        changelog_width,
        log_path,
        strings,
      )),
      key,
    })
  });
  let mut cache = cache.lock().expect("changelog cache lock failed");
  let key = ChangelogCacheKey::from_theme(theme, changelog_width, strings);
  if cache.key != key {
    let changelog = crate::core::changelog::changelog();
    cache.changelog_lines = Arc::new(build_changelog_lines(
      changelog,
      theme,
      changelog_width,
      log_path,
      strings,
    ));
    cache.key = key;
  }
  Arc::clone(&cache.changelog_lines)
}

/// Re-spans a cached line borrowing its span content instead of cloning the
/// Strings. Cached changelog lines carry span-level styling only, so copying
/// the spans is lossless.
fn borrow_line<'a>(line: &'a Line<'static>) -> Line<'a> {
  Line::from(
    line
      .spans
      .iter()
      .map(|span| Span::styled(span.content.as_ref(), span.style))
      .collect::<Vec<Span<'a>>>(),
  )
}

struct BannerGradientCache {
  key: (
    crate::core::theme::Color,
    crate::core::theme::Color,
    crate::core::theme::Color,
  ),
  gradient: colorgrad::LinearGradient,
}

static BANNER_GRADIENT_CACHE: OnceLock<Mutex<BannerGradientCache>> = OnceLock::new();

fn build_banner_gradient(theme: &crate::core::user_config::Theme) -> colorgrad::LinearGradient {
  fn to_rgba(color: ratatui::style::Color) -> (u8, u8, u8, u8) {
    match color {
      ratatui::style::Color::Rgb(r, g, b) => (r, g, b, 255),
      ratatui::style::Color::Black => (0, 0, 0, 255),
      ratatui::style::Color::Red => (255, 0, 0, 255),
      ratatui::style::Color::Green => (0, 255, 0, 255),
      ratatui::style::Color::Yellow => (255, 255, 0, 255),
      ratatui::style::Color::Blue => (0, 0, 255, 255),
      ratatui::style::Color::Magenta => (255, 0, 255, 255),
      ratatui::style::Color::Cyan => (0, 255, 255, 255),
      ratatui::style::Color::Gray => (128, 128, 128, 255),
      ratatui::style::Color::DarkGray => (64, 64, 64, 255),
      ratatui::style::Color::LightRed => (255, 128, 128, 255),
      ratatui::style::Color::LightGreen => (128, 255, 128, 255),
      ratatui::style::Color::LightYellow => (255, 255, 128, 255),
      ratatui::style::Color::LightBlue => (128, 128, 255, 255),
      ratatui::style::Color::LightMagenta => (255, 128, 255, 255),
      ratatui::style::Color::LightCyan => (128, 255, 255, 255),
      ratatui::style::Color::White => (255, 255, 255, 255),
      _ => (255, 255, 255, 255),
    }
  }

  let c1 = to_rgba(theme.banner.into());
  let c2 = to_rgba(theme.hovered.into());
  let c3 = to_rgba(theme.active.into());

  // Build a looping gradient: banner → hovered → active → banner
  // This ensures a smooth wrap-around for continuous animation
  colorgrad::GradientBuilder::new()
    .colors(&[
      colorgrad::Color::from_rgba8(c1.0, c1.1, c1.2, c1.3),
      colorgrad::Color::from_rgba8(c2.0, c2.1, c2.2, c2.3),
      colorgrad::Color::from_rgba8(c3.0, c3.1, c3.2, c3.3),
      colorgrad::Color::from_rgba8(c1.0, c1.1, c1.2, c1.3),
    ])
    .build::<colorgrad::LinearGradient>()
    .unwrap()
}

fn draw_banner_gradient(
  buffer: &mut ratatui::buffer::Buffer,
  area: Rect,
  theme: &crate::core::user_config::Theme,
  animation_tick: u64,
) {
  // Only the phase changes per frame; the gradient itself depends solely on
  // the three theme colors, so rebuild it only when those change.
  let key = (theme.banner, theme.hovered, theme.active);
  let cache = BANNER_GRADIENT_CACHE.get_or_init(|| {
    Mutex::new(BannerGradientCache {
      key,
      gradient: build_banner_gradient(theme),
    })
  });
  let mut cache = cache.lock().expect("banner gradient cache lock failed");
  if cache.key != key {
    cache.gradient = build_banner_gradient(theme);
    cache.key = key;
  }
  let grad = &cache.gradient;

  // Phase offset scrolls the gradient over time (~4 seconds per full cycle at 62 FPS)
  let phase = animation_tick as f64 * 0.004;

  // Every banner glyph occupies one cell. Write only the visible cells,
  // leaving the foreground of spaces stable across animation frames.
  for (row, line) in BANNER.lines().take(area.height.into()).enumerate() {
    let line_len = line.chars().count();
    for (col, ch) in line.chars().take(area.width.into()).enumerate() {
      let Some(cell) = buffer.cell_mut((area.x + col as u16, area.y + row as u16)) else {
        continue;
      };
      cell.set_char(ch);
      if ch != ' ' {
        let t = ((col as f64 / line_len as f64) + (row as f64 * 0.08) + phase) % 1.0;
        let [r, g, b, _] = grad.at(t as f32).to_rgba8();
        cell.set_fg(Color::Rgb(r, g, b));
      }
    }
  }
}

#[derive(Clone)]
struct StyledSegment {
  text: String,
  style: Style,
}

fn parse_markdown_inline(text: &str, base_style: Style) -> Vec<StyledSegment> {
  let mut segments: Vec<StyledSegment> = Vec::new();
  let mut buffer = String::new();
  let mut chars = text.chars().peekable();
  let mut is_bold = false;

  while let Some(ch) = chars.next() {
    if ch == '*' && chars.peek() == Some(&'*') {
      if !buffer.is_empty() {
        let style = if is_bold {
          base_style.add_modifier(Modifier::BOLD)
        } else {
          base_style
        };
        segments.push(StyledSegment {
          text: std::mem::take(&mut buffer),
          style,
        });
      }
      chars.next();
      is_bold = !is_bold;
    } else {
      buffer.push(ch);
    }
  }

  if !buffer.is_empty() {
    let style = if is_bold {
      base_style.add_modifier(Modifier::BOLD)
    } else {
      base_style
    };
    segments.push(StyledSegment {
      text: buffer,
      style,
    });
  }

  segments
}

fn segments_to_spans(segments: Vec<StyledSegment>) -> Vec<Span<'static>> {
  segments
    .into_iter()
    .map(|segment| Span::styled(segment.text, segment.style))
    .collect()
}

fn split_segments_by_whitespace(segments: &[StyledSegment]) -> Vec<StyledSegment> {
  let mut tokens = Vec::new();

  for segment in segments {
    let mut buffer = String::new();
    let mut buffer_is_whitespace: Option<bool> = None;

    for ch in segment.text.chars() {
      let is_whitespace = ch.is_whitespace();
      match buffer_is_whitespace {
        Some(current_state) if current_state == is_whitespace => buffer.push(ch),
        Some(_) => {
          tokens.push(StyledSegment {
            text: std::mem::take(&mut buffer),
            style: segment.style,
            // Assuming this is fine for now; might need adjustment if logic changes
          });
          buffer.push(ch);
          buffer_is_whitespace = Some(is_whitespace);
        }
        None => {
          buffer.push(ch);
          buffer_is_whitespace = Some(is_whitespace);
        }
      }
    }

    if !buffer.is_empty() {
      tokens.push(StyledSegment {
        text: buffer,
        style: segment.style,
      });
    }
  }

  tokens
}

fn wrap_segments_with_indent(
  segments: &[StyledSegment],
  max_width: usize,
  prefix: &str,
  prefix_style: Style,
  indent: &str,
  indent_style: Style,
) -> Vec<Line<'static>> {
  let prefix_width = UnicodeWidthStr::width(prefix);
  let indent_width = UnicodeWidthStr::width(indent);
  let mut lines: Vec<Line<'static>> = Vec::new();
  let tokens = split_segments_by_whitespace(segments);
  let mut current: Vec<StyledSegment> = Vec::new();
  let mut current_width = 0;
  let mut is_first_line = true;

  for token in tokens {
    let token_width = UnicodeWidthStr::width(token.text.as_str());
    let is_whitespace = token.text.chars().all(char::is_whitespace);
    let available_width = if is_first_line {
      max_width.saturating_sub(prefix_width)
    } else {
      max_width.saturating_sub(indent_width)
    };

    if current_width == 0 && is_whitespace {
      continue;
    }

    if current_width + token_width > available_width && current_width > 0 {
      let prefix_to_use = if is_first_line { prefix } else { indent };
      let style_to_use = if is_first_line {
        prefix_style
      } else {
        indent_style
      };
      let mut spans = Vec::with_capacity(current.len() + 1);
      spans.push(Span::styled(prefix_to_use.to_string(), style_to_use));
      spans.extend(segments_to_spans(current));
      lines.push(Line::from(spans));

      current = Vec::new();
      current_width = 0;
      is_first_line = false;

      if is_whitespace {
        continue;
      }
    }

    current_width += token_width;
    current.push(token);
  }

  if !current.is_empty() || lines.is_empty() {
    let prefix_to_use = if is_first_line { prefix } else { indent };
    let style_to_use = if is_first_line {
      prefix_style
    } else {
      indent_style
    };
    let mut spans = Vec::with_capacity(current.len() + 1);
    spans.push(Span::styled(prefix_to_use.to_string(), style_to_use));
    spans.extend(segments_to_spans(current));
    lines.push(Line::from(spans));
  }

  lines
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::App;
  use ratatui::{backend::TestBackend, Terminal};

  #[test]
  #[ignore = "offline performance benchmark"]
  fn perf_home() {
    let mut app = App::default();
    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    for (name, gradient) in [("home_static", false), ("home_animated", true)] {
      app.user_config.behavior.banner_gradient = gradient;
      crate::core::test_helpers::measure(name, 20, || {
        app.view.animation_tick += 1;
        terminal.draw(|f| draw_home(f, &app, f.area())).unwrap();
      });
    }
  }

  // draw_home layout at 100x40: margin 2 -> inner rows 2..38, banner rows
  // 2..9, changelog rows 9..38. Row strings exclude the outer border columns.
  fn rendered_rows(app: &App) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    terminal.draw(|f| draw_home(f, app, f.area())).unwrap();
    let buffer = terminal.backend().buffer();
    (0..40)
      .map(|y| {
        (2..98)
          .filter_map(|x| buffer.cell((x, y)).map(|c| c.symbol().to_string()))
          .collect::<String>()
      })
      .collect()
  }

  #[test]
  fn home_changelog_scroll_shifts_rows_one_to_one() {
    let mut app = App::default();
    let rows_at_top = rendered_rows(&app);
    assert!(
      rows_at_top[9..38].iter().any(|row| !row.trim().is_empty()),
      "changelog area should have content"
    );

    app.view.home_scroll = 3;
    let rows_scrolled = rendered_rows(&app);
    for y in 9..35 {
      assert_eq!(
        rows_scrolled[y],
        rows_at_top[y + 3],
        "scrolling by 3 should shift row {} up by exactly 3 rows",
        y + 3
      );
    }
  }

  #[test]
  fn the_animated_banner_uses_one_cell_per_glyph_and_clips_at_the_margin() {
    let app = App::default();
    let area = Rect::new(1, 1, 9, 3);
    let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 12, 6));
    draw_banner_gradient(&mut buffer, area, &app.user_config.theme, 3);
    for (row, line) in BANNER.lines().enumerate() {
      assert_eq!(line.width(), line.chars().count());
      if row < area.height as usize {
        let visible = (0..area.width)
          .map(|x| buffer[(x + 1, row as u16 + 1)].symbol())
          .collect::<String>();
        assert_eq!(
          visible.trim_end(),
          line.chars().take(9).collect::<String>().trim_end()
        );
      }
    }
    assert_eq!(buffer[(10, 2)].symbol(), " ");
    assert_eq!(buffer[(3, 4)].symbol(), " ");
  }

  #[test]
  fn banner_spaces_stay_stable_while_the_glyphs_animate() {
    let app = App::default();
    let area = Rect::new(0, 0, 68, 7);
    let mut first = ratatui::buffer::Buffer::empty(area);
    let mut next = first.clone();
    draw_banner_gradient(&mut first, area, &app.user_config.theme, 0);
    draw_banner_gradient(&mut next, area, &app.user_config.theme, 50);
    let mut changed = false;
    for (a, b) in first.content.iter().zip(&next.content) {
      assert_eq!(a.symbol(), b.symbol());
      if a.symbol() == " " {
        assert_eq!(a.style(), b.style());
      } else {
        changed |= a.style() != b.style();
      }
    }
    assert!(changed);
  }

  #[test]
  fn banner_gradient_toggle_switches_between_rgb_and_theme_color() {
    fn banner_fg(app: &App) -> Color {
      let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
      terminal.draw(|f| draw_home(f, app, f.area())).unwrap();
      let buffer = terminal.backend().buffer();
      for y in 2..9u16 {
        for x in 2..98u16 {
          if let Some(cell) = buffer.cell((x, y)) {
            if cell.symbol() == "█" {
              return cell.fg;
            }
          }
        }
      }
      panic!("no banner glyph found in banner rows");
    }

    let mut app = App::default();
    assert!(
      matches!(banner_fg(&app), Color::Rgb(..)),
      "gradient banner should render RGB colors"
    );

    // With the gradient off, the banner uses the theme's banner color as-is,
    // so an ANSI color (Terminal preset) passes through to the terminal.
    app.user_config.behavior.banner_gradient = false;
    app.user_config.theme = crate::core::user_config::ThemePreset::Terminal.to_theme();
    assert_eq!(banner_fg(&app), app.user_config.theme.banner.into());
  }

  #[test]
  fn home_changelog_scroll_past_end_renders_blank() {
    let mut app = App::default();
    app.view.home_scroll = u16::MAX;
    let rows = rendered_rows(&app);
    for (y, row) in rows.iter().enumerate().take(38).skip(9) {
      assert!(
        row.trim().is_empty(),
        "row {y} should be blank when scrolled past the end: {row:?}"
      );
    }
  }
}

fn build_changelog_lines(
  changelog: &str,
  theme: &crate::core::user_config::Theme,
  max_width: u16,
  log_path: &str,
  strings: &crate::core::i18n::screens::ScreenStrings,
) -> Vec<Line<'static>> {
  let mut lines: Vec<Line<'static>> = vec![];
  let max_width = usize::from(max_width);

  // Every line is wrapped to max_width here so that one cached line is one
  // rendered row: draw_home slices this list by the scroll offset instead of
  // paying Paragraph's per-frame wrap composition over everything above it.
  let push_wrapped = |lines: &mut Vec<Line<'static>>, segments: &[StyledSegment]| {
    lines.extend(wrap_segments_with_indent(
      segments,
      max_width,
      "",
      Style::default(),
      "",
      Style::default(),
    ));
  };

  push_wrapped(
    &mut lines,
    &[StyledSegment {
      text: strings.log_location(log_path),
      style: Style::default().fg(theme.hint.into()),
    }],
  );

  push_wrapped(
    &mut lines,
    &[StyledSegment {
      text: strings.report_bugs.to_string(),
      style: Style::default().fg(theme.hint.into()),
    }],
  );
  lines.push(Line::from(""));

  for line in changelog.lines() {
    if line.starts_with("- ") {
      let content = line.trim_start_matches("- ");
      let segments = parse_markdown_inline(content, Style::default().fg(theme.text.into()));
      let bullet_prefix = "  • ";
      let indent = " ".repeat(UnicodeWidthStr::width(bullet_prefix));
      lines.extend(wrap_segments_with_indent(
        &segments,
        max_width,
        bullet_prefix,
        Style::default().fg(theme.inactive.into()),
        &indent,
        Style::default().fg(theme.text.into()),
      ));
      continue;
    }

    if line.starts_with("# ") {
      push_wrapped(
        &mut lines,
        &[StyledSegment {
          text: line.trim_start_matches("# ").to_string(),
          style: Style::default()
            .fg(theme.banner.into())
            .add_modifier(Modifier::BOLD),
        }],
      );
    } else if line.starts_with("## [") {
      push_wrapped(
        &mut lines,
        &[StyledSegment {
          text: format!("═══ {} ═══", line.trim_start_matches("## ")),
          style: Style::default()
            .fg(theme.active.into())
            .add_modifier(Modifier::BOLD),
        }],
      );
    } else {
      let segments = parse_markdown_inline(line, Style::default().fg(theme.text.into()));
      push_wrapped(&mut lines, &segments);
    }
  }

  lines
}

#[cfg(test)]
mod localization_cache_tests {
  use super::*;
  #[test]
  fn changing_only_the_bug_report_text_refreshes_the_home_cache() {
    let theme = crate::core::user_config::UserConfig::new().theme;
    let english = crate::core::i18n::screens::EN;
    let translated = crate::core::i18n::screens::ScreenStrings {
      report_bugs: "报告问题",
      ..english
    };
    let first = get_changelog_cache(&theme, 200, "example.log", &english);
    let second = get_changelog_cache(&theme, 200, "example.log", &translated);
    assert!(!Arc::ptr_eq(&first, &second));
    assert!(second.iter().any(|line| line.to_string() == "报告问题"));
    assert!(!second
      .iter()
      .any(|line| line.to_string() == english.report_bugs));
  }
}
