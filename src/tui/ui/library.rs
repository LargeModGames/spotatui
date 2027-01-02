use crate::core::app::{ActiveBlock, App};
use crate::core::source::Source;
use crate::tui::layout::{is_wide_layout, library_constraints, split_input_help_and_settings};
use ratatui::{
  layout::{Constraint, Layout, Rect},
  Frame,
};

use super::{
  search::draw_input_and_help_box,
  util::{draw_selectable_list, FOLDER_ICON},
};

pub fn draw_library_block(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let current_route = app.get_current_route();
  let highlight_state = (
    current_route.active_block == ActiveBlock::Library,
    current_route.hovered_block == ActiveBlock::Library,
  );
  let rows: Vec<&str> = app
    .library_rows()
    .iter()
    .map(|target| target.localized_name(app.strings()))
    .collect();
  draw_selectable_list(
    f,
    app,
    layout_chunk,
    app.strings().sidebar.library,
    &rows,
    highlight_state,
    Some(app.library_cursor()),
    &app.view.library_scroll_offset,
  );
}

/// Sidebar label for the pinned community playlist.
fn community_pin_label(app: &App) -> String {
  app.strings().sidebar.community_pin.to_string()
}

/// The row that names the way to the account of the active source, while there is none.
fn sign_in_hint(app: &App) -> Option<String> {
  let strings = &app.strings().sidebar;
  let key = app.user_config.keys.manage_devices.to_string();
  if app.active_source != Source::YouTubeMusic {
    return (!app.spotify_connected).then(|| strings.empty_spotify(&key));
  }
  let account = app.youtube_music_account();
  if account.signing_in {
    Some(strings.youtube_music_waiting.to_string())
  } else {
    (!account.signed_in).then(|| strings.empty_youtube_music(&key))
  }
}

pub fn draw_playlist_block(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let strings = &app.strings().sidebar;
  let highlight_state = {
    let current_route = app.get_current_route();
    (
      current_route.active_block == ActiveBlock::MyPlaylists,
      current_route.hovered_block == ActiveBlock::MyPlaylists,
    )
  };

  let mut draw = |title: &str, count: usize, label: &dyn Fn(usize) -> String| {
    super::util::draw_selectable_rows(
      f,
      app,
      layout_chunk,
      title,
      count,
      label,
      highlight_state,
      app.view.selected_playlist_index,
      &app.view.playlist_scroll_offset,
    );
  };
  let key = || app.user_config.keys.manage_devices.to_string();
  match app.active_source {
    Source::Local => {
      let folders = app.local_playlists();
      draw(
        strings.local_files,
        folders.len().max(1),
        &|i| match folders.get(i) {
          Some(p) => format!("{FOLDER_ICON} {}", p.display_name(app.strings())),
          None => strings.empty_local(&key()),
        },
      );
    }
    Source::AppleMusic => {
      let rows = app.apple_music_playlists();
      draw(
        strings.apple_music,
        rows.len().max(1),
        &|i| match rows.get(i) {
          Some(p) => format!(
            "\u{1F3B5} {}",
            strings.playlist_label(Source::AppleMusic, &p.uri, &p.name)
          ),
          None => strings.empty_apple_music(&key()),
        },
      );
    }
    Source::Subsonic => {
      let rows = app.subsonic_playlists();
      draw(
        strings.subsonic,
        rows.len().max(1),
        &|i| match rows.get(i) {
          Some(p) => format!("\u{1F3B5} {}", p.name),
          None => strings.empty_subsonic(&key()),
        },
      );
    }
    Source::Qobuz => {
      let rows = app.qobuz_playlists();
      draw(strings.qobuz, rows.len().max(1), &|i| match rows.get(i) {
        Some(p) => strings
          .playlist_label(Source::Qobuz, &p.uri, &p.name)
          .to_string(),
        None => strings.empty_qobuz(&key()),
      });
    }
    Source::Radio => {
      let rows = app.radio_stations();
      draw(
        strings.radio_stations,
        rows.len().max(1),
        &|i| match rows.get(i) {
          Some(s) => format!("\u{1F4FB} {}", s.name),
          None => strings.empty_radio.to_string(),
        },
      );
    }
    Source::YouTube => {
      let rows = app.youtube_playlists();
      draw(
        strings.youtube_playlists,
        rows.len() + 1,
        &|i| match rows.get(i) {
          Some(p) => format!("\u{1F4FC} {} ({})", p.name, p.track_count),
          None => strings.new_playlist.to_string(),
        },
      );
    }
    Source::Spotify | Source::YouTubeMusic => {
      let order = match app.runtime_state.playlist_sidebar_order {
        crate::core::sort::SidebarPlaylistOrder::Spotify => strings.source_label(app.active_source),
        crate::core::sort::SidebarPlaylistOrder::RecentlyPlayed => {
          app.strings().popups.sort_recently_played
        }
        crate::core::sort::SidebarPlaylistOrder::Name => app.strings().popups.sort_name,
      };
      let title = format!("{} · {}", strings.playlists, order);
      // Before folder data arrives, show the current page with the same pin.
      let fallback = app.playlist_folder_items().is_empty();
      let pin = usize::from(fallback && app.community_pin_visible());
      let page = app
        .playlists()
        .as_ref()
        .map_or(&[][..], |p| p.items.as_slice());
      let len = if fallback {
        page.len() + pin
      } else {
        app.get_playlist_display_count()
      };
      // The last row when signed out is a hint, outside the cursor range.
      let hint = sign_in_hint(app);
      draw(&title, 1 + len + usize::from(hint.is_some()), &|i| {
        if i == 0 {
          return strings.add_playlist.to_string();
        }
        if i > len {
          return hint.clone().unwrap_or_default();
        }
        let row = i - 1;
        if fallback {
          return if row < pin {
            community_pin_label(app)
          } else {
            page[row - pin].name.clone()
          };
        }
        match app
          .get_playlist_display_item_at(row)
          .expect("row inside playlist level")
        {
          crate::core::app::PlaylistFolderItem::Folder(folder) => {
            let name = folder.display_name(app.strings());
            if name.starts_with('\u{2190}') {
              name.into_owned()
            } else {
              format!("{FOLDER_ICON} {}", name)
            }
          }
          crate::core::app::PlaylistFolderItem::Playlist { index, .. } => app
            .all_playlists()
            .get(*index)
            .map(|p| {
              if app.is_playlist_pinned(&p.uri) {
                format!("📌 {}", p.name)
              } else {
                p.name.clone()
              }
            })
            .unwrap_or_else(|| strings.unknown.to_string()),
          crate::core::app::PlaylistFolderItem::CommunityPin => community_pin_label(app),
        }
      });
    }
  }
}

