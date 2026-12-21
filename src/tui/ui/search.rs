use crate::core::app::{ActiveBlock, App, InputContext, SearchResultBlock};
use crate::tui::layout::COMPACT_TOP_ROW_THRESHOLD;
use crate::tui::theme::ThemeExt;
use ratatui::{
  layout::{Constraint, Layout, Rect},
  style::Style,
  text::{Span, Text},
  widgets::{Block, BorderType, Borders, Paragraph, Wrap},
  Frame,
};

use super::util::{
  draw_selectable_list, get_color, get_search_results_highlight_state, join_artist_names,
  main_highlight_state, pad_to_width, playing_row_id, truncate_text,
};
use unicode_width::UnicodeWidthStr;

/// Below this width the two lists of a YouTube search are stacked.
const YOUTUBE_STACK_WIDTH: u16 = 80;

/// Draws the search input, Help button and Settings button into pre-split
/// areas (see `tui::layout::split_input_help_and_settings`). Splitting is
/// owned by `compute_main_layout` so mouse hit-testing always matches.
pub fn draw_input_and_help_box(
  f: &mut Frame<'_>,
  app: &App,
  input_area: Rect,
  help_area: Rect,
  settings_area: Rect,
) {
  let row_width = input_area
    .width
    .saturating_add(help_area.width)
    .saturating_add(settings_area.width);
  let compact_top_row = row_width < COMPACT_TOP_ROW_THRESHOLD;

  let current_route = app.get_current_route();

  let highlight_state = main_highlight_state(
    app,
    (
      current_route.active_block == ActiveBlock::Input,
      current_route.hovered_block == ActiveBlock::Input,
    ),
  );

  let show_loading =
    (app.is_loading || app.is_source_track_table_loading() || app.is_source_search_running())
      && app.user_config.behavior.show_loading_indicator;
  let border_type = if show_loading {
    BorderType::Double
  } else {
    BorderType::Rounded
  };

  let input_string: String = app.view.input.iter().collect();
  let lines = Text::from(input_string.clone());
  // Compute horizontal scroll so the cursor stays visible within the input box.
  // inner width = total width - 2 (for left and right borders)
  let inner_width = input_area.width.saturating_sub(2);
  let scroll_offset = if inner_width > 0 && app.view.input_cursor_position >= inner_width {
    app.view.input_cursor_position - inner_width + 1
  } else {
    0
  };
  app.view.input_scroll_offset.set(scroll_offset);

  let input_title = match app.view.input_context {
    InputContext::PlaylistTrackSearch => app.strings().screens.search_playlist,
    InputContext::SavedTrackSearch => app.strings().screens.search_liked,
    InputContext::GlobalSearch => app.strings().screens.search,
  };

  let input = Paragraph::new(lines).scroll((0, scroll_offset)).block(
    Block::default()
      .borders(Borders::ALL)
      .border_type(border_type)
      .title(Span::styled(
        input_title,
        get_color(highlight_state, app.user_config.theme),
      ))
      .style(app.user_config.theme.base_style())
      .border_style(get_color(highlight_state, app.user_config.theme)),
  );
  f.render_widget(input, input_area);

  let help_content = if show_loading {
    (app.user_config.theme.hint, "...")
  } else if compact_top_row {
    (app.user_config.theme.inactive, "?")
  } else {
    (
      app.user_config.theme.inactive,
      app.strings().screens.type_help,
    )
  };

  let block = Block::default()
    .title(Span::styled(
      app.strings().screens.help,
      Style::default().fg(help_content.0.into()),
    ))
    .borders(Borders::ALL)
    .border_type(BorderType::Rounded)
    .border_style(Style::default().fg(help_content.0.into()));

  let lines = Text::from(help_content.1);
  let help = Paragraph::new(lines).block(block).style(
    Style::default()
      .fg(help_content.0.into())
      .bg(app.user_config.theme.background.into()),
  );
  f.render_widget(help, help_area);

  let settings_keybind_string = app
    .effective_open_settings_key()
    .to_string()
    .trim_matches(|c| c == '<' || c == '>')
    .to_string();
  let settings_hint = if compact_top_row {
    settings_keybind_string
  } else {
    app.strings().screens.type_key(&settings_keybind_string)
  };
  let settings_color = app.user_config.theme.inactive;
  let settings_block = Block::default()
    .title(Span::styled(
      app.strings().screens.settings,
      Style::default().fg(settings_color.into()),
    ))
    .borders(Borders::ALL)
    .border_type(BorderType::Rounded)
    .border_style(Style::default().fg(settings_color.into()));

  let settings = Paragraph::new(settings_hint).block(settings_block).style(
    Style::default()
      .fg(settings_color.into())
      .bg(app.user_config.theme.background.into()),
  );
  f.render_widget(settings, settings_area);
}

