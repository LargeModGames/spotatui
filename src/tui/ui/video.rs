//! TUI renderer for YouTube video frames (Sixel, Kitty, and half-block fallback).

use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::Arc;

use crossterm::{
  cursor::{MoveTo, RestorePosition, SavePosition},
  queue,
};
use ratatui::{
  buffer::Buffer,
  layout::{Alignment, Constraint, Layout, Rect},
  style::{Color, Style},
  widgets::{Block, Borders, Paragraph, Wrap},
  Frame,
};
use tidewarp_term::{fit, kitty, sixel, Protocol};

use crate::core::app::App;
use crate::core::video::{VideoFrame, VideoStatus};
use crate::tui::image_layer::{
  self, all_cells_skipped, covered_rect, kitty_files_supported, mark_skip_cells,
};
use crate::tui::layout::fullscreen_view_layout;

/// Dedicated Kitty graphics image id for YouTube video ("vide"), distinct from MilkDrop/cover art.
const KITTY_ID: u32 = 0x7669_6465;

/// Identity of the last image emitted to the terminal, for redraw deduplication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WrittenKey {
  pub seq: u64,
  pub stamp: u64,
  pub rect: Rect,
}

struct Pending {
  frame: Arc<VideoFrame>,
  covered: Rect,
  protocol: Protocol,
  target_size: (u32, u32),
  cells: (u16, u16),
  scale: u32,
}

struct State {
  pending: Option<Pending>,
  last_written: Option<WrittenKey>,
  was_hidden: bool,
  kitty_shown: bool,
  image: Vec<u8>,
  resampled: Vec<u8>,
  sixel: sixel::Encoder,
  last_sixel_key: Option<(u64, (u32, u32))>,
  files: Option<kitty::FileFrames>,
}

impl State {
  fn new() -> Self {
    Self {
      pending: None,
      last_written: None,
      was_hidden: false,
      kitty_shown: false,
      image: Vec::new(),
      resampled: Vec::new(),
      sixel: sixel::Encoder::default(),
      last_sixel_key: None,
      files: kitty_files_supported().then(kitty::FileFrames::default),
    }
  }

  fn encode(&mut self, pending: &Pending) {
    self.image.clear();
    match pending.protocol {
      Protocol::Kitty => {
        let dims = (pending.frame.width, pending.frame.height);
        let sent = self.files.as_mut().is_some_and(|files| {
          files
            .encode(
              &pending.frame.rgba,
              dims,
              pending.cells,
              KITTY_ID,
              &mut self.image,
            )
            .is_ok()
        });
        if !sent {
          self.files = None;
          kitty::encode(
            &pending.frame.rgba,
            dims,
            pending.cells,
            KITTY_ID,
            &mut self.image,
          );
        }
      }
      Protocol::Sixel => {
        let key = (pending.frame.stamp, pending.target_size);
        if self.last_sixel_key != Some(key) {
          self.sixel = sixel::Encoder::default();
          self.last_sixel_key = Some(key);
        }
        resample_rgba_nearest(
          &pending.frame.rgba,
          (pending.frame.width, pending.frame.height),
          pending.target_size,
          &mut self.resampled,
        );
        self.sixel.encode(
          &self.resampled,
          pending.target_size,
          pending.scale,
          256,
          &mut self.image,
        );
      }
    }
  }
}

thread_local! {
  static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
  STATE.with(|cell| {
    let mut slot = cell.borrow_mut();
    f(slot.get_or_insert_with(State::new))
  })
}

/// True while video holds an image on screen that may need synchronized redraw or cleanup.
pub fn has_active_image() -> bool {
  STATE.with(|cell| {
    cell
      .borrow()
      .as_ref()
      .is_some_and(|s| s.kitty_shown || s.last_written.is_some())
  })
}

/// Decide whether [`flush`] must emit a new terminal image for `(seq, stamp, rect)`.
pub(crate) fn should_write(
  last_written: Option<WrittenKey>,
  seq: u64,
  stamp: u64,
  rect: Rect,
  was_hidden: bool,
) -> bool {
  was_hidden || last_written != Some(WrittenKey { seq, stamp, rect })
}

