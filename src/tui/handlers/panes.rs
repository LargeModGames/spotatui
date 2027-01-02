//! The pane keys, and the keys of a detached pane while it has focus.

#[cfg(feature = "cover-art")]
use super::cover_art_view;
use super::{analysis, common_key_events, is_input_mode, lyrics_view, miniplayer, queue_menu};
use crate::core::action::{Action, NavTarget};
use crate::core::app::{ActiveBlock, App};
use crate::core::input::Arrow;
use crate::core::pane::{Pane, PaneNode};
use crate::tui::event::Key;
use crate::tui::layout::{
  compute_pane_layout, compute_pane_layout_for, detach_axis, focused_detached_pane,
  main_layout_has_keys, neighbor_pane, pane_area,
};
use ratatui::layout::Rect;

const RESIZE_STEP: i16 = 5;
const STATUS_TTL_SECS: u64 = 4;

/// Handle a key of the pane layout; false when `key` is not one.
pub(super) fn handle_pane_key(key: Key, app: &mut App) -> bool {
  let keys = app.user_config.keys.clone();
  if key == keys.detach_pane {
    match focused_detached_pane(app) {
      Some(pane) => attach_pane(app, pane),
      None => detach_current_view(app),
    }
    return true;
  }
  if !main_layout_has_keys(app) {
    return false;
  }
  if key == keys.reset_panes {
    app.change_pane_layout(|tree| std::mem::take(tree) != PaneNode::default());
    return true;
  }
  if key == Key::Esc && leave_focused_pane(app) {
    return true;
  }
  let open_keys = [
    (keys.lyrics_view, Pane::Lyrics),
    (keys.audio_analysis, Pane::Visualizer),
    (keys.cover_art_view, Pane::CoverArt),
    (keys.show_queue, Pane::Queue),
    (keys.miniplayer_view, Pane::MiniPlayer),
  ];
  if let Some((_, pane)) = open_keys
    .into_iter()
    .find(|(open, pane)| *open == key && pane_area(app, *pane).is_some())
  {
    // The visualizer key shows the visualizer style again, as it does full screen.
    #[cfg(feature = "milkdrop")]
    if pane == Pane::Visualizer {
      app.view.milkdrop = false;
    }
    app.view.focused_pane = pane;
    return true;
  }
  #[cfg(feature = "milkdrop")]
  if key == keys.milkdrop && pane_area(app, Pane::Visualizer).is_some() {
    app.view.milkdrop = true;
    app.view.focused_pane = Pane::Visualizer;
    return true;
  }

  let directions = [
    (keys.focus_pane_left, keys.move_pane_left, Arrow::Left),
    (keys.focus_pane_down, keys.move_pane_down, Arrow::Down),
    (keys.focus_pane_up, keys.move_pane_up, Arrow::Up),
    (keys.focus_pane_right, keys.move_pane_right, Arrow::Right),
  ];
  let op = directions
    .into_iter()
    .find_map(|(focus_key, move_key, arrow)| {
      if key == focus_key || key == Key::AltArrow(arrow) {
        Some(PaneOp::Focus(arrow))
      } else if key == move_key || key == Key::AltShiftArrow(arrow) {
        Some(PaneOp::Swap(arrow))
      } else {
        None
      }
    })
    .or_else(|| {
      if key == keys.close_pane {
        Some(PaneOp::Close)
      } else if key == keys.rotate_pane {
        Some(PaneOp::Rotate)
      } else if key == keys.grow_pane {
        Some(PaneOp::Resize(RESIZE_STEP))
      } else if key == keys.shrink_pane {
        Some(PaneOp::Resize(-RESIZE_STEP))
      } else {
        None
      }
    });
  if let Some(op) = op {
    let Some(layout) = compute_pane_layout(app) else {
      if *app.pane_layout() != PaneNode::default() {
        handle_hidden_panes(matches!(op, PaneOp::Close), app);
      }
      return true;
    };
    let focused = focused_detached_pane(app).unwrap_or(Pane::Main);
    match op {
      PaneOp::Focus(arrow) => {
        if let Some(neighbor) = neighbor_pane(&layout, focused, arrow) {
          app.view.focused_pane = neighbor;
        }
      }
      PaneOp::Swap(arrow) => {
        if let Some(neighbor) = neighbor_pane(&layout, focused, arrow) {
          app.change_pane_layout(|tree| tree.swap(focused, neighbor));
        }
      }
      PaneOp::Close => {
        app.close_pane(focused);
      }
      PaneOp::Rotate => {
        app.change_pane_layout(|tree| tree.rotate(focused));
      }
      PaneOp::Resize(step) => {
        app.change_pane_layout(|tree| tree.resize(focused, step));
      }
    }
    return true;
  }

  // Plain arrows also cross between panes, but only when the arrow has no job
  // in the focused view (or points out of the main layout).
  let Some(arrow) = plain_arrow(key) else {
    return false;
  };
  let Some(layout) = compute_pane_layout(app) else {
    return false;
  };
  let from = focused_detached_pane(app).unwrap_or(Pane::Main);
  if !arrow_leaves_pane(app, from, key, arrow) {
    return false;
  }
  if let Some(neighbor) = neighbor_pane(&layout, from, arrow) {
    app.view.focused_pane = neighbor;
    return true;
  }
  false
}

