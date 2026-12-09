//! The MilkDrop visualizer style: tidewarp's built-in presets, drawn as real pixels where
//! the terminal has the Kitty or Sixel protocol, and as half-blocks elsewhere.
//!
//! The engine lives in a thread-local, like the retro styles' animation state, because
//! draw functions only see `&App`. The runner feeds it the capture's new samples, and
//! writes the encoded image with [`flush`] after ratatui drew the frame.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crossterm::{
  cursor::{MoveTo, RestorePosition, SavePosition},
  queue, terminal,
};
use log::warn;
use ratatui::{
  buffer::{Buffer, CellDiffOption},
  layout::Rect,
  style::Color,
};
use tidewarp::{
  presets, presets::BuiltinPreset, Config, Engine, PresetId, TextureFolder, Transition,
};
use tidewarp_term::{fit, kitty, sixel, Protocol};

use crate::core::paths;
use crate::infra::audio::RecentAudio;
use crate::tui::event::Key;

/// Seconds each preset plays before the next one blends in.
const SECONDS_PER_PRESET: f64 = 30.0;
const BLEND_SECONDS: f64 = 5.0;
/// The id of the MilkDrop Kitty image, apart from the cover art's images.
const KITTY_ID: u32 = 0x6d69_6c6b;
/// The id of the query for Kitty frames through temporary files.
const FILE_QUERY_ID: u32 = KITTY_ID + 1;

/// The terminal answered that it reads Kitty frames from temporary files.
static KITTY_FILES: AtomicBool = AtomicBool::new(false);

/// Where a preset's text comes from.
enum Source {
  Builtin(&'static BuiltinPreset),
  File(PathBuf),
}

struct Entry {
  name: String,
  source: Source,
}

impl Entry {
  fn text(&self) -> Option<String> {
    match &self.source {
      Source::Builtin(preset) => Some(preset.text.to_string()),
      Source::File(path) => std::fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
    }
  }
}

struct State {
  engine: Engine,
  /// The engine renders on the GPU.
  gpu: bool,
  entries: Vec<Entry>,
  current: usize,
  /// The preset that is playing; it is unloaded when the next one starts.
  loaded: Option<PresetId>,
  started: Instant,
  switched_at: f64,
  written: u64,
  rgba: Vec<u8>,
  /// The engine size the last render asked for.
  size: (u32, u32),
  /// The frame the last render left for [`flush`], and the buffer it is encoded into.
  pending: Option<Pending>,
  image: Vec<u8>,
  sixel: sixel::Encoder,
  /// Sends Kitty frames as temporary files, when the terminal reads them.
  files: Option<kitty::FileFrames>,
  /// A Kitty image is on the screen; it stays above the text until it is deleted.
  kitty_shown: bool,
  /// The images in the preset folder that presets sample by name.
  textures: TextureFolder,
}

/// A rendered frame that waits for [`flush`]: the cells it covers and how to encode it.
#[derive(Clone, Copy)]
struct Pending {
  covered: Rect,
  protocol: Protocol,
  /// The size of the frame in pixels.
  rendered: (u32, u32),
  /// The columns and rows a Kitty image is scaled to.
  cells: (u16, u16),
  /// The enlargement of a Sixel image.
  scale: u32,
}

/// A new seed for each run, so `rand()` and the random textures roll again.
fn run_seed() -> u64 {
  SystemTime::now()
    .duration_since(SystemTime::UNIX_EPOCH)
    .map_or(1, |d| d.as_nanos() as u64)
}

/// A `.milk` preset or a `.milk2` double preset.
fn is_preset_file(path: &Path) -> bool {
  path
    .extension()
    .is_some_and(|e| e.eq_ignore_ascii_case("milk") || e.eq_ignore_ascii_case("milk2"))
}

/// The preset files under `dir`, sorted by path. A folder that a link reaches again is
/// read once, so a link cycle ends.
fn preset_files(dir: PathBuf) -> Vec<PathBuf> {
  let mut files = Vec::new();
  let mut seen = HashSet::new();
  let mut pending = vec![dir];
  while let Some(dir) = pending.pop() {
    let entries = std::fs::canonicalize(&dir).and_then(|real| {
      seen
        .insert(real)
        .then(|| std::fs::read_dir(&dir))
        .transpose()
    });
    let entries = match entries {
      Ok(Some(entries)) => entries,
      Ok(None) => continue,
      Err(error) => {
        warn!(
          "MilkDrop: cannot read the folder {}: {error}",
          dir.display()
        );
        continue;
      }
    };
    for entry in entries.flatten() {
      let path = entry.path();
      if path.is_dir() {
        pending.push(path);
      } else if is_preset_file(&path) {
        files.push(path);
      }
    }
  }
  files.sort();
  files
}

/// The preset files under the user's preset folder, sorted by path. The folder is
/// created when it is missing, so the user can find it.
fn user_presets() -> Vec<Entry> {
  let Some(dir) = paths::milkdrop_presets_dir() else {
    return Vec::new();
  };
  let _ = std::fs::create_dir_all(&dir);
  preset_files(dir)
    .into_iter()
    .map(|path| Entry {
      name: path
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
      source: Source::File(path),
    })
    .collect()
}

impl State {
  fn new() -> State {
    let config = Config {
      width: 1,
      height: 1,
      seed: run_seed(),
      ..Config::default()
    };
    // Shader presets need the GPU; without one the CPU engine plays the others.
    let (mut engine, gpu) = match Engine::with_gpu(config.clone()) {
      Ok(engine) => (engine, true),
      Err(_) => (Engine::new(config), false),
    };
    let mut entries: Vec<Entry> = presets::ALL
      .iter()
      .map(|p| Entry {
        name: p.name.to_string(),
        source: Source::Builtin(p),
      })
      .collect();
    let mut textures = TextureFolder::default();
    // Tests never read the user's real preset folder.
    if !cfg!(test) {
      entries.extend(user_presets());
      if let Some(dir) = paths::milkdrop_presets_dir() {
        textures = TextureFolder::scan([dir]);
      }
    }
    engine.set_texture_names(textures.names());
    let mut state = State {
      engine,
      gpu,
      entries,
      current: 0,
      loaded: None,
      started: Instant::now(),
      switched_at: 0.0,
      written: 0,
      rgba: Vec::new(),
      size: (0, 0),
      pending: None,
      image: Vec::new(),
      sixel: sixel::Encoder::default(),
      files: KITTY_FILES
        .load(Ordering::Relaxed)
        .then(kitty::FileFrames::default),
      kitty_shown: false,
      textures,
    };
    state.show(0, 1, Transition::Cut);
    state
  }

