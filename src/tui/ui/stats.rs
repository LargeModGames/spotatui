use crate::core::app::{ActiveBlock, App};
use crate::infra::history::{format_duration_with, period_label_with, RankedEntry, RecapPeriod};
use ratatui::{
  layout::{Constraint, Layout, Rect},
  style::{Modifier, Style},
  text::{Line, Span},
  widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs},
  Frame,
};

use super::util::{get_color, hint_span, main_highlight_state};
use crate::tui::theme::EmphasisExt;

pub fn draw_stats(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let current_route = app.get_current_route();
  let highlight_state = main_highlight_state(
    app,
    (
      current_route.active_block == ActiveBlock::Stats,
      current_route.hovered_block == ActiveBlock::Stats,
    ),
  );
  let theme = app.user_config.theme;

  let [tabs_area, summary_area, lists_area, days_area, help_area] =
    layout_chunk.layout(&Layout::vertical([
      Constraint::Length(3),
      Constraint::Length(3),
      Constraint::Min(6),
      Constraint::Length(7),
      Constraint::Length(1),
    ]));

  // Period tabs
  let titles: Vec<Line> = RecapPeriod::ALL_PERIODS
    .iter()
    .map(|period| Line::from(period_label_with(*period, app.strings())))
    .collect();
  let selected = RecapPeriod::ALL_PERIODS
    .iter()
    .position(|period| *period == app.stats_period)
    .unwrap_or(0);
  let tabs = Tabs::new(titles)
    .select(selected)
    .block(
      Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
          app.strings().screens.stats,
          get_color(highlight_state, theme),
        ))
        .border_style(get_color(highlight_state, theme)),
    )
    .style(Style::default().fg(theme.text.into()))
    .highlight_style(
      Style::default()
        .fg(theme.active.into())
        .add_modifier(app.user_config.behavior.emphasis(Modifier::BOLD)),
    );
  f.render_widget(tabs, tabs_area);

  // Summary strip: streak + totals
  let mut summary_spans: Vec<Span> = Vec::new();
  if let Some(streaks) = &app.listening_streaks {
    summary_spans.push(Span::styled(
      app.strings().screens.day_streak(streaks.current_days),
      Style::default()
        .fg(theme.active.into())
        .add_modifier(app.user_config.behavior.emphasis(Modifier::BOLD)),
    ));
    summary_spans.push(Span::styled(
      app.strings().screens.streak_best_today(
        streaks.longest_days,
        &format_duration_with(streaks.today_ms, app.strings()),
      ),
      Style::default().fg(theme.text.into()),
    ));
  }
  if app.stats_loading() {
    summary_spans.push(Span::styled(
      app.strings().screens.stats_loading,
      Style::default().fg(theme.hint.into()),
    ));
  } else if let Some(stats) = &app.stats_data {
    summary_spans.push(Span::styled(
      app.strings().screens.stats_totals(
        stats.total_plays as u64,
        &format_duration_with(stats.total_time_ms, app.strings()),
      ),
      Style::default().fg(theme.text.into()),
    ));
  }
  if summary_spans.is_empty() {
    summary_spans.push(Span::styled(
      app.strings().screens.stats_empty,
      Style::default().fg(theme.hint.into()),
    ));
  }
  let summary = Paragraph::new(Line::from(summary_spans)).block(
    Block::default()
      .borders(Borders::ALL)
      .title(Span::styled(
        period_label_with(app.stats_period, app.strings()),
        Style::default().fg(theme.inactive.into()),
      ))
      .border_style(Style::default().fg(theme.inactive.into())),
  );
  f.render_widget(summary, summary_area);

  // Three ranked lists side by side
  let [tracks_area, artists_area, albums_area] = lists_area.layout(&Layout::horizontal([
    Constraint::Percentage(40),
    Constraint::Percentage(30),
    Constraint::Percentage(30),
  ]));

  let (top_tracks, top_artists, top_albums): (&[RankedEntry], &[RankedEntry], &[RankedEntry]) =
    match &app.stats_data {
      Some(stats) => (&stats.top_tracks, &stats.top_artists, &stats.top_albums),
      None => (&[], &[], &[]),
    };

  draw_ranked_panel(
    f,
    app,
    tracks_area,
    app.strings().screens.top_tracks,
    top_tracks,
    get_color(highlight_state, theme),
    Some(app.view.stats_selected_track),
  );
  draw_ranked_panel(
    f,
    app,
    artists_area,
    app.strings().screens.top_artists,
    top_artists,
    Style::default().fg(theme.inactive.into()),
    None,
  );
  draw_ranked_panel(
    f,
    app,
    albums_area,
    app.strings().screens.top_albums,
    top_albums,
    Style::default().fg(theme.inactive.into()),
    None,
  );

  // Last-10-days bars + hint line
  let days = app
    .stats_data
    .as_ref()
    .map(|stats| stats.days.as_slice())
    .unwrap_or(&[]);
  let max_value = days
    .iter()
    .map(|entry| entry.value)
    .max()
    .unwrap_or(1)
    .max(1);
  let mut day_lines: Vec<Line> = days
    .iter()
    .map(|entry| {
      let width = ((entry.value as f64 / max_value as f64) * 24.0).round() as usize;
      Line::from(vec![
        Span::styled(
          format!("{}  ", entry.display),
          Style::default().fg(theme.text.into()),
        ),
        Span::styled(
          "█".repeat(width.max(1)),
          Style::default().fg(theme.active.into()),
        ),
        Span::styled(
          format!(" {}", entry.detail),
          Style::default().fg(theme.hint.into()),
        ),
      ])
    })
    .collect();
  if day_lines.is_empty() {
    day_lines.push(Line::from(Span::styled(
      app.strings().screens.stats_period_empty,
      Style::default().fg(theme.hint.into()),
    )));
  }

  let days_panel = Paragraph::new(day_lines).block(
    Block::default()
      .borders(Borders::ALL)
      .title(Span::styled(
        app.strings().screens.last_ten_days,
        Style::default().fg(theme.inactive.into()),
      ))
      .border_style(Style::default().fg(theme.inactive.into())),
  );
  f.render_widget(days_panel, days_area);

  draw_help_bar(f, app, help_area);
}