/// Internet-radio search results: one full-area station list instead of the
/// five-block Spotify layout (a directory search returns only stations, so
/// Artists/Albums/Playlists/Podcasts would all be dead panels). Backed by the
/// same `SongSearch` block/index as the songs list so selection and Enter
/// share the existing machinery.
fn draw_radio_station_results(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let stations: Vec<String> = match &app.search_results().tracks {
    Some(tracks) => tracks
      .items
      .iter()
      .map(|station| {
        let mut row = format!("\u{1F4FB} {}", station.name);
        // Genre tags land in `artists`, the country/codec/bitrate summary in
        // `album` (see infra::radio::station_to_track_info); both optional.
        if !station.artists.is_empty() {
          row += &format!(" - {}", station.artists.join(", "));
        }
        if !station.album.is_empty() {
          row += &format!("  ({})", station.album);
        }
        row
      })
      .collect(),
    None => vec![],
  };

  draw_selectable_list(
    f,
    app,
    layout_chunk,
    app.strings().screens.radio_stations,
    &stations,
    get_search_results_highlight_state(app, SearchResultBlock::SongSearch),
    app.view.search_selected_tracks_index,
    &app.view.search_tracks_scroll_offset,
  );
}

/// `text` cut to leave the duration at the right edge of `width` columns.
fn row_with_duration(text: &str, duration_ms: u64, width: usize) -> String {
  if duration_ms == 0 {
    return text.to_string();
  }
  let duration = crate::core::format::millis_to_minutes(u128::from(duration_ms));
  let cut = truncate_text(text, width.saturating_sub(duration.len() + 1));
  pad_to_width(&cut, width.saturating_sub(duration.len())) + &duration
}

/// One list of a YouTube search: Songs, or Videos when `videos` is set.
fn draw_youtube_list(
  f: &mut Frame<'_>,
  app: &App,
  area: Rect,
  videos: bool,
  playing: Option<&str>,
) {
  let strings = &app.strings().screens;
  let results = app.search_results();
  let (page, heading, empty, cursor, scroll_offset) = if videos {
    (
      &results.videos,
      strings.videos,
      strings.no_videos_found,
      app.view.search_selected_videos_index,
      &app.view.search_videos_scroll_offset,
    )
  } else {
    (
      &results.tracks,
      strings.songs,
      strings.no_songs_found,
      app.view.search_selected_tracks_index,
      &app.view.search_tracks_scroll_offset,
    )
  };
  let highlight_state = main_highlight_state(
    app,
    (
      app.view.search_selected_block
        == if videos {
          SearchResultBlock::VideoSearch
        } else {
          SearchResultBlock::SongSearch
        },
      app.get_current_route().hovered_block == ActiveBlock::SearchResultBlock
        && (app.view.search_hovered_block == SearchResultBlock::VideoSearch) == videos,
    ),
  );
  let Some(page) = page else {
    let none: [&str; 0] = [];
    draw_selectable_list(
      f,
      app,
      area,
      heading,
      &none,
      highlight_state,
      None,
      scroll_offset,
    );
    return;
  };
  let title = format!("{heading} ({})", page.items.len());
  if page.items.is_empty() {
    let color = get_color(highlight_state, app.user_config.theme);
    let block = Block::default()
      .title(Span::styled(title, color))
      .borders(Borders::ALL)
      .border_type(BorderType::Rounded)
      .border_style(color);
    let hint = Paragraph::new(empty)
      .style(Style::default().fg(app.user_config.theme.hint.into()))
      .block(block);
    f.render_widget(hint, area);
    return;
  }
  // The list keeps the marker and one space free in front of each row.
  let marker = app.user_config.behavior.list_highlight_icon.width() + 1;
  let width = usize::from(area.width).saturating_sub(2 + marker);
  let rows: Vec<String> = page
    .items
    .iter()
    .map(|item| {
      let mut text = String::new();
      if playing.is_some() && item.uri.as_deref() == playing {
        text += "▶ ";
      }
      if item
        .id
        .as_ref()
        .is_some_and(|id| app.liked_song_ids_set().contains(id))
      {
        text += &app.user_config.padded_liked_icon();
      }
      text += item.display_name(app.strings());
      if !item.artists.is_empty() {
        text += &format!(" - {}", item.artists.join(", "));
      }
      row_with_duration(&text, item.duration_ms, width)
    })
    .collect();
  draw_selectable_list(
    f,
    app,
    area,
    &title,
    &rows,
    highlight_state,
    cursor,
    scroll_offset,
  );
}

