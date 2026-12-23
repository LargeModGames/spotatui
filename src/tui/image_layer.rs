//! Shared terminal image-layer helpers for MilkDrop and YouTube video frames.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::{
  cursor::{MoveTo, RestorePosition, SavePosition},
  queue,
};
use ratatui::{
  buffer::{Buffer, CellDiffOption},
  layout::{Position, Rect},
};
use tidewarp_term::{kitty, Protocol};

/// Kitty image query id used at startup to probe temporary-file frame transport.
const FILE_QUERY_ID: u32 = 0x6d69_6c6c;

/// Whether the probed Kitty terminal reads frames from temporary files.
static KITTY_FILES: AtomicBool = AtomicBool::new(false);

/// Image protocol and cell pixel dimensions `(width, height)` from the cover-art probe.
pub fn frame_protocol() -> Option<(Protocol, (u32, u32))> {
  #[cfg(feature = "cover-art")]
  {
    crate::tui::cover_art::frame_protocol()
  }
  #[cfg(not(feature = "cover-art"))]
  {
    None
  }
}

/// Measured cell height-to-width ratio from the cover-art probe, defaulting to `2.0`.
#[cfg(feature = "youtube-video")]
pub fn cell_ratio() -> f32 {
  #[cfg(feature = "cover-art")]
  {
    crate::tui::cover_art::cell_ratio().unwrap_or(2.0)
  }
  #[cfg(not(feature = "cover-art"))]
  {
    2.0
  }
}

/// Whether the terminal answered that it reads Kitty frames from temporary files.
pub fn kitty_files_supported() -> bool {
  KITTY_FILES.load(Ordering::Relaxed)
}

/// Ask a Kitty terminal if it reads frames from temporary files (call before stdin reader starts).
pub fn probe_frame_files(out: &mut impl Write) {
  if !cfg!(target_os = "linux") || !matches!(frame_protocol(), Some((Protocol::Kitty, _))) {
    return;
  }
  let input = StdinUntil(Instant::now() + Duration::from_secs(1));
  KITTY_FILES.store(terminal_reads_files(out, input), Ordering::Relaxed);
}

/// Compute the cells completely covered by a Kitty or Sixel image rendered into `area`.
pub fn covered_rect(
  area: Rect,
  protocol: Protocol,
  rendered: (u32, u32),
  scale: u32,
  cell: (u32, u32),
) -> Rect {
  match protocol {
    Protocol::Kitty => area,
    Protocol::Sixel => {
      let whole = |pixels: u32, cell_px: u32| (pixels * scale / cell_px.max(1)) as u16;
      Rect {
        width: whole(rendered.0, cell.0).min(area.width),
        height: whole(rendered.1 / 6 * 6, cell.1).min(area.height),
        ..area
      }
    }
  }
}

/// Mark every cell in `rect` as `CellDiffOption::Skip` so ratatui does not overwrite the image.
pub fn mark_skip_cells(buf: &mut Buffer, rect: Rect) {
  for position in rect.positions() {
    if let Some(cell) = buf.cell_mut(position) {
      cell.set_diff_option(CellDiffOption::Skip);
    }
  }
}

/// True when `buf`'s cell at `position` is still marked `Skip`.
pub fn skipped(buf: &Buffer, position: Position) -> bool {
  buf
    .cell(position)
    .is_some_and(|cell| cell.diff_option == CellDiffOption::Skip)
}

/// True when `rect` is non-empty and every cell inside it is still marked `Skip`.
pub fn all_cells_skipped(buf: &Buffer, rect: Rect) -> bool {
  rect.width > 0 && rect.height > 0 && rect.positions().all(|position| skipped(buf, position))
}

/// Encode a Kitty frame through a temporary file when `files` is set, else inline.
/// A file that cannot be written ends the file path for this run.
pub fn encode_kitty(
  files: &mut Option<kitty::FileFrames>,
  rgba: &[u8],
  dims: (u32, u32),
  cells: (u16, u16),
  id: u32,
  out: &mut Vec<u8>,
) {
  let sent = files
    .as_mut()
    .is_some_and(|files| files.encode(rgba, dims, cells, id, out).is_ok());
  if !sent {
    *files = None;
    kitty::encode(rgba, dims, cells, id, out);
  }
}

