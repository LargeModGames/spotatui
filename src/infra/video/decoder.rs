//! Worker-thread ffmpeg raw RGBA decoder synchronized to [`VideoClock`].

use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tempfile::TempPath;

use crate::core::video::{
  clock_went_back, frame_action, needs_restart, paused_seek, FrameAction, FrameSlot, VideoClock,
  VideoFailure, VideoFrame, VideoWorkerStatus,
};
use crate::infra::youtube::{parse_extra_args, YTDLP_ARGS_ENV};

/// The longest wait for a clock update while paused, held or at the end of the file.
const IDLE_WAIT: Duration = Duration::from_millis(100);
const WAIT_SLICE: Duration = Duration::from_millis(10);

pub struct DecoderConfig {
  pub file: Arc<TempPath>,
  pub width: u32,
  pub height: u32,
  pub fps: u32,
  /// The source size is unknown, so ffmpeg keeps the aspect inside the frame with black bars.
  pub keep_aspect: bool,
  pub clock: Arc<VideoClock>,
  pub slot: Arc<FrameSlot>,
  pub status: Arc<VideoWorkerStatus>,
}

/// Active child process plus Windows Job containment, shared with the stop handle.
struct ActiveChild {
  child: Child,
  #[cfg(windows)]
  job: Option<crate::infra::youtube::job::Job>,
}

impl ActiveChild {
  fn terminate(&mut self) {
    #[cfg(windows)]
    if let Some(job) = self.job.as_ref() {
      job.terminate();
    }
    let _ = self.child.kill();
  }
}

pub struct VideoDecoder {
  stop: Arc<AtomicBool>,
  active: Arc<Mutex<Option<ActiveChild>>>,
  clock: Arc<VideoClock>,
  done_rx: Option<mpsc::Receiver<()>>,
  join: Option<JoinHandle<()>>,
}

impl VideoDecoder {
  /// Spawn a background worker that decodes `config.file` to RGBA frames in `config.slot`.
  pub fn spawn(config: DecoderConfig) -> Self {
    Self::spawn_with_binaries(None, config)
  }

  fn spawn_with_binaries(binaries: Option<Vec<PathBuf>>, config: DecoderConfig) -> Self {
    let stop = Arc::new(AtomicBool::new(false));
    let active: Arc<Mutex<Option<ActiveChild>>> = Arc::new(Mutex::new(None));
    let (done_tx, done_rx) = mpsc::channel();

    let worker_stop = Arc::clone(&stop);
    let worker_active = Arc::clone(&active);
    let status_on_err = Arc::clone(&config.status);
    let clock = Arc::clone(&config.clock);
    let join = thread::Builder::new()
      .name("spotatui-video-decode".to_string())
      .spawn(move || {
        let mut factory = FfmpegFactory {
          binaries,
          file: Arc::clone(&config.file),
          width: config.width,
          height: config.height,
          fps: config.fps,
          keep_aspect: config.keep_aspect,
          active: Arc::clone(&worker_active),
          stop: Arc::clone(&worker_stop),
        };
        run_worker_loop(
          &mut factory,
          config.width,
          config.height,
          config.fps,
          &config.clock,
          &config.slot,
          &config.status,
          &worker_stop,
        );
        // Drop the factory before `config.file` so any child/Job is gone first.
        drop(factory);
        drop(config.file);
        let _ = done_tx.send(());
      })
      .ok();

    if join.is_none() {
      status_on_err.set_failed(VideoFailure::DecoderStopped(
        "failed to spawn worker thread".into(),
      ));
    }

    Self {
      stop,
      active,
      clock,
      done_rx: Some(done_rx),
      join,
    }
  }

  /// Signal the worker to exit and kill any active ffmpeg child without blocking on join.
  pub fn stop(&self) {
    self.stop.store(true, Ordering::Release);
    self.clock.wake();
    kill_active(&self.active);
  }

  /// Stop the worker and wait up to `timeout` for it to reap ffmpeg and unlink its tempfile.
  pub fn stop_and_join(&mut self, timeout: Duration) {
    self.stop();
    if let Some(rx) = self.done_rx.take() {
      match rx.recv_timeout(timeout) {
        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
          if let Some(handle) = self.join.take() {
            let _ = handle.join();
          }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {}
      }
    }
  }
}

impl Drop for VideoDecoder {
  fn drop(&mut self) {
    self.stop();
  }
}

