use crate::core::app::{self, ActiveBlock, App, RouteId};
use crate::core::driver::{Driver, TickEnv};
use crate::core::pane::Pane;
use crate::core::user_config::UserConfig;
use crate::infra::network::sync::PartyStatus;
use crate::infra::network::IoEvent;
use crate::tui::event::{self, Key};
use crate::tui::handlers;
use crate::tui::ui;
use anyhow::Result;
use crossterm::{
  event::{
    DisableMouseCapture, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
  },
  execute,
  terminal::{enable_raw_mode, supports_keyboard_enhancement, EnterAlternateScreen, SetTitle},
};
use log::info;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
  cmp::{max, min},
  io::{stdout, BufWriter, Stdout},
  sync::Arc,
  time::Instant,
};
use tokio::sync::Mutex;

/// Whether the terminal renders real pixels. False until the renderer is
/// initialized, and always false in a decode-only build (`art-decode` without
/// `cover-art`), where art is fetched solely for the adaptive theme.
#[cfg(feature = "art-decode")]
fn cover_art_full_image_support() -> bool {
  #[cfg(feature = "cover-art")]
  {
    crate::tui::cover_art::full_image_support()
  }
  #[cfg(not(feature = "cover-art"))]
  {
    false
  }
}

fn back_key_clears_playlist_filter(app: &mut App, active_block: ActiveBlock) -> bool {
  active_block == ActiveBlock::TrackTable && handlers::clear_active_track_filter(app)
}

/// The runner normally handles the configurable back key before `handle_app`.
/// Help's inline filter must get first chance while it is being edited (so `q`
/// can be query text), when opening the filter, and when Esc should clear a
/// confirmed filter rather than close Help.
fn help_menu_captures_key_before_back(app: &App, key: Key) -> bool {
  app.get_current_route().active_block == ActiveBlock::HelpMenu
    && (app.view.help_filter_editing
      || key == app.user_config.keys.search
      || (key == Key::Esc && !app.view.help_filter.is_empty()))
}

/// The DJ screen is a typing surface, exactly like `ActiveBlock::Input`, and the
/// runner's back-key branch has to leave it alone for the same reason: the default
/// back key is `q`, and both the prompt ("play me some Queen") and the picker's
/// free-text model step ("qwen2.5-coder") need that character to be text. Without
/// this the key never reaches `handle_app`, so the picker's "swallows everything"
/// guarantee is void — the route pops out from under an open modal.
///
/// Leaving the screen still works: `ai_dj::handler` pops the stack on Esc once
/// there is nothing left to abandon.
#[cfg(feature = "ai-dj")]
fn dj_captures_key_before_back(app: &App) -> bool {
  app.get_current_route().active_block == ActiveBlock::AiDj
}

/// An open plugin popup or sort menu gets every key, the back key included.
fn modal_captures_key_before_back(app: &App) -> bool {
  app.plugin_popup.is_some() || app.get_current_route().active_block == ActiveBlock::SortMenu
}

// Prevents the 'Create Playlist' form from being closed accidentally
// when the user types 'q'.
fn create_playlist_captures_key_before_back(app: &App) -> bool {
  app.get_current_route().active_block == ActiveBlock::CreatePlaylistForm
}

/// The Friends search box and the add-friend dialog take text: while either is
/// up, a typed `q` is the letter, not "back". The idle list keeps `q` as back.
fn friends_captures_key_before_back(app: &App) -> bool {
  app.get_current_route().active_block == ActiveBlock::Friends
    && (app.view.friend_add_dialog_visible || !app.view.friend_search_input.is_empty())
}

/// The Party popup's join code and guest name take text: while either holds
/// input in the entry states, a typed `q` is the letter, not "back". The idle
/// menu and a running party keep `q`.
fn party_captures_key_before_back(app: &App) -> bool {
  app.get_current_route().active_block == ActiveBlock::Party
    && matches!(
      app.party_status(),
      PartyStatus::Disconnected | PartyStatus::Connecting
    )
    && (!app.view.party_input.is_empty() || !app.view.party_join_name.is_empty())
}

/// Blocks that must see the configurable back key *before* the runner acts on it
/// themselves. Ordering is the whole point, so this is one predicate rather than
/// two conditions spelled out at the call site: a screen that is missing here has
/// its route popped instead of receiving the key, however well its own handler
/// copes with it.
fn key_reaches_handlers_before_back(app: &App, key: Key) -> bool {
  if create_playlist_captures_key_before_back(app) {
    return true;
  }
  if friends_captures_key_before_back(app) {
    return true;
  }
  if party_captures_key_before_back(app) {
    return true;
  }
  if modal_captures_key_before_back(app) {
    return true;
  }
  #[cfg(feature = "ai-dj")]
  if dj_captures_key_before_back(app) {
    return true;
  }
  if handlers::playlist_picker_captures_key(app, key) {
    return true;
  }
  help_menu_captures_key_before_back(app, key)
}

/// Ratatui hides the cursor at the end of other frames. Only these editors
/// can leave it visible while the next frame is written.
fn frame_may_show_cursor(active_block: ActiveBlock) -> bool {
  matches!(
    active_block,
    ActiveBlock::Input | ActiveBlock::CreatePlaylistForm
  )
}

/// Returns the cursor position when the focused search box is drawable.
fn frame_cursor_position(app: &App, active_block: ActiveBlock) -> Option<(u16, u16)> {
  if active_block != ActiveBlock::Input {
    return None;
  }

  let input = crate::tui::layout::compute_main_layout(app)?.input?;
  if input.width < 3 || input.height < 3 {
    return None;
  }

  Some((
    input.x + 1 + app.view.input_cursor_position - app.view.input_scroll_offset.get(),
    input.y + 1,
  ))
}