/// Compute the centered letterboxed cell rectangle inside `area` preserving aspect ratio.
pub(crate) fn letterbox_rect(area: Rect, frame_w: u32, frame_h: u32, cell_ratio: f32) -> Rect {
  if area.width == 0 || area.height == 0 || frame_w == 0 || frame_h == 0 {
    return Rect::new(area.x, area.y, 0, 0);
  }
  let ratio = if cell_ratio.is_finite() && cell_ratio > 0.1 {
    f64::from(cell_ratio)
  } else {
    2.0
  };
  let target_aspect = f64::from(frame_w) / f64::from(frame_h);
  let area_aspect = f64::from(area.width) / (f64::from(area.height) * ratio);
  let (w, h) = if area_aspect > target_aspect {
    let h = area.height;
    let w = (f64::from(h) * ratio * target_aspect)
      .round()
      .clamp(1.0, f64::from(area.width)) as u16;
    (w, h)
  } else {
    let w = area.width;
    let h = (f64::from(w) / (ratio * target_aspect))
      .round()
      .clamp(1.0, f64::from(area.height)) as u16;
    (w, h)
  };
  Rect {
    x: area.x + (area.width.saturating_sub(w)) / 2,
    y: area.y + (area.height.saturating_sub(h)) / 2,
    width: w,
    height: h,
  }
}

/// Nearest-neighbor RGBA resampler into `out` (reuses capacity across frames).
pub(crate) fn resample_rgba_nearest(
  src: &[u8],
  (src_w, src_h): (u32, u32),
  (dst_w, dst_h): (u32, u32),
  out: &mut Vec<u8>,
) {
  let needed_src = (src_w as usize)
    .saturating_mul(src_h as usize)
    .saturating_mul(4);
  let needed_dst = (dst_w as usize)
    .saturating_mul(dst_h as usize)
    .saturating_mul(4);
  out.resize(needed_dst, 0);
  if needed_dst == 0 || needed_src == 0 || src.len() < needed_src {
    out.fill(0);
    return;
  }
  if src_w == dst_w && src_h == dst_h {
    out.copy_from_slice(&src[..needed_dst]);
    return;
  }
  let (sw, sh, dw, dh) = (
    src_w as usize,
    src_h as usize,
    dst_w as usize,
    dst_h as usize,
  );
  for dy in 0..dh {
    let sy = (dy * sh / dh).min(sh - 1);
    let src_row = sy * sw * 4;
    let dst_row = dy * dw * 4;
    for dx in 0..dw {
      let sx = (dx * sw / dw).min(sw - 1);
      let s_at = src_row + sx * 4;
      let d_at = dst_row + dx * 4;
      out[d_at..d_at + 4].copy_from_slice(&src[s_at..s_at + 4]);
    }
  }
}

/// Render the YouTube video view inside the main content pane.
#[allow(dead_code)] // Wired from draw_route_content when RouteId::Video lands.
pub fn draw_video(f: &mut Frame<'_>, app: &App, area: Rect) {
  let active = app.get_current_route().active_block == crate::core::app::ActiveBlock::Empty;
  let border_color = if active {
    app.user_config.theme.inactive
  } else {
    app.user_config.theme.active
  };
  let block = Block::default()
    .title(app.strings().screens.video_title)
    .borders(Borders::ALL)
    .border_style(Style::default().fg(border_color.into()));
  let inner = block.inner(area);
  f.render_widget(block, area);
  draw_video_inner(f, app, inner);
}

/// Render the fullscreen YouTube video view, always keeping the last terminal row free of Sixel.
#[allow(dead_code)] // Wired from draw_frame when RouteId::Video lands.
pub fn draw_video_fullscreen(f: &mut Frame<'_>, app: &App) {
  let (content_area, playbar_area) = fullscreen_view_layout(&app.runtime_state, f.area());
  if let Some(playbar_area) = playbar_area {
    draw_video_inner(f, app, content_area);
    super::draw_playbar(f, app, playbar_area);
  } else if content_area.height > 1 {
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(content_area);
    draw_video_inner(f, app, chunks[0]);
    let hint = Paragraph::new(app.strings().screens.video_fullscreen_hint)
      .style(Style::default().fg(app.user_config.theme.hint.into()))
      .alignment(Alignment::Center);
    f.render_widget(hint, chunks[1]);
  } else if content_area.height == 1 {
    let hint = Paragraph::new(app.strings().screens.video_fullscreen_hint)
      .style(Style::default().fg(app.user_config.theme.hint.into()))
      .alignment(Alignment::Center);
    f.render_widget(hint, content_area);
  }
}