fn kill_active(active: &Mutex<Option<ActiveChild>>) {
  let mut guard = active
    .lock()
    .unwrap_or_else(std::sync::PoisonError::into_inner);
  if let Some(child) = guard.as_mut() {
    child.terminate();
  }
}

/// The ffmpeg executables to try in order: the `--ffmpeg-location` of `SPOTATUI_YTDLP_ARGS`, then PATH.
fn ffmpeg_candidates() -> Vec<PathBuf> {
  ffmpeg_candidates_with(std::env::var_os(YTDLP_ARGS_ENV).as_deref())
}

pub(crate) fn ffmpeg_candidates_with(ytdlp_args_env: Option<&OsStr>) -> Vec<PathBuf> {
  let on_path = PathBuf::from("ffmpeg");
  let configured = resolve_ffmpeg_binary_with(ytdlp_args_env);
  if configured == on_path {
    vec![on_path]
  } else {
    vec![configured, on_path]
  }
}

/// Runs `spawn` for each binary until one exists, and returns its index with the result.
fn spawn_first_found<T>(
  binaries: &[PathBuf],
  mut spawn: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(usize, T)> {
  let mut missing = io::Error::from(ErrorKind::NotFound);
  for (index, binary) in binaries.iter().enumerate() {
    match spawn(binary) {
      Ok(value) => return Ok((index, value)),
      Err(err) if err.kind() == ErrorKind::NotFound => missing = err,
      Err(err) => return Err(err),
    }
  }
  Err(missing)
}

/// The ffmpeg executable that `--ffmpeg-location` in the env value names, else `ffmpeg`.
pub(crate) fn resolve_ffmpeg_binary_with(ytdlp_args_env: Option<&OsStr>) -> PathBuf {
  let Some(args) = ytdlp_args_env.and_then(|raw| parse_extra_args(raw).ok()) else {
    return PathBuf::from("ffmpeg");
  };
  let mut location: Option<&str> = None;
  let mut idx = 0;
  while idx < args.len() {
    if args[idx] == "--ffmpeg-location" {
      if let Some(next) = args.get(idx + 1) {
        location = Some(next.as_str());
        idx += 2;
        continue;
      }
    } else if let Some(val) = args[idx].strip_prefix("--ffmpeg-location=") {
      location = Some(val);
    }
    idx += 1;
  }
  let Some(loc) = location.filter(|s| !s.trim().is_empty()) else {
    return PathBuf::from("ffmpeg");
  };
  let path = Path::new(loc);
  let trailing_sep = loc.ends_with('/') || loc.ends_with('\\');
  resolve_ffmpeg_location(path, trailing_sep || path.is_dir())
}

pub(crate) fn resolve_ffmpeg_location(path: &Path, is_dir: bool) -> PathBuf {
  if is_dir {
    let exe = if cfg!(windows) {
      "ffmpeg.exe"
    } else {
      "ffmpeg"
    };
    path.join(exe)
  } else {
    path.to_path_buf()
  }
}

/// Build the ffmpeg arguments for decoding `input` starting at `start_ms` to raw RGBA.
pub(crate) fn ffmpeg_args(
  input: &Path,
  start_ms: u64,
  fps: u32,
  width: u32,
  height: u32,
  keep_aspect: bool,
) -> Vec<OsString> {
  let secs = start_ms / 1_000;
  let millis = start_ms % 1_000;
  let ss = format!("{secs}.{millis:03}");
  let vf = if keep_aspect {
    format!(
      "fps={fps},scale={width}:{height}:flags=bilinear:force_original_aspect_ratio=decrease,\
       pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:black"
    )
  } else {
    format!("fps={fps},scale={width}:{height}:flags=bilinear")
  };
  vec![
    OsString::from("-nostdin"),
    OsString::from("-hide_banner"),
    OsString::from("-loglevel"),
    OsString::from("error"),
    OsString::from("-threads"),
    OsString::from("1"),
    OsString::from("-filter_threads"),
    OsString::from("1"),
    OsString::from("-ss"),
    OsString::from(ss),
    OsString::from("-i"),
    input.as_os_str().to_os_string(),
    OsString::from("-map"),
    OsString::from("0:v:0"),
    OsString::from("-an"),
    OsString::from("-sn"),
    OsString::from("-dn"),
    OsString::from("-vf"),
    OsString::from(vf),
    OsString::from("-pix_fmt"),
    OsString::from("rgba"),
    OsString::from("-f"),
    OsString::from("rawvideo"),
    OsString::from("pipe:1"),
  ]
}

enum ReadFrame {
  Frame,
  Eof,
  Error(String),
}

enum StreamExit {
  Clean,
  Failed(String),
}

/// Abstraction over a running ffmpeg stream, enabling deterministic tests without ffmpeg.
trait FrameStream {
  fn read_frame(&mut self, buf: &mut [u8]) -> ReadFrame;
  fn finish(self, kill: bool) -> StreamExit;
}

trait StreamFactory {
  type Stream: FrameStream;
  fn spawn(&mut self, start_ms: u64) -> Result<Self::Stream, VideoFailure>;
}

struct FfmpegFactory {
  /// `None` until the worker thread resolves them, because the lookup reads the disk.
  binaries: Option<Vec<PathBuf>>,
  file: Arc<TempPath>,
  width: u32,
  height: u32,
  fps: u32,
  keep_aspect: bool,
  active: Arc<Mutex<Option<ActiveChild>>>,
  stop: Arc<AtomicBool>,
}

struct FfmpegStream {
  stdout: Option<std::process::ChildStdout>,
  stderr_join: Option<JoinHandle<Option<String>>>,
  active: Arc<Mutex<Option<ActiveChild>>>,
}

impl StreamFactory for FfmpegFactory {
  type Stream = FfmpegStream;

  fn spawn(&mut self, start_ms: u64) -> Result<Self::Stream, VideoFailure> {
    let args = ffmpeg_args(
      self.file.as_ref(),
      start_ms,
      self.fps,
      self.width,
      self.height,
      self.keep_aspect,
    );
    let binaries = self.binaries.get_or_insert_with(ffmpeg_candidates);
    let (found, mut child) = spawn_first_found(binaries, |binary| {
      let mut cmd = Command::new(binary);
      cmd
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

      #[cfg(windows)]
      {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::youtube::CREATE_NO_WINDOW);
      }

      #[cfg(target_os = "linux")]
      // SAFETY: prctl is async-signal-safe; sends SIGTERM when the spawning thread exits.
      unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
          libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
          Ok(())
        });
      }

      cmd.spawn()
    })
    .map_err(|err| {
      if err.kind() == ErrorKind::NotFound {
        VideoFailure::FfmpegMissing
      } else {
        VideoFailure::DecoderStopped(err.to_string())
      }
    })?;
    binaries.drain(..found);

    let stdout = child.stdout.take();
    let stderr_join = child.stderr.take().map(spawn_stderr_drain);

    #[cfg(windows)]
    let job = {
      use std::os::windows::io::AsRawHandle;
      crate::infra::youtube::job::Job::contain_raw_handle(child.as_raw_handle())
    };

    {
      let mut guard = self
        .active
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
      *guard = Some(ActiveChild {
        child,
        #[cfg(windows)]
        job,
      });
    }

    // Close the race window if `stop()` fired before `active` held the child.
    if self.stop.load(Ordering::Acquire) {
      kill_active(&self.active);
    }

    Ok(FfmpegStream {
      stdout,
      stderr_join,
      active: Arc::clone(&self.active),
    })
  }
}