/// Build the tick's video demand from the active route and probed terminal protocol.
#[cfg(feature = "youtube-video")]
fn video_need(app: &App) -> Option<crate::core::video::VideoNeed> {
  use crate::core::video::{VideoClass, VideoNeed};
  if !app.is_video_route() {
    return None;
  }
  let class = match crate::tui::image_layer::frame_protocol() {
    Some((tidewarp_term::Protocol::Sixel, _)) => VideoClass::Sixel,
    Some((tidewarp_term::Protocol::Kitty, _)) => VideoClass::Kitty,
    None => VideoClass::Cells,
  };
  Some(VideoNeed {
    class,
    kitty_files: crate::tui::image_layer::kitty_files_supported(),
  })
}

/// Whether this frame moves and needs the animation tick rate.
fn animation_active(app: &App) -> bool {
  let current_route = app.get_current_route();
  // The banner animates whenever the Home screen is displayed, regardless
  // of which block has focus (on Home the focused block is usually Empty
  // or Library, not Home), so gate the fast tick on the route. A disabled
  // banner gradient renders statically and needs no fast tick.
  // A pane animates only while it moves: the visualizer while a track
  // plays or its bars fall, the lyrics while they follow playback, ease,
  // or are browsed by hand.
  let pane_shows = |pane| crate::tui::layout::visible_pane_area(app, pane).is_some();
  let lyrics_move = app.playing_as_of_last_tick()
    || app.view.lyrics_view.is_easing()
    || app.view.lyrics_view.manual_index.is_some();
  (current_route.id == RouteId::Home && app.user_config.behavior.banner_gradient)
    || current_route.active_block == ActiveBlock::Analysis
    || (app.visualizer_moves() && pane_shows(Pane::Visualizer))
    || (lyrics_move
      && (current_route.id == RouteId::LyricsView || pane_shows(Pane::Lyrics))
      && app.lyrics_status() == crate::core::app::LyricsStatus::Found)
    || app.view.liked_song_animation_frame.is_some()
    || app.theme_fade_active()
    || {
      #[cfg(feature = "youtube-video")]
      {
        app.video_frames_live()
      }
      #[cfg(not(feature = "youtube-video"))]
      {
        false
      }
    }
}

/// Whether this frame draws or clears an animated pixel layer and needs one DEC 2026 pair.
#[cfg(any(feature = "milkdrop", feature = "youtube-video"))]
fn frame_needs_sync(app: &App, active_block: ActiveBlock) -> bool {
  let milkdrop = {
    #[cfg(feature = "milkdrop")]
    {
      (app.view.milkdrop
        && (active_block == ActiveBlock::Analysis
          || crate::tui::layout::visible_pane_area(app, Pane::Visualizer).is_some()))
        || ui::milkdrop::has_active_image()
    }
    #[cfg(not(feature = "milkdrop"))]
    {
      let _ = (app, active_block);
      false
    }
  };
  let video = {
    #[cfg(feature = "youtube-video")]
    {
      app.is_video_route() || ui::video::has_active_image()
    }
    #[cfg(not(feature = "youtube-video"))]
    {
      false
    }
  };
  milkdrop || video
}

/// Draw one frame of the screen that `active_block` names.
fn draw_frame(f: &mut ratatui::Frame<'_>, app: &mut App, active_block: ActiveBlock) {
  use ratatui::{prelude::Style, widgets::Block};
  // The layout reads `app.view.size`, so it must be the size of this frame.
  sync_viewport(app, f.area());
  if active_block == ActiveBlock::HelpMenu {
    ui::ensure_help_menu_model(app);
  }
  f.render_widget(
    Block::default().style(Style::default().bg(app.user_config.theme.background.into())),
    f.area(),
  );

  match active_block {
    ActiveBlock::HelpMenu => ui::draw_help_menu(f, app),
    ActiveBlock::Queue => ui::draw_queue(f, app),
    ActiveBlock::Party => {
      ui::draw_main_layout(f, app);
      ui::draw_party(f, app);
    }
    ActiveBlock::Error => ui::draw_error_screen(f, app),
    ActiveBlock::SelectDevice => ui::draw_device_list(f, app),
    ActiveBlock::Analysis => ui::audio_analysis::draw(f, app),
    ActiveBlock::LyricsView => ui::draw_lyrics_view(f, app),
    ActiveBlock::MiniPlayer => ui::draw_miniplayer(f, app),
    #[cfg(feature = "cover-art")]
    ActiveBlock::CoverArtView => ui::draw_cover_art_view(f, app),
    #[cfg(feature = "youtube-video")]
    ActiveBlock::Video if app.view.video_fullscreen => ui::video::draw_video_fullscreen(f, app),
    ActiveBlock::AnnouncementPrompt => ui::draw_announcement_prompt(f, app),
    ActiveBlock::RecapPrompt => {
      ui::draw_main_layout(f, app);
      ui::draw_recap_prompt(f, app);
    }
    ActiveBlock::CommunityPinPrompt => {
      ui::draw_main_layout(f, app);
      ui::draw_community_pin_prompt(f, app);
    }
    ActiveBlock::ExitPrompt => ui::draw_exit_prompt(f, app),
    ActiveBlock::Settings => ui::settings::draw_settings(f, app),
    ActiveBlock::PluginScreen => ui::draw_plugin_screen(f, app),
    ActiveBlock::CreatePlaylistForm => {
      ui::draw_main_layout(f, app);
      ui::draw_create_playlist_form(f, app);
    }
    _ => ui::draw_main_layout(f, app),
  }

  ui::draw_soloist_pairing(f, app);
  ui::draw_soloist_offer(f, app);
  // Plugin popup overlays every screen.
  ui::draw_plugin_popup(f, app);

  // Cursor management lives inside the frame: ratatui shows and moves the
  // terminal cursor when a widget requests a position and hides it when
  // none does. The old post-draw hide/show pair ran on every animation
  // frame (16 ms on Home), and the alternating toggle reset the
  // terminal's blink phase each frame, so the cursor strobed.
  if let Some(position) = frame_cursor_position(app, active_block) {
    f.set_cursor_position(position);
  }
}