fn draw_video_inner(f: &mut Frame<'_>, app: &App, area: Rect) {
  if area.width == 0 || area.height == 0 {
    return;
  }
  let screens = &app.strings().screens;
  match app.video_status() {
    VideoStatus::Idle => draw_centered_message(f, app, area, screens.video_idle, false),
    VideoStatus::Fetching => draw_centered_message(f, app, area, screens.video_loading, false),
    VideoStatus::NoVideo => draw_centered_message(f, app, area, screens.video_no_video, false),
    VideoStatus::Failed(msg) => draw_centered_message(f, app, area, msg, true),
    VideoStatus::Ready | VideoStatus::Playing => {
      if let Some(frame) = app.video_frame() {
        render_frame_with(
          f.buffer_mut(),
          area,
          frame,
          image_layer::frame_protocol(),
          image_layer::cell_ratio(),
        );
      } else {
        draw_centered_message(f, app, area, screens.video_loading, false);
      }
    }
  }
}

fn draw_centered_message(f: &mut Frame<'_>, app: &App, area: Rect, text: &str, is_error: bool) {
  let color = if is_error {
    app.user_config.theme.error_text
  } else {
    app.user_config.theme.inactive
  };
  let line_height = area.height.min(3);
  let y = area.y + area.height.saturating_sub(line_height) / 2;
  let rect = Rect::new(area.x, y, area.width, line_height);
  let paragraph = Paragraph::new(text)
    .style(Style::default().fg(color.into()))
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
  f.render_widget(paragraph, rect);
}

fn render_frame_with(
  buf: &mut Buffer,
  area: Rect,
  frame: Arc<VideoFrame>,
  protocol: Option<(Protocol, (u32, u32))>,
  cell_ratio: f32,
) {
  let letterboxed = letterbox_rect(area, frame.width, frame.height, cell_ratio);
  if letterboxed.width == 0 || letterboxed.height == 0 {
    return;
  }
  if let Some((protocol, cell)) = protocol {
    let fitted = fit(protocol, (letterboxed.width, letterboxed.height), cell);
    let target_size = match protocol {
      Protocol::Kitty => (frame.width, frame.height),
      Protocol::Sixel => (fitted.width, fitted.height),
    };
    let covered = covered_rect(letterboxed, protocol, target_size, fitted.scale, cell);
    if covered.width > 0 && covered.height > 0 {
      mark_skip_cells(buf, covered);
      with_state(|state| {
        state.pending = Some(Pending {
          frame,
          covered,
          protocol,
          target_size,
          cells: (letterboxed.width, letterboxed.height),
          scale: fitted.scale,
        });
      });
      return;
    }
  }
  render_halfblocks(buf, letterboxed, &frame);
}

fn render_halfblocks(buf: &mut Buffer, area: Rect, frame: &VideoFrame) {
  let (sw, sh) = (frame.width as usize, frame.height as usize);
  if sw == 0 || sh == 0 || frame.rgba.len() < sw.saturating_mul(sh).saturating_mul(4) {
    return;
  }
  let cols = usize::from(area.width);
  let rows2 = usize::from(area.height) * 2;
  let sample = |x: usize, y: usize| -> Color {
    let at = (y * sw + x) * 4;
    Color::Rgb(frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2])
  };
  for row in 0..usize::from(area.height) {
    let sy_top = ((row * 2) * sh / rows2).min(sh - 1);
    let sy_bot = ((row * 2 + 1) * sh / rows2).min(sh - 1);
    for col in 0..cols {
      let sx = (col * sw / cols).min(sw - 1);
      if let Some(cell) = buf.cell_mut((area.x + col as u16, area.y + row as u16)) {
        cell
          .set_symbol("\u{2580}")
          .set_fg(sample(sx, sy_top))
          .set_bg(sample(sx, sy_bot));
      }
    }
  }
}