  /// Starts entry `start`, or the first entry after it in steps of `delta` that loads.
  fn show(&mut self, start: usize, delta: isize, transition: Transition) {
    let count = self.entries.len();
    for tries in 0..count {
      // Both values are small, so the casts cannot overflow.
      let index = (start as isize + delta * tries as isize).rem_euclid(count as isize) as usize;
      let Some(text) = self.entries[index].text() else {
        continue;
      };
      let Ok(id) = self.engine.load_preset(&text) else {
        continue;
      };
      let added = self.textures.add_needed(&mut self.engine, id);
      let switched = self.engine.switch_to(id, transition);
      // The running preset keeps its textures; the engine's copies are freed.
      for name in &added {
        self.engine.remove_texture(name);
      }
      if switched.is_err() {
        let _ = self.engine.unload_preset(id);
        continue;
      }
      if let Some(old) = self.loaded.replace(id) {
        let _ = self.engine.unload_preset(old);
      }
      self.current = index;
      return;
    }
  }

  /// Continues on the CPU after the GPU stopped, with the presets that need no shaders.
  fn use_cpu(&mut self) {
    let config = self.engine.config().clone();
    self.engine = Engine::new(config);
    self.engine.set_texture_names(self.textures.names());
    self.gpu = false;
    self.loaded = None;
    self.show(self.current, 1, Transition::Cut);
  }

  /// Encodes the rendered frame into `image`. A Kitty frame goes through a temporary
  /// file when the terminal reads them, so its pixels stay out of the terminal stream.
  fn encode(&mut self, pending: Pending) {
    self.image.clear();
    match pending.protocol {
      Protocol::Kitty => {
        let sent = self.files.as_mut().is_some_and(|files| {
          files
            .encode(
              &self.rgba,
              pending.rendered,
              pending.cells,
              KITTY_ID,
              &mut self.image,
            )
            .is_ok()
        });
        if !sent {
          // A file that cannot be written ends the file path for this run.
          self.files = None;
          kitty::encode(
            &self.rgba,
            pending.rendered,
            pending.cells,
            KITTY_ID,
            &mut self.image,
          );
        }
      }
      Protocol::Sixel => {
        self.sixel.encode(
          &self.rgba,
          pending.rendered,
          pending.scale,
          256,
          &mut self.image,
        );
      }
    }
  }