fn draw_help_bar(f: &mut Frame<'_>, app: &App, area: Rect) {
  let theme = app.user_config.theme;
  let label = |text: &'static str| Span::styled(text, Style::default().fg(theme.inactive.into()));

  let line = Line::from(vec![
    hint_span("↑/↓", theme),
    label(app.strings().screens.select_track_hint),
    hint_span("Enter", theme),
    label(app.strings().screens.play_hint),
    hint_span("[ / ]", theme),
    label(app.strings().screens.period_hint),
    Span::styled(
      app.user_config.keys.generate_recap.to_string(),
      Style::default()
        .fg(theme.hint.into())
        .add_modifier(Modifier::BOLD),
    ),
    label(app.strings().screens.share_card_hint),
    hint_span("←/Esc", theme),
    label(app.strings().screens.back_hint),
  ]);

  f.render_widget(Paragraph::new(line), area);
}

fn ranked_list_items<'a>(entries: &'a [RankedEntry], app: &App) -> Vec<ListItem<'a>> {
  let theme = app.user_config.theme;
  entries
    .iter()
    .enumerate()
    .map(|(i, entry)| {
      ListItem::new(Line::from(vec![
        Span::styled(
          format!("{:>2}. ", i + 1),
          Style::default().fg(theme.hint.into()),
        ),
        Span::styled(
          entry.display.as_str(),
          Style::default().fg(theme.text.into()),
        ),
        Span::styled(
          format!("  {}", entry.detail),
          Style::default().fg(theme.hint.into()),
        ),
      ]))
    })
    .collect()
}

fn draw_ranked_panel(
  f: &mut Frame<'_>,
  app: &App,
  area: Rect,
  title: &str,
  entries: &[RankedEntry],
  style: Style,
  selected: Option<usize>,
) {
  let list = List::new(ranked_list_items(entries, app)).block(
    Block::default()
      .borders(Borders::ALL)
      .title(Span::styled(title, style))
      .border_style(style),
  );
  match selected {
    Some(index) => {
      let list = list
        .highlight_style(style.add_modifier(app.user_config.behavior.emphasis(Modifier::BOLD)))
        .highlight_symbol(Line::from("▶ ").style(style));
      let mut state = ListState::default();
      if !entries.is_empty() {
        state.select(Some(index.min(entries.len() - 1)));
      }
      f.render_stateful_widget(list, area, &mut state);
    }
    None => f.render_widget(list, area),
  }
}