fn plain_arrow(key: Key) -> Option<Arrow> {
  match key {
    Key::Left => Some(Arrow::Left),
    Key::Right => Some(Arrow::Right),
    Key::Up => Some(Arrow::Up),
    Key::Down => Some(Arrow::Down),
    _ => None,
  }
}

/// Whether `key` has no in-view action in `pane` and should move focus to
/// the neighboring pane instead.
fn arrow_leaves_pane(app: &App, pane: Pane, key: Key, arrow: Arrow) -> bool {
  let keys = &app.user_config.keys;
  match pane {
    Pane::Main => arrow_leaves_main(app, key),
    // Lyrics keeps all four arrows: Up/Down scroll and Left/Right nudge timing.
    // Leave with Esc/back or an Alt+arrow.
    Pane::Lyrics => false,
    // Queue uses Up/Down to pick rows; Left/Right leave unless one is bound to
    // a queue action such as move_up/move_down.
    Pane::Queue => {
      matches!(arrow, Arrow::Left | Arrow::Right)
        && !common_key_events::up_event(key, keys)
        && !common_key_events::down_event(key, keys)
        && key != keys.remove_from_queue
    }
    Pane::Visualizer | Pane::CoverArt | Pane::MiniPlayer | Pane::NowPlaying => true,
  }
}

fn arrow_leaves_main(app: &App, key: Key) -> bool {
  let route = app.get_current_route();
  let target = if route.active_block == ActiveBlock::Empty {
    route.hovered_block
  } else {
    route.active_block
  };
  let keys = &app.user_config.keys;
  // A physical arrow always triggers its own direction, and configured move
  // bindings can also make it trigger another direction. If the focused view
  // handles any of them, it keeps the key.
  let vertical = common_key_events::up_event(key, keys) || common_key_events::down_event(key, keys);
  match target {
    // The sidebar consumes movement and the key toward the content area; the
    // outer arrow leaves.
    ActiveBlock::Library | ActiveBlock::MyPlaylists => {
      !(common_key_events::toward_content_event(key, &app.user_config) || vertical)
    }
    // These views move a column cursor with both horizontal arrows.
    ActiveBlock::ArtistBlock | ActiveBlock::SearchResultBlock => false,
    // The playbar consumes the direction that leaves it; the other three leave.
    ActiveBlock::PlayBar => !common_key_events::away_from_playbar_event(key, &app.user_config),
    // The video view only handles the arrow toward the sidebar; every other
    // arrow, including vertical movement, leaves for an adjacent pane.
    ActiveBlock::Video => !common_key_events::toward_sidebar_event(key, &app.user_config),
    // Content consumes vertical movement and the arrow toward the sidebar; the
    // outer arrow leaves.
    _ => !(common_key_events::toward_sidebar_event(key, &app.user_config) || vertical),
  }
}