/// Emit the pending Sixel or Kitty video frame after ratatui drew `buf`, or clear when covered.
pub fn flush(buf: &Buffer, out: &mut impl Write) -> io::Result<()> {
  STATE.with(|cell| {
    let mut slot = cell.borrow_mut();
    let Some(state) = slot.as_mut() else {
      return Ok(());
    };
    let pending = state.pending.take();
    let had_pending = pending.is_some();
    let visible = pending.filter(|p| all_cells_skipped(buf, p.covered));
    match visible {
      Some(pending) => {
        if !should_write(
          state.last_written,
          pending.frame.seq,
          pending.frame.stamp,
          pending.covered,
          state.was_hidden,
        ) {
          state.was_hidden = false;
          return Ok(());
        }
        state.encode(&pending);
        queue!(
          out,
          SavePosition,
          MoveTo(pending.covered.x, pending.covered.y)
        )?;
        out.write_all(&state.image)?;
        queue!(out, RestorePosition)?;
        state.last_written = Some(WrittenKey {
          seq: pending.frame.seq,
          stamp: pending.frame.stamp,
          rect: pending.covered,
        });
        state.was_hidden = false;
        state.kitty_shown = pending.protocol == Protocol::Kitty;
        out.flush()
      }
      None => {
        state.was_hidden = true;
        if !had_pending {
          state.last_written = None;
        }
        if state.kitty_shown {
          let mut bytes = Vec::new();
          kitty::delete(KITTY_ID, &mut bytes);
          out.write_all(&bytes)?;
          state.kitty_shown = false;
          return out.flush();
        }
        Ok(())
      }
    }
  })
}