/// Store the size of the frame to draw and update what depends on it.
fn sync_viewport(app: &mut App, area: ratatui::layout::Rect) {
  let size = crate::core::geometry::Viewport {
    width: area.width,
    height: area.height,
  };
  if app.view.size == size {
    return;
  }
  app.view.help_menu_offset = 0;
  app.view.help_menu_page = 0;
  app.view.size = size;

  let potential_limit = max((size.height as i32) - 13, 0) as u32;
  let max_limit = min(potential_limit, 50);
  let large_search_limit = min((f32::from(size.height) / 1.4) as u32, max_limit);
  let small_search_limit = min((f32::from(size.height) / 2.85) as u32, max_limit / 2);

  app.dispatch(IoEvent::UpdateSearchLimits(
    large_search_limit,
    small_search_limit,
  ));

  app.view.help_menu_max_lines = (size.height as u32).saturating_sub(8);
}

/// One keypress, from the runner's event loop. Returns `true` when the user asked
/// to quit and the loop must break.
///
/// Extracted from the loop so the ordering of these branches is testable: the bug
/// this guards against is not "does the DJ handler cope with `q`" but "does `q`
/// ever get as far as the DJ handler". `Key::Ctrl('c')` stays at the call site,
/// because it is an unconditional quit that predates any of this.
fn dispatch_key(key: Key, app: &mut App) -> bool {
  let key = match key.plain_arrow() {
    Some(plain) if !handlers::pane_arrows_apply(app) => plain,
    _ => key,
  };
  let current_active_block = app.get_current_route().active_block;

  if current_active_block == ActiveBlock::ExitPrompt {
    match key {
      Key::Enter | Key::Char('y') | Key::Char('Y') => {
        app.close_io_channel();
        return true;
      }
      Key::Esc | Key::Char('n') | Key::Char('N') => {
        app.pop_navigation_stack();
      }
      _ if key == app.user_config.keys.back => {
        app.pop_navigation_stack();
      }
      _ => {}
    }
  } else if app.soloist_offer_shows() || app.soloist_pairing_device().is_some() {
    // A Soloist modal sits over every screen, an open input included.
    handlers::handle_app(key, app);
  } else if current_active_block == ActiveBlock::Input {
    handlers::input_handler(key, app);
  } else if key_reaches_handlers_before_back(app, key) {
    handlers::handle_app(key, app);
  } else if key == app.user_config.keys.back {
    if !handlers::leave_focused_pane(app)
      && !back_key_clears_playlist_filter(app, current_active_block)
    {
      if current_active_block == ActiveBlock::Settings {
        handlers::handle_app(key, app);
      } else if app.get_current_route().active_block == ActiveBlock::AnnouncementPrompt {
        handlers::dismiss_announcement(app);
      } else if let ActiveBlock::Dialog(dialog_context) = current_active_block {
        handlers::dismiss_dialog(app, dialog_context);
      } else if current_active_block == ActiveBlock::Video {
        handlers::handle_escape(app);
      } else if app.get_current_route().active_block != ActiveBlock::Input {
        let pop_result = match app.pop_navigation_stack() {
          Some(ref x) if x.id == RouteId::Search => app.pop_navigation_stack(),
          Some(x) => Some(x),
          None => None,
        };
        if pop_result.is_none() {
          app.push_navigation_stack(RouteId::ExitPrompt, ActiveBlock::ExitPrompt);
        }
      }
    }
  } else {
    handlers::handle_app(key, app);
  }
  false
}

/// The terminal state `start_ui` leaves for the exit path; fields drop in the order the old locals did.
pub struct TerminalSession {
  _events: event::Events,
  _terminal: Terminal<CrosstermBackend<BufWriter<Stdout>>>,
  keyboard_enhancement_enabled: bool,
}