pub fn draw_user_block(f: &mut Frame<'_>, app: &App, layout_chunk: Rect) {
  let lib_constraints = library_constraints(&app.runtime_state);
  if is_wide_layout(app) {
    let [input_area, library_area, playlist_area] = layout_chunk.layout(&Layout::vertical([
      Constraint::Length(3),
      lib_constraints[0],
      lib_constraints[1],
    ]));

    // Search input and help
    let [input_text_area, help_area, settings_area] =
      split_input_help_and_settings(app, input_area);
    draw_input_and_help_box(f, app, input_text_area, help_area, settings_area);
    draw_library_block(f, app, library_area);
    draw_playlist_block(f, app, playlist_area);
  } else {
    let [library_area, playlist_area] = layout_chunk.layout(&Layout::vertical(lib_constraints));
    draw_library_block(f, app, library_area);
    draw_playlist_block(f, app, playlist_area);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::plugin_api::PlaylistInfo;
  use crate::tui::event::Key;
  use ratatui::{backend::TestBackend, Terminal};

  fn rendered(app: &App, area: Rect) -> String {
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal.draw(|f| draw_user_block(f, app, area)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..area.height)
      .flat_map(|y| (0..area.width).map(move |x| (x, y)))
      .filter_map(|(x, y)| buffer.cell((x, y)).map(|c| c.symbol().to_string()))
      .collect()
  }

  #[test]
  fn sidebar_playlist_title_shows_each_order_in_all_three_languages() {
    use crate::core::action::Action;
    use crate::core::i18n::Language;
    use crate::core::sort::{SortContext, SortField};
    let mut app = App::default_connected();
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      for field in [
        SortField::Default,
        SortField::RecentlyPlayed,
        SortField::Name,
      ] {
        app.apply(Action::Sort {
          context: SortContext::SidebarPlaylists,
          field,
        });
        let label = if field == SortField::Default {
          app.strings().sidebar.spotify
        } else {
          app.strings().popups.sort_field(field)
        };
        let title = format!("{} · {}", app.strings().sidebar.playlists, label);
        // Wide characters leave continuation cells in the TestBackend buffer.
        let compact = |text: &str| {
          text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
        };
        assert!(
          compact(&rendered(&app, Rect::new(0, 0, 140, 30))).contains(&compact(&title)),
          "{language:?} {field:?}"
        );
      }
    }
  }

  #[test]
  fn the_youtube_music_sidebar_lists_the_account_and_names_the_way_to_sign_in() {
    use crate::core::test_helpers::app_on_youtube_music;
    let area = Rect::new(0, 0, 60, 40);
    let (mut app, _rx) = app_on_youtube_music(false);

    let content = rendered(&app, area);
    assert!(content.contains("(`d`: sign in)"), "{content}");
    assert!(content.contains("Playlists · YouTube Music"), "{content}");
    assert!(!content.contains("Spotify"), "{content}");
    assert!(!content.contains("Liked Songs"), "{content}");

    app.apply(crate::core::action::Action::YouTubeMusic(
      crate::core::app::YouTubeMusicRequest::SignIn,
    ));
    let content = rendered(&app, area);
    assert!(
      content.contains("Waiting for the sign-in in the browser"),
      "{content}"
    );
    assert!(!content.contains("(`d`: sign in)"), "{content}");

    let (mut app, _rx) = app_on_youtube_music(true);
    *app.all_playlists_mut() = vec![PlaylistInfo {
      uri: "ytmusic:playlist:PLmix".to_string(),
      id: Some("ytmusic:playlist:PLmix".to_string()),
      ..folder("Road trip")
    }];
    *app.playlist_folder_items_mut() = vec![crate::core::app::PlaylistFolderItem::Playlist {
      index: 0,
      current_id: 0,
    }];
    let content = rendered(&app, area);
    for row in ["+ Add Playlist", "Road trip", "Liked Songs", "Artists"] {
      assert!(content.contains(row), "{row}: {content}");
    }
    assert!(!content.contains("sign in"), "{content}");
    assert!(content.contains("Podcasts"), "{content}");
  }

  fn folder(name: &str) -> PlaylistInfo {
    PlaylistInfo {
      generated_name: None,
      uri: format!("file:///music/{name}"),
      name: name.to_string(),
      owner: "local".to_string(),
      track_count: 0,
      id: None,
      owner_id: None,
      collaborative: false,
      public: None,
      image_url: None,
    }
  }

  #[test]
  fn local_source_sidebar_lists_folders_below_the_free_library_rows() {
    let mut app = App::default_connected();
    app.active_source = Source::Local;
    *app.local_playlists_mut() = vec![folder("Jazz")];
    let content = rendered(&app, Rect::new(0, 0, 32, 40));
    assert!(
      content.contains("Jazz"),
      "local folder should render: {content}"
    );
    assert!(
      content.contains("Local Files"),
      "panel title should be Local Files: {content}"
    );
    assert!(
      content.contains("Stats"),
      "the free library rows stay under Local: {content}"
    );
    assert!(
      !content.contains("Liked Songs"),
      "Spotify library entries must be hidden under Local: {content}"
    );
  }

  /// The foreground of the first cell drawing `symbol`, if any cell does.
  fn fg_of(app: &App, area: Rect, symbol: &str) -> Option<ratatui::style::Color> {
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal.draw(|f| draw_user_block(f, app, area)).unwrap();
    let buffer = terminal.backend().buffer();
    buffer
      .content()
      .iter()
      .find(|c| c.symbol() == symbol)
      .map(|c| c.fg)
  }

  #[test]
  fn sidebar_folder_icon_is_a_text_glyph_in_the_theme_text_color() {
    use crate::core::app::{PlaylistFolder, PlaylistFolderItem};
    use crate::core::theme::Color;
    use crate::tui::ui::util::FOLDER_ICON;
    let mut app = App::default();
    app.user_config.theme.text = Color::Rgb(1, 2, 3);
    *app.playlist_folder_items_mut() = vec![PlaylistFolderItem::Folder(PlaylistFolder {
      generated_name: false,
      name: "Moods".into(),
      current_id: 0,
      target_id: 1,
    })];
    let area = Rect::new(0, 0, 40, 40);
    let content = rendered(&app, area);
    // An emoji is drawn as a fixed-color picture no theme can recolor.
    assert!(!content.contains('\u{1F4C1}'), "{content}");
    assert!(
      content.contains(&format!("{FOLDER_ICON} Moods")),
      "{content}"
    );
    assert_eq!(
      fg_of(&app, area, FOLDER_ICON),
      Some(ratatui::style::Color::Rgb(1, 2, 3))
    );
  }

  #[test]
  fn local_source_folder_icon_is_a_text_glyph_in_the_theme_text_color() {
    use crate::core::theme::Color;
    use crate::tui::ui::util::FOLDER_ICON;
    let mut app = App::default_connected();
    app.active_source = Source::Local;
    app.user_config.theme.text = Color::Rgb(1, 2, 3);
    *app.local_playlists_mut() = vec![folder("Jazz")];
    let area = Rect::new(0, 0, 32, 40);
    let content = rendered(&app, area);
    assert!(!content.contains('\u{1F4C1}'), "{content}");
    assert!(
      content.contains(&format!("{FOLDER_ICON} Jazz")),
      "{content}"
    );
    assert_eq!(
      fg_of(&app, area, FOLDER_ICON),
      Some(ratatui::style::Color::Rgb(1, 2, 3))
    );
  }

  #[test]
  fn empty_local_sidebar_names_the_configured_source_key() {
    let mut app = App::default_connected();
    app.active_source = Source::Local;
    app.user_config.keys.manage_devices = Key::Char('D');
    // 60 columns: the 32-column tests above cut this hint off.
    let content = rendered(&app, Rect::new(0, 0, 60, 40));
    assert!(
      content.contains("press `D`"),
      "empty Local hint should name the rebound key: {content}"
    );
    assert!(
      !content.contains("press `d`"),
      "empty Local hint must not still show the default key: {content}"
    );
  }

  #[test]
  fn spotify_source_sidebar_shows_library() {
    let app = App::default_connected(); // Spotify is the default source
    let content = rendered(&app, Rect::new(0, 0, 32, 40));
    assert!(
      content.contains("Liked Songs"),
      "Spotify library entries should render: {content}"
    );
  }

  #[test]
  fn spotify_scope_without_a_session_keeps_only_the_free_library_rows() {
    let app = App::default();
    let content = rendered(&app, Rect::new(0, 0, 32, 40));
    assert!(
      content.contains("Stats") && content.contains("Friends"),
      "Friends and Stats need no session: {content}"
    );
    assert!(
      !content.contains("Liked Songs"),
      "Spotify rows need a session: {content}"
    );
  }

  #[test]
  fn spotify_scope_without_a_session_shows_the_login_hint_with_the_configured_key() {
    let mut app = App::default();
    app.user_config.keys.manage_devices = Key::Char('D');
    app.view.selected_playlist_index = Some(0);
    // The default sidebar on a 120-column terminal, with the cursor gutter.
    let content = rendered(&app, Rect::new(0, 0, 24, 40));
    assert!(
      content.contains("(`D`: log in"),
      "the hint names the rebound key: {content}"
    );
  }

  #[test]
  fn spotify_scope_with_a_session_shows_no_login_hint() {
    let app = App::default_connected();
    let content = rendered(&app, Rect::new(0, 0, 60, 40));
    assert!(!content.contains("log in to Spotify"), "{content}");
  }

  #[test]
  fn pinned_playlists_render_with_a_marker_below_the_community_pin() {
    use crate::core::app::PlaylistFolderItem;
    use crate::core::test_helpers::playlist_info;
    let mut app = App::default();
    *app.all_playlists_mut() = ["Ordinary", "Pinned"]
      .iter()
      .enumerate()
      .map(|(i, name)| playlist_info(&format!("p{i}"), name, "me", false))
      .collect();
    *app.playlist_folder_items_mut() = (0..2)
      .map(|index| PlaylistFolderItem::Playlist {
        index,
        current_id: 0,
      })
      .collect();
    app.runtime_state.pinned_playlists = vec!["spotify:playlist:p1".into()];
    let compact = |text: String| {
      text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
    };
    let content = compact(rendered(&app, Rect::new(0, 0, 60, 40)));
    assert!(content.contains("📌Pinned"), "{content}");
    assert!(content.find("spotatuicommunity").unwrap() < content.find("📌Pinned").unwrap());
    assert!(content.find("📌Pinned").unwrap() < content.find("Ordinary").unwrap());
    app.current_playlist_folder_id = 1;
    *app.playlist_folder_items_mut() = vec![PlaylistFolderItem::Playlist {
      index: 1,
      current_id: 1,
    }];
    assert!(compact(rendered(&app, Rect::new(0, 0, 60, 40))).contains("📌Pinned"));
  }

  #[test]
  fn community_pin_renders_below_add_and_above_playlists() {
    use crate::core::app::PlaylistFolderItem;
    use crate::core::test_helpers::playlist_info;
    let mut app = App::default(); // Spotify default, toggle on by default
    *app.all_playlists_mut() = vec![playlist_info(
      "37i9dQZF1DXcBWIGoYBM5M",
      "My Mix",
      "me",
      false,
    )];
    *app.playlist_folder_items_mut() = vec![PlaylistFolderItem::Playlist {
      index: 0,
      current_id: 0,
    }];
    let content = rendered(&app, Rect::new(0, 0, 40, 40));
    // Top-to-bottom: "+ Add Playlist", then the pin, then the user's playlists.
    let add_idx = content
      .find("Add Playlist")
      .expect("Add Playlist should render");
    let pin_idx = content
      .find("spotatui community")
      .expect("pin should render for Spotify");
    let mix_idx = content.find("My Mix").expect("real playlist should render");
    assert!(add_idx < pin_idx, "Add must be above the pin: {content}");
    assert!(pin_idx < mix_idx, "pin must be above playlists: {content}");
  }

  #[test]
  fn community_pin_absent_under_non_spotify_source() {
    let mut app = App::default();
    app.active_source = Source::Local;
    *app.local_playlists_mut() = vec![folder("Jazz")];
    let content = rendered(&app, Rect::new(0, 0, 40, 40));
    assert!(
      !content.contains("spotatui community"),
      "pin must not render off Spotify: {content}"
    );
  }

  #[test]
  fn community_pin_absent_when_toggle_off() {
    let mut app = App::default();
    app.user_config.behavior.pin_community_playlist = false;
    let content = rendered(&app, Rect::new(0, 0, 40, 40));
    assert!(
      !content.contains("spotatui community"),
      "pin must not render when toggled off: {content}"
    );
  }

  #[test]
  fn community_pin_absent_when_already_following() {
    use crate::core::app::{PlaylistFolderItem, COMMUNITY_PLAYLIST_ID};
    use crate::core::test_helpers::playlist_info;
    let mut app = App::default();
    *app.all_playlists_mut() = vec![playlist_info(
      COMMUNITY_PLAYLIST_ID,
      "Community Follow",
      "spotatui",
      false,
    )];
    *app.playlist_folder_items_mut() = vec![PlaylistFolderItem::Playlist {
      index: 0,
      current_id: 0,
    }];
    let content = rendered(&app, Rect::new(0, 0, 40, 40));
    assert!(
      content.contains("Community Follow"),
      "followed playlist should render: {content}"
    );
    assert!(
      !content.contains("spotatui community"),
      "pin must be suppressed when already following: {content}"
    );
  }

  #[test]
  fn list_shrinking_after_scrolling_resets_offset_and_renders_items() {
    let mut app = App::default_connected();
    app.active_source = Source::Local;
    let area = Rect::new(0, 0, 32, 10);

    // Populate with 20 items and scroll down
    *app.local_playlists_mut() = (0..20).map(|i| folder(&format!("Folder {i}"))).collect();
    app.view.selected_playlist_index = Some(15);
    rendered(&app, area);
    assert!(
      app.view.playlist_scroll_offset.get() > 0,
      "offset should be scrolled down"
    );

    // Shrink the list to 2 items
    *app.local_playlists_mut() = vec![folder("ShrunkA"), folder("ShrunkB")];
    app.view.selected_playlist_index = Some(0);
    let content = rendered(&app, area);

    // Offset must clamp to 0 and render the remaining items instead of blank space
    assert_eq!(
      app.view.playlist_scroll_offset.get(),
      0,
      "offset must clamp back to 0"
    );
    assert!(
      content.contains("ShrunkA"),
      "shrunken list must render top item: {content}"
    );
    assert!(
      content.contains("ShrunkB"),
      "shrunken list must render second item: {content}"
    );
  }
}