impl FrameStream for FfmpegStream {
  fn read_frame(&mut self, buf: &mut [u8]) -> ReadFrame {
    let Some(stdout) = self.stdout.as_mut() else {
      return ReadFrame::Eof;
    };
    match stdout.read_exact(buf) {
      Ok(()) => ReadFrame::Frame,
      Err(err) if err.kind() == ErrorKind::UnexpectedEof => ReadFrame::Eof,
      Err(err) => ReadFrame::Error(err.to_string()),
    }
  }

  fn finish(mut self, kill: bool) -> StreamExit {
    // Drop stdout before waiting so ffmpeg never blocks on a full pipe.
    drop(self.stdout.take());
    let active_child = self
      .active
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .take();
    let exit_status: Option<ExitStatus> = if let Some(mut active) = active_child {
      if kill {
        active.terminate();
      }
      let status = active.child.wait().ok();
      // Dropping the Job kills the process tree, so a clean exit must finish first.
      drop(active);
      status
    } else {
      None
    };
    let last_stderr = self
      .stderr_join
      .take()
      .and_then(|h| h.join().ok())
      .flatten();
    if kill || exit_status.is_some_and(|s| s.success()) {
      StreamExit::Clean
    } else {
      let detail = last_stderr
        .or_else(|| exit_status.map(|s| format!("exit {s}")))
        .unwrap_or_else(|| "ffmpeg exited unexpectedly".to_string());
      StreamExit::Failed(detail)
    }
  }
}