impl TerminalSession {
  /// Undoes the terminal setup of `start_ui`.
  pub fn restore(&self, driver: &mut Driver) {
    if let Some(title) = driver.window_title_reset() {
      let _ = execute!(stdout(), SetTitle(title));
    }
    let _ = execute!(stdout(), DisableMouseCapture);
    if self.keyboard_enhancement_enabled {
      let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    #[cfg(feature = "milkdrop")]
    ui::milkdrop::clear(&mut stdout());
    #[cfg(feature = "youtube-video")]
    ui::video::clear(&mut stdout());
    ratatui::restore();
  }
}

/// Wait for a pause in scrolling before resolving the row in sidebar order. `focus`
/// is a row and the time it became selected, with no time once the row was due.
#[cfg(feature = "youtube-music")]
fn playlist_focus_due(
  focus: &mut Option<(usize, Option<Instant>)>,
  selected: Option<usize>,
  now: Instant,
) -> bool {
  const PAUSE: std::time::Duration = std::time::Duration::from_millis(200);
  match (selected, *focus) {
    (Some(row), Some((old, start))) if old == row => {
      if start.is_some_and(|at| now.saturating_duration_since(at) >= PAUSE) {
        *focus = Some((row, None));
        return true;
      }
    }
    _ => *focus = selected.map(|row| (row, Some(now))),
  }
  false
}

/// Runs the terminal loop; the returned session keeps the terminal alive until the exit path restores it.
pub async fn start_ui(
  user_config: UserConfig,
  app: &Arc<Mutex<App>>,
  driver: &mut Driver,
) -> Result<TerminalSession> {
  // Crossterm formats a cell as many small writes. Buffer them until Ratatui
  // flushes the frame, without locking stdout across input or async waits.
  // The runtime panic hook already restores the terminal.
  enable_raw_mode()?;
  let mut output = BufWriter::with_capacity(32 * 1024, stdout());
  let mut terminal = execute!(output, EnterAlternateScreen)
    .and_then(|_| Terminal::new(CrosstermBackend::new(output)))
    .inspect_err(|_| ratatui::restore())?;
  // Probe the terminal's image protocol only now that the terminal is set up;
  // `App` construction must not touch stdout.
  #[cfg(feature = "cover-art")]
  crate::tui::cover_art::init_renderer();
  #[cfg(any(feature = "milkdrop", feature = "youtube-video"))]
  crate::tui::image_layer::probe_frame_files(&mut stdout());
  execute!(stdout(), EnableMouseCapture)?;
  let keyboard_enhancement_supported = supports_keyboard_enhancement().unwrap_or(false);
  let keyboard_enhancement_enabled = keyboard_enhancement_supported
    && execute!(
      stdout(),
      PushKeyboardEnhancementFlags(
        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
          | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
          | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
      )
    )
    .is_ok();
  if keyboard_enhancement_enabled {
    info!("enabled keyboard enhancement flags");
  }
  {
    let mut app = app.lock().await;
    app.view.terminal_input_caps.keyboard_enhancement_supported = keyboard_enhancement_supported;
    app.view.terminal_input_caps.keyboard_enhancement_enabled = keyboard_enhancement_enabled;
    app.view.terminal_input_caps.ctrl_punct_reliable = app::CapabilityState::Unknown;
    app.keep_pane_focus_in_layout();
    app.open_now_playing_panel_on_startup();
  }
  let mut route_depth = app.lock().await.navigation_depth();

  let mut events = event::Events::new(user_config.behavior.tick_rate_milliseconds);
  let inspector = crate::tui::dev_inspect::Inspector::from_env(events.sender());
  let mut pending_snapshot = None;

  #[cfg(feature = "youtube-music")]
  let mut playlist_focus = None;
  let mut is_first_render = true;
  let mut cursor_may_be_visible = true;

  loop {
    // The cursor must be invisible while the frame diff is written. Ratatui
    // applies the diff first and shows or hides the cursor afterwards, so a
    // cursor left visible by the previous frame travels over every freshly
    // written cell run and shows up as a strobing block inside the animated
    // banner. Hide it here, before the app lock; the draw closure below
    // re-shows it at the input position after the write.
    if cursor_may_be_visible {
      terminal.hide_cursor()?;
    }

    let title_update = {
      let mut app = app.lock().await;

      handlers::show_main_for_new_screen(&mut app, route_depth);
      route_depth = app.navigation_depth();

      let active_block = app.get_current_route().active_block;

      // Drop protocol caches for art the store no longer holds; rebuilds are
      // lazy, so this is a no-op whenever the art is unchanged.
      #[cfg(feature = "cover-art")]
      crate::tui::cover_art::sync(&app.cover_art);

      cursor_may_be_visible = frame_may_show_cursor(active_block);

      #[cfg(any(feature = "milkdrop", feature = "youtube-video"))]
      let sync_frame = frame_needs_sync(&app, active_block);
      #[cfg(any(feature = "milkdrop", feature = "youtube-video"))]
      if sync_frame {
        let _ = crossterm::queue!(stdout(), crossterm::terminal::BeginSynchronizedUpdate);
      }
      let mut title_update = None;
      let mut tick_rate = app.user_config.behavior.tick_rate_milliseconds;
      let inspection =
        inspector
          .as_ref()
          .zip(pending_snapshot.take())
          .map(|(inspector, snapshot)| {
            let route = format!("{:?}/{:?}", app.get_current_route().id, active_block);
            (inspector, snapshot, route)
          });
      let draw_and_flush = (|| -> Result<()> {
        let frame = terminal.draw(|f| {
          draw_frame(f, &mut app, active_block);
          if animation_active(&app) {
            tick_rate = app.user_config.behavior.animation_tick_rate_milliseconds;
          }
          title_update = driver.next_window_title(&app);
          // Ratatui still has to diff the frame and flush it to the terminal.
          // Playback and network events can use the app while that I/O waits.
          drop(app);
        })?;
        #[cfg(feature = "milkdrop")]
        ui::milkdrop::flush(frame.buffer, &mut stdout())?;
        #[cfg(feature = "youtube-video")]
        ui::video::flush(frame.buffer, &mut stdout())?;
        if let Some((inspector, snapshot, route)) = inspection {
          inspector.write_frame(&snapshot, &route, frame.buffer);
        }
        Ok(())
      })();
      #[cfg(any(feature = "milkdrop", feature = "youtube-video"))]
      if sync_frame {
        let _ = execute!(stdout(), crossterm::terminal::EndSynchronizedUpdate);
      }
      draw_and_flush?;

      events.set_tick_rate(tick_rate);
      title_update
    };
    if let Some(title) = title_update {
      execute!(stdout(), SetTitle(title.as_str()))?;
    }

    // Start the initial fetches and plugins after the first frame, before
    // blocking on terminal input or a potentially slow idle tick.
    if is_first_render {
      let mut app = app.lock().await;
      driver.dispatch_startup(&mut app);
      is_first_render = false;
    }

    match events.next()? {
      event::Event::Input(key) => {
        let mut app = app.lock().await;
        if key == Key::Ctrl('c') {
          app.close_io_channel();
          break;
        }

        // `break` before the scripting hook below, not after: a quit must not run
        // one more round of pending plugin commands on its way out.
        if dispatch_key(key, &mut app) {
          break;
        }
        driver.run_pending_script_commands(&mut app);
      }
      event::Event::Snapshot(snapshot) => pending_snapshot = Some(snapshot),
      event::Event::Mouse(mouse) => {
        let mut app = app.lock().await;
        if !app.user_config.behavior.disable_mouse_inputs {
          handlers::mouse_handler(mouse, &mut app);
        }
      }
      event::Event::Tick(elapsed) => {
        // The frontend owns the macOS main thread, so its run loop is pumped
        // here rather than by the driver.
        #[cfg(all(feature = "macos-media", target_os = "macos"))]
        {
          use objc2_foundation::{NSDate, NSRunLoop};
          NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
        }

        let mut app = app.lock().await;
        // The visualizer bar count is frontend geometry (terminal width and
        // layout margin), so it is resolved here and injected.
        #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
        let viz_bars = ui::audio_analysis::visualizer_inner_width(&app).map(|width| {
          ui::audio_analysis::visualizer_bar_count(app.user_config.behavior.visualizer_style, width)
        });
        #[cfg(feature = "youtube-video")]
        let video = video_need(&app);
        driver.tick(
          &mut app,
          elapsed,
          TickEnv {
            now: Instant::now(),
            #[cfg(any(feature = "audio-viz", feature = "audio-viz-cpal"))]
            viz: viz_bars.map(crate::core::driver::VizNeed::Bars),
            #[cfg(feature = "art-decode")]
            cover_art_full_image_support: cover_art_full_image_support(),
            #[cfg(feature = "youtube-video")]
            video,
          },
        );
        #[cfg(feature = "youtube-music")]
        {
          let focused = app.active_source == crate::core::source::Source::YouTubeMusic
            && app.get_current_route().active_block == ActiveBlock::MyPlaylists;
          let selected = app.view.selected_playlist_index.filter(|_| focused);
          if playlist_focus_due(&mut playlist_focus, selected, Instant::now()) {
            if let Some(uri) = app.selected_sidebar_playlist_id() {
              app.prefetch_playlist(uri);
            }
          }
        }
        #[cfg(feature = "milkdrop")]
        if app.view.milkdrop && !app.is_video_route() {
          if let Some(audio) = driver.recent_audio() {
            ui::milkdrop::feed(&audio);
          }
        }
      }
    }
  }

  Ok(TerminalSession {
    _events: events,
    _terminal: terminal,
    keyboard_enhancement_enabled,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::action::Action;
  use crate::core::app::{DialogContext, TrackTableContext};
  use crate::core::geometry::Viewport;
  use crate::core::plugin_api::PluginPopup;
  use crate::core::sort::SortContext;
  use std::{sync::mpsc::channel, time::SystemTime};

  fn app() -> App {
    let (tx, _rx) = channel();
    App::new(
      tx,
      crate::core::user_config::UserConfig::new(),
      Some(SystemTime::now()),
    )
  }

  fn search_app(width: u16, height: u16) -> App {
    let mut app = app();
    app.view.size = Viewport { width, height };
    app.view.input_cursor_position = 7;
    app.view.input_scroll_offset.set(2);
    app
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_pause_in_sidebar_scrolling_prefetches_only_the_final_playlist_once() {
    let now = Instant::now();
    let mut focus = None;
    let mut due =
      |row, ms| playlist_focus_due(&mut focus, row, now + std::time::Duration::from_millis(ms));
    assert!(!due(Some(1), 0));
    assert!(!due(Some(2), 100));
    assert!(!due(Some(2), 210));
    assert!(due(Some(2), 301));
    assert!(!due(Some(2), 2000));
    assert!(!due(None, 2100));
    assert!(!due(Some(2), 2500));
    assert!(due(Some(2), 2700));
  }

  #[test]
  fn a_frame_narrower_than_the_last_known_size_draws_without_a_panic() {
    let mut app = app();
    app.view.size = Viewport {
      width: 110,
      height: 51,
    };
    app.current_playback_context = Some(crate::core::test_helpers::playing_with_art("a", "u"));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(105, 51)).unwrap();

    terminal
      .draw(|f| draw_frame(f, &mut app, ActiveBlock::Home))
      .unwrap();
  }

  #[test]
  fn alt_arrow_is_a_plain_arrow_where_no_pane_uses_it() {
    let mut app = app();
    app.view.input = "abc".chars().collect();
    app.view.input_idx = 3;
    app.view.input_cursor_position = 3;
    app.set_current_route_state(Some(ActiveBlock::Input), None);

    dispatch_key(Key::AltArrow(crate::core::input::Arrow::Left), &mut app);

    assert_eq!(app.view.input_idx, 2);
  }

  #[test]
  fn a_visualizer_pane_ticks_fast_only_while_a_track_plays_or_its_bars_fall() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    assert!(!animation_active(&app));

    app.spectrum_data = Some(crate::infra::audio::SpectrumData {
      bands: vec![0.0, 0.4],
      ..Default::default()
    });
    assert!(animation_active(&app));

    app.spectrum_data = None;
    app.note_analysis_clock(true, Instant::now());
    assert!(animation_active(&app));
  }

  #[test]
  fn full_screen_lyrics_return_to_the_idle_tick_after_a_paused_scroll() {
    let mut app = App::default();
    app.push_navigation_stack(RouteId::LyricsView, ActiveBlock::LyricsView);
    app.set_lyrics(
      app::LyricsStatus::Found,
      Some(vec![(0, "one".into()), (5_000, "two".into())]),
      true,
    );
    app.view.lyrics_view.snap_to(0.0);
    assert!(!animation_active(&app));
    app
      .view
      .lyrics_view
      .ease_toward(1.0, std::time::Duration::from_millis(16));
    assert!(animation_active(&app));
    app.view.lyrics_view.snap_to(1.0);
    assert!(!animation_active(&app));
    app.note_analysis_clock(true, Instant::now());
    assert!(animation_active(&app));
  }

  #[test]
  fn a_paused_lyrics_pane_ticks_fast_only_while_it_is_browsed() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    app.change_pane_layout(|tree| tree.close(Pane::Visualizer));
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    app.set_lyrics(
      app::LyricsStatus::Found,
      Some(vec![(0, "one".to_string()), (5_000, "two".to_string())]),
      false,
    );
    app.view.lyrics_view.snap_to(0.0);

    assert!(!animation_active(&app));

    app.view.lyrics_view.manual_index = Some(1);

    assert!(animation_active(&app));
  }

  #[test]
  fn a_screen_that_covers_the_panes_drops_their_fast_tick_and_capture() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    app.note_analysis_clock(true, Instant::now());
    app.push_navigation_stack(RouteId::Settings, ActiveBlock::Settings);

    assert!(!animation_active(&app));
    assert_eq!(ui::audio_analysis::visualizer_inner_width(&app), None);
  }