/// A YouTube search has only songs and videos: two lists that use the full area.
fn draw_youtube_results(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let halves = [Constraint::Percentage(50), Constraint::Percentage(50)];
  let layout = if layout_chunk.width < YOUTUBE_STACK_WIDTH {
    Layout::vertical(halves)
  } else {
    Layout::horizontal(halves)
  };
  let [songs_area, videos_area] = layout_chunk.layout(&layout);
  let playing = crate::infra::media_metadata::tracking_playback_snapshot(app)
    .and_then(|snapshot| snapshot.item_uri);
  draw_youtube_list(f, app, songs_area, false, playing.as_deref());
  draw_youtube_list(f, app, videos_area, true, playing.as_deref());
}

pub fn draw_search_results(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  if app.active_source == crate::core::source::Source::Radio {
    draw_radio_station_results(f, app, layout_chunk);
    return;
  }
  if app.active_source == crate::core::source::Source::YouTube {
    draw_youtube_results(f, app, layout_chunk);
    return;
  }

  // YouTube Music has no podcast results.
  let on_youtube_music = app.active_source == crate::core::source::Source::YouTubeMusic;
  let heights = if on_youtube_music {
    [50, 50, 0]
  } else {
    [35, 35, 25]
  };
  let [song_artist_area, albums_playlist_area, podcasts_area] =
    layout_chunk.layout(&Layout::vertical(heights.map(Constraint::Percentage)));

  {
    let [songs_area, artists_area] = song_artist_area.layout(&Layout::horizontal([
      Constraint::Percentage(50),
      Constraint::Percentage(50),
    ]));

    let currently_playing_id = playing_row_id(app).unwrap_or_default();

    let songs = match &app.search_results().tracks {
      Some(tracks) => tracks
        .items
        .iter()
        .map(|item| {
          let mut song_name = "".to_string();
          let id = item.id.clone().unwrap_or_default();
          if currently_playing_id == id {
            song_name += "▶ "
          }
          if app.liked_song_ids_set().contains(&id) {
            song_name += &app.user_config.padded_liked_icon();
          }

          song_name += item.display_name(app.strings());
          song_name += &format!(" - {}", item.artists.join(", "));
          song_name
        })
        .collect(),
      None => vec![],
    };

    draw_selectable_list(
      f,
      app,
      songs_area,
      app.strings().screens.songs,
      &songs,
      get_search_results_highlight_state(app, SearchResultBlock::SongSearch),
      app.view.search_selected_tracks_index,
      &app.view.search_tracks_scroll_offset,
    );

    let artists = match &app.search_results().artists {
      Some(artists) => artists
        .items
        .iter()
        .map(|item| {
          let mut artist = String::new();
          if let Some(ref id) = item.id {
            if app.followed_artist_ids_set().contains(id.as_str()) {
              artist.push_str(&app.user_config.padded_liked_icon());
            }
          }
          artist.push_str(&item.name);
          artist
        })
        .collect(),
      None => vec![],
    };

    draw_selectable_list(
      f,
      app,
      artists_area,
      app.strings().screens.artists,
      &artists,
      get_search_results_highlight_state(app, SearchResultBlock::ArtistSearch),
      app.view.search_selected_artists_index,
      &app.view.search_artists_scroll_offset,
    );
  }

  {
    let [albums_area, playlist_area] = albums_playlist_area.layout(&Layout::horizontal([
      Constraint::Percentage(50),
      Constraint::Percentage(50),
    ]));

    let albums = match &app.search_results().albums {
      Some(albums) => albums
        .items
        .iter()
        .map(|item| {
          let mut album_artist = String::new();
          if let Some(ref id) = item.id {
            if app.saved_album_ids_set().contains(id.as_str()) {
              album_artist.push_str(&app.user_config.padded_liked_icon());
            }
          }
          album_artist.push_str(&format!(
            "{} - {} ({})",
            item.name,
            join_artist_names(&item.artists),
            app.strings().screens.album_type(item.album_type.as_deref())
          ));
          album_artist
        })
        .collect(),
      None => vec![],
    };

    draw_selectable_list(
      f,
      app,
      albums_area,
      app.strings().screens.albums,
      &albums,
      get_search_results_highlight_state(app, SearchResultBlock::AlbumSearch),
      app.view.search_selected_album_index,
      &app.view.search_albums_scroll_offset,
    );

    let playlists = match &app.search_results().playlists {
      Some(playlists) => playlists
        .items
        .iter()
        .map(|item| item.name.to_owned())
        .collect::<Vec<String>>(),
      None => vec![],
    };

    if playlists.is_empty() && !on_youtube_music {
      let warning_text = app.strings().screens.spotify_playlist_warning;
      let warning_paragraph = Paragraph::new(warning_text)
        .wrap(Wrap { trim: true })
        .style(Style::default().fg(app.user_config.theme.hint.into()))
        .block(
          Block::default()
            .title(Span::styled(
              app.strings().screens.playlists,
              get_color(
                get_search_results_highlight_state(app, SearchResultBlock::PlaylistSearch),
                app.user_config.theme,
              ),
            ))
            .borders(Borders::ALL)
            .border_style(get_color(
              get_search_results_highlight_state(app, SearchResultBlock::PlaylistSearch),
              app.user_config.theme,
            )),
        );
      f.render_widget(warning_paragraph, playlist_area);
    } else {
      draw_selectable_list(
        f,
        app,
        playlist_area,
        app.strings().screens.playlists,
        &playlists,
        get_search_results_highlight_state(app, SearchResultBlock::PlaylistSearch),
        app.view.search_selected_playlists_index,
        &app.view.search_playlists_scroll_offset,
      );
    }
  }

  if !on_youtube_music {
    draw_selectable_list(
      f,
      app,
      podcasts_area,
      app.strings().screens.podcasts,
      &match &app.search_results().shows {
        Some(podcasts) => podcasts
          .items
          .iter()
          .map(|item| {
            let mut show_name = String::new();
            if let Some(ref id) = item.id {
              if app.saved_show_ids_set().contains(id.as_str()) {
                show_name.push_str(&app.user_config.padded_liked_icon());
              }
            }
            show_name.push_str(&item.name);
            show_name
          })
          .collect(),
        None => vec![],
      },
      get_search_results_highlight_state(app, SearchResultBlock::ShowSearch),
      app.view.search_selected_shows_index,
      &app.view.search_shows_scroll_offset,
    );
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::pagination::Paged;
  use crate::core::plugin_api::TrackInfo;
  use crate::core::source::Source;
  use ratatui::{backend::TestBackend, Terminal};

  fn rendered(app: &App, area: Rect) -> String {
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal
      .draw(|f| draw_search_results(f, app, area))
      .unwrap();
    let buffer = terminal.backend().buffer();
    (0..area.height)
      .flat_map(|y| (0..area.width).map(move |x| (x, y)))
      .filter_map(|(x, y)| buffer.cell((x, y)).map(|c| c.symbol().to_string()))
      .collect()
  }

  fn station(name: &str, tags: Vec<String>, summary: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(format!("radio:https://example.com/{name}")),
      name: name.to_string(),
      artists: tags,
      album: summary.to_string(),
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
    }
  }

  /// Radio search results must render as one full-area Stations panel, not
  /// the five-block Spotify layout with stations shoved under "Songs".
  #[test]
  fn radio_results_render_single_station_panel() {
    let mut app = App::default();
    app.active_source = Source::Radio;
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![
          station(
            "Groove Salad",
            vec!["ambient".to_string(), "chillout".to_string()],
            "US \u{2022} MP3 \u{2022} 128 kbps",
          ),
          station("Bare FM", vec![], ""),
        ],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });

    let content = rendered(&app, Rect::new(0, 0, 90, 30));

    assert!(
      content.contains("Radio Stations"),
      "panel title should be Radio Stations: {content}"
    );
    assert!(
      content.contains("Groove Salad - ambient, chillout"),
      "station rows should show name and tags: {content}"
    );
    for spotify_panel in ["Songs", "Artists", "Albums", "Playlists", "Podcasts"] {
      assert!(
        !content.contains(spotify_panel),
        "{spotify_panel} panel must not render under Radio: {content}"
      );
    }
    assert!(
      !content.contains("Bare FM -"),
      "a station without tags must not render a dangling separator: {content}"
    );
  }

  fn youtube_row(id: &str, name: &str, duration_ms: u64) -> TrackInfo {
    TrackInfo {
      uri: Some(format!("youtube:{id}")),
      id: Some(id.to_string()),
      duration_ms,
      ..station(name, vec!["Artist".to_string()], "")
    }
  }

  fn youtube_app(songs: Vec<TrackInfo>, videos: Option<Vec<TrackInfo>>) -> App {
    let page = |items: Vec<TrackInfo>| Paged {
      total: items.len() as u32,
      items,
      ..Default::default()
    };
    let mut app = App::default();
    app.active_source = Source::YouTube;
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(page(songs)),
      videos: videos.map(page),
      ..Default::default()
    });
    app
  }

  fn lines(app: &App, area: Rect) -> Vec<String> {
    let content: Vec<char> = rendered(app, area).chars().collect();
    content
      .chunks(usize::from(area.width))
      .map(|line| line.iter().collect())
      .collect()
  }

  #[test]
  fn youtube_results_are_two_full_height_columns_with_only_songs_and_videos() {
    let app = youtube_app(
      vec![
        youtube_row("song1", "Song One", 214_000),
        youtube_row("song2", "Song Two", 0),
      ],
      Some(vec![youtube_row("clip1", "Video One", 251_000)]),
    );
    let lines = lines(&app, Rect::new(0, 0, 100, 12));
    assert!(lines[0].contains("Songs (2)") && lines[0].contains("Videos (1)"));
    assert!(lines[11].starts_with('╰') && lines[11].ends_with('╯'));
    assert!(lines[1].contains("Song One - Artist") && lines[1].contains("3:34"));
    assert!(lines[1].contains("Video One - Artist") && lines[1].contains("4:11"));
    let content = lines.concat();
    for spotify_only in [
      "Artists",
      "Albums",
      "Playlists",
      "Podcasts",
      "Cannot display",
    ] {
      assert!(!content.contains(spotify_only), "{spotify_only}: {content}");
    }
  }

  #[test]
  fn youtube_results_stack_on_a_narrow_area() {
    let app = youtube_app(
      vec![youtube_row("song1", "Song One", 214_000)],
      Some(vec![youtube_row("clip1", "Video One", 251_000)]),
    );
    let lines = lines(&app, Rect::new(0, 0, 79, 12));
    assert!(lines[0].contains("Songs (1)") && !lines[0].contains("Videos"));
    assert!(lines[6].contains("Videos (1)"));
  }

  #[test]
  fn youtube_durations_end_at_the_border_with_a_wide_marker_and_a_wide_title() {
    let mut app = youtube_app(
      vec![
        youtube_row("song1", "Song One", 214_000),
        youtube_row(
          "song2",
          "とても長い日本語のタイトルとても長い日本語のタイトル",
          251_000,
        ),
      ],
      None,
    );
    app.user_config.behavior.list_highlight_icon = "=>>".to_string();
    app.view.search_selected_tracks_index = Some(0);
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    terminal
      .draw(|f| draw_search_results(f, &app, Rect::new(0, 0, 60, 8)))
      .unwrap();
    let buffer = terminal.backend().buffer();
    let tail = |y: u16| -> String {
      (55..60)
        .map(|x| buffer.cell((x, y)).unwrap().symbol())
        .collect()
    };
    assert_eq!(tail(1), "3:34│");
    assert_eq!(tail(2), "4:11│");
  }

  #[test]
  fn a_row_keeps_its_duration_inside_the_width() {
    assert_eq!(row_with_duration("Song", 214_000, 12), "Song    3:34");
    assert_eq!(
      row_with_duration("A longer song", 214_000, 12),
      "A long… 3:34"
    );
    let wide = row_with_duration("日本語のタイトル", 214_000, 12);
    assert_eq!(wide, "日本語… 3:34");
    assert_eq!(wide.width(), 12);
    assert_eq!(row_with_duration("Song", 0, 12), "Song");
    assert_eq!(row_with_duration("Song", 214_000, 3), "3:34");
  }

  #[test]
  fn an_empty_youtube_list_says_so_and_a_missing_video_list_stays_blank() {
    let app = youtube_app(vec![], Some(vec![]));
    let content = rendered(&app, Rect::new(0, 0, 100, 8));
    assert!(content.contains("Songs (0)") && content.contains("No songs found"));
    assert!(content.contains("Videos (0)") && content.contains("No videos found"));

    let fallback = youtube_app(vec![youtube_row("song1", "Song One", 0)], None);
    let content = rendered(&fallback, Rect::new(0, 0, 100, 8));
    assert!(content.contains("Videos") && !content.contains("No videos found"));
  }

  #[test]
  fn youtube_music_results_fill_the_area_with_four_blocks_and_mark_the_playing_song() {
    use crate::core::test_helpers::{app_on_youtube_music, youtube_music_track};
    let (mut app, _rx) = app_on_youtube_music(false);
    let area = Rect::new(0, 0, 90, 30);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![
          youtube_music_track("song1", "Song One"),
          youtube_music_track("song2", "Song Two"),
        ],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });
    app
      .liked_song_ids_set_mut()
      .insert("ytmusic:track:song1".to_string());
    let content = rendered(&app, area);
    for panel in ["Songs", "Artists", "Albums", "Playlists"] {
      assert!(content.contains(panel), "{panel}: {content}");
    }
    assert!(!content.contains("Podcasts"), "{content}");
    assert!(!content.contains("Spotify"), "{content}");
    let liked = format!("{}Song One", app.user_config.padded_liked_icon());
    assert!(content.contains(&liked), "{content}");
    assert!(lines(&app, area)[29].starts_with('╰'), "{content}");

    #[cfg(feature = "youtube-music")]
    {
      crate::core::test_helpers::play_on_youtube_music(
        &mut app,
        youtube_music_track("song2", "Song Two"),
      );
      let content = rendered(&app, area);
      assert!(content.contains("▶ Song Two"), "{content}");
      assert!(!content.contains("▶ Song One"), "{content}");
    }
  }

  #[test]
  fn spotify_results_still_render_five_blocks() {
    let app = App::default();
    let content = rendered(&app, Rect::new(0, 0, 90, 30));
    for spotify_panel in ["Songs", "Artists", "Albums", "Playlists", "Podcasts"] {
      assert!(
        content.contains(spotify_panel),
        "{spotify_panel} panel should render under Spotify: {content}"
      );
    }
  }

  #[test]
  fn search_album_types_translate_without_changing_album_titles() {
    use crate::core::i18n::Language;
    use crate::core::plugin_api::AlbumInfo;
    let mut app = App::default();
    app.set_search_results(crate::core::app::SearchResult {
      albums: Some(crate::core::pagination::Paged {
        items: vec![AlbumInfo {
          name: "single {title}".into(),
          album_type: Some("single".into()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      let mut terminal = Terminal::new(TestBackend::new(180, 40)).unwrap();
      terminal
        .draw(|frame| draw_search_results(frame, &app, frame.area()))
        .unwrap();
      let buffer = terminal.backend().buffer();
      let mut text = String::new();
      for y in 0..40 {
        let mut x = 0;
        while x < 180 {
          let symbol = buffer[(x, y)].symbol();
          text.push_str(symbol);
          x += symbol.width().max(1) as u16;
        }
      }
      assert!(text.contains("single {title}"), "{text}");
      assert!(
        text.contains(&format!("({})", app.strings().screens.album_type_single)),
        "{text}"
      );
    }
  }

  fn rendered_input(app: &App, area: Rect) -> String {
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal
      .draw(|f| {
        draw_input_and_help_box(
          f,
          app,
          area,
          // The help and settings boxes only matter for the compact-row
          // decision; the title under test is on the input box itself.
          Rect::new(0, 0, 0, 0),
          Rect::new(0, 0, 0, 0),
        )
      })
      .unwrap();
    let buffer = terminal.backend().buffer();
    (0..area.height)
      .flat_map(|y| (0..area.width).map(move |x| (x, y)))
      .filter_map(|(x, y)| buffer.cell((x, y)).map(|c| c.symbol().to_string()))
      .collect()
  }

  /// A decoded-source list keeps the global spinner off, so its own pending
  /// flag must still draw the search box's double-line loading border.
  #[test]
  fn a_pending_source_playlist_draws_the_loading_border() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, crate::core::user_config::UserConfig::new(), None);
    app.user_config.behavior.show_loading_indicator = true;
    let area = Rect::new(0, 0, 40, 3);
    assert!(!rendered_input(&app, area).contains('═'));

    app.open_source_playlist_tracks("subsonic:playlist:1".into());
    assert!(!app.is_loading);
    assert!(
      rendered_input(&app, area).contains('═'),
      "the open playlist should show the loading border"
    );
  }

  /// A YouTube search runs off the pump with the global spinner off, so its
  /// running task must still draw the loading border.
  #[cfg(feature = "youtube")]
  #[tokio::test]
  async fn a_running_youtube_search_draws_the_loading_border() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, crate::core::user_config::UserConfig::new(), None);
    app.user_config.behavior.show_loading_indicator = true;
    let area = Rect::new(0, 0, 40, 3);
    assert!(!rendered_input(&app, area).contains('═'));

    let search = tokio::spawn(std::future::pending::<()>());
    app.replace_youtube_search(search.abort_handle());
    assert!(!app.is_loading);
    assert!(
      rendered_input(&app, area).contains('═'),
      "the running search should show the loading border"
    );
    search.abort();
  }

  /// The input box title names the search it feeds, so a saved-track search is
  /// not mistaken for a global one.
  #[test]
  fn saved_track_search_input_titles_the_box() {
    let mut app = App::default();
    app.view.input_context = InputContext::SavedTrackSearch;
    app.view.input = "cherry".chars().collect();

    let content = rendered_input(&app, Rect::new(0, 0, 40, 3));

    assert!(
      content.contains("Search Liked Songs"),
      "the input box should title the saved-track search: {content}"
    );
    assert!(
      !content.contains("Search Playlist"),
      "the saved-track search is not the playlist one: {content}"
    );
  }
}