/// Write `image` at the top-left cell of `rect`; the cursor goes back to where ratatui put it.
pub fn write_image_at(out: &mut impl Write, rect: Rect, image: &[u8]) -> io::Result<()> {
  queue!(out, SavePosition, MoveTo(rect.x, rect.y))?;
  out.write_all(image)?;
  queue!(out, RestorePosition)
}

/// Delete the Kitty image `id` and flush `out`.
pub fn delete_kitty(id: u32, out: &mut impl Write) -> io::Result<()> {
  let mut bytes = Vec::new();
  kitty::delete(id, &mut bytes);
  out.write_all(&bytes)?;
  out.flush()
}

/// Stdin until a deadline so bytes arriving late stay for the event reader.
struct StdinUntil(Instant);

impl Read for StdinUntil {
  fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
    #[cfg(target_os = "linux")]
    {
      let left = self.0.saturating_duration_since(Instant::now());
      if left.is_zero() {
        return Ok(0);
      }
      let timeout = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
      let mut stdin = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
      };
      // SAFETY: `stdin` is one valid `pollfd` and `buf` is writable for `buf.len()` bytes.
      let read = unsafe {
        if libc::poll(&mut stdin, 1, timeout) <= 0 {
          return Ok(0);
        }
        libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len())
      };
      usize::try_from(read).map_err(|_| io::Error::last_os_error())
    }
    #[cfg(not(target_os = "linux"))]
    {
      let _ = (self.0, buf);
      Ok(0)
    }
  }
}

/// Send the frame-file query to `out` and read `input` until the device attributes reply ends.
fn terminal_reads_files(out: &mut impl Write, mut input: impl Read) -> bool {
  let mut files = kitty::FileFrames::default();
  let mut query = Vec::new();
  if files.query(FILE_QUERY_ID, &mut query).is_err() {
    return false;
  }
  query.extend_from_slice(b"\x1b[c");
  if out.write_all(&query).and_then(|()| out.flush()).is_err() {
    return false;
  }
  let mut reply = Vec::new();
  let mut buf = [0u8; 1024];
  while !has_device_attributes(&reply) {
    match input.read(&mut buf) {
      Ok(0) | Err(_) => break,
      Ok(n) => reply.extend_from_slice(&buf[..n]),
    }
  }
  reads_files(&reply)
}

fn has_device_attributes(reply: &[u8]) -> bool {
  reply.windows(3).enumerate().any(|(at, start)| {
    start == b"\x1b[?"
      && reply[at + 3..]
        .iter()
        .find(|byte| !byte.is_ascii_digit() && **byte != b';')
        == Some(&b'c')
  })
}

fn reads_files(reply: &[u8]) -> bool {
  let ok = format!("\x1b_Gi={FILE_QUERY_ID};OK");
  reply.windows(ok.len()).any(|part| part == ok.as_bytes())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_file_reply_and_the_device_attributes_are_found_in_a_reply() {
    let local = format!("\x1b_Gi={FILE_QUERY_ID};OK\x1b\\\x1b[?62;52;c");
    let remote = format!("\x1b_Gi={FILE_QUERY_ID};EBADF:Failed to open file\x1b\\\x1b[?62;c");
    assert!(reads_files(local.as_bytes()) && has_device_attributes(local.as_bytes()));
    assert!(!reads_files(remote.as_bytes()) && has_device_attributes(remote.as_bytes()));
    assert!(!has_device_attributes(b"\x1b_Gi=1;OK\x1b\\\x1b[?62;5"));
    assert!(!has_device_attributes(b"\x1b[?2026;2$y"));
  }

  #[test]
  fn the_probe_sends_the_file_query_and_reads_the_reply_of_the_terminal() {
    let ask = |reply: String| {
      let mut out = Vec::new();
      let reads = terminal_reads_files(&mut out, io::Cursor::new(reply.into_bytes()));
      (reads, String::from_utf8_lossy(&out).into_owned())
    };
    let (reads, out) = ask(format!("\x1b_Gi={FILE_QUERY_ID};OK\x1b\\\x1b[?62;c"));
    assert!(reads);
    let query = format!("\x1b_Gi={FILE_QUERY_ID},s=1,v=1,a=q,t=t,f=24;");
    assert!(
      out.starts_with(&query) && out.ends_with("\x1b\\\x1b[c"),
      "{out:?}"
    );
    assert!(
      !ask(format!(
        "\x1b_Gi={FILE_QUERY_ID};EBADF:no file\x1b\\\x1b[?62;c"
      ))
      .0
    );
    assert!(!ask(String::new()).0);
  }
}