  /// Blends `delta` presets forward (or back, when negative) and restarts the timer.
  fn step(&mut self, delta: isize) {
    let count = self.entries.len();
    if count == 0 {
      return;
    }
    let start = (self.current as isize + delta).rem_euclid(count as isize) as usize;
    self.show(start, delta.signum(), Transition::Blend(BLEND_SECONDS));
    self.switched_at = self.started.elapsed().as_secs_f64();
  }
}

thread_local! {
  // Leaked on purpose: dropping the GPU device during thread teardown would read
  // thread-locals that are already gone. The OS frees it when the process ends.
  static STATE: RefCell<Option<&'static mut State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
  STATE.with(|cell| {
    let mut slot = cell.borrow_mut();
    f(slot.get_or_insert_with(|| Box::leak(Box::new(State::new()))))
  })
}

/// Blends to the next (`1`) or previous (`-1`) preset.
fn step_preset(delta: isize) {
  with_state(|state| state.step(delta));
}

/// `]` blends to the next preset and `[` to the previous one, while MilkDrop is `shown`.
pub fn handle_key(key: Key, shown: bool) {
  if !shown {
    return;
  }
  match key {
    Key::Char(']') => step_preset(1),
    Key::Char('[') => step_preset(-1),
    _ => {}
  }
}

/// The name of the preset that is playing or blending in.
pub fn current_name() -> String {
  with_state(|state| {
    state
      .entries
      .get(state.current)
      .map_or_else(String::new, |e| e.name.clone())
  })
}

/// Feeds the samples the capture took in since the last call.
pub fn feed(audio: &RecentAudio) {
  with_state(|state| {
    let new = audio.written.saturating_sub(state.written);
    state.written = audio.written;
    let count = usize::try_from(new).map_or(audio.samples.len(), |n| n.min(audio.samples.len()));
    let fresh = &audio.samples[audio.samples.len() - count..];
    state.engine.push_pcm(fresh, 1, audio.sample_rate);
  });
}

/// The image protocol of the terminal, from the cover art's probe.
fn frame_protocol() -> Option<(Protocol, (u32, u32))> {
  #[cfg(feature = "cover-art")]
  {
    crate::tui::cover_art::frame_protocol()
  }
  #[cfg(not(feature = "cover-art"))]
  {
    None
  }
}

/// Asks a Kitty terminal if it reads frames from temporary files, which only a terminal
/// on this machine can. Call it after the cover art's probe and before the event thread
/// reads stdin.
pub fn probe_frame_files(out: &mut impl Write) {
  // Only Linux has the read with a deadline. Inside tmux the protocol is not Kitty.
  if !cfg!(target_os = "linux") || !matches!(frame_protocol(), Some((Protocol::Kitty, _))) {
    return;
  }
  let input = StdinUntil(Instant::now() + Duration::from_secs(1));
  KITTY_FILES.store(terminal_reads_files(out, input), Ordering::Relaxed);
}

/// Stdin until a deadline: a read gives no bytes when none come in time, so nothing
/// reads the terminal after the probe.
struct StdinUntil(Instant);

impl Read for StdinUntil {
  fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
    #[cfg(target_os = "linux")]
    {
      let left = self.0.saturating_duration_since(Instant::now());
      // After the deadline, bytes that are ready stay for the event reader.
      if left.is_zero() {
        return Ok(0);
      }
      let timeout = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
      let mut stdin = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
      };
      // `stdin` is one valid `pollfd`, and `buf` is writable for `buf.len()` bytes.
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

/// Sends the query for a frame file to `out` and reads the reply from `input`, until
/// the reply is complete or `input` gives no more bytes.
fn terminal_reads_files(out: &mut impl Write, mut input: impl Read) -> bool {
  // Kept until the reply is in, so the query file exists while the terminal reads it.
  let mut files = kitty::FileFrames::default();
  let mut query = Vec::new();
  if files.query(FILE_QUERY_ID, &mut query).is_err() {
    return false;
  }
  // Every terminal answers the device attributes query, so its reply ends the wait.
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

/// True when `reply` holds the reply to the device attributes query, `ESC [ ? ... c`.
fn has_device_attributes(reply: &[u8]) -> bool {
  reply.windows(3).enumerate().any(|(at, start)| {
    start == b"\x1b[?"
      && reply[at + 3..]
        .iter()
        .find(|byte| !byte.is_ascii_digit() && **byte != b';')
        == Some(&b'c')
  })
}

/// True when `reply` says that the terminal read the query file.
fn reads_files(reply: &[u8]) -> bool {
  let ok = format!("\x1b_Gi={FILE_QUERY_ID};OK");
  reply.windows(ok.len()).any(|part| part == ok.as_bytes())
}

/// Renders the engine for the area: as an image that [`flush`] writes after the frame
/// when the terminal has Kitty or Sixel, otherwise as half-block cells, two pixels each.
pub fn render(buf: &mut Buffer, area: Rect) {
  render_with(buf, area, frame_protocol());
}

fn render_with(buf: &mut Buffer, area: Rect, protocol: Option<(Protocol, (u32, u32))>) {
  if area.width == 0 || area.height == 0 {
    return;
  }
  with_state(|state| {
    let (cols, rows) = (area.width, area.height);
    let fitted = protocol.map(|(protocol, cell)| fit(protocol, (cols, rows), cell));
    let size = fitted.map_or((u32::from(cols), u32::from(rows) * 2), |s| {
      (s.width, s.height)
    });
    if state.size != size {
      state.engine.resize(size.0, size.1);
      state.size = size;
    }
    // The engine clamps each side to the GPU limit, so its own size is the frame's.
    let (width, height) = {
      let config = state.engine.config();
      (config.width as usize, config.height as usize)
    };
    state.rgba.resize(width * height * 4, 0);
    let now = state.started.elapsed().as_secs_f64();
    if now - state.switched_at > SECONDS_PER_PRESET {
      state.step(1);
    }
    match state.engine.render_into(now, &mut state.rgba, width * 4) {
      Ok(_) => {}
      // A lost device does not come back; the next frame comes from the CPU engine.
      Err(tidewarp::Error::Gpu(_)) if state.gpu => {
        state.use_cpu();
        return;
      }
      Err(_) => return,
    }
    if let (Some((protocol, cell)), Some(fitted)) = (protocol, fitted) {
      let rendered = (width as u32, height as u32);
      // A Kitty image fills the area. A Sixel image is drawn pixel for pixel and can
      // end inside the last row or column, whose cells ratatui must still clear.
      let covered = match protocol {
        Protocol::Kitty => area,
        Protocol::Sixel => {
          let whole = |pixels: u32, cell: u32| (pixels * fitted.scale / cell.max(1)) as u16;
          Rect {
            width: whole(rendered.0, cell.0).min(cols),
            height: whole(rendered.1 / 6 * 6, cell.1).min(rows),
            ..area
          }
        }
      };
      // Ratatui leaves skipped cells alone, so the image is not drawn over.
      for position in covered.positions() {
        if let Some(cell) = buf.cell_mut(position) {
          cell.set_diff_option(CellDiffOption::Skip);
        }
      }
      state.pending = Some(Pending {
        covered,
        protocol,
        rendered,
        cells: (cols, rows),
        scale: fitted.scale,
      });
      return;
    }
    for row in 0..rows {
      for col in 0..cols {
        // The engine can clamp the frame below the area; then its last pixels repeat.
        let pixel = |y: usize| {
          let at = (y.min(height - 1) * width + usize::from(col).min(width - 1)) * 4;
          Color::Rgb(state.rgba[at], state.rgba[at + 1], state.rgba[at + 2])
        };
        let top = pixel(usize::from(row) * 2);
        let bottom = pixel(usize::from(row) * 2 + 1);
        if let Some(cell) = buf.cell_mut((area.x + col, area.y + row)) {
          cell.set_symbol("\u{2580}").set_fg(top).set_bg(bottom);
        }
      }
    }
  });
}

/// Encodes the frame of the last render and writes it at its area, after ratatui drew
/// `buf`. An overlay that took cells of the area wins: the image waits, and a Kitty
/// image, which stays above the text, is deleted. When MilkDrop is not shown, it deletes
/// the Kitty image too. Without an engine, nothing happens.
pub fn flush(buf: &Buffer, out: &mut impl Write) -> io::Result<()> {
  STATE.with(|cell| {
    let mut slot = cell.borrow_mut();
    let Some(state) = slot.as_mut() else {
      return Ok(());
    };
    let pending = state.pending.take();
    let visible = pending.filter(|p| p.covered.positions().all(|position| skipped(buf, position)));
    let mut bytes = Vec::new();
    match visible {
      Some(pending) => {
        state.encode(pending);
        // The cursor goes back to where ratatui put it, for example in the search input.
        queue!(
          out,
          terminal::BeginSynchronizedUpdate,
          SavePosition,
          MoveTo(pending.covered.x, pending.covered.y)
        )?;
        out.write_all(&state.image)?;
        queue!(out, RestorePosition, terminal::EndSynchronizedUpdate)?;
        state.kitty_shown = pending.protocol == Protocol::Kitty;
      }
      None if state.kitty_shown => {
        kitty::delete(KITTY_ID, &mut bytes);
        out.write_all(&bytes)?;
        state.kitty_shown = false;
      }
      None => return Ok(()),
    }
    out.flush()
  })
}

fn skipped(buf: &Buffer, position: ratatui::layout::Position) -> bool {
  buf
    .cell(position)
    .is_some_and(|cell| cell.diff_option == CellDiffOption::Skip)
}

/// Deletes the Kitty image on exit.
pub fn clear(out: &mut impl Write) {
  STATE.with(|cell| {
    if let Some(state) = cell.borrow_mut().as_mut().filter(|s| s.kitty_shown) {
      let mut bytes = Vec::new();
      kitty::delete(KITTY_ID, &mut bytes);
      let _ = out.write_all(&bytes);
      let _ = out.flush();
      state.kitty_shown = false;
    }
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  fn flushed(buf: &Buffer) -> Vec<u8> {
    let mut out = Vec::new();
    flush(buf, &mut out).unwrap();
    out
  }

  #[test]
  fn a_sixel_frame_is_written_at_its_area_after_the_cells_are_skipped() {
    let area = Rect::new(2, 1, 8, 3);
    let mut buf = Buffer::empty(Rect::new(0, 0, 12, 5));
    render_with(&mut buf, area, Some((Protocol::Sixel, (10, 20))));
    assert!(area.positions().all(|p| skipped(&buf, p)));
    assert!(!skipped(&buf, (0, 0).into()));
    let out = String::from_utf8_lossy(&flushed(&buf)).into_owned();
    // Synchronized output, the cursor saved and put at column 3 row 2, the Sixel image,
    // then the cursor back at its saved position.
    assert!(
      out.starts_with("\x1b[?2026h\x1b7\x1b[2;3H\x1bPq"),
      "{out:?}"
    );
    assert!(out.ends_with("\x1b8\x1b[?2026l"), "{out:?}");
    // Nothing is pending until the next render.
    assert!(flushed(&buf).is_empty());
  }

  #[test]
  fn a_sixel_row_the_image_covers_only_in_part_is_not_skipped() {
    // Two rows of 23 pixels are 46 pixels; the image is 42, whole bands of six.
    let area = Rect::new(0, 0, 8, 2);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, Some((Protocol::Sixel, (10, 23))));
    assert!((0..8).all(|x| skipped(&buf, (x, 0).into())));
    assert!((0..8).all(|x| !skipped(&buf, (x, 1).into())));
    assert!(!flushed(&buf).is_empty());
  }

  #[test]
  fn an_overlay_over_the_area_holds_the_image_and_deletes_a_kitty_image() {
    let area = Rect::new(0, 0, 6, 2);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, Some((Protocol::Kitty, (10, 20))));
    assert!(String::from_utf8_lossy(&flushed(&buf)).contains("\x1b_Ga=T"));
    render_with(&mut buf, area, Some((Protocol::Kitty, (10, 20))));
    // A popup draws one cell of the area.
    buf[(1, 1)]
      .set_diff_option(CellDiffOption::None)
      .set_symbol("x");
    let out = String::from_utf8_lossy(&flushed(&buf)).into_owned();
    assert_eq!(out, format!("\x1b_Ga=d,d=I,i={KITTY_ID},q=2\x1b\\"));
  }

  #[test]
  fn an_image_under_an_overlay_is_not_encoded() {
    let area = Rect::new(0, 0, 6, 2);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, Some((Protocol::Sixel, (10, 20))));
    buf[(1, 0)]
      .set_diff_option(CellDiffOption::None)
      .set_symbol("x");
    assert!(flushed(&buf).is_empty());
    assert!(with_state(|state| state.image.is_empty()));
  }

  #[test]
  fn the_file_reply_and_the_device_attributes_are_found_in_a_reply() {
    // kitty on this machine, then kitty over ssh, which does not find the file.
    let local = format!("\x1b_Gi={FILE_QUERY_ID};OK\x1b\\\x1b[?62;52;c");
    let remote = format!("\x1b_Gi={FILE_QUERY_ID};EBADF:Failed to open file\x1b\\\x1b[?62;c");
    assert!(reads_files(local.as_bytes()) && has_device_attributes(local.as_bytes()));
    assert!(!reads_files(remote.as_bytes()) && has_device_attributes(remote.as_bytes()));
    // The reply is not complete before the device attributes end.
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
    // Over ssh the terminal does not find the file; a terminal can also give no reply.
    assert!(
      !ask(format!(
        "\x1b_Gi={FILE_QUERY_ID};EBADF:no file\x1b\\\x1b[?62;c"
      ))
      .0
    );
    assert!(!ask(String::new()).0);
  }

  #[test]
  fn without_a_protocol_the_cells_are_half_blocks() {
    let area = Rect::new(0, 0, 4, 2);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, None);
    assert!(area
      .positions()
      .all(|p| !skipped(&buf, p) && buf[p].symbol() == "\u{2580}"));
  }