enum PaneOp {
  Focus(Arrow),
  Swap(Arrow),
  Close,
  Rotate,
  Resize(i16),
}

/// The panes are saved but do not fit the terminal: the close key removes the
/// last one, and every pane key says why nothing shows.
fn handle_hidden_panes(close: bool, app: &mut App) {
  if close {
    if let Some(last) = app
      .pane_layout()
      .panes()
      .into_iter()
      .rfind(|pane| *pane != Pane::Main)
    {
      app.close_pane(last);
    }
  }
  if *app.pane_layout() != PaneNode::default() && compute_pane_layout(app).is_none() {
    let key = app.user_config.keys.close_pane.to_string();
    let message = app.strings().status.app.pane_hidden(&key);
    app.set_status_message(message, STATUS_TTL_SECS);
  }
}

/// Show a hidden `Main` again when a screen opened in it since the stack was `depth_before` deep.
pub fn show_main_for_new_screen(app: &mut App, depth_before: usize) {
  if app.navigation_depth() > depth_before && main_layout_has_keys(app) {
    app.change_pane_layout(PaneNode::show_main);
  }
}

/// Whether Alt with an arrow is a pane key now; elsewhere it stays a plain arrow.
pub fn pane_arrows_apply(app: &App) -> bool {
  !is_input_mode(app) && main_layout_has_keys(app) && app.pane_layout().is_split()
}

/// Give a key to the focused detached pane; false when no pane has focus.
pub(super) fn handle_focused_pane_key(key: Key, app: &mut App) -> bool {
  let Some(pane) = focused_detached_pane(app) else {
    return false;
  };
  if key == app.user_config.keys.back {
    leave_focused_pane(app);
    return true;
  }
  match pane {
    Pane::Main | Pane::NowPlaying => return false,
    Pane::Lyrics => lyrics_view::handler(key, app),
    Pane::Visualizer => analysis::handler(key, app),
    Pane::CoverArt => {
      #[cfg(feature = "cover-art")]
      cover_art_view::handler(key, app);
    }
    Pane::Queue => queue_menu::handler(key, app),
    Pane::MiniPlayer => miniplayer::handler(key, app),
  }
  true
}

/// Back or Esc in a focused pane: lyrics browsing ends first, then the focus returns to Main.
pub fn leave_focused_pane(app: &mut App) -> bool {
  let Some(pane) = focused_detached_pane(app) else {
    return false;
  };
  if pane == Pane::Lyrics && app.view.lyrics_view.manual_index.is_some() {
    app.view.lyrics_view.manual_index = None;
  } else if app.pane_layout().contains(Pane::Main) {
    app.view.focused_pane = Pane::Main;
  } else {
    return false;
  }
  true
}

/// Close `pane` and open its view full screen again.
fn attach_pane(app: &mut App, pane: Pane) {
  app.change_pane_layout(|tree| tree.close(pane));
  match pane {
    Pane::Main | Pane::NowPlaying => {}
    Pane::Lyrics => {
      app.apply(Action::Navigate(NavTarget::Lyrics));
    }
    Pane::Visualizer => {
      app.apply(Action::Navigate(NavTarget::Analysis));
    }
    Pane::CoverArt => app.push_navigation_stack(
      crate::core::app::RouteId::CoverArtView,
      ActiveBlock::CoverArtView,
    ),
    Pane::Queue => {
      app.apply(Action::Navigate(NavTarget::Queue));
    }
    Pane::MiniPlayer => {
      app.apply(Action::Navigate(NavTarget::MiniPlayer));
    }
  }
}