  #[test]
  fn back_key_in_a_focused_pane_returns_the_focus_without_a_pop() {
    let mut app = crate::tui::layout::app_with_panes(160, 50);
    app.view.focused_pane = Pane::Visualizer;
    let route = app.get_current_route().id.clone();

    dispatch_key(app.user_config.keys.back, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Main);
    assert_eq!(app.get_current_route().id, route);
  }

  #[test]
  fn back_key_clears_playlist_filter_before_navigation_pop() {
    let mut app = app();
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.playlist_track_table_id = Some("37i9dQZF1DX4WYpdgoIcn6".to_string());
    app.active_playlist_track_filter = Some("query".to_string());
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    assert!(back_key_clears_playlist_filter(
      &mut app,
      ActiveBlock::TrackTable
    ));

    assert!(app.active_playlist_track_filter.is_none());
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
  }

  #[test]
  fn back_key_clears_the_saved_track_filter_before_navigation_pop() {
    let mut app = app();
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    app.apply_saved_track_search_results("query".to_string(), vec![]);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    assert!(back_key_clears_playlist_filter(
      &mut app,
      ActiveBlock::TrackTable
    ));

    assert!(!app.is_saved_track_filter_active());
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
  }

  #[test]
  fn escape_keeps_liked_rows_when_liked_songs_opened_after_a_playlist_search() {
    use crate::core::action::LibraryTarget;
    use crate::core::pagination::Paged;
    use crate::core::plugin_api::{PlayableInfo, TrackInfo};

    let mut app = app();
    let playlist_id = "37i9dQZF1DX4WYpdgoIcn6".to_string();
    app.playlist_track_table_id = Some(playlist_id);
    // A playlist search left over from before the user switched to Liked Songs,
    // with cached playlist rows that clearing the filter would otherwise
    // restore into the table.
    app.active_playlist_track_filter = Some("leftover".to_string());
    app.playlist_track_pages.upsert_page_by_offset(Paged {
      items: vec![(
        0,
        PlayableInfo::Track(TrackInfo {
          generated_name: None,
          uri: None,
          name: "Playlist Track".to_string(),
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
        }),
      )],
      limit: 1,
      next: None,
      offset: 0,
      previous: None,
      total: 1,
    });

    app.open_library_section(LibraryTarget::LikedSongs);

    handlers::handle_app(Key::Esc, &mut app);

    // The leftover playlist filter must not survive opening Liked Songs, so Esc
    // must not swap the liked rows out for the playlist's cached rows.
    assert!(app.active_playlist_track_filter.is_none());
    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::SavedTracks)
    );
    assert!(app.track_table.tracks.is_empty());
  }

  #[test]
  fn back_key_without_a_filter_falls_through_to_navigation() {
    let mut app = app();
    app.track_table.context = Some(TrackTableContext::SavedTracks);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    assert!(!back_key_clears_playlist_filter(
      &mut app,
      ActiveBlock::TrackTable
    ));

    // A filter is none of the back key's business off the TrackTable block.
    app.apply_saved_track_search_results("query".to_string(), vec![]);

    assert!(!back_key_clears_playlist_filter(
      &mut app,
      ActiveBlock::MyPlaylists
    ));
    assert!(app.is_saved_track_filter_active());
  }

  // Both help tests assert through `key_reaches_handlers_before_back`, the function
  // the runner actually consults, rather than through
  // `help_menu_captures_key_before_back` directly. On the Help route the two agree,
  // but only the outer one fails when Help stops being wired into the gate at all,
  // which is the way this protection would realistically be lost.
  #[test]
  fn both_editors_leave_a_cursor_to_hide_before_the_next_frame() {
    let mut app = search_app(160, 50);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
    for block in [
      ActiveBlock::Input,
      ActiveBlock::Home,
      ActiveBlock::CreatePlaylistForm,
      ActiveBlock::ExitPrompt,
    ] {
      terminal
        .draw(|frame| draw_frame(frame, &mut app, block))
        .unwrap();
      assert_eq!(
        frame_may_show_cursor(block),
        terminal.backend().cursor_visible()
      );
    }
  }

  #[test]
  fn input_frame_places_the_cursor_after_the_visible_prefix() {
    let app = search_app(160, 50);
    let input = crate::tui::layout::compute_main_layout(&app)
      .expect("main layout")
      .input
      .expect("input area");

    assert_eq!(
      frame_cursor_position(&app, ActiveBlock::Input),
      Some((input.x + 1 + 5, input.y + 1))
    );
  }

  #[test]
  fn the_search_cursor_follows_the_input_box_when_the_playbar_is_on_top() {
    let mut app = search_app(160, 50);
    app.user_config.behavior.playbar_position = "top".to_string();

    let input = crate::tui::layout::compute_main_layout(&app)
      .expect("main layout")
      .input
      .expect("input area");

    assert_eq!(
      frame_cursor_position(&app, ActiveBlock::Input),
      Some((input.x + 6, input.y + 1))
    );
  }

  #[test]
  fn the_search_cursor_follows_the_input_box_when_the_sidebar_is_on_the_right() {
    let mut app = search_app(160, 50);
    app.user_config.behavior.sidebar_position = "right".to_string();

    let input = crate::tui::layout::compute_main_layout(&app)
      .expect("main layout")
      .input
      .expect("input area");

    assert_eq!(
      frame_cursor_position(&app, ActiveBlock::Input),
      Some((input.x + 6, input.y + 1))
    );
  }

  #[test]
  fn the_search_cursor_follows_the_input_row_in_a_narrow_terminal_with_the_playbar_on_top() {
    let mut app = search_app(100, 40);
    app.user_config.behavior.playbar_position = "top".to_string();

    let input = crate::tui::layout::compute_main_layout(&app)
      .expect("main layout")
      .input
      .expect("input area");

    assert_eq!(
      frame_cursor_position(&app, ActiveBlock::Input),
      Some((input.x + 6, input.y + 1))
    );
  }

  #[test]
  fn the_search_cursor_stays_hidden_when_the_sidebar_is_hidden() {
    let mut app = search_app(160, 50);
    app.user_config.behavior.sidebar_position = "hidden".to_string();
    app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));

    assert_eq!(frame_cursor_position(&app, ActiveBlock::Input), None);
  }

  #[test]
  fn non_input_frames_leave_the_cursor_hidden() {
    let mut app = app();
    app.view.input_cursor_position = 7;

    for block in [
      ActiveBlock::Home,
      ActiveBlock::TrackTable,
      ActiveBlock::Library,
    ] {
      assert_eq!(frame_cursor_position(&app, block), None);
    }
  }

  #[test]
  fn back_key_closes_a_confirmation_dialog_and_clears_its_state() {
    let mut app = app();
    app.push_navigation_stack(
      RouteId::Dialog,
      ActiveBlock::Dialog(DialogContext::RemoveTrackFromPlaylistConfirm),
    );
    app.view.dialog = Some("Song".to_string());
    app.view.confirm = true;

    assert!(!dispatch_key(Key::Char('q'), &mut app));

    assert!(app.view.dialog.is_none());
    assert!(!app.view.confirm);
    assert_ne!(app.get_current_route().id, RouteId::Dialog);
  }

  #[test]
  fn playlist_picker_search_captures_back_key_while_editing() {
    let mut app = app();
    app.push_navigation_stack(
      RouteId::Dialog,
      ActiveBlock::Dialog(crate::core::app::DialogContext::AddTrackToPlaylistPicker),
    );
    app.view.playlist_picker_filter_editing = true;

    assert!(!dispatch_key(Key::Char('q'), &mut app));

    assert_eq!(app.view.playlist_picker_filter, "q");
    assert_eq!(app.get_current_route().id, RouteId::Dialog);
  }

  #[test]
  fn help_filter_captures_back_key_while_editing() {
    let mut app = app();
    app.push_navigation_stack(RouteId::HelpMenu, ActiveBlock::HelpMenu);
    app.view.help_filter_editing = true;

    assert!(key_reaches_handlers_before_back(
      &app,
      app.user_config.keys.back
    ));
  }

  #[test]
  fn confirmed_help_filter_captures_escape_but_not_normal_back_key() {
    let mut app = app();
    app.push_navigation_stack(RouteId::HelpMenu, ActiveBlock::HelpMenu);
    app.view.help_filter = "volume".to_string();

    assert!(key_reaches_handlers_before_back(&app, Key::Esc));
    assert!(!key_reaches_handlers_before_back(
      &app,
      app.user_config.keys.back
    ));
  }

  /// The default back key is `q`, and the DJ's free-text model step exists so an
  /// Ollama user can type `qwen2.5-coder`. If the runner claims the key first, the
  /// first character of that name closes the screen instead.
  #[cfg(feature = "ai-dj")]
  #[test]
  fn the_back_key_types_into_the_dj_picker_instead_of_closing_the_screen() {
    use crate::infra::dj::setup::{DjSetup, DjSetupStep};

    let mut app = app();
    app.push_navigation_stack(RouteId::AiDj, ActiveBlock::AiDj);
    let mut setup = DjSetup::new(&app.user_config.behavior);
    setup.step = DjSetupStep::Custom;
    setup.custom.clear();
    app.dj.setup = Some(setup);

    assert_eq!(
      app.user_config.keys.back,
      Key::Char('q'),
      "the default this test is about"
    );
    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert_eq!(app.dj.setup.as_ref().unwrap().custom, "q");
    assert_eq!(
      app.get_current_route().id,
      RouteId::AiDj,
      "and the picker is still open on the screen it belongs to"
    );
  }

  /// The other half of the same rule: exempting the DJ must not exempt everything
  /// else. `q` on an ordinary screen still goes back.
  #[test]
  fn the_back_key_still_pops_the_route_outside_the_dj() {
    let mut app = app();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert_ne!(app.get_current_route().id, RouteId::TrackTable);
  }

  #[test]
  fn the_back_key_closes_the_sort_menu_and_keeps_the_playlist_open() {
    let mut app = app();
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.view.sort_context = Some(SortContext::PlaylistTracks);
    app.view.sort_menu_visible = true;
    app.set_current_route_state(Some(ActiveBlock::SortMenu), None);

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert!(!app.view.sort_menu_visible);
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::Empty,
      "close_sort_menu leaves the active block empty until another click or key focuses it"
    );
  }

  #[test]
  fn the_back_key_closes_a_plugin_popup_without_leaving_the_screen() {
    let mut app = app();
    app.apply(Action::ShowPopup(PluginPopup {
      title: "t".into(),
      lines: vec![],
    }));

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert!(app.plugin_popup.is_none());
    assert_eq!(app.get_current_route().id, RouteId::Home);

    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.apply(Action::ShowPopup(PluginPopup {
      title: "t".into(),
      lines: vec![],
    }));

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert!(app.plugin_popup.is_none());
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
  }

  /// `y` at the exit prompt is the one keypress that ends the process, and the
  /// runner's loop reads that from this return value now that the chain is a
  /// function.
  #[test]
  fn confirming_the_exit_prompt_asks_the_loop_to_break() {
    let mut app = app();
    app.push_navigation_stack(RouteId::ExitPrompt, ActiveBlock::ExitPrompt);

    assert!(dispatch_key(Key::Char('y'), &mut app));
  }

  #[cfg(feature = "soloist")]
  #[test]
  fn the_back_key_closes_a_soloist_modal_over_an_input_instead_of_the_screen() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Search, ActiveBlock::Input);
    app.soloist_notice(crate::infra::soloist::Notice::NotPaired);
    assert!(app.soloist_pairing_device().is_some());

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));

    assert_eq!(app.soloist_pairing_device(), None);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
  }

  #[test]
  fn typing_q_into_the_new_playlist_name_types_it() {
    let mut app = app();
    app.push_navigation_stack(RouteId::CreatePlaylist, ActiveBlock::CreatePlaylistForm);
    dispatch_key(Key::Char('q'), &mut app);

    assert_eq!(app.view.create_playlist_name, ['q']);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::CreatePlaylistForm
    );

    dispatch_key(Key::Esc, &mut app);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
    assert!(app.view.create_playlist_name.is_empty());
  }

  #[test]
  fn typing_q_into_the_friend_search_types_it() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);
    app.view.friend_search_input = vec!['a'];

    dispatch_key(Key::Char('q'), &mut app);

    assert_eq!(app.view.friend_search_input, vec!['a', 'q']);
    assert_eq!(app.get_current_route().id, RouteId::Friends);
  }

  #[test]
  fn typing_q_into_the_add_friend_box_types_it() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);
    app.open_friend_add_dialog();

    dispatch_key(Key::Char('q'), &mut app);

    assert_eq!(app.view.friend_add_input, vec!['q']);
    assert!(app.view.friend_add_dialog_visible);
    assert_eq!(app.get_current_route().id, RouteId::Friends);
  }

  #[test]
  fn q_on_the_idle_friends_list_goes_back() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Friends, ActiveBlock::Friends);

    dispatch_key(Key::Char('q'), &mut app);

    assert_ne!(app.get_current_route().id, RouteId::Friends);
  }

  #[cfg(feature = "youtube-video")]
  #[test]
  fn back_key_leaves_video_fullscreen_first_then_pops_the_route() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Video, ActiveBlock::Video);
    app.view.video_fullscreen = true;

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));
    assert!(!app.view.video_fullscreen);
    assert_eq!(app.get_current_route().id, RouteId::Video);

    assert!(!dispatch_key(app.user_config.keys.back, &mut app));
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn typing_q_into_the_party_code_types_it() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Party, ActiveBlock::Party);

    dispatch_key(Key::Char('2'), &mut app);
    dispatch_key(Key::Char('q'), &mut app);

    assert!(app.view.party_input.contains(&'Q'));
    assert_eq!(app.get_current_route().id, RouteId::Party);
  }

  #[test]
  fn typing_q_into_the_party_guest_name_types_it() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Party, ActiveBlock::Party);

    dispatch_key(Key::Char('2'), &mut app);
    for c in "ABCDEF".chars() {
      dispatch_key(Key::Char(c), &mut app);
    }
    dispatch_key(Key::Char('q'), &mut app);

    assert_eq!(app.view.party_join_name, vec!['q']);
    assert_eq!(app.get_current_route().id, RouteId::Party);
  }

  #[test]
  fn q_on_the_idle_party_menu_goes_back() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Party, ActiveBlock::Party);

    dispatch_key(Key::Char('q'), &mut app);

    assert_ne!(app.get_current_route().id, RouteId::Party);
  }

  #[test]
  fn typing_while_a_party_connects_does_not_keep_q_captured_once_joined() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Party, ActiveBlock::Party);
    app.set_party_status(PartyStatus::Connecting);

    dispatch_key(Key::Char('x'), &mut app);

    assert!(app.view.party_input.is_empty());
    assert!(app.view.party_join_name.is_empty());

    app.set_party_status(PartyStatus::Joined);
    dispatch_key(Key::Char('q'), &mut app);

    assert_ne!(app.get_current_route().id, RouteId::Party);
  }

  #[test]
  fn the_back_key_while_a_party_connects_clears_entry_and_closes_the_popup() {
    let mut app = app();
    app.push_navigation_stack(RouteId::Party, ActiveBlock::Party);
    dispatch_key(Key::Char('2'), &mut app);
    dispatch_key(Key::Char('a'), &mut app);
    app.set_party_status(PartyStatus::Connecting);

    dispatch_key(app.user_config.keys.back, &mut app);

    assert_ne!(app.get_current_route().id, RouteId::Party);
    assert!(app.view.party_input.is_empty());
    assert_eq!(app.view.party_input_idx, 0);
    assert!(app.view.party_join_name.is_empty());
  }
}