/// Delete any active Kitty video placement on exit.
pub fn clear(out: &mut impl Write) {
  STATE.with(|cell| {
    if let Some(state) = cell.borrow_mut().as_mut() {
      state.pending = None;
      state.last_written = None;
      state.was_hidden = false;
      if state.kitty_shown {
        let mut bytes = Vec::new();
        kitty::delete(KITTY_ID, &mut bytes);
        let _ = out.write_all(&bytes);
        let _ = out.flush();
        state.kitty_shown = false;
      }
    }
  });
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::tui::image_layer::skipped;
  use ratatui::{backend::TestBackend, buffer::CellDiffOption, Terminal};

  fn sample_frame(seq: u64, stamp: u64, w: u32, h: u32) -> Arc<VideoFrame> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for chunk in rgba.chunks_exact_mut(4) {
      chunk.copy_from_slice(&[30, 120, 210, 255]);
    }
    Arc::new(VideoFrame {
      seq,
      stamp,
      width: w,
      height: h,
      rgba: Arc::from(rgba),
    })
  }

  fn reset_state() {
    STATE.with(|cell| {
      *cell.borrow_mut() = None;
    });
  }

  fn flushed(buf: &Buffer) -> Vec<u8> {
    let mut out = Vec::new();
    flush(buf, &mut out).unwrap();
    out
  }

  #[test]
  fn letterbox_rect_preserves_aspect_and_centers_inside_bounds() {
    let wide = letterbox_rect(Rect::new(10, 5, 100, 20), 160, 90, 2.0);
    assert_eq!(wide.height, 20);
    assert!(wide.width < 100 && wide.width >= 70);
    assert_eq!(wide.y, 5);
    assert!(wide.x > 10);

    let tall = letterbox_rect(Rect::new(0, 0, 40, 40), 160, 90, 2.0);
    assert_eq!(tall.width, 40);
    assert!(tall.height < 40 && tall.height >= 10);
    assert!(tall.y > 0);

    assert_eq!(letterbox_rect(Rect::new(0, 0, 0, 10), 16, 9, 2.0).width, 0);
  }

  #[test]
  fn should_write_deduplicates_and_redraws_on_rect_or_hidden_change() {
    let r1 = Rect::new(2, 2, 20, 10);
    let r2 = Rect::new(4, 2, 30, 15);
    let last = Some(WrittenKey {
      seq: 5,
      stamp: 1,
      rect: r1,
    });
    assert!(!should_write(last, 5, 1, r1, false));
    assert!(should_write(last, 6, 1, r1, false));
    assert!(should_write(last, 5, 2, r1, false));
    assert!(should_write(last, 5, 1, r2, false));
    assert!(should_write(last, 5, 1, r1, true));
  }

  #[test]
  fn sixel_frame_skips_covered_cells_deduplicates_paused_and_redraws_on_resize() {
    reset_state();
    let frame = sample_frame(1, 1, 16, 12);
    let area = Rect::new(1, 1, 12, 6);
    let mut buf = Buffer::empty(Rect::new(0, 0, 20, 10));
    render_frame_with(
      &mut buf,
      area,
      Arc::clone(&frame),
      Some((Protocol::Sixel, (10, 20))),
      2.0,
    );
    let lb = letterbox_rect(area, 16, 12, 2.0);
    assert!(skipped(&buf, (lb.x, lb.y).into()));
    let first = String::from_utf8_lossy(&flushed(&buf)).into_owned();
    assert!(first.contains("\x1bPq"), "{first:?}");
    assert!(!first.contains("\x1b[?2026"), "DEC 2026 belongs in runner");

    // Same paused frame at the same rect emits nothing.
    render_frame_with(
      &mut buf,
      area,
      Arc::clone(&frame),
      Some((Protocol::Sixel, (10, 20))),
      2.0,
    );
    assert!(flushed(&buf).is_empty());

    // Resizing while paused redraws the same frame at the new rect.
    let bigger = Rect::new(1, 1, 16, 8);
    let mut buf2 = Buffer::empty(Rect::new(0, 0, 20, 12));
    render_frame_with(
      &mut buf2,
      bigger,
      frame,
      Some((Protocol::Sixel, (10, 20))),
      2.0,
    );
    assert!(!flushed(&buf2).is_empty());
  }

  #[test]
  fn overlay_over_kitty_video_deletes_placement_and_redraws_when_uncovered() {
    reset_state();
    let frame = sample_frame(1, 1, 16, 12);
    let area = Rect::new(0, 0, 8, 4);
    let mut buf = Buffer::empty(area);
    render_frame_with(
      &mut buf,
      area,
      Arc::clone(&frame),
      Some((Protocol::Kitty, (10, 20))),
      2.0,
    );
    assert!(String::from_utf8_lossy(&flushed(&buf)).contains("\x1b_Ga=T"));

    // An overlay overwrites one covered cell: Kitty placement is deleted.
    render_frame_with(
      &mut buf,
      area,
      Arc::clone(&frame),
      Some((Protocol::Kitty, (10, 20))),
      2.0,
    );
    let lb = letterbox_rect(area, 16, 12, 2.0);
    buf[(lb.x, lb.y)]
      .set_diff_option(CellDiffOption::None)
      .set_symbol("x");
    let del = String::from_utf8_lossy(&flushed(&buf)).into_owned();
    assert_eq!(del, format!("\x1b_Ga=d,d=I,i={KITTY_ID},q=2\x1b\\"));

    // Once uncovered, the same paused frame redraws immediately because `was_hidden` was set.
    let mut clean = Buffer::empty(area);
    render_frame_with(
      &mut clean,
      area,
      frame,
      Some((Protocol::Kitty, (10, 20))),
      2.0,
    );
    assert!(String::from_utf8_lossy(&flushed(&clean)).contains("\x1b_Ga=T"));
  }

  #[test]
  fn without_protocol_video_draws_halfblocks_inside_letterbox() {
    reset_state();
    let frame = sample_frame(1, 1, 16, 8);
    let area = Rect::new(0, 0, 8, 6);
    let mut buf = Buffer::empty(area);
    render_frame_with(&mut buf, area, frame, None, 2.0);
    let lb = letterbox_rect(area, 16, 8, 2.0);
    assert!(lb
      .positions()
      .all(|p| !skipped(&buf, p) && buf[p].symbol() == "\u{2580}"));
  }

  #[test]
  fn fullscreen_with_hidden_playbar_reserves_bottom_hint_row() {
    reset_state();
    let mut app = App::default();
    app.runtime_state.playbar_height_rows = 0;
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    terminal.draw(|f| draw_video_fullscreen(f, &app)).unwrap();
    let buf = terminal.backend().buffer();
    let last_row: String = (0..60).map(|x| buf[(x, 11)].symbol()).collect();
    assert!(
      last_row.contains("Esc"),
      "last row must keep hint strip, got: {last_row:?}"
    );
    assert!((0..60).all(|x| !skipped(buf, (x, 11).into())));
  }

  #[test]
  fn tiny_terminal_renders_status_without_panicking() {
    reset_state();
    let mut app = App::default();
    app.runtime_state.playbar_height_rows = 0;
    let mut terminal = Terminal::new(TestBackend::new(2, 1)).unwrap();
    terminal.draw(|f| draw_video_fullscreen(f, &app)).unwrap();
    terminal
      .draw(|f| draw_video(f, &app, Rect::new(0, 0, 2, 1)))
      .unwrap();
  }
}