fn detach_current_view(app: &mut App) {
  let pane = match app.get_current_route().active_block {
    ActiveBlock::LyricsView => Pane::Lyrics,
    ActiveBlock::Analysis => Pane::Visualizer,
    ActiveBlock::CoverArtView => Pane::CoverArt,
    ActiveBlock::Queue => Pane::Queue,
    ActiveBlock::MiniPlayer => Pane::MiniPlayer,
    _ => {
      let key = app.user_config.keys.detach_pane.to_string();
      let message = app.strings().status.app.pane_nothing_to_detach(&key);
      app.set_status_message(message, STATUS_TTL_SECS);
      return;
    }
  };
  if app.pane_open(pane) {
    handle_hidden_panes(false, app);
    return;
  }

  let focused = app.view.focused_pane;
  let (target, area) = pane_area(app, focused)
    .map(|area| (focused, area))
    .unwrap_or((
      Pane::Main,
      Rect::new(0, 0, app.view.size.width, app.view.size.height),
    ));
  let mut tree = app.pane_layout().clone();
  if !tree.detach(target, pane, detach_axis(area)) || compute_pane_layout_for(app, &tree).is_none()
  {
    let message = app.strings().status.app.pane_no_room;
    app.set_status_message(message, STATUS_TTL_SECS);
    return;
  }
  app.pop_navigation_stack();
  app.change_pane_layout(|saved| {
    *saved = tree;
    true
  });
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::app::RouteId;
  use crate::core::plugin_api::TrackInfo;
  use crate::core::test_helpers::full_track;
  use crate::core::user_config::VisualizerStyle;
  use crate::tui::handlers::handle_app;
  use crate::tui::layout::app_with_panes;

  #[test]
  fn alt_d_in_the_lyrics_view_detaches_it_beside_main() {
    let mut app = App::default();
    app.view.size = crate::core::geometry::Viewport {
      width: 160,
      height: 50,
    };
    app.push_navigation_stack(RouteId::LyricsView, ActiveBlock::LyricsView);

    handle_app(Key::Alt('d'), &mut app);

    assert_ne!(app.get_current_route().id, RouteId::LyricsView);
    assert_eq!(app.pane_layout().panes(), vec![Pane::Main, Pane::Lyrics]);
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn alt_d_without_a_full_screen_view_explains_itself_and_changes_nothing() {
    let mut app = App::default();

    handle_app(Key::Alt('d'), &mut app);

    assert!(!app.pane_layout().is_split());
    assert!(app.status_message().is_some_and(|m| m.contains("<Alt+d>")));
  }

  #[test]
  fn the_open_key_of_a_detached_view_focuses_its_pane() {
    let mut app = app_with_panes(160, 50);

    handle_app(app.user_config.keys.lyrics_view, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Lyrics);
    assert_ne!(app.get_current_route().id, RouteId::LyricsView);
  }

  #[cfg(feature = "milkdrop")]
  #[test]
  fn the_milkdrop_and_visualizer_keys_choose_what_a_detached_pane_shows() {
    let mut app = app_with_panes(160, 50);
    let route = app.get_current_route().id.clone();

    handle_app(app.user_config.keys.milkdrop, &mut app);
    assert!(app.view.milkdrop);
    assert_eq!(app.view.focused_pane, Pane::Visualizer);
    assert_eq!(app.get_current_route().id, route);

    app.view.focused_pane = Pane::Main;
    handle_app(app.user_config.keys.audio_analysis, &mut app);
    assert!(!app.view.milkdrop);
    assert_eq!(app.view.focused_pane, Pane::Visualizer);
    assert_eq!(app.get_current_route().id, route);
  }

  #[test]
  fn a_key_in_the_focused_visualizer_pane_reaches_the_visualizer() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Visualizer;
    let before = app.user_config.behavior.visualizer_style;

    handle_app(Key::Char('V'), &mut app);

    let after: VisualizerStyle = app.user_config.behavior.visualizer_style;
    assert_ne!(after, before);
    assert_eq!(app.view.focused_pane, Pane::Visualizer);
  }

  #[test]
  fn esc_in_a_focused_pane_gives_the_focus_back_to_main() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Visualizer;
    let route = app.get_current_route().id.clone();

    handle_app(Key::Esc, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Main);
    assert_eq!(app.get_current_route().id, route);
  }

  #[test]
  fn focus_keys_move_between_panes_and_alt_x_closes_the_focused_one() {
    let mut app = app_with_panes(160, 50);

    handle_app(Key::Alt('l'), &mut app);
    assert_eq!(app.view.focused_pane, Pane::Lyrics);
    handle_app(Key::Alt('j'), &mut app);
    assert_eq!(app.view.focused_pane, Pane::Visualizer);

    handle_app(Key::Alt('x'), &mut app);

    assert_eq!(app.pane_layout().panes(), vec![Pane::Main, Pane::Lyrics]);
    assert_eq!(app.view.focused_pane, Pane::Lyrics);
  }

  #[test]
  fn closing_focused_lyrics_focuses_its_adjacent_pane() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Lyrics;

    handle_app(Key::Alt('x'), &mut app);

    assert_eq!(
      app.pane_layout().panes(),
      vec![Pane::Main, Pane::Visualizer]
    );
    assert_eq!(app.view.focused_pane, Pane::Visualizer);
  }

  #[test]
  fn move_keys_swap_the_focused_pane_with_its_neighbor() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Visualizer;

    handle_app(Key::Alt('K'), &mut app);

    assert_eq!(
      app.pane_layout().panes(),
      vec![Pane::Main, Pane::Visualizer, Pane::Lyrics]
    );
    assert_eq!(app.view.focused_pane, Pane::Visualizer);
  }

  #[test]
  fn pane_keys_wait_while_a_full_screen_view_covers_the_panes() {
    let mut app = app_with_panes(160, 50);
    app.push_navigation_stack(RouteId::HelpMenu, ActiveBlock::HelpMenu);

    handle_app(Key::Alt('x'), &mut app);
    handle_app(Key::Alt('l'), &mut app);

    assert!(app.pane_open(Pane::Visualizer));
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn alt_d_in_a_focused_pane_puts_it_back_full_screen() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Lyrics;

    handle_app(Key::Alt('d'), &mut app);

    assert_eq!(app.get_current_route().id, RouteId::LyricsView);
    assert!(!app.pane_open(Pane::Lyrics));
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn a_detach_that_would_not_fit_is_refused_and_keeps_the_view() {
    let mut app = app_with_panes(100, 30);
    let before = app.pane_layout().clone();
    app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue);

    handle_app(Key::Alt('d'), &mut app);

    assert_eq!(app.pane_layout(), &before);
    assert_eq!(app.get_current_route().id, RouteId::Queue);
    assert_eq!(
      app.status_message(),
      Some(app.strings().status.app.pane_no_room)
    );
  }

  #[test]
  fn alt_x_closes_hidden_panes_one_at_a_time_and_says_why_they_hide() {
    let mut app = app_with_panes(60, 20);

    handle_app(Key::Alt('x'), &mut app);

    assert_eq!(app.pane_layout().panes(), vec![Pane::Main, Pane::Lyrics]);
    assert!(app.status_message().is_some_and(|m| m.contains("<Alt+x>")));

    handle_app(Key::Alt('x'), &mut app);

    assert!(!app.pane_layout().is_split());
  }

  #[test]
  fn alt_0_closes_every_pane_also_when_they_hide() {
    for (width, height) in [(160, 50), (60, 20)] {
      let mut app = app_with_panes(width, height);
      app.view.focused_pane = Pane::Lyrics;

      handle_app(Key::Alt('0'), &mut app);

      assert_eq!(app.pane_layout(), &PaneNode::default());
      assert_eq!(app.view.focused_pane, Pane::Main);
    }
  }

  #[test]
  fn alt_0_brings_main_back_when_one_pane_is_left() {
    let mut app = app_with_panes(160, 50);
    app.change_pane_layout(|tree| {
      *tree = PaneNode::Leaf(Pane::Lyrics);
      true
    });
    app.view.focused_pane = Pane::Lyrics;

    handle_app(Key::Alt('0'), &mut app);

    assert_eq!(app.pane_layout(), &PaneNode::default());
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn alt_x_closes_the_last_hidden_pane_and_brings_main_back() {
    let mut app = app_with_panes(20, 8);
    app.change_pane_layout(|tree| {
      *tree = PaneNode::Leaf(Pane::Lyrics);
      true
    });
    assert!(compute_pane_layout(&app).is_none());

    handle_app(Key::Alt('x'), &mut app);

    assert_eq!(app.pane_layout(), &PaneNode::default());
  }

  #[test]
  fn alt_x_on_main_hides_it_and_alt_0_brings_it_back() {
    let mut app = app_with_panes(160, 50);

    handle_app(Key::Alt('x'), &mut app);

    assert_eq!(
      app.pane_layout().panes(),
      vec![Pane::Lyrics, Pane::Visualizer]
    );
    assert_eq!(app.view.focused_pane, Pane::Lyrics);

    handle_app(Key::Esc, &mut app);
    assert_eq!(app.view.focused_pane, Pane::Lyrics);

    handle_app(Key::Alt('0'), &mut app);

    assert_eq!(app.pane_layout(), &PaneNode::default());
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn a_new_screen_in_main_shows_a_hidden_main_but_a_full_screen_view_does_not() {
    let mut app = app_with_panes(160, 50);
    app.change_pane_layout(|tree| tree.close(Pane::Main));

    let depth = app.navigation_depth();
    app.push_navigation_stack(RouteId::LyricsView, ActiveBlock::LyricsView);
    show_main_for_new_screen(&mut app, depth);
    assert!(!app.pane_open(Pane::Main));

    app.pop_navigation_stack();
    let depth = app.navigation_depth();
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    show_main_for_new_screen(&mut app, depth);

    assert_eq!(
      app.pane_layout().panes(),
      vec![Pane::Main, Pane::Lyrics, Pane::Visualizer]
    );
  }

  #[test]
  fn alt_arrows_focus_and_alt_shift_arrows_swap() {
    let mut app = app_with_panes(160, 50);

    handle_app(Key::AltArrow(Arrow::Right), &mut app);
    assert_eq!(app.view.focused_pane, Pane::Lyrics);
    handle_app(Key::AltArrow(Arrow::Down), &mut app);
    assert_eq!(app.view.focused_pane, Pane::Visualizer);

    handle_app(Key::AltShiftArrow(Arrow::Up), &mut app);

    assert_eq!(
      app.pane_layout().panes(),
      vec![Pane::Main, Pane::Visualizer, Pane::Lyrics]
    );
  }

  fn app_with_panes_on_track_table() -> App {
    let mut app = app_with_panes(160, 50);
    app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
    app.set_current_route_state(Some(ActiveBlock::TrackTable), Some(ActiveBlock::TrackTable));
    app
  }

  #[test]
  fn plain_right_from_main_content_focuses_the_pane_on_the_right() {
    let mut app = app_with_panes_on_track_table();

    handle_app(Key::Right, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Lyrics);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::TrackTable
    );
  }

  #[test]
  fn an_arrow_bound_to_move_down_stays_in_the_track_table() {
    let mut fixture = app_with_panes_on_track_table();
    fixture.track_table.tracks = vec![
      TrackInfo::from(&full_track("0000000000000000000001", "Track 1")),
      TrackInfo::from(&full_track("0000000000000000000002", "Track 2")),
    ]
    .into();
    fixture.view.track_table_index = 0;
    fixture.user_config.keys.move_down = Key::Right;

    handle_app(Key::Right, &mut fixture);

    assert_eq!(fixture.view.focused_pane, Pane::Main);
    assert_eq!(fixture.view.track_table_index, 1);
  }

  fn app_with_focused_queue() -> App {
    let mut app = App::default();
    app.view.size = crate::core::geometry::Viewport {
      width: 160,
      height: 50,
    };
    app.change_pane_layout(|tree| {
      tree.detach(
        Pane::Main,
        Pane::Queue,
        crate::core::pane::SplitAxis::Horizontal,
      )
    });
    app.view.focused_pane = Pane::Queue;
    app.add_track_to_native_queue(TrackInfo::from(&full_track(
      "0000000000000000000001",
      "Track 1",
    )));
    app.add_track_to_native_queue(TrackInfo::from(&full_track(
      "0000000000000000000002",
      "Track 2",
    )));
    app
  }

  #[test]
  fn plain_left_from_a_focused_queue_returns_to_main() {
    let mut app = app_with_focused_queue();

    handle_app(Key::Left, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn an_arrow_bound_to_move_down_stays_in_the_queue() {
    let mut fixture = app_with_focused_queue();
    fixture.view.queue_selected_index = 1;
    fixture.user_config.keys.move_down = Key::Left;

    handle_app(Key::Left, &mut fixture);

    assert_eq!(fixture.view.focused_pane, Pane::Queue);
    assert_eq!(fixture.view.queue_selected_index, 2);
  }

  fn app_with_video_above_lyrics() -> App {
    let mut app = App::default();
    app.view.size = crate::core::geometry::Viewport {
      width: 160,
      height: 50,
    };
    app.change_pane_layout(|tree| {
      tree.detach(
        Pane::Main,
        Pane::Lyrics,
        crate::core::pane::SplitAxis::Vertical,
      )
    });
    app.push_navigation_stack(RouteId::Video, ActiveBlock::Video);
    app.set_current_route_state(Some(ActiveBlock::Video), Some(ActiveBlock::Video));
    app
  }

  #[test]
  fn video_leaves_its_unused_down_arrow_to_the_adjacent_pane() {
    let mut app = app_with_video_above_lyrics();

    handle_app(Key::Down, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Lyrics);
  }

  #[cfg(feature = "youtube-video")]
  #[test]
  fn video_keeps_the_arrow_toward_the_sidebar() {
    let mut app = app_with_video_above_lyrics();

    handle_app(Key::Left, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Main);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
  }

  #[test]
  fn plain_left_from_a_focused_pane_returns_to_main() {
    let mut app = app_with_panes_on_track_table();
    app.view.focused_pane = Pane::Visualizer;

    handle_app(Key::Left, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn plain_horizontal_arrows_keep_main_navigation_working() {
    let mut app = app_with_panes_on_track_table();

    handle_app(Key::Left, &mut app);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
    assert_eq!(app.view.focused_pane, Pane::Main);

    handle_app(Key::Right, &mut app);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::TrackTable
    );
    assert_eq!(app.view.focused_pane, Pane::Main);
  }

  #[test]
  fn plain_left_in_lyrics_nudges_timing_and_keeps_focus() {
    let mut app = app_with_panes(160, 50);
    app.set_lyrics(
      crate::core::app::LyricsStatus::Found,
      Some(vec![(0, "Line 0".to_string())]),
      true,
    );
    app.view.focused_pane = Pane::Lyrics;

    handle_app(Key::Left, &mut app);

    assert_eq!(app.view.focused_pane, Pane::Lyrics);
    assert_eq!(app.view.lyrics_view.timing_offset_ms, -500);
  }

  #[test]
  fn plain_up_down_still_scroll_a_focused_lyrics_pane() {
    let mut app = app_with_panes(160, 50);
    app.set_lyrics(
      crate::core::app::LyricsStatus::Found,
      Some(vec![
        (0, "Line 0".to_string()),
        (5_000, "Line 1".to_string()),
      ]),
      true,
    );
    app.view.lyrics_view.manual_index = Some(0);
    app.view.focused_pane = Pane::Lyrics;

    handle_app(Key::Down, &mut app);

    assert_eq!(app.view.lyrics_view.manual_index, Some(1));
    assert_eq!(app.view.focused_pane, Pane::Lyrics);
  }

  #[test]
  fn plain_arrows_walk_a_pane_layout_by_its_geometry() {
    let mut app = app_with_panes(160, 50);
    app.view.focused_pane = Pane::Visualizer;

    handle_app(Key::Up, &mut app);
    assert_eq!(app.view.focused_pane, Pane::Lyrics);

    app.view.focused_pane = Pane::Visualizer;
    handle_app(Key::Left, &mut app);
    assert_eq!(app.view.focused_pane, Pane::Main);
  }
}