  #[test]
  fn brackets_change_the_preset_only_while_milkdrop_is_shown() {
    let first = current_name();
    handle_key(Key::Char(']'), false);
    assert_eq!(current_name(), first);
    handle_key(Key::Char(']'), true);
    assert_ne!(current_name(), first);
    handle_key(Key::Char('['), true);
    assert_eq!(current_name(), first);
  }

  #[test]
  fn milk_and_milk2_files_are_presets() {
    assert!(is_preset_file(Path::new("a/Geiss.milk")));
    assert!(is_preset_file(Path::new("a/Double.MILK2")));
    assert!(!is_preset_file(Path::new("a/texture.jpg")));
    assert!(!is_preset_file(Path::new("a/milk")));
  }

  #[test]
  fn after_the_gpu_stops_the_cpu_engine_plays_the_same_preset() {
    step_preset(1);
    let name = current_name();
    with_state(|state| {
      state.use_cpu();
      assert!(!state.gpu);
      assert!(state.loaded.is_some());
    });
    assert_eq!(current_name(), name);
    let area = Rect::new(0, 0, 4, 2);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, None);
    assert!(area.positions().all(|p| buf[p].symbol() == "\u{2580}"));
  }

  #[test]
  fn an_area_taller_than_the_largest_frame_repeats_the_last_pixels() {
    // 2049 rows ask for 4098 pixel rows; the engine gives 4096 at most.
    let area = Rect::new(0, 0, 2, 2049);
    let mut buf = Buffer::empty(area);
    render_with(&mut buf, area, None);
    assert_eq!(buf[(1, 2048)].symbol(), "\u{2580}");
  }

  #[test]
  fn presets_in_nested_folders_are_found_once_through_a_link_cycle() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink as link_dir;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir as link_dir;

    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(root.path().join("b.milk"), "").unwrap();
    std::fs::write(nested.join("a.milk2"), "").unwrap();
    std::fs::write(nested.join("image.jpg"), "").unwrap();
    // Windows makes a link only with a privilege; without it the folders are still read.
    let linked = link_dir(root.path(), nested.join("loop")).is_ok();

    let files = preset_files(root.path().to_path_buf());

    assert_eq!(
      files,
      [root.path().join("b.milk"), nested.join("a.milk2")],
      "linked: {linked}"
    );
  }

  #[test]
  fn stepping_moves_through_the_presets_and_wraps() {
    let first = current_name();
    step_preset(1);
    assert_ne!(current_name(), first);
    step_preset(-1);
    assert_eq!(current_name(), first);
    step_preset(-1);
    assert_eq!(
      current_name(),
      presets::ALL.last().unwrap().name.to_string()
    );
  }
}