/// Drain ffmpeg's stderr and keep its last non-empty line.
fn spawn_stderr_drain(stderr: std::process::ChildStderr) -> JoinHandle<Option<String>> {
  thread::spawn(move || {
    BufReader::new(stderr)
      .lines()
      .map_while(Result::ok)
      .filter_map(|line| {
        let trimmed = line.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
      })
      .last()
  })
}

/// Core decode/sync loop parameterized by [`StreamFactory`] for testing without ffmpeg.
#[allow(clippy::too_many_arguments)]
fn run_worker_loop<F: StreamFactory>(
  factory: &mut F,
  width: u32,
  height: u32,
  fps: u32,
  clock: &VideoClock,
  slot: &FrameSlot,
  status: &VideoWorkerStatus,
  stop: &AtomicBool,
) {
  let fps = fps.max(1);
  let period_ms = (1_000 / u64::from(fps)).max(1);
  let frame_bytes = (width as usize)
    .saturating_mul(height as usize)
    .saturating_mul(4);
  if frame_bytes == 0 {
    return;
  }

  let mut seq: u64 = 0;
  let mut stamp: u64 = 0;
  // Frame buffers shared with the UI; one that no reader holds any more is read into again.
  let mut buffers: Vec<Arc<[u8]>> = Vec::new();

  'outer: while !stop.load(Ordering::Acquire) {
    if clock.snapshot().hold {
      clock.wait_snapshot(IDLE_WAIT);
      continue;
    }

    let start_ms = clock.estimate_ms(Instant::now());
    let frame_ms_at =
      |index: u64| start_ms.saturating_add(index.saturating_mul(1_000) / u64::from(fps));
    stamp = stamp.wrapping_add(1);
    let mut stream = match factory.spawn(start_ms) {
      Ok(stream) => stream,
      Err(failure) => {
        if !stop.load(Ordering::Acquire) {
          status.set_failed(failure);
        }
        return;
      }
    };

    let mut frame_index: u64 = 0;
    let mut published_any_this_spawn = false;

    loop {
      if stop.load(Ordering::Acquire) {
        let _ = stream.finish(true);
        return;
      }

      // The first frame publishes during a pause, so a paused seek or open shows a picture.
      let mut sample = clock.snapshot();
      while (sample.hold || (!sample.playing && published_any_this_spawn))
        && !stop.load(Ordering::Acquire)
      {
        let current_t = frame_ms_at(frame_index);
        let clock_ms = sample.estimate_ms(Instant::now());
        if !sample.hold
          && (needs_restart(clock_ms, current_t, period_ms)
            || paused_seek(clock_ms, current_t, period_ms))
        {
          let _ = stream.finish(true);
          continue 'outer;
        }
        sample = clock.wait_snapshot(IDLE_WAIT);
      }
      if stop.load(Ordering::Acquire) {
        let _ = stream.finish(true);
        return;
      }

      let frame_ms = frame_ms_at(frame_index);
      let clock_ms = sample.estimate_ms(Instant::now());
      if needs_restart(clock_ms, frame_ms, period_ms) {
        let _ = stream.finish(true);
        continue 'outer;
      }

      let free = match buffers.iter_mut().position(|b| Arc::get_mut(b).is_some()) {
        Some(index) => index,
        None => {
          buffers.push(vec![0u8; frame_bytes].into());
          buffers.len() - 1
        }
      };
      let buf = Arc::get_mut(&mut buffers[free]).expect("no reader holds a free buffer");
      match stream.read_frame(buf) {
        ReadFrame::Frame => {
          frame_index = frame_index.saturating_add(1);
        }
        ReadFrame::Eof => {
          let exit = stream.finish(false);
          if stop.load(Ordering::Acquire) {
            return;
          }
          match exit {
            StreamExit::Clean => {
              // After the end of the file only a jump back has frames to show.
              while !stop.load(Ordering::Acquire) {
                let s = clock.wait_snapshot(IDLE_WAIT);
                if !s.hold && clock_went_back(s.estimate_ms(Instant::now()), frame_ms, period_ms) {
                  continue 'outer;
                }
              }
              return;
            }
            StreamExit::Failed(detail) => {
              status.set_failed(VideoFailure::DecoderStopped(detail));
              return;
            }
          }
        }
        ReadFrame::Error(err) => {
          let exit = stream.finish(true);
          if !stop.load(Ordering::Acquire) {
            let detail = match exit {
              StreamExit::Failed(msg) => msg,
              StreamExit::Clean => err,
            };
            status.set_failed(VideoFailure::DecoderStopped(detail));
          }
          return;
        }
      }

      let publish = loop {
        if stop.load(Ordering::Acquire) {
          let _ = stream.finish(true);
          return;
        }
        let s = clock.snapshot();
        if s.hold {
          clock.wait_snapshot(IDLE_WAIT);
          continue;
        }
        let now_ms = s.estimate_ms(Instant::now());
        let seeked =
          !s.playing && published_any_this_spawn && paused_seek(now_ms, frame_ms, period_ms);
        if seeked || needs_restart(now_ms, frame_ms, period_ms) {
          let _ = stream.finish(true);
          continue 'outer;
        }
        if !s.playing && !published_any_this_spawn {
          break true;
        }
        if !s.playing {
          clock.wait_snapshot(IDLE_WAIT);
          continue;
        }
        match frame_action(now_ms, frame_ms, period_ms) {
          FrameAction::Drop => break false,
          FrameAction::Wait(dur) => thread::sleep(dur.min(WAIT_SLICE)),
          FrameAction::Publish => break true,
        }
      };
      if publish {
        seq = seq.wrapping_add(1);
        published_any_this_spawn = true;
        slot.publish(Arc::new(VideoFrame {
          seq,
          stamp,
          width,
          height,
          rgba: Arc::clone(&buffers[free]),
        }));
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::video::ClockSample;

  #[test]
  fn ffmpeg_args_match_expected_pipeline_and_format_start_time() {
    let args = ffmpeg_args(Path::new("/tmp/video.mp4"), 12_345, 25, 426, 240, false);
    let strings: Vec<String> = args
      .iter()
      .map(|a| a.to_string_lossy().into_owned())
      .collect();
    assert_eq!(strings[0], "-nostdin");
    assert!(strings.windows(2).any(|w| w == ["-ss", "12.345"]));
    assert!(strings.windows(2).any(|w| w == ["-i", "/tmp/video.mp4"]));
    assert!(strings
      .windows(2)
      .any(|w| w == ["-vf", "fps=25,scale=426:240:flags=bilinear"]));
    assert!(strings.windows(2).any(|w| w == ["-pix_fmt", "rgba"]));
    assert!(strings.windows(2).any(|w| w == ["-f", "rawvideo"]));
    assert_eq!(strings.last().map(String::as_str), Some("pipe:1"));
  }

  #[test]
  fn an_unknown_source_size_keeps_the_aspect_inside_a_frame_of_the_same_size() {
    let args = ffmpeg_args(Path::new("v.mp4"), 0, 25, 426, 240, true);
    let vf = args[args.iter().position(|a| a == "-vf").unwrap() + 1]
      .to_string_lossy()
      .into_owned();
    assert_eq!(
      vf,
      "fps=25,scale=426:240:flags=bilinear:force_original_aspect_ratio=decrease,\
       pad=426:240:(ow-iw)/2:(oh-ih)/2:black"
    );
  }

  #[test]
  fn a_configured_ffmpeg_is_tried_before_the_one_on_path() {
    let json = serde_json::to_string(&["--ffmpeg-location=/opt/custom-ffmpeg"]).unwrap();
    assert_eq!(
      ffmpeg_candidates_with(Some(OsStr::new(&json))),
      [PathBuf::from("/opt/custom-ffmpeg"), PathBuf::from("ffmpeg")]
    );
    assert_eq!(ffmpeg_candidates_with(None), [PathBuf::from("ffmpeg")]);
  }

  #[test]
  fn a_missing_configured_ffmpeg_falls_back_to_the_next_binary() {
    let binaries = [PathBuf::from("missing"), PathBuf::from("ffmpeg")];
    let found = spawn_first_found(&binaries, |binary| {
      if binary == Path::new("missing") {
        Err(io::Error::from(ErrorKind::NotFound))
      } else {
        Ok(binary.to_path_buf())
      }
    });
    assert_eq!(found.unwrap(), (1, PathBuf::from("ffmpeg")));

    let none = spawn_first_found(&binaries, |_| -> io::Result<()> {
      Err(io::Error::from(ErrorKind::NotFound))
    });
    assert_eq!(none.unwrap_err().kind(), ErrorKind::NotFound);

    let denied = spawn_first_found(&binaries, |_| -> io::Result<()> {
      Err(io::Error::from(ErrorKind::PermissionDenied))
    });
    assert_eq!(denied.unwrap_err().kind(), ErrorKind::PermissionDenied);
  }

  #[test]
  fn resolve_ffmpeg_location_handles_file_and_directory_paths() {
    let expected_bin = if cfg!(windows) {
      "ffmpeg.exe"
    } else {
      "ffmpeg"
    };
    assert_eq!(
      resolve_ffmpeg_location(Path::new("/opt/ffmpeg/bin"), true),
      Path::new("/opt/ffmpeg/bin").join(expected_bin)
    );
    assert_eq!(
      resolve_ffmpeg_location(Path::new("/opt/ffmpeg/bin/my-ffmpeg"), false),
      PathBuf::from("/opt/ffmpeg/bin/my-ffmpeg")
    );
  }

  #[test]
  fn resolve_ffmpeg_binary_parses_json_ytdlp_args_both_forms_and_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    let expected_bin = if cfg!(windows) {
      "ffmpeg.exe"
    } else {
      "ffmpeg"
    };
    let file_path = dir.path().join("custom-ffmpeg");
    std::fs::write(&file_path, b"").unwrap();

    let sep_json = serde_json::to_string(&vec![
      "--ffmpeg-location".to_string(),
      dir.path().to_string_lossy().into_owned(),
    ])
    .unwrap();
    assert_eq!(
      resolve_ffmpeg_binary_with(Some(OsStr::new(&sep_json))),
      dir.path().join(expected_bin)
    );

    let eq_json = serde_json::to_string(&vec![format!(
      "--ffmpeg-location={}",
      file_path.to_string_lossy()
    )])
    .unwrap();
    assert_eq!(
      resolve_ffmpeg_binary_with(Some(OsStr::new(&eq_json))),
      file_path
    );

    assert_eq!(resolve_ffmpeg_binary_with(None), PathBuf::from("ffmpeg"));
    assert_eq!(
      resolve_ffmpeg_binary_with(Some(OsStr::new("not-json"))),
      PathBuf::from("ffmpeg")
    );
  }

  struct ScriptedStream {
    remaining: usize,
    fill_byte: u8,
    exit_error: Option<String>,
    reaped: Arc<AtomicBool>,
  }

  impl FrameStream for ScriptedStream {
    fn read_frame(&mut self, buf: &mut [u8]) -> ReadFrame {
      if self.remaining == 0 {
        return ReadFrame::Eof;
      }
      self.remaining -= 1;
      buf.fill(self.fill_byte);
      ReadFrame::Frame
    }

    fn finish(self, kill: bool) -> StreamExit {
      self.reaped.store(true, Ordering::SeqCst);
      if kill {
        StreamExit::Clean
      } else if let Some(msg) = self.exit_error {
        StreamExit::Failed(msg)
      } else {
        StreamExit::Clean
      }
    }
  }

  struct ScriptedFactory {
    spawns: Arc<Mutex<Vec<u64>>>,
    frames_per_spawn: usize,
    exit_error: Option<String>,
    reaped: Arc<AtomicBool>,
  }

  impl StreamFactory for ScriptedFactory {
    type Stream = ScriptedStream;

    fn spawn(&mut self, start_ms: u64) -> Result<Self::Stream, VideoFailure> {
      let mut spawns = self.spawns.lock().unwrap();
      spawns.push(start_ms);
      let fill_byte = spawns.len() as u8;
      Ok(ScriptedStream {
        remaining: self.frames_per_spawn,
        fill_byte,
        exit_error: self.exit_error.clone(),
        reaped: Arc::clone(&self.reaped),
      })
    }
  }

  #[test]
  fn after_a_clean_eof_only_a_jump_back_starts_ffmpeg_again() {
    let start = Instant::now();
    let clock = Arc::new(VideoClock::new(ClockSample {
      pos_ms: 5_000,
      at: start,
      playing: true,
      hold: false,
    }));
    let slot = Arc::new(FrameSlot::default());
    let status = Arc::new(VideoWorkerStatus::default());
    let stop = Arc::new(AtomicBool::new(false));
    let spawns = Arc::new(Mutex::new(Vec::new()));
    let reaped = Arc::new(AtomicBool::new(false));

    let mut factory = ScriptedFactory {
      spawns: Arc::clone(&spawns),
      frames_per_spawn: 2,
      exit_error: None,
      reaped: Arc::clone(&reaped),
    };

    let c = Arc::clone(&clock);
    let s = Arc::clone(&slot);
    let st = Arc::clone(&status);
    let sp = Arc::clone(&stop);
    let handle = thread::spawn(move || {
      run_worker_loop(&mut factory, 2, 2, 25, &c, &s, &st, &sp);
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while slot.latest().is_none() && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }
    let first = slot.latest().expect("initial frame published");
    assert_eq!(first.stamp, 1);

    let deadline = Instant::now() + Duration::from_secs(2);
    while !reaped.load(Ordering::SeqCst) && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }
    assert!(reaped.load(Ordering::SeqCst), "the stream reached its end");

    clock.update(ClockSample {
      pos_ms: 10_000,
      at: Instant::now(),
      playing: true,
      hold: false,
    });
    thread::sleep(Duration::from_millis(150));
    assert_eq!(spawns.lock().unwrap().len(), 1);

    clock.update(ClockSample {
      pos_ms: 0,
      at: Instant::now(),
      playing: true,
      hold: false,
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while slot.latest().is_none_or(|f| f.stamp < 2) && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(slot.latest().expect("frame after the repeat").stamp, 2);

    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    assert!(status.take_failure().is_none());
    assert!(reaped.load(Ordering::SeqCst));
    let spawns = spawns.lock().unwrap();
    assert_eq!(spawns.len(), 2);
    assert!(spawns[0] >= 5_000 && spawns[1] < 500, "{spawns:?}");
  }

  #[test]
  fn worker_reports_decoder_failure_on_non_zero_exit() {
    let clock = VideoClock::new(ClockSample {
      pos_ms: 0,
      at: Instant::now(),
      playing: true,
      hold: false,
    });
    let slot = FrameSlot::default();
    let status = VideoWorkerStatus::default();
    let stop = AtomicBool::new(false);
    let mut factory = ScriptedFactory {
      spawns: Arc::new(Mutex::new(Vec::new())),
      frames_per_spawn: 0,
      exit_error: Some("invalid data found".to_string()),
      reaped: Arc::new(AtomicBool::new(false)),
    };

    run_worker_loop(&mut factory, 2, 2, 25, &clock, &slot, &status, &stop);
    assert_eq!(
      status.take_failure(),
      Some(VideoFailure::DecoderStopped(
        "invalid data found".to_string()
      ))
    );
  }

  #[test]
  fn worker_pauses_and_holds_without_restarting() {
    let clock = Arc::new(VideoClock::new(ClockSample {
      pos_ms: 0,
      at: Instant::now(),
      playing: false,
      hold: false,
    }));
    let slot = Arc::new(FrameSlot::default());
    let status = Arc::new(VideoWorkerStatus::default());
    let stop = Arc::new(AtomicBool::new(false));
    let spawns = Arc::new(Mutex::new(Vec::new()));
    let reaped = Arc::new(AtomicBool::new(false));
    let mut factory = ScriptedFactory {
      spawns: Arc::clone(&spawns),
      frames_per_spawn: 10,
      exit_error: None,
      reaped: Arc::clone(&reaped),
    };

    let c = Arc::clone(&clock);
    let s = Arc::clone(&slot);
    let st = Arc::clone(&status);
    let sp = Arc::clone(&stop);
    let handle = thread::spawn(move || {
      run_worker_loop(&mut factory, 2, 2, 25, &c, &s, &st, &sp);
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while slot.latest().is_none() && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }
    let first_seq = slot.latest().unwrap().seq;
    thread::sleep(Duration::from_millis(50));
    assert_eq!(slot.latest().unwrap().seq, first_seq);
    assert_eq!(spawns.lock().unwrap().len(), 1);

    clock.update(ClockSample {
      pos_ms: 0,
      at: Instant::now(),
      playing: true,
      hold: true,
    });
    thread::sleep(Duration::from_millis(50));
    assert_eq!(slot.latest().unwrap().seq, first_seq);

    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    assert!(reaped.load(Ordering::SeqCst));
  }

  #[test]
  fn a_paused_seek_inside_the_drift_window_shows_the_new_position() {
    let paused_at = |pos_ms| ClockSample {
      pos_ms,
      at: Instant::now(),
      playing: false,
      hold: false,
    };
    let clock = Arc::new(VideoClock::new(paused_at(10_000)));
    let slot = Arc::new(FrameSlot::default());
    let status = Arc::new(VideoWorkerStatus::default());
    let stop = Arc::new(AtomicBool::new(false));
    let spawns = Arc::new(Mutex::new(Vec::new()));
    let mut factory = ScriptedFactory {
      spawns: Arc::clone(&spawns),
      frames_per_spawn: 10,
      exit_error: None,
      reaped: Arc::new(AtomicBool::new(false)),
    };

    let c = Arc::clone(&clock);
    let s = Arc::clone(&slot);
    let st = Arc::clone(&status);
    let sp = Arc::clone(&stop);
    let handle = thread::spawn(move || {
      run_worker_loop(&mut factory, 2, 2, 25, &c, &s, &st, &sp);
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while slot.latest().is_none() && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }
    let first_seq = slot.latest().unwrap().seq;
    clock.update(paused_at(11_000));
    while slot.latest().unwrap().seq == first_seq && Instant::now() < deadline {
      thread::sleep(Duration::from_millis(5));
    }

    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    assert_eq!(*spawns.lock().unwrap(), vec![10_000, 11_000]);
    assert!(slot.latest().unwrap().seq > first_seq);
  }

  #[test]
  fn a_one_fps_stream_does_not_restart_while_paused_or_playing() {
    for playing in [false, true] {
      let clock = Arc::new(VideoClock::new(ClockSample {
        pos_ms: 0,
        at: Instant::now(),
        playing,
        hold: false,
      }));
      let slot = Arc::new(FrameSlot::default());
      let status = Arc::new(VideoWorkerStatus::default());
      let stop = Arc::new(AtomicBool::new(false));
      let spawns = Arc::new(Mutex::new(Vec::new()));
      let mut factory = ScriptedFactory {
        spawns: Arc::clone(&spawns),
        frames_per_spawn: 10,
        exit_error: None,
        reaped: Arc::new(AtomicBool::new(false)),
      };
      let (c, s, st, sp) = (
        Arc::clone(&clock),
        Arc::clone(&slot),
        Arc::clone(&status),
        Arc::clone(&stop),
      );
      let handle = thread::spawn(move || {
        run_worker_loop(&mut factory, 2, 2, 1, &c, &s, &st, &sp);
      });
      let deadline = Instant::now() + Duration::from_secs(2);
      while slot.latest().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
      }
      thread::sleep(Duration::from_millis(150));
      stop.store(true, Ordering::Release);
      handle.join().unwrap();
      assert_eq!(spawns.lock().unwrap().len(), 1, "playing: {playing}");
    }
  }

  #[test]
  fn spawn_with_missing_binary_records_ffmpeg_missing_and_joins_cleanly() {
    let tmp = tempfile::NamedTempFile::with_suffix(".mp4").unwrap();
    let path = tmp.path().to_path_buf();
    let file = Arc::new(tmp.into_temp_path());
    let status = Arc::new(VideoWorkerStatus::default());
    let mut decoder = VideoDecoder::spawn_with_binaries(
      Some(vec![PathBuf::from(
        "spotatui-nonexistent-ffmpeg-binary-xyz",
      )]),
      DecoderConfig {
        file: Arc::clone(&file),
        width: 2,
        height: 2,
        fps: 25,
        keep_aspect: false,
        clock: Arc::new(VideoClock::new(ClockSample {
          pos_ms: 0,
          at: Instant::now(),
          playing: true,
          hold: false,
        })),
        slot: Arc::new(FrameSlot::default()),
        status: Arc::clone(&status),
      },
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut failure = None;
    while failure.is_none() && Instant::now() < deadline {
      failure = status.take_failure();
      if failure.is_none() {
        thread::sleep(Duration::from_millis(5));
      }
    }
    assert_eq!(failure, Some(VideoFailure::FfmpegMissing));
    decoder.stop_and_join(Duration::from_secs(1));
    drop(file);
    assert!(!path.exists(), "tempfile unlinked after worker exit");
  }
}
