//! YouTube media source (YouTube Music search, the external `yt-dlp` binary for audio).
//!
//! Deliberately the thinnest possible wrapper: no YouTube crates, no API keys —
//! [`YouTubeSource`] shells out to `yt-dlp`, which owns the extraction
//! treadmill (PO tokens, signature ciphers, throttling). Search asks YouTube
//! Music for song rows first (`music.rs`) and falls back to
//! `--flat-playlist --dump-json ytsearchN:`; playback downloads the AAC/M4A
//! audio-only format (itag 140, decodable by rodio's default `mp4` feature) to
//! a tempfile and plays it through the shared [`LocalPlayer`] — the same
//! download-then-play model as the Subsonic source.
//!
//! This source is **unofficial-fragile by design** (see plan-multi-source.md):
//! when YouTube hardens extraction, updating the `yt-dlp` binary is the fix,
//! not a spotatui release.
//!
//! ## URIs
//!
//! `youtube:<video-id>` — the suffix is the 11-character video id. Ids are
//! charset-validated before being passed to `yt-dlp` (defense against argument
//! injection; they are embedded in a full watch URL, never passed bare).

use std::borrow::Cow;
use std::ffi::OsString;
use std::fmt;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::core::i18n::status_infra::{self, InfraStatusStrings};
use crate::core::playlist_sync::SyncTrack;
use crate::core::plugin_api::{SearchResults, TrackInfo};
use crate::core::source::Searcher;
use crate::infra::audio::LocalPlayer;
use crate::infra::queue::ResumePoint;

pub mod dispatch;
mod music;
pub mod playlists;
mod types;
#[cfg(feature = "youtube-video")]
pub(crate) mod video;

use music::{MusicSearch, MusicTrack};
use types::YtVideo;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const YOUTUBE_PREFIX: &str = "youtube:";

/// The `yt-dlp` binary to invoke when the user has not configured
/// `behavior.ytdlp_path` — resolved through `$PATH`.
const DEFAULT_YTDLP: &str = "yt-dlp";
pub(crate) const YTDLP_ARGS_ENV: &str = "SPOTATUI_YTDLP_ARGS";

/// Result page size of the yt-dlp fallback search. Each flat-search page is one
/// remote request for yt-dlp, so this is also the dominant term in its latency (~3-6 s).
const SEARCH_LIMIT: usize = 20;

/// Audio format selector: itag 140 (AAC/M4A ~128 kbps) first — the format the
/// bundled symphonia decoder is known to handle — then any m4a, then whatever
/// audio exists (a webm/opus fallback will fail to decode, but a clear decode
/// error beats no audio at all when 140 disappears someday).
const FORMAT_SELECTOR: &str = "140/bestaudio[ext=m4a]/bestaudio";

/// Extractor override for the download retry: YouTube's GVS PO-token
/// enforcement 403s music-label content on the default player clients, while
/// the embedded players still serve tokenless media URLs for any embeddable
/// video — which label uploads are. Tried after an extraction or download
/// error where changing clients may help. A non-embeddable gated video
/// stays undownloadable without a real PO-token provider.
const EMBEDDED_PLAYER_CLIENTS: &str = "youtube:player_client=web_embedded,tv_embedded";

/// What the download prints on stdout once yt-dlp has the video's page: the
/// fields [`YtVideo`] reads, as one JSON object. The download already resolves
/// the page, so a video started from a bare URI (#716) gets its title,
/// channel and duration with no second request. `--print` alone would skip
/// the download (it implies `--simulate`), hence `--no-simulate` next to it.
const METADATA_TEMPLATE: &str = "%(.{id,title,channel,uploader,duration,view_count,thumbnail})j";

/// Printed before match filters run, so exit 101 can be tied to a live video.
const LIVE_STATUS_TEMPLATE: &str = "pre_process:spotatui-is-live:%(is_live)j";

/// Cap on a search invocation. yt-dlp searches normally return in a few
/// seconds; a hung process must not wedge the IoEvent pump forever.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(45);

/// Cap on a download invocation (a ~4 MiB audio file, but allow slow links).
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// Keeps a windowed build (the GUI, the desktop app) from opening a console for yt-dlp.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// YouTubePlaybackState
// ---------------------------------------------------------------------------

/// The active YouTube playback session — same decoupled shape as the Subsonic
/// one: it owns the live [`LocalPlayer`], the queue of searched videos with
/// the current index, and the downloaded tempfile for the playing track. It
/// never writes Spotify/librespot fields; the playbar reads progress/pause
/// live from `player`.
pub struct YouTubePlaybackState {
  pub player: Arc<LocalPlayer>,
  /// Source handle, reused to download each track on Next/advance.
  pub source: Arc<YouTubeSource>,
  /// The queued videos (with search metadata) in order.
  pub tracks: Vec<TrackInfo>,
  /// Index into [`tracks`](Self::tracks) of the currently playing video.
  pub index: usize,
  /// Auto-advance guard — set while a track change is downloading/decoding so
  /// the runner tick does not mistake the empty sink for end-of-track. The
  /// yt-dlp download window is even longer than Subsonic's, so this guard is
  /// load-bearing.
  pub advancing: bool,
  /// The downloaded audio for the current track, kept alive while it plays.
  pub tempfile: tempfile::NamedTempFile,
  /// Backup of the pre-shuffle track order while shuffle is on (`None` in natural
  /// order). Set by [`set_shuffle(true)`](Self::set_shuffle); restored exactly by
  /// `set_shuffle(false)`.
  pub shuffle_backup: Option<crate::infra::queue::ShuffleBackup>,
  /// A seek and pause to apply when the next track is staged (device
  /// recovery, the native queue's resume).
  pub resume_at: Option<ResumePoint>,
  /// Stamp of the download in flight; a finished download with another stamp is dropped.
  pub fetch_id: u64,
  /// The download task in flight, until its stage starts; aborted when the
  /// session is replaced or restamped.
  pub fetch: Option<tokio::task::AbortHandle>,
  /// The row a track change downloads. `index` moves to it when its file is staged.
  pub pending_index: Option<usize>,
  /// How a claimed track change starts, from its claim until its commit.
  pub staging: Option<ResumePoint>,
  /// A device recovery's replay found a change in flight and left it to the commit.
  pub replay_waits: bool,
}

impl Drop for YouTubePlaybackState {
  fn drop(&mut self) {
    if let Some(fetch) = self.fetch.take() {
      fetch.abort();
    }
  }
}

static FETCH_SEQ: AtomicU64 = AtomicU64::new(0);

/// A fresh stamp for a YouTube download.
pub(crate) fn next_fetch_id() -> u64 {
  FETCH_SEQ.fetch_add(1, Ordering::Relaxed)
}

impl YouTubePlaybackState {
  /// No track change waits for its download: `tempfile` holds the track at `index`.
  pub(crate) fn file_is_current(&self) -> bool {
    self.pending_index.is_none()
  }

  /// Cancel the track change in flight: a download that ends later is stale,
  /// and a stage already started cannot reach the sink or resume it. Returns
  /// the row the change downloaded.
  pub(crate) fn cancel_fetch(&mut self) -> Option<usize> {
    if let Some(fetch) = self.fetch.take() {
      fetch.abort();
    }
    self.fetch_id = next_fetch_id();
    let pending = self.pending_index.take();
    // Only a change stages; a replay in flight keeps its stage. The change keeps
    // its restore point for a restart, and a later press writes it. A claimed
    // stage keeps `staging` and a silent sink, so a press leaves the sink alone
    // whether or not the stage cleared it.
    if pending.is_some() {
      self.player.begin_stage();
      self.resume_at = Some(self.resume_at.or(self.staging).unwrap_or_default());
      if self.staging.is_some() {
        self.player.pause();
      }
    }
    self.replay_waits = false;
    pending
  }

  /// Paused as the user sees it: how the next restore or track change starts
  /// when one waits, not a sink that a stage, a queue or a reopen paused.
  pub(crate) fn is_paused(&self) -> bool {
    self
      .resume_at
      .or(self.staging)
      .map_or_else(|| self.player.is_paused(), |point| point.paused)
  }

  /// Pause or resume. A press during a track change also decides how the new
  /// track starts, and while its stage runs that is all it changes.
  pub(crate) fn set_paused(&mut self, paused: bool) {
    if let Some(point) = self.resume_at.as_mut() {
      point.paused = paused;
    } else if self.fetch.is_some() {
      self.resume_at = Some(ResumePoint {
        position_ms: 0,
        paused,
      });
    }
    if let Some(point) = self.staging.as_mut() {
      point.paused = paused;
      return;
    }
    if paused {
      self.player.pause();
    } else {
      self.player.resume();
    }
  }

  /// Where a restore starts: the row a change downloads at its restore point,
  /// else the playing row at a replay's waiting restore point or the live
  /// position.
  pub(crate) fn restore_point(&self) -> (usize, ResumePoint) {
    match self.pending_index {
      Some(row) => (row, self.resume_at.or(self.staging).unwrap_or_default()),
      None => (
        self.index,
        self.resume_at.unwrap_or_else(|| ResumePoint {
          position_ms: self.player.position().as_millis() as u64,
          paused: self.player.is_paused(),
        }),
      ),
    }
  }

  /// The currently playing video, if `index` is in range.
  #[cfg(feature = "tui")]
  pub fn current(&self) -> Option<&TrackInfo> {
    self.tracks.get(self.index)
  }

  /// Turn in-place shuffle on or off — see
  /// [`toggle_shuffle`](crate::infra::queue::toggle_shuffle) for the shared
  /// semantics (current track stays playing at the front; un-shuffle restores
  /// order + index; idempotent).
  pub fn set_shuffle(&mut self, on: bool) {
    // The row a change downloads moves with the reorder.
    let pending = self.pending_index;
    let mut rows: Vec<(TrackInfo, bool)> = std::mem::take(&mut self.tracks)
      .into_iter()
      .enumerate()
      .map(|(i, track)| (track, Some(i) == pending))
      .collect();
    crate::infra::queue::toggle_shuffle(&mut rows, &mut self.index, &mut self.shuffle_backup, on);
    if pending.is_some() {
      self.pending_index = rows.iter().position(|(_, is_pending)| *is_pending);
    }
    self.tracks = rows.into_iter().map(|(track, _)| track).collect();
  }
}

// ---------------------------------------------------------------------------
// URI helpers
// ---------------------------------------------------------------------------

/// Whether a URI is owned by the YouTube source.
pub fn is_youtube_uri(uri: &str) -> bool {
  uri.starts_with(YOUTUBE_PREFIX)
}

/// Strip the `youtube:` prefix and return the video id, validating its
/// charset. The validation is load-bearing: the id is interpolated into a
/// `yt-dlp` argument, so a crafted "id" must not be able to smuggle flags or
/// URL structure.
pub fn video_id_from_uri(uri: &str) -> Result<&str> {
  let id = uri
    .strip_prefix(YOUTUBE_PREFIX)
    .ok_or_else(|| anyhow!("Not a YouTube URI: {}", uri))?;
  if !is_valid_video_id(id) {
    bail!("Invalid YouTube video id: {id:?}");
  }
  Ok(id)
}

pub(super) fn is_valid_video_id(id: &str) -> bool {
  !id.is_empty()
    && id
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Build the `youtube:` URI for a video id.
pub fn uri_for_video_id(id: &str) -> String {
  format!("{YOUTUBE_PREFIX}{id}")
}

// ---------------------------------------------------------------------------
// YouTubeSource
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(super) enum YtdlpError {
  InvalidArgs,
  ConflictingBreakFilter,
  LiveStream,
  NoAudioFile,
  WithConfigHint(String),
}

impl YtdlpError {
  fn message(&self, strings: &InfraStatusStrings) -> String {
    match self {
      Self::InvalidArgs => strings.youtube_invalid_ytdlp_args.to_string(),
      Self::ConflictingBreakFilter => strings.youtube_conflicting_break_filter.to_string(),
      Self::LiveStream => strings.youtube_no_live.to_string(),
      Self::NoAudioFile => strings.youtube_no_audio_file.to_string(),
      Self::WithConfigHint(error) => strings.youtube_config_ignored(error),
    }
  }
}

impl fmt::Display for YtdlpError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.message(&status_infra::EN))
  }
}

impl std::error::Error for YtdlpError {}

pub(super) fn error_detail(strings: &InfraStatusStrings, error: &anyhow::Error) -> String {
  ytdlp_error_detail(strings, error).unwrap_or_else(|| error.to_string())
}

/// The localized message for a yt-dlp failure, or `None` for any other error.
pub(super) fn ytdlp_error_detail(
  strings: &InfraStatusStrings,
  error: &anyhow::Error,
) -> Option<String> {
  error
    .downcast_ref::<YtdlpError>()
    .map(|error| error.message(strings))
}

enum YtdlpRequest {
  Search,
  Download,
}

/// Client for YouTube: YouTube Music for search, an external `yt-dlp` binary for the rest.
pub struct YouTubeSource {
  /// Path or name of the `yt-dlp` binary (name is resolved via `$PATH`).
  ytdlp: String,
  extra_args: Option<OsString>,
  music: Arc<MusicSearch>,
}

impl YouTubeSource {
  /// `ytdlp_path` is the user's `behavior.ytdlp_path` override, if any.
  pub fn new(ytdlp_path: Option<String>) -> Self {
    YouTubeSource {
      ytdlp: ytdlp_path.unwrap_or_else(|| DEFAULT_YTDLP.to_string()),
      extra_args: std::env::var_os(YTDLP_ARGS_ENV),
      music: MusicSearch::shared(),
    }
  }

  /// Song rows from YouTube Music, or yt-dlp's video rows when that search fails.
  async fn search_tracks(&self, query: &str) -> Result<Vec<TrackInfo>> {
    Ok(self.search_tracks_with_origin(query).await?.0)
  }

  /// The rows of `search_tracks`, and true when YouTube Music gave them.
  async fn search_tracks_with_origin(&self, query: &str) -> Result<(Vec<TrackInfo>, bool)> {
    match self.music.search_songs(query).await {
      Ok(songs) => return Ok((songs.into_iter().map(song_to_track_info).collect(), true)),
      // yt-dlp from the same address only adds load.
      Err(error) if error.is::<music::RateLimited>() => return Err(error),
      Err(error) => log::info!("YouTube Music search failed, searching with yt-dlp: {error:#}"),
    }
    let videos = self.search_videos(query).await?;
    Ok((videos.iter().map(video_to_track_info).collect(), false))
  }

  /// Video rows from YouTube Music: each one plays with its own audio.
  async fn search_video_rows(&self, query: &str) -> Result<Vec<TrackInfo>> {
    let videos = self.music.search_videos(query).await?;
    Ok(videos.into_iter().map(song_to_track_info).collect())
  }

  /// Search YouTube by keywords, returning up to [`SEARCH_LIMIT`] videos.
  ///
  /// Flat extraction (`--flat-playlist`) returns one JSON object per line
  /// without resolving each video page, keeping the search to one remote
  /// round-trip.
  pub async fn search_videos(&self, query: &str) -> Result<Vec<YtVideo>> {
    let stdout = self
      .run(
        &[
          "--flat-playlist",
          "--dump-json",
          "--no-warnings",
          &format!("ytsearch{SEARCH_LIMIT}:{query}"),
        ],
        SEARCH_TIMEOUT,
      )
      .await?;

    // One JSON object per line; skip lines that fail to parse rather than
    // failing the whole search (yt-dlp occasionally interleaves notices).
    Ok(
      stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<YtVideo>(line).ok())
        .filter(|v| !v.id.is_empty())
        .collect(),
    )
  }

  /// Recordings from search that can be used as sync candidates.
  pub(crate) async fn sync_search(&self, query: &str) -> Result<Vec<SyncTrack>> {
    Ok(
      self
        .search_tracks(query)
        .await?
        .into_iter()
        .filter(|track| track.is_playable)
        .map(track_info_to_sync_track)
        .collect(),
    )
  }

  /// Download a video's audio (itag 140 AAC/M4A preferred) to `dest`, and
  /// return the video's metadata when yt-dlp printed it (see
  /// [`METADATA_TEMPLATE`]); a download whose metadata cannot be read still
  /// succeeds, with `None`.
  ///
  /// When `ffmpeg` is on `$PATH`, yt-dlp remuxes the DASH fragments into a
  /// plain MP4 container ("FixupM4a"); without it the file stays fragmented,
  /// which the bundled decoder may reject — the dispatch surfaces an
  /// install-ffmpeg hint on decode failure for that case.
  pub async fn download_audio(&self, video_id: &str, dest: &Path) -> Result<Option<TrackInfo>> {
    // Belt-and-braces: the dispatch already validated the id, but this method
    // is also callable directly (tests, future callers).
    if !is_valid_video_id(video_id) {
      bail!("Invalid YouTube video id: {video_id:?}");
    }
    let dest = dest
      .to_str()
      .ok_or_else(|| anyhow!("Non-UTF-8 tempfile path"))?;
    let url = format!("https://www.youtube.com/watch?v={video_id}");

    let extra_args = self.configured_args()?;
    if has_configured_break_match_filters(&extra_args) {
      return Err(YtdlpError::ConflictingBreakFilter.into());
    }
    let stdout = run_with_embedded_fallback(DownloadKind::Audio, |embedded| {
      let extra_args = &extra_args;
      let args = download_args(dest, &url, embedded);
      async move {
        // `--no-part` writes into `dest` directly, so a failed attempt can
        // leave a fragment there. Start every attempt from an empty file, so
        // only the attempt that succeeds can supply the audio.
        discard_partial_download(dest).await?;
        let stdout = self
          .run_command(&args, extra_args, DOWNLOAD_TIMEOUT, YtdlpRequest::Download)
          .await?;
        // yt-dlp can exit successfully without writing the requested audio.
        if !is_nonempty_file(dest).await? {
          return Err(YtdlpError::NoAudioFile.into());
        }
        Ok(stdout)
      }
    })
    .await?;
    Ok(track_from_download_output(&stdout, video_id))
  }

  async fn run(&self, args: &[&str], timeout: Duration) -> Result<String> {
    self
      .run_command(
        args,
        &self.configured_args()?,
        timeout,
        YtdlpRequest::Search,
      )
      .await
  }

  fn configured_args(&self) -> Result<Vec<String>> {
    match &self.extra_args {
      Some(value) => parse_extra_args(value),
      None => Ok(Vec::new()),
    }
  }

  /// Run `yt-dlp`, capturing both pipes. Report the final error and its
  /// downloader diagnostic on a non-zero exit and kill on timeout.
  async fn run_command(
    &self,
    args: &[&str],
    extra_args: &[String],
    timeout: Duration,
    request: YtdlpRequest,
  ) -> Result<String> {
    let mut command = Command::new(&self.ytdlp);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
      // Gettext downloaders use LANGUAGE for English diagnostics even with
      // LC_ALL set. Unlike changing the locale, this preserves the encoding.
      .env("LANGUAGE", "en")
      .arg("--ignore-config")
      .args(extra_args)
      .arg("--no-download-archive")
      .args(args)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .kill_on_drop(true)
      .spawn()
      .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
          anyhow!(
            "`{}` not found — install yt-dlp (or set behavior.ytdlp_path)",
            self.ytdlp
          )
        } else {
          anyhow!("failed to spawn `{}`: {e}", self.ytdlp)
        }
      })?;
    // Keep one-file yt-dlp launcher children in a kill-on-close Job on Windows so
    // cancel/timeout tears down the full process tree, not only the launcher PID.
    #[cfg(windows)]
    let _job = job::Job::contain(&child);
    // On Unix the child leads its own process group, so the same applies to an
    // ffmpeg that yt-dlp starts.
    #[cfg(unix)]
    let _group = ProcessGroup::of(&child);

    // Read both pipes concurrently with wait(); reading stdout after wait()
    // would deadlock once the pipe buffer fills on large outputs.
    let mut stdout_pipe = child.stdout.take().context("yt-dlp stdout not piped")?;
    let mut stderr_pipe = child.stderr.take().context("yt-dlp stderr not piped")?;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (_, _, status) = tokio::time::timeout(timeout, async {
      tokio::try_join!(
        stdout_pipe.read_to_end(&mut stdout),
        stderr_pipe.read_to_end(&mut stderr),
        child.wait(),
      )
    })
    .await
    .map_err(|_| anyhow!("yt-dlp timed out after {}s", timeout.as_secs()))?
    .context("collecting yt-dlp output")?;

    let stdout = String::from_utf8_lossy(&stdout);
    // A legacy rejection flag or download limit can also exit 101. Confirm
    // the video's status before attributing the exit to !is_live. With
    // --break-per-input, yt-dlp treats the same rejection as a successful exit.
    if matches!(request, YtdlpRequest::Download)
      && matches!(status.code(), Some(0 | 101))
      && stdout.lines().any(|line| line == "spotatui-is-live:true")
    {
      return Err(YtdlpError::LiveStream.into());
    }
    if !status.success() {
      let (detail, retry_embedded) = ytdlp_exit_detail(&String::from_utf8_lossy(&stderr), &stdout);
      let detail = redact_diagnostic_urls(&detail);
      let error = anyhow::Error::new(YtdlpExitError {
        message: format!("yt-dlp failed ({status}): {detail}"),
        retry_embedded: status.code().is_some() && retry_embedded,
      });
      if status.code().is_some() {
        let hint = YtdlpError::WithConfigHint(error.to_string());
        return Err(error.context(hint));
      }
      return Err(error);
    }
    Ok(stdout.into_owned())
  }
}

/// The process group that a yt-dlp child leads; drop kills every process in it.
#[cfg(unix)]
struct ProcessGroup(libc::pid_t);

#[cfg(unix)]
impl ProcessGroup {
  fn of(child: &tokio::process::Child) -> Option<Self> {
    child
      .id()
      .and_then(|id| libc::pid_t::try_from(id).ok())
      .map(Self)
  }
}

#[cfg(unix)]
impl Drop for ProcessGroup {
  fn drop(&mut self) {
    // SAFETY: `kill` only sends a signal. A negative pid names the group the child leads.
    unsafe {
      libc::kill(-self.0, libc::SIGKILL);
    }
  }
}

#[cfg(windows)]
pub(crate) mod job {
  use std::ffi::c_void;
  use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
  use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
  };

  /// Windows Job object that terminates its assigned process tree on drop.
  pub struct Job(HANDLE);

  // SAFETY: a job handle is a kernel object handle, valid across threads.
  unsafe impl Send for Job {}
  unsafe impl Sync for Job {}

  impl Job {
    /// Contain a tokio child process in a kill-on-close Job object.
    pub fn contain(child: &tokio::process::Child) -> Option<Job> {
      Self::contain_raw_handle(child.raw_handle()?)
    }

    /// Contain any Win32 child process handle in a kill-on-close Job object.
    pub fn contain_raw_handle(process: *mut c_void) -> Option<Job> {
      if process.is_null() {
        return None;
      }
      // SAFETY: Win32 job calls on a fresh handle and our own child process handle.
      unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
          return None;
        }
        let job = Job(handle);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let limited = SetInformationJobObject(
          handle,
          JobObjectExtendedLimitInformation,
          std::ptr::from_ref(&info).cast(),
          std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) != 0;
        (limited && AssignProcessToJobObject(handle, process as HANDLE) != 0).then_some(job)
      }
    }

    /// Terminate every process currently assigned to this Job object.
    #[cfg(feature = "youtube-video")]
    pub fn terminate(&self) {
      // SAFETY: handle came from CreateJobObjectW and stays open until Drop.
      unsafe {
        TerminateJobObject(self.0, 1);
      }
    }
  }

  impl Drop for Job {
    fn drop(&mut self) {
      // SAFETY: handle came from CreateJobObjectW and is terminated and closed once.
      unsafe {
        TerminateJobObject(self.0, 1);
        CloseHandle(self.0);
      }
    }
  }
}

#[derive(Debug)]
struct YtdlpExitError {
  message: String,
  retry_embedded: bool,
}

impl std::fmt::Display for YtdlpExitError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(&self.message)
  }
}

impl std::error::Error for YtdlpExitError {}

fn ytdlp_exit_detail(stderr: &str, stdout: &str) -> (String, bool) {
  let stderr = strip_sgr(stderr);
  // Progress or debug lines can follow the final yt-dlp error.
  let mut lines = stderr.lines().rev();
  let Some(error) = lines.find_map(ytdlp_error_message) else {
    let detail = if stderr.trim().is_empty() {
      "no error output".to_string()
    } else {
      let mut tail: Vec<_> = stderr.lines().rev().take(3).collect();
      tail.reverse();
      tail.join(" | ")
    };
    return (detail, false);
  };
  let summary = format!("ERROR: {error}");
  let Some(downloader) = external_downloader_exit(error) else {
    return (summary, should_retry_embedded(error));
  };

  // External downloaders print their own diagnostics before yt-dlp's exit
  // summary. An earlier yt-dlp error belongs to a separate failure.
  let mut diagnostics = lines
    .take_while(|line| ytdlp_error_message(line).is_none())
    .map(str::trim)
    .filter(|line| {
      !line.is_empty()
        && !["WARNING:", "[debug]", "[download]", "[info]", "[youtube]"]
          .iter()
          .any(|prefix| line.starts_with(prefix))
    });
  let last_line = diagnostics.next();
  // aria2c normally logs to stdout, alongside yt-dlp's JSON metadata.
  let aria2c_stdout = strip_sgr(if downloader == "aria2c" { stdout } else { "" });
  let aria2c_lines = aria2c_stdout
    .lines()
    .rev()
    .flat_map(|line| line.rsplit('\r'))
    .map(str::trim);
  if let Some(record) = aria2c_error_record(aria2c_lines.clone()) {
    // Some responses (including 404) have no status= line. Once a complete
    // record is present, an older response cannot explain this failure.
    let retry = external_http_status(downloader, &record) == Some(403);
    return (format!("{record} | {summary}"), retry);
  }
  // Without a full record, use the last recognizable HTTP response or diagnostic.
  let response = last_line
    .into_iter()
    .chain(diagnostics)
    .chain(aria2c_lines.filter(|line| !line.starts_with('{')))
    .find_map(|line| external_http_status(downloader, line).map(|status| (line, status)));
  let diagnostic = response
    .map(|(line, _)| line.to_owned())
    .or_else(|| last_line.map(str::to_owned));
  let detail = match diagnostic {
    Some(diagnostic) => format!("{diagnostic} | {summary}"),
    None => summary,
  };
  (detail, response.is_some_and(|(_, status)| status == 403))
}

/// Keep the URL's host and path for diagnosis, without forwarding credentials
/// or signed query parameters from the downloader to status messages or logs.
fn redact_diagnostic_urls(detail: &str) -> String {
  let delimiter = |c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | '`');
  let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
  let mut redacted = String::with_capacity(detail.len());
  for span in detail.split_inclusive(delimiter) {
    let (mut token, suffix) = span.split_at(span.trim_end_matches(delimiter).len());
    while let Some((prefix, url)) = token.split_once("://") {
      let query_start = url.find('?').unwrap_or(url.len());
      let next_url = url.match_indices("://").find_map(|(index, _)| {
        let before_scheme = url[..index].trim_end_matches(scheme_char);
        let end = before_scheme.trim_end_matches(',').len();
        // A forwarded URL can start in the path. Inside a query, keep the
        // value redacted unless a comma introduces a separate diagnostic URL.
        (end < before_scheme.len() || end < query_start).then_some(end)
      });
      let (url, rest) = url.split_at(next_url.unwrap_or(url.len()));
      let url = &url[..query_start.min(url.len())];
      let (authority, path) = url.split_at(url.find(['/', '#']).unwrap_or(url.len()));
      let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
      redacted.push_str(prefix);
      redacted.push_str("://");
      redacted.push_str(host);
      redacted.push_str(path);
      token = rest;
    }
    redacted.push_str(token);
    redacted.push_str(suffix);
  }
  redacted
}

fn aria2c_error_record<'a>(newest_first: impl Iterator<Item = &'a str>) -> Option<String> {
  // The console logger prints a timestamp and level, then any exception stack
  // immediately after the header. A different kind of line breaks the record.
  let mut record = Vec::new();
  for line in newest_first {
    if line.as_bytes().first().is_some_and(u8::is_ascii_digit)
      && line.split_ascii_whitespace().nth(2) == Some("[ERROR]")
    {
      record.push(line);
      record.reverse();
      return Some(record.join(" | "));
    }
    if line.starts_with("Exception: [") || line.starts_with("-> [") {
      record.push(line);
    } else {
      record.clear();
    }
  }
  None
}

fn ytdlp_error_message(line: &str) -> Option<&str> {
  line.trim_start().strip_prefix("ERROR:").map(str::trim)
}

/// Remove SGR styling, including the inline color in aria2c's `[ERROR]` tag.
fn strip_sgr(text: &str) -> Cow<'_, str> {
  const CSI: &str = "\x1b[";
  let Some((prefix, tail)) = text.split_once(CSI) else {
    return Cow::Borrowed(text);
  };
  let mut plain = String::with_capacity(text.len());
  plain.push_str(prefix);
  for span in tail.split(CSI) {
    if let Some(uncolored) = span
      .trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, ';' | ':'))
      .strip_prefix('m')
    {
      plain.push_str(uncolored);
    } else {
      plain.push_str(CSI);
      plain.push_str(span);
    }
  }
  Cow::Owned(plain)
}

fn external_downloader_exit(error: &str) -> Option<&str> {
  let (downloader, code) = error.split_once(" exited with code ")?;
  code.parse::<i32>().ok()?;
  matches!(
    downloader,
    "aria2c" | "axel" | "curl" | "ffmpeg" | "httpie" | "wget"
  )
  .then_some(downloader)
}

fn external_http_status(downloader: &str, diagnostic: &str) -> Option<u16> {
  let diagnostic = diagnostic.to_ascii_lowercase();
  let response = match downloader {
    "wget" => diagnostic.rsplit_once("error ")?.1,
    "axel" => match diagnostic.strip_prefix("error ") {
      Some(error) => {
        let (status, _) = error.split_once(':')?;
        if status.len() != 3 {
          return None;
        }
        return status
          .parse()
          .ok()
          .filter(|status| (300..600).contains(status));
      }
      None => diagnostic
        .strip_prefix("http/")?
        .split_ascii_whitespace()
        .nth(1)?,
    },
    "curl" => diagnostic.strip_prefix("curl: (22) the requested url returned error: ")?,
    "aria2c" => {
      diagnostic
        .split_once("the response status is not successful. status=")?
        .1
    }
    "ffmpeg" => diagnostic.rsplit_once("http error ")?.1,
    "httpie" => diagnostic.strip_prefix("http ").or_else(|| {
      diagnostic
        .split_once(": warning: http ")
        .map(|(_, status)| status)
    })?,
    _ => return None,
  };
  response
    .split(|c: char| !c.is_ascii_digit())
    .next()?
    .parse()
    .ok()
}

fn should_retry_embedded(error: &str) -> bool {
  let error = error.to_ascii_lowercase();
  [
    "po token",
    "po-token",
    "http error 403",
    "403 forbidden",
    "requested format is not available",
    "the downloaded file is empty",
    "did not get any data blocks",
  ]
  .iter()
  .any(|marker| error.contains(marker))
    || error
      .strip_prefix("[youtube] ")
      .and_then(|error| error.split_once(": "))
      .is_some_and(|(_, detail)| detail.starts_with("no video formats found!"))
    || error.split_once("fragment ").is_some_and(|(_, detail)| {
      detail
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start()
        .starts_with("not found")
    })
}

enum DownloadKind {
  Audio,
  #[cfg(feature = "youtube-video")]
  Video,
}

/// Try the default clients first, then at most one retry through the embedded
/// players. Report a live rejection directly. Keep the primary error for
/// other double failures.
async fn run_with_embedded_fallback<T, F, Fut>(kind: DownloadKind, mut attempt: F) -> Result<T>
where
  F: FnMut(bool) -> Fut,
  Fut: std::future::Future<Output = Result<T>>,
{
  let primary = match attempt(false).await {
    Ok(out) => return Ok(out),
    Err(error) => error,
  };
  let retry = match kind {
    DownloadKind::Audio => {
      matches!(
        primary.downcast_ref::<YtdlpError>(),
        Some(YtdlpError::NoAudioFile)
      ) || primary
        .downcast_ref::<YtdlpExitError>()
        .is_some_and(|error| error.retry_embedded)
    }
    // Video shares a deadline across both attempts and owns cancellation.
    #[cfg(feature = "youtube-video")]
    DownloadKind::Video => true,
  };
  if !retry {
    return Err(primary);
  }
  match attempt(true).await {
    Ok(out) => Ok(out),
    Err(error) if matches!(error.downcast_ref(), Some(YtdlpError::LiveStream)) => Err(error),
    Err(fallback) => {
      log::info!("youtube: embedded-client download fallback also failed: {fallback:#}");
      Err(primary)
    }
  }
}

/// Empty `dest` before a download attempt. A missing file is fine: yt-dlp
/// creates it, and the size check after the download catches it otherwise.
async fn discard_partial_download(dest: &str) -> Result<()> {
  match tokio::fs::OpenOptions::new()
    .write(true)
    .truncate(true)
    .open(dest)
    .await
  {
    Ok(_) => Ok(()),
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(error) => Err(error.into()),
  }
}

/// Parse the JSON argument list of `SPOTATUI_YTDLP_ARGS`.
pub(crate) fn parse_extra_args(value: &std::ffi::OsStr) -> Result<Vec<String>> {
  let json = value.to_str().ok_or(YtdlpError::InvalidArgs)?;
  let args: Vec<String> = serde_json::from_str(json).map_err(|_| YtdlpError::InvalidArgs)?;
  if args.iter().any(|arg| arg == "--" || arg.contains('\0')) {
    return Err(YtdlpError::InvalidArgs.into());
  }
  Ok(args)
}

/// True when `path` is a file with content; a missing file is `false`.
async fn is_nonempty_file(path: &str) -> std::io::Result<bool> {
  match tokio::fs::metadata(path).await {
    Ok(metadata) => Ok(metadata.is_file() && metadata.len() > 0),
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
    Err(error) => Err(error),
  }
}

fn has_configured_break_match_filters(args: &[String]) -> bool {
  // yt-dlp also accepts unambiguous prefixes of long options.
  args.iter().any(|arg| arg.starts_with("--break-m"))
}

/// Arguments for one download attempt; the retry differs from the first try
/// only by the embedded-client extractor override.
fn download_args<'a>(dest: &'a str, url: &'a str, embedded_fallback: bool) -> Vec<&'a str> {
  let mut args: Vec<&str> = Vec::new();
  if embedded_fallback {
    args.extend_from_slice(&["--extractor-args", EMBEDDED_PLAYER_CLIENTS]);
  }
  args.extend_from_slice(&[
    "--no-simulate",
    "--print",
    METADATA_TEMPLATE,
    "--print",
    LIVE_STATUS_TEMPLATE,
    // A saved row or bare URI might have no live status. Let the extractor
    // check once it has the page and fail before starting an endless download.
    // Multiple breaking filters are alternatives, so reset any from extra args.
    "--no-break-match-filters",
    "--break-match-filters",
    "!is_live",
    "-f",
    FORMAT_SELECTOR,
    "--no-playlist",
    // The NamedTempFile already exists (0 bytes); overwrite it.
    "--force-overwrites",
    // Write straight to dest instead of a .part file next to it.
    "--no-part",
    "--no-warnings",
    "--no-progress",
    // --print implies --quiet, which silences the FFmpeg HTTP error we need.
    "--no-quiet",
    "-o",
    dest,
    url,
  ]);
  args
}

impl Searcher for YouTubeSource {
  async fn search(&self, query: &str) -> Result<SearchResults> {
    Ok(SearchResults {
      tracks: self.search_tracks(query).await?,
      albums: vec![],
      artists: vec![],
      playlists: vec![],
      shows: vec![],
    })
  }
}

// ---------------------------------------------------------------------------
// Domain type conversions
// ---------------------------------------------------------------------------

/// Map a search row onto the shared [`TrackInfo`] the track table, search
/// results and playbar already render.
///
/// - `uri` = `youtube:<video-id>`.
/// - `artists` (the subtitle column) = the channel name.
/// - `album` = a `"YouTube • 863M views"` style summary.
/// - `is_playable` = false for known live or upcoming streams.
/// - `duration_ms` = 0 for livestreams and rows with no known duration.
fn video_to_track_info(v: &YtVideo) -> TrackInfo {
  let channel = v
    .channel
    .as_deref()
    .or(v.uploader.as_deref())
    .unwrap_or_default()
    .trim()
    .to_string();
  let mut track = youtube_track_info(
    &v.id,
    v.title.trim().to_string(),
    vec![channel],
    video_summary(v.view_count),
    v.duration.map(|s| (s * 1000.0) as u64).unwrap_or(0),
    v.thumbnail.clone(),
  );
  if v.is_live_or_upcoming() {
    track.duration_ms = 0;
    track.is_playable = false;
  }
  track
}

fn song_to_track_info(song: MusicTrack) -> TrackInfo {
  youtube_track_info(
    &song.video_id,
    song.title,
    song.artists,
    song.album.unwrap_or_default(),
    song.duration_ms,
    song.cover_url,
  )
}

/// A YouTube row has no album or artist page, and without a cover it shows the video thumbnail.
pub(super) fn youtube_track_info(
  video_id: &str,
  name: String,
  mut artists: Vec<String>,
  album: String,
  duration_ms: u64,
  cover_url: Option<String>,
) -> TrackInfo {
  artists.retain(|artist| !artist.is_empty());
  TrackInfo {
    generated_name: None,
    uri: Some(uri_for_video_id(video_id)),
    name,
    artists,
    album,
    duration_ms,
    id: Some(video_id.to_string()),
    album_id: None,
    artist_refs: vec![],
    is_playable: true,
    is_local: false,
    track_number: 0,
    explicit: false,
    image_url: cover_url.or_else(|| Some(thumbnail_url_for_video_id(video_id))),
    release_date: None,
  }
}

/// The metadata a download printed for `video_id` (see [`METADATA_TEMPLATE`]),
/// mapped like a search row. The last line that parses for this video wins;
/// anything else on stdout (a notice, an older yt-dlp printing nothing) gives
/// `None`, never an error.
fn track_from_download_output(stdout: &str, video_id: &str) -> Option<TrackInfo> {
  stdout
    .lines()
    .rev()
    .filter_map(|line| serde_json::from_str::<YtVideo>(line.trim()).ok())
    .find(|v| v.id == video_id && !v.title.trim().is_empty())
    .map(|v| video_to_track_info(&v))
}

/// Map a search row onto the sync currency with its first artist; an absent duration stays absent.
fn track_info_to_sync_track(t: TrackInfo) -> SyncTrack {
  SyncTrack {
    key: t.id.unwrap_or_default(),
    isrc: None,
    title: t.name,
    artist: t.artists.into_iter().next().unwrap_or_default(),
    duration_ms: (t.duration_ms > 0).then_some(t.duration_ms),
  }
}

/// Deterministic YouTube thumbnail URL for a video id. `hqdefault.jpg` exists
/// for every video (unlike `maxresdefault`), so it serves as the cover-art
/// fallback when yt-dlp's flat rows or a stored playlist carry no thumbnail.
pub(crate) fn thumbnail_url_for_video_id(video_id: &str) -> String {
  format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
}

/// The album column of a video row, which has no album.
pub(super) const VIDEO_ALBUM: &str = "YouTube";

/// `"YouTube • 863M views"`-style one-liner for the album column.
fn video_summary(view_count: Option<u64>) -> String {
  match view_count {
    Some(views) => format!("{VIDEO_ALBUM} \u{2022} {} views", humanize_count(views)),
    None => VIDEO_ALBUM.to_string(),
  }
}

/// Whether an album column is the summary of a video row and not an album name.
pub(super) fn is_video_summary(album: &str) -> bool {
  album
    .strip_prefix(VIDEO_ALBUM)
    .is_some_and(|rest| rest.is_empty() || rest.starts_with(" \u{2022} "))
}

/// `1234` -> `"1.2K"`, `863781229` -> `"863.8M"` — coarse is fine for a
/// subtitle column.
fn humanize_count(n: u64) -> String {
  const UNITS: [(f64, &str); 3] = [(1_000.0, "K"), (1_000_000.0, "M"), (1_000_000_000.0, "B")];
  let mut tier = match n {
    0..=999 => return n.to_string(),
    1_000..=999_999 => 0,
    1_000_000..=999_999_999 => 1,
    _ => 2,
  };
  let mut text = format!("{:.1}", n as f64 / UNITS[tier].0);
  // Rounding to one decimal can carry a count just below the next unit up to
  // `1000.0` (999,999 -> "1000.0K"). Show it in the next unit instead. B has no
  // unit above it.
  if text == "1000.0" && tier + 1 < UNITS.len() {
    tier += 1;
    text = format!("{:.1}", n as f64 / UNITS[tier].0);
  }
  format!("{text}{}", UNITS[tier].1)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
  use super::*;

  // Two representative flat-search lines (trimmed to the fields we read) plus
  // one junk line that must be skipped.
  const SEARCH_LINES: &str = concat!(
    r#"{"id": "5NV6Rdv1a3I", "title": " Daft Punk - Get Lucky (Official Audio) ", "channel": "Daft Punk", "uploader": "Daft Punk", "duration": 249.0, "view_count": 863781229}"#,
    "\n",
    "not json at all\n",
    r#"{"id": "dQw4w9WgXcQ", "title": "Live now", "uploader": "Some Channel", "duration": null, "live_status": "is_live"}"#,
    "\n",
  );

  #[test]
  fn parse_search_lines_and_map_to_track_info() {
    let videos: Vec<YtVideo> = SEARCH_LINES
      .lines()
      .filter_map(|l| serde_json::from_str(l).ok())
      .collect();
    assert_eq!(videos.len(), 2, "junk lines must be skipped");

    let row = video_to_track_info(&videos[0]);
    assert_eq!(row.uri.as_deref(), Some("youtube:5NV6Rdv1a3I"));
    assert_eq!(row.name, "Daft Punk - Get Lucky (Official Audio)");
    assert_eq!(row.artists, vec!["Daft Punk"]);
    assert_eq!(row.album, "YouTube \u{2022} 863.8M views");
    assert_eq!(row.duration_ms, 249_000);
    assert_eq!(row.id.as_deref(), Some("5NV6Rdv1a3I"));
    assert!(row.is_playable);

    // No duration (livestream) -> the LIVE-style 0 sentinel; channel falls
    // back to uploader.
    let live = video_to_track_info(&videos[1]);
    assert_eq!(live.duration_ms, 0);
    assert!(!live.is_playable);
    assert_eq!(live.artists, vec!["Some Channel"]);
    assert_eq!(live.album, "YouTube");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn sync_search_excludes_known_streams_and_keeps_recordings_without_duration() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let mock = dir.path().join("yt-dlp-fixture");
    std::fs::write(
      &mock,
      concat!(
        "#!/bin/sh\n/bin/cat <<'RESULTS'\n",
        "{\"id\":\"live\",\"title\":\"Song\",\"live_status\":\"is_live\"}\n",
        "{\"id\":\"upcoming\",\"title\":\"Song\",\"live_status\":\"is_upcoming\"}\n",
        "{\"id\":\"recorded\",\"title\":\"Song\",\"live_status\":\"not_live\"}\n",
        "{\"id\":\"unknown\",\"title\":\"Song\"}\n",
        "RESULTS\n",
      ),
    )
    .unwrap();
    std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (base_url, server) = music::tests::serve(vec![(
      "500 Internal Server Error",
      "application/json",
      "{}",
    )])
    .await;
    let source = YouTubeSource {
      ytdlp: mock.to_str().unwrap().into(),
      extra_args: None,
      music: Arc::new(MusicSearch::new(&base_url)),
    };

    let candidates = source.sync_search("Song").await.unwrap();
    server.await.unwrap();

    let keys: Vec<_> = candidates.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(keys, ["recorded", "unknown"]);
    assert!(candidates.iter().all(|row| row.duration_ms.is_none()));
  }

  #[test]
  fn youtube_uri_round_trip() {
    let uri = uri_for_video_id("5NV6Rdv1a3I");
    assert_eq!(uri, "youtube:5NV6Rdv1a3I");
    assert!(is_youtube_uri(&uri));
    assert_eq!(video_id_from_uri(&uri).unwrap(), "5NV6Rdv1a3I");
    // Ids may contain - and _.
    assert_eq!(video_id_from_uri("youtube:a-b_c123").unwrap(), "a-b_c123");
  }

  #[test]
  fn video_id_rejects_injection_shaped_input() {
    // Flags, URL structure, spaces, and other schemes must all be rejected.
    assert!(video_id_from_uri("youtube:--exec=rm").is_err());
    assert!(video_id_from_uri("youtube:id&x=1").is_err());
    assert!(video_id_from_uri("youtube:a b").is_err());
    assert!(video_id_from_uri("youtube:").is_err());
    assert!(video_id_from_uri("spotify:track:x").is_err());
    assert!(!is_youtube_uri("radio:https://x.example/s"));
    // A leading dash alone is caught by charset? No — '-' is allowed in ids,
    // so bare "-flag" survives charset checks. It is defused structurally:
    // the id is embedded in a watch URL, never passed as its own argument.
    assert!(video_id_from_uri("youtube:-abcdefghij").is_ok());
  }

  #[test]
  fn summary_humanizes_view_counts() {
    assert_eq!(video_summary(None), "YouTube");
    assert_eq!(video_summary(Some(999)), "YouTube \u{2022} 999 views");
    assert_eq!(video_summary(Some(1_500)), "YouTube \u{2022} 1.5K views");
    assert_eq!(
      video_summary(Some(863_781_229)),
      "YouTube \u{2022} 863.8M views"
    );
    assert_eq!(
      video_summary(Some(1_200_000_000)),
      "YouTube \u{2022} 1.2B views"
    );
  }

  #[test]
  fn view_counts_just_below_a_unit_boundary_round_up_to_the_next_unit() {
    assert_eq!(video_summary(Some(999_999)), "YouTube \u{2022} 1.0M views");
    assert_eq!(
      video_summary(Some(999_949)),
      "YouTube \u{2022} 999.9K views"
    );
    assert_eq!(
      video_summary(Some(999_999_999)),
      "YouTube \u{2022} 1.0B views"
    );
  }

  #[test]
  fn download_retry_only_prepends_the_embedded_client_override() {
    let url = "https://www.youtube.com/watch?v=5NV6Rdv1a3I";
    let first_try = download_args("dest.m4a", url, false);
    let retry = download_args("dest.m4a", url, true);

    assert!(!first_try.contains(&"--extractor-args"));
    assert_eq!(retry[..2], ["--extractor-args", EMBEDDED_PLAYER_CLIENTS]);
    assert_eq!(retry[2..], first_try[..], "everything else stays identical");
  }

  #[test]
  fn every_download_attempt_prints_the_metadata_and_still_downloads() {
    let url = "https://www.youtube.com/watch?v=5NV6Rdv1a3I";
    for embedded in [false, true] {
      let args = download_args("dest.m4a", url, embedded);
      let print = args.iter().position(|a| *a == "--print").unwrap();
      assert_eq!(args[print + 1], METADATA_TEMPLATE);
      assert!(args
        .windows(2)
        .any(|pair| pair == ["--print", LIVE_STATUS_TEMPLATE]));
      // Without it `--print` turns the download into a dry run.
      assert!(args.contains(&"--no-simulate"));
      assert!(args
        .windows(2)
        .any(|pair| pair == ["--break-match-filters", "!is_live"]));
      assert_eq!(args[args.len() - 3..], ["-o", "dest.m4a", url]);
    }
  }

  #[test]
  fn detects_configured_breaking_filters_in_both_option_forms() {
    for option in [
      "--break-match-filters",
      "--break-match-filters=duration < 60",
      "--break-m",
      "--break-match-filter=duration < 60",
    ] {
      assert!(
        has_configured_break_match_filters(&[option.into()]),
        "{option}"
      );
    }
    for option in [
      "--match-filters",
      "--break-on-existing",
      "--break-per-input",
    ] {
      assert!(
        !has_configured_break_match_filters(&[option.into()]),
        "{option}"
      );
    }
  }

  #[test]
  fn downloads_reset_configured_breaking_filters_on_both_attempts() {
    let url = "https://www.youtube.com/watch?v=5NV6Rdv1a3I";
    for embedded in [false, true] {
      let args = download_args("dest.m4a", url, embedded);
      assert!(args.windows(3).any(|args| args
        == [
          "--no-break-match-filters",
          "--break-match-filters",
          "!is_live",
        ]));
    }
  }

  /// What yt-dlp 2026.03.17 printed for `METADATA_TEMPLATE` on a local info
  /// JSON (`--load-info-json`), with a notice line around it.
  const DOWNLOAD_STDOUT: &str = concat!(
    "[info] a notice\n",
    r#"{"id": "5NV6Rdv1a3I", "title": "Daft Punk - Get Lucky (Official Audio)", "channel": "Daft Punk", "uploader": "Daft Punk", "duration": 249.0, "view_count": 863781229, "thumbnail": "https://i.ytimg.com/vi/5NV6Rdv1a3I/maxresdefault.jpg"}"#,
    "\n",
  );

  #[test]
  fn a_download_reports_the_title_channel_and_duration_it_printed() {
    let track = track_from_download_output(DOWNLOAD_STDOUT, "5NV6Rdv1a3I").unwrap();
    assert_eq!(track.uri.as_deref(), Some("youtube:5NV6Rdv1a3I"));
    assert_eq!(track.name, "Daft Punk - Get Lucky (Official Audio)");
    assert_eq!(track.artists, ["Daft Punk"]);
    assert_eq!(track.duration_ms, 249_000);
    assert_eq!(
      track.image_url.as_deref(),
      Some("https://i.ytimg.com/vi/5NV6Rdv1a3I/maxresdefault.jpg")
    );
  }

  #[test]
  fn a_download_with_no_usable_metadata_reports_none() {
    assert!(track_from_download_output("", "5NV6Rdv1a3I").is_none());
    assert!(track_from_download_output("not json\n", "5NV6Rdv1a3I").is_none());
    // Another video's line is not this video's title.
    assert!(track_from_download_output(DOWNLOAD_STDOUT, "dQw4w9WgXcQ").is_none());
    // A line with no title would only replace the URI with an empty name.
    assert!(track_from_download_output(r#"{"id": "5NV6Rdv1a3I"}"#, "5NV6Rdv1a3I").is_none());
  }

  #[test]
  fn a_download_with_no_duration_still_reports_playable_metadata() {
    for duration in ["null", "0"] {
      let stdout = format!(
        r#"{{"id": "5NV6Rdv1a3I", "title": "Daft Punk - Get Lucky", "duration": {duration}}}"#
      );
      let track = track_from_download_output(&stdout, "5NV6Rdv1a3I").unwrap();
      assert_eq!(track.duration_ms, 0);
      assert!(track.is_playable);
    }
  }

  #[tokio::test]
  async fn download_fallback_never_runs_after_a_primary_success() {
    let mut attempts = Vec::new();
    run_with_embedded_fallback(DownloadKind::Audio, |embedded| {
      attempts.push(embedded);
      async { Ok(()) }
    })
    .await
    .unwrap();
    assert_eq!(attempts, [false]);
  }

  #[tokio::test]
  async fn download_retries_exactly_once_through_the_embedded_clients() {
    let mut attempts = Vec::new();
    run_with_embedded_fallback(DownloadKind::Audio, |embedded| {
      attempts.push(embedded);
      async move {
        if embedded {
          Ok(())
        } else {
          Err(
            YtdlpExitError {
              message: "HTTP Error 403".into(),
              retry_embedded: true,
            }
            .into(),
          )
        }
      }
    })
    .await
    .unwrap();
    assert_eq!(attempts, [false, true]);
  }

  #[tokio::test]
  async fn double_download_failure_surfaces_the_primary_error() {
    let err = run_with_embedded_fallback::<(), _, _>(DownloadKind::Audio, |embedded| async move {
      Err(
        YtdlpExitError {
          message: if embedded {
            "format not available"
          } else {
            "HTTP Error 403"
          }
          .into(),
          retry_embedded: true,
        }
        .into(),
      )
    })
    .await
    .unwrap_err();
    assert!(err.to_string().contains("403"), "got: {err}");
  }

  #[tokio::test]
  async fn a_timeout_does_not_start_an_embedded_client_retry() {
    let mut attempts = Vec::new();
    let error = run_with_embedded_fallback::<(), _, _>(DownloadKind::Audio, |embedded| {
      attempts.push(embedded);
      async { Err(anyhow!("yt-dlp timed out")) }
    })
    .await
    .unwrap_err();
    assert_eq!(attempts, [false]);
    assert_eq!(error.to_string(), "yt-dlp timed out");
  }

  #[test]
  fn embedded_retry_requires_a_matching_error_line() {
    let retry = |stderr: &str| ytdlp_exit_detail(stderr, "").1;
    for detail in [
      "A PO Token is required",
      "A PO-token is required",
      "HTTP Error 403: Forbidden",
      "403 Forbidden",
      "Requested format is not available. Use --list-formats",
      "The downloaded file is empty",
      "Did not get any data blocks",
      "fragment 7 not found, unable to continue",
      "fragment not found, unable to continue",
    ] {
      assert!(retry(&format!(
        "ERROR: [youtube] {detail}\ninfo 1\ninfo 2\ninfo 3\ninfo 4\n"
      )));
    }
    assert!(retry("\x1b[0;31mERROR:\x1b[0m HTTP Error 403: Forbidden"));
    for stderr in [
      "curl: (22) The requested URL returned error: 403\nERROR: curl exited with code 22",
      "The response status is not successful. status=403\nERROR: aria2c exited with code 22",
      "[https @ 0x0] HTTP error 403 Forbidden\nERROR: ffmpeg exited with code 1",
    ] {
      assert!(retry(stderr), "{stderr}");
    }
    for stderr in [
      "WARNING: PO Token is missing\nERROR: This video is unavailable",
      "ERROR: HTTP Error 403: Forbidden\nERROR: No space left on device",
      "ERROR: HTTP Error 503: Service Unavailable",
      "ERROR: Temporary failure in name resolution",
      "ERROR: fragment downloader not found",
      "ERROR: [generic] video: No video formats found!",
      "ERROR: [youtube] video: This video is DRM protected",
      "WARNING: HTTP Error 403: Forbidden\nERROR: wget exited with code 8",
      "ERROR: HTTP Error 403: Forbidden\nERROR: wget exited with code 8",
      "12:34:56 ERROR 403: Forbidden.\n12:34:57 ERROR 503: Service Unavailable.\nERROR: wget exited with code 8",
      "12:34:56 ERROR 403: Forbidden.\nERROR: unknown exited with code 8",
    ] {
      assert!(!retry(stderr), "{stderr}");
    }
  }

  #[test]
  fn wget_and_default_downloader_ignore_stdout_on_failure() {
    for (stderr, stdout) in [
      (
        "ERROR: wget exited with code 8",
        "12:34:56 ERROR 403: Forbidden.",
      ),
      (
        "ERROR: unable to download video data",
        "ERROR: HTTP Error 403: Forbidden",
      ),
    ] {
      assert_eq!(
        ytdlp_exit_detail(stderr, stdout),
        (stderr.to_owned(), false)
      );
    }
  }

  #[test]
  fn axel_error_prefix_requires_a_three_digit_http_status() {
    for (code, expected) in [
      ("22", None),
      ("299", None),
      ("300", Some(300)),
      ("599", Some(599)),
      ("600", None),
      ("0403", None),
    ] {
      let diagnostic = format!("error {code}: download failed");
      assert_eq!(
        external_http_status("axel", &diagnostic),
        expected,
        "{diagnostic}"
      );
    }
  }

  #[cfg(unix)]
  async fn run_fake_download(primary: &str, fallback: &str) -> (Vec<bool>, Result<String>) {
    let (_primary_dir, primary) = config_isolation::fake_ytdlp(primary);
    let (_fallback_dir, fallback) = config_isolation::fake_ytdlp(fallback);
    let mut attempts = Vec::new();
    let result = run_with_embedded_fallback(DownloadKind::Audio, |embedded| {
      attempts.push(embedded);
      let source = if embedded { &fallback } else { &primary };
      async move { source.run(&[], Duration::from_secs(5)).await }
    })
    .await;
    (attempts, result)
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn double_download_failure_keeps_the_primary_error_above_the_stderr_tail() {
    let (attempts, result) = run_fake_download(
      "printf '%s\\n' 'ERROR: HTTP Error 403: Forbidden' one two three four >&2; exit 1",
      "echo 'ERROR: Requested format is not available' >&2; exit 1",
    )
    .await;
    assert_eq!(attempts, [false, true]);
    assert!(result
      .unwrap_err()
      .to_string()
      .ends_with("ERROR: HTTP Error 403: Forbidden"));
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn youtube_no_formats_retries_through_the_embedded_clients() {
    let (attempts, result) = run_fake_download(
      "echo 'ERROR: [youtube] 5NV6Rdv1a3I: No video formats found!; please report this issue' >&2; exit 1",
      "printf audio",
    )
    .await;
    assert_eq!(attempts, [false, true], "{result:?}");
    assert_eq!(result.unwrap(), "audio");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn wget_media_403_retries_and_keeps_the_primary_diagnostic() {
    let (attempts, result) = run_fake_download(
      "printf '%s\\n' '12:34:56 ERROR 403: Forbidden.' '' '' 'ERROR: wget exited with code 8' one two three four >&2; exit 1",
      "echo 'ERROR: Requested format is not available' >&2; exit 1",
    )
    .await;
    let error = result.unwrap_err().to_string();
    assert_eq!(attempts, [false, true], "{error}");
    assert!(error.contains("ERROR 403: Forbidden."), "{error}");
    assert!(error.contains("wget exited with code 8"), "{error}");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn ffmpeg_media_403_from_download_args_triggers_embedded_retry() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("yt-dlp");
    std::fs::write(
      &script,
      format!(
        r#"#!/bin/sh
quiet=yes # --print implies quiet unless explicitly overridden.
for arg do
  case "$arg" in
    --quiet) quiet=yes ;;
    --no-quiet) quiet=no ;;
    "{EMBEDDED_PLAYER_CLIENTS}")
      printf 'retried\n' > "$0.retried"
      printf '%s\n' 'ERROR: Requested format is not available' >&2
      exit 1 ;;
  esac
done
if [ "$quiet" = no ]; then
  printf '%s\n' '[https @ 0x0] HTTP error 403 Forbidden' >&2
fi
printf '%s\n' 'ERROR: ffmpeg exited with code 1' >&2
exit 1
"#
      ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let source = YouTubeSource::new(Some(script.to_str().unwrap().into()));
    let error = source
      .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
      .await
      .unwrap_err()
      .to_string();
    assert!(dir.path().join("yt-dlp.retried").is_file(), "{error}");
    assert!(error.contains("HTTP error 403 Forbidden"), "{error}");
    assert!(error.contains("ffmpeg exited with code 1"), "{error}");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn wget_media_503_keeps_the_diagnostic_without_retrying() {
    let (attempts, result) = run_fake_download(
      "printf '%s\\n' '12:34:56 ERROR 503: Service Unavailable.' '' '' 'ERROR: wget exited with code 8' >&2; exit 1",
      "echo 'ERROR: Requested format is not available' >&2; exit 1",
    )
    .await;
    let error = result.unwrap_err().to_string();
    assert_eq!(attempts, [false], "{error}");
    assert!(error.contains("ERROR 503: Service Unavailable."), "{error}");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn download_does_not_retry_an_http_503_exit() {
    let (attempts, result) = run_fake_download(
      "echo 'ERROR: unable to download video data: HTTP Error 503: Service Unavailable' >&2; exit 1",
      "echo 'ERROR: Requested format is not available' >&2; exit 1",
    )
    .await;
    let error = result.unwrap_err().to_string();
    assert_eq!(attempts, [false], "{error}");
    assert!(
      error.contains("HTTP Error 503: Service Unavailable"),
      "{error}"
    );
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn download_retries_after_a_matching_error_above_the_display_tail() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("yt-dlp");
    std::fs::write(
      &script,
      format!(
        r#"#!/bin/sh
case "$*" in
  *"{EMBEDDED_PLAYER_CLIENTS}"*)
    while [ "$#" -gt 0 ]; do
      if [ "$1" = "-o" ]; then
        shift
        printf audio > "$1"
      fi
      shift
    done
    printf '{{"id":"5NV6Rdv1a3I","title":"Vid\351o","duration":1}}\n'
    ;;
  *)
    printf 'ERROR: Vid\351o: HTTP Error 403: Forbidden\n' >&2
    printf '%s\n' 'info 1' 'info 2' 'info 3' 'info 4' >&2
    exit 1
    ;;
esac
"#
      ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let source = YouTubeSource::new(Some(script.to_str().unwrap().into()));
    let dest = dir.path().join("audio.m4a");
    let track = source
      .download_audio("5NV6Rdv1a3I", &dest)
      .await
      .unwrap()
      .unwrap();
    assert_eq!(track.name, "Vid\u{fffd}o");
    assert_eq!(std::fs::read(dest).unwrap(), b"audio");
  }

  #[tokio::test]
  async fn missing_binary_shows_install_advice_without_the_configuration_hint() {
    let dir = tempfile::tempdir().unwrap();
    let source = YouTubeSource {
      ytdlp: dir.path().join("yt-dlp").to_str().unwrap().into(),
      extra_args: None,
      music: MusicSearch::shared(),
    };
    let err = source
      .search_videos("test")
      .await
      .expect_err("missing binary must error");
    let message = error_detail(&status_infra::EN, &err);
    assert!(message.contains("install yt-dlp"), "{message}");
    assert!(!message.contains(YTDLP_ARGS_ENV), "{message}");
  }

  fn source_without_ytdlp(music_url: &str) -> (tempfile::TempDir, YouTubeSource) {
    let dir = tempfile::tempdir().unwrap();
    let source = YouTubeSource {
      ytdlp: dir.path().join("yt-dlp").to_str().unwrap().into(),
      extra_args: None,
      music: Arc::new(MusicSearch::new(music_url)),
    };
    (dir, source)
  }

  #[tokio::test]
  async fn a_failed_music_search_falls_back_to_ytdlp() {
    let (base_url, server) = music::tests::serve(vec![(
      "500 Internal Server Error",
      "application/json",
      "{}",
    )])
    .await;
    let (_dir, source) = source_without_ytdlp(&base_url);
    let error = source.search("song").await.unwrap_err();
    assert!(
      error_detail(&status_infra::EN, &error).contains("install yt-dlp"),
      "{error}"
    );
    server.await.unwrap();
  }

  #[tokio::test]
  async fn a_rate_limited_music_search_does_not_fall_back_to_ytdlp() {
    let (base_url, server) =
      music::tests::serve(vec![("429 Too Many Requests", "text/html", "slow")]).await;
    let (_dir, source) = source_without_ytdlp(&base_url);
    let error = source.sync_search("song").await.unwrap_err();
    assert!(error.is::<music::RateLimited>(), "{error}");
    server.await.unwrap();
  }

  #[tokio::test]
  async fn music_search_rows_carry_their_artists_album_and_duration() {
    let (base_url, server) =
      music::tests::serve(vec![("200 OK", "application/json", music::tests::FIXTURE)]).await;
    let (_dir, source) = source_without_ytdlp(&base_url);
    let tracks = source.search("song").await.unwrap().tracks;
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].uri.as_deref(), Some("youtube:fixtureVid1"));
    assert_eq!(tracks[0].artists, ["Artist A", "Artist B"]);
    assert_eq!(tracks[0].album, "Album X");
    assert_eq!(tracks[0].duration_ms, 117_000);
    server.await.unwrap();
  }

  #[cfg(unix)]
  mod config_isolation {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    pub(super) fn fake_ytdlp(body: &str) -> (tempfile::TempDir, YouTubeSource) {
      let dir = tempfile::tempdir().unwrap();
      let script = dir.path().join("yt-dlp");
      std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\n{body}\n"),
      )
      .unwrap();
      std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
      let source = YouTubeSource {
        ytdlp: script.to_str().unwrap().into(),
        extra_args: None,
        music: MusicSearch::shared(),
      };
      (dir, source)
    }

    const WRITE_AUDIO: &str = r#"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    shift
    printf audio > "$1"
  fi
  shift
done
printf '%s\n' '{"id":"5NV6Rdv1a3I","title":"Song","duration":1}'
"#;

    // Console records captured from aria2c 1.37.0 against a loopback server.
    const ARIA2C_FORBIDDEN: &str = concat!(
      "12/23 18:23:56 [\x1b[1;31mERROR\x1b[0m] CUID#7 - Download aborted. URI=http://127.0.0.1:57698/403\n",
      "Exception: [AbstractCommand.cc:351] errorCode=22 URI=http://127.0.0.1:57698/403\n",
      "  -> [HttpSkipResponseCommand.cc:240] errorCode=22 The response status is not successful. status=403",
    );
    const ARIA2C_MISSING: &str = concat!(
      "12/23 18:23:56 [\x1b[1;31mERROR\x1b[0m] CUID#7 - Download aborted. URI=http://127.0.0.1:57698/404\n",
      "Exception: [AbstractCommand.cc:351] errorCode=3 URI=http://127.0.0.1:57698/404\n",
      "  -> [HttpSkipResponseCommand.cc:219] errorCode=3 Resource not found",
    );
    const ARIA2C_REFUSED: &str = concat!(
      "12/23 18:24:16 [\x1b[1;31mERROR\x1b[0m] CUID#7 - Download aborted. URI=http://127.0.0.1:57701/refused\n",
      "Exception: [AbstractCommand.cc:856] errorCode=1 Failed to establish connection, cause: Connection refused",
    );

    #[test]
    fn aria2c_colored_404_displays_the_missing_resource() {
      let (detail, retry) = ytdlp_exit_detail("ERROR: aria2c exited with code 3", ARIA2C_MISSING);
      assert!(detail.contains("Resource not found"), "{detail}");
      assert!(!detail.contains('\x1b'), "{detail:?}");
      assert!(!retry);
    }

    #[test]
    fn a_later_aria2c_not_found_supersedes_a_forbidden_response() {
      let stdout = format!("{ARIA2C_FORBIDDEN}\n\n{ARIA2C_MISSING}");
      let (detail, retry) = ytdlp_exit_detail("ERROR: aria2c exited with code 3", &stdout);
      assert!(detail.contains("Resource not found"), "{detail}");
      assert!(!detail.contains("status=403"), "{detail}");
      assert!(!retry);
    }

    #[test]
    fn aria2c_colored_connection_error_displays_the_root_cause() {
      let alternate = ARIA2C_REFUSED
        .replace("\x1b[1;31m", "\x1b[38:5:9m")
        .replace("\x1b[0m", "\x1b[m");
      for record in [ARIA2C_REFUSED, &alternate] {
        let (detail, retry) = ytdlp_exit_detail("ERROR: aria2c exited with code 1", record);
        assert!(detail.contains("Connection refused"), "{detail}");
        assert!(detail.contains("[ERROR]"), "{detail}");
        assert!(!detail.contains('\x1b'), "{detail:?}");
        assert!(!retry);
      }
    }

    #[tokio::test]
    async fn download_errors_remove_url_credentials_and_queries() {
      let record = ARIA2C_MISSING.replace(
        "http://127.0.0.1:57698/404",
        "https://fixture-user:fixture-password@media.example/audio?sig=fixture-signature&expire=123",
      );
      let (dir, source) = fake_ytdlp(&format!(
        r#"
printf '%s\n' '{record}'
printf '%s\n' 'ERROR: aria2c exited with code 3' >&2
exit 1
"#
      ));
      let error = source
        .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
        .await
        .unwrap_err();
      let detail = format!("{error:#}");
      assert!(detail.contains("Resource not found"), "{detail}");
      assert!(
        detail.contains("URI=https://media.example/audio"),
        "{detail}"
      );
      for secret in ["fixture-user", "fixture-password", "sig=", "expire="] {
        assert!(!detail.contains(secret), "{detail}");
      }
    }

    #[test]
    fn diagnostic_urls_keep_the_host_and_path_beside_the_error() {
      let detail =
        "<HTTPS://alice:pw@[::1]:443/at@path?q=token> refused \"http://bob@host?key=value\"";
      assert_eq!(
        redact_diagnostic_urls(detail),
        "<HTTPS://[::1]:443/at@path> refused \"http://host\""
      );
    }

    #[test]
    fn diagnostic_urls_redact_comma_separated_addresses() {
      assert_eq!(
        redact_diagnostic_urls("URI=https://alice:pw@one/a?sig=one,http://bob:pw@two/b?sig=two"),
        "URI=https://one/a,http://two/b"
      );
    }

    #[test]
    fn diagnostic_urls_redact_forwarded_addresses() {
      assert_eq!(
        redact_diagnostic_urls("http://proxy/https://user:pw@host/media?sig=token"),
        "http://proxy/https://host/media"
      );
    }

    #[tokio::test]
    async fn downloads_request_english_diagnostics_without_changing_lc_all() {
      const TEST_LOCALE: &str = "SPOTATUI_TEST_YTDLP_EXPECTED_LC_ALL";
      if let Ok(lc_all) = std::env::var(TEST_LOCALE) {
        let (dir, source) = fake_ytdlp(
          r#"printf 'ERROR: LANGUAGE=%s LC_ALL=%s\n' "${LANGUAGE-unset}" "${LC_ALL-unset}" >&2; exit 1"#,
        );
        let audio_error = source
          .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
          .await
          .unwrap_err()
          .to_string();
        let expected = format!("LANGUAGE=en LC_ALL={lc_all}");

        #[cfg(feature = "youtube-video")]
        {
          use crate::core::video::{VideoClass, VideoFailure, VideoFetchOutcome};
          let (_keep_alive, cancel) = tokio::sync::watch::channel(());
          let video = video::download_video(
            &source,
            "youtube:5NV6Rdv1a3I",
            1000,
            VideoClass::Cells,
            cancel,
          )
          .await;
          let Some(VideoFetchOutcome::Failed(VideoFailure::YtdlpFailed(video_error))) = video
          else {
            panic!("expected a video downloader diagnostic, got {video:?}");
          };
          assert!(
            video_error.contains(&expected),
            "video: {video_error}\naudio: {audio_error}"
          );
        }
        assert!(audio_error.contains(&expected), "audio: {audio_error}");
        return;
      }

      let test = concat!(
        module_path!(),
        "::downloads_request_english_diagnostics_without_changing_lc_all"
      );
      let (_, test) = test.split_once("::").unwrap();
      for lc_all in [None, Some("zh_CN.UTF-8")] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
          .args(["--exact", test, "--nocapture"])
          .env("LANGUAGE", "zh_CN")
          .env(TEST_LOCALE, lc_all.unwrap_or("unset"))
          .env_remove("LC_ALL");
        if let Some(lc_all) = lc_all {
          child.env("LC_ALL", lc_all);
        }
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
          output.status.success() && stdout.contains("1 passed"),
          "{stdout}\n{}",
          String::from_utf8_lossy(&output.stderr)
        );
      }
    }

    #[test]
    fn aria2c_non_http_errors_keep_the_latest_stdout_diagnostic() {
      let error =
        "12/10 16:00:00 [ERROR] CUID#7 - Download aborted. URI=https://media.example/audio";
      let exception =
        "Exception: [AbstractCommand.cc:351] errorCode=19 URI=https://media.example/audio";
      let cause = "  -> [NameResolver.cc:60] errorCode=19 Failed to resolve the hostname media.example, cause: Name or service not known";
      let summary = "ERROR: aria2c exited with code 19";
      let stdout = [
        "12/10 15:59:59 [ERROR] earlier error",
        "Exception: [Earlier.cc:1] errorCode=19 Earlier failure",
        "[#123456 0B/0B CN:1 DL:0B]\r",
        error,
        exception,
        cause,
        "[#123456 0B/0B CN:1 DL:0B]\r\nDownload Results:",
        r#"{"title": "a [ERROR] song"}"#,
      ]
      .join("\n");
      assert_eq!(
        ytdlp_exit_detail(summary, &stdout),
        ([error, exception, cause.trim(), summary].join(" | "), false)
      );
    }

    #[tokio::test]
    async fn aria2c_download_uses_stdout_for_its_latest_http_status() {
      let response = "The response status is not successful. status=";
      for (diagnostics, latest) in [
        (ARIA2C_FORBIDDEN.to_owned(), Some(403)),
        (format!("{response}403\n{response}503"), Some(503)),
        (format!("{response}403\r{response}503"), Some(503)),
        (String::new(), None),
      ] {
        let (dir, mut source) = fake_ytdlp(&format!(
          r#"
for arg do
  if [ "$arg" = "{EMBEDDED_PLAYER_CLIENTS}" ]; then
    {WRITE_AUDIO}
    exit 0
  fi
done
printf '%s\r%s\n' '[#123456 0B/0B CN:1 DL:0B]' '{{"id":"5NV6Rdv1a3I","title":"{response}403","duration":1}}'
printf '%s\n' '{diagnostics}'
printf '%s\n' 'ERROR: aria2c exited with code 22' >&2
exit 1
"#
        ));
        source.extra_args = Some(r#"["--downloader","aria2c"]"#.into());

        let dest = dir.path().join("audio.m4a");
        let result = source.download_audio("5NV6Rdv1a3I", &dest).await;
        let argv = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
        assert!(argv.contains("--downloader\naria2c\n"), "{argv}");
        let retried = argv.lines().any(|arg| arg == EMBEDDED_PLAYER_CLIENTS);
        assert_eq!(retried, latest == Some(403), "{result:?}");
        if retried {
          assert_eq!(result.unwrap().unwrap().name, "Song");
          assert_eq!(std::fs::read(&dest).unwrap(), b"audio");
        } else {
          let error = result.unwrap_err().to_string();
          assert!(error.contains("aria2c exited with code 22"), "{error}");
          if let Some(status) = latest {
            assert!(error.contains(&format!("{response}{status}")), "{error}");
          }
        }
      }
    }

    #[tokio::test]
    async fn axel_download_uses_the_latest_http_status_to_decide_whether_to_retry() {
      let forbidden = "HTTP/1.1 403 Forbidden";
      let unavailable = "HTTP/1.1 503 Service Unavailable";
      for (first, latest) in [
        (forbidden, None),
        (forbidden, Some(unavailable)),
        ("ERROR 403: Forbidden.", None),
        (forbidden, Some("ERROR 503: Service Unavailable.")),
        ("ERROR 403: Forbidden.", Some(unavailable)),
      ] {
        let (dir, mut source) = fake_ytdlp(&format!(
          r#"
for arg do
  if [ "$arg" = "{EMBEDDED_PLAYER_CLIENTS}" ]; then
    {WRITE_AUDIO}
    exit 0
  fi
done
"${{0%/*}}/axel" >&2
code=$?
printf 'ERROR: axel exited with code %s\n' "$code" >&2
exit "$code"
"#
        ));
        let axel = dir.path().join("axel");
        let diagnostics = format!("{first}\n{}", latest.unwrap_or_default());
        std::fs::write(
          &axel,
          format!("#!/bin/sh\nprintf '%s\\n' '{diagnostics}'\nexit 7\n"),
        )
        .unwrap();
        std::fs::set_permissions(&axel, std::fs::Permissions::from_mode(0o700)).unwrap();
        source.extra_args = Some(r#"["--downloader","axel"]"#.into());

        let dest = dir.path().join("audio.m4a");
        let result = source.download_audio("5NV6Rdv1a3I", &dest).await;
        let argv = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
        assert!(argv.contains("--downloader\naxel\n"), "{argv}");
        let retried = argv.lines().any(|arg| arg == EMBEDDED_PLAYER_CLIENTS);
        assert_eq!(retried, latest.is_none(), "{result:?}");
        if let Some(final_status) = latest {
          let error = result.unwrap_err().to_string();
          assert!(error.contains(final_status), "{error}");
          assert!(error.contains("axel exited with code 7"), "{error}");
        } else {
          assert_eq!(result.unwrap().unwrap().name, "Song");
          assert_eq!(std::fs::read(&dest).unwrap(), b"audio");
        }
      }
    }

    #[tokio::test]
    async fn httpie_download_uses_the_latest_http_status_to_decide_whether_to_retry() {
      for (earlier, latest, code, retry) in [
        ("503 Service Unavailable", "403 Forbidden", 4, true),
        ("403 Forbidden", "503 Service Unavailable", 5, false),
      ] {
        let (dir, mut source) = fake_ytdlp(&format!(
          r#"
for arg do
  if [ "$arg" = "{EMBEDDED_PLAYER_CLIENTS}" ]; then
    printf 'retried\n' > "$0.retried"
    printf '%s\n' 'ERROR: Requested format is not available' >&2
    exit 1
  fi
done
printf '%s\n' 'http: warning: HTTP {earlier}' 'http: warning: HTTP {latest}' >&2
printf '%s\n' 'ERROR: httpie exited with code {code}' >&2
exit 1
"#
        ));
        source.extra_args = Some(r#"["--downloader","httpie"]"#.into());
        let error = source
          .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
          .await
          .unwrap_err()
          .to_string();
        let argv = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
        assert!(argv.contains("--downloader\nhttpie\n"), "{argv}");
        assert_eq!(
          dir.path().join("yt-dlp.retried").is_file(),
          retry,
          "{error}"
        );
        assert!(error.contains(&format!("HTTP {latest}")), "{error}");
        assert!(
          error.contains(&format!("httpie exited with code {code}")),
          "{error}"
        );
      }
    }

    #[tokio::test]
    async fn a_timeout_does_not_include_the_configuration_hint() {
      let (_dir, source) = fake_ytdlp("exec sleep 60");
      let error = source
        .run(&[], Duration::from_millis(10))
        .await
        .unwrap_err();
      let message = error_detail(&status_infra::EN, &error);
      assert!(message.starts_with("yt-dlp timed out after"), "{message}");
      assert!(!message.contains(YTDLP_ARGS_ENV), "{message}");
    }

    #[tokio::test]
    async fn a_timeout_ends_the_processes_that_yt_dlp_started() {
      // The child counts into a file; a reaped or zombie child both stop counting.
      let (dir, source) =
        fake_ytdlp("(i=0; while :; do i=$((i+1)); echo $i > \"$0.beat\"; sleep 0.1; done) &\nwait");
      source
        .run(&[], Duration::from_millis(500))
        .await
        .unwrap_err();
      let beat = dir.path().join("yt-dlp.beat");
      assert!(beat.exists(), "the child of yt-dlp never started");
      std::thread::sleep(Duration::from_millis(200));
      let before = std::fs::read_to_string(&beat).unwrap();
      std::thread::sleep(Duration::from_millis(500));
      let after = std::fs::read_to_string(&beat).unwrap();
      assert_eq!(before, after, "the child of yt-dlp still runs");
    }

    #[tokio::test]
    async fn a_nonzero_exit_puts_the_configuration_hint_before_the_diagnostic() {
      // The terminal playbar shows a status on one line and cuts off the rest.
      let diagnostic = format!("ERROR: {}", "x".repeat(400));
      let (_dir, source) = fake_ytdlp(&format!("printf '%s\\n' '{diagnostic}' >&2\nexit 1"));
      let error = source.search_videos("song").await.unwrap_err();

      for strings in [
        &crate::core::i18n::EN,
        &crate::core::i18n::ZH_HANS,
        &crate::core::i18n::ZH_HANT,
      ] {
        let message = error_detail(&strings.status.infra, &error);
        assert!(!message.contains('\n'), "{message}");
        let hint = message.find(YTDLP_ARGS_ENV).expect("hint");
        let detail = message.find(&diagnostic).expect("diagnostic");
        assert!(hint < detail, "{message}");
      }
    }

    #[tokio::test]
    async fn a_download_stopped_by_the_live_filter_is_not_retried() {
      // A per-input break may exit successfully without writing anything.
      for status in [101, 0] {
        let script = format!("printf '%s\\n' 'spotatui-is-live:true'\nexit {status}");
        let (dir, source) = fake_ytdlp(&script);
        let error = source
          .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
          .await
          .unwrap_err();

        let args = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
        assert!(args.lines().any(|arg| arg == "!is_live"));
        assert!(args.lines().any(|arg| arg == LIVE_STATUS_TEMPLATE));
        assert!(!args.lines().any(|arg| arg == EMBEDDED_PLAYER_CLIENTS));
        assert_eq!(
          error_detail(&status_infra::EN, &error),
          status_infra::EN.youtube_no_live
        );
      }
    }

    #[tokio::test]
    async fn a_recording_rejected_by_a_configured_filter_keeps_its_own_error() {
      let (dir, mut source) = fake_ytdlp(
        "printf '%s\\n' 'spotatui-is-live:false'\nprintf '%s\\n' 'Rejected by duration filter' >&2\nexit 101",
      );
      source.extra_args = Some(r#"["--match-filters","duration < 60","--break-on-reject"]"#.into());
      let error = source
        .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
        .await
        .unwrap_err();

      let args = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
      assert!(args.contains("--match-filters\nduration < 60\n"));
      assert!(error_detail(&status_infra::EN, &error).contains("Rejected by duration filter"));
    }

    #[tokio::test]
    async fn the_embedded_retry_can_also_report_a_live_stream() {
      let script = format!(
        r#"
case " $* " in
  *" {EMBEDDED_PLAYER_CLIENTS} "*)
    printf '%s\n' 'spotatui-is-live:true'
    exit 101
    ;;
  *)
    printf '%s\n' 'ERROR: unable to download video data: HTTP Error 403: Forbidden' >&2
    exit 1
    ;;
esac
"#
      );
      let (dir, source) = fake_ytdlp(&script);
      let error = source
        .download_audio("5NV6Rdv1a3I", &dir.path().join("audio.m4a"))
        .await
        .unwrap_err();

      assert_eq!(
        error_detail(&status_infra::EN, &error),
        status_infra::EN.youtube_no_live
      );
    }

    #[tokio::test]
    async fn a_breaking_filter_in_search_keeps_the_configuration_hint() {
      let (_dir, mut source) = fake_ytdlp("exit 101");
      source.extra_args = Some(r#"["--break-match-filters","duration < 60"]"#.into());
      let error = source.search_videos("song").await.unwrap_err();

      assert!(error_detail(&status_infra::EN, &error).contains(YTDLP_ARGS_ENV));
    }

    #[tokio::test]
    async fn a_configured_breaking_filter_fails_before_starting_a_download() {
      let (dir, mut source) = fake_ytdlp(WRITE_AUDIO);
      let dest = dir.path().join("audio.m4a");
      for value in [
        r#"["--break-match-filters","duration < 60"]"#,
        r#"["--break-match-filters=duration < 60"]"#,
        r#"["--break-m","duration < 60"]"#,
        r#"["--break-m=duration < 60"]"#,
      ] {
        source.extra_args = Some(value.into());
        let error = source
          .download_audio("5NV6Rdv1a3I", &dest)
          .await
          .expect_err(value);
        let detail = error_detail(&status_infra::EN, &error);
        assert!(detail.contains("--break-match-filters"));
        assert!(detail.contains("--match-filters"));
        assert!(!dir.path().join("yt-dlp.args").exists());
      }
    }

    #[tokio::test]
    async fn a_successful_exit_without_audio_retries_with_embedded_clients() {
      let script = format!(
        r#"case " $* " in
  *" --extractor-args {EMBEDDED_PLAYER_CLIENTS} "*) printf 'embedded\n' >> "$0.attempts" ;;
  *) printf 'default\n' >> "$0.attempts"; exit 0 ;;
esac
{WRITE_AUDIO}"#
      );
      let (dir, source) = fake_ytdlp(&script);
      let dest = dir.path().join("audio.m4a");

      let track = source.download_audio("5NV6Rdv1a3I", &dest).await.unwrap();

      assert_eq!(
        std::fs::read_to_string(dir.path().join("yt-dlp.attempts")).unwrap(),
        "default\nembedded\n"
      );
      assert_eq!(track.unwrap().name, "Song");
      assert_eq!(std::fs::read(dest).unwrap(), b"audio");
    }

    #[tokio::test]
    async fn search_and_download_ignore_automatic_configuration() {
      let (dir, source) = fake_ytdlp(WRITE_AUDIO);
      let args_path = dir.path().join("yt-dlp.args");
      assert_eq!(source.search_videos("song").await.unwrap().len(), 1);
      let search_args = std::fs::read_to_string(&args_path).unwrap();

      let dest = dir.path().join("audio.m4a");
      std::fs::write(&dest, b"").unwrap();
      let track = source.download_audio("5NV6Rdv1a3I", &dest).await.unwrap();
      assert_eq!(track.unwrap().name, "Song");
      assert_eq!(std::fs::read(&dest).unwrap(), b"audio");
      let download_args = std::fs::read_to_string(args_path).unwrap();

      for args in [&search_args, &download_args] {
        assert_eq!(args.lines().next(), Some("--ignore-config"));
        assert!(args.lines().any(|arg| arg == "--no-download-archive"));
      }
    }

    #[tokio::test]
    async fn a_successful_exit_without_audio_is_a_download_error() {
      let (dir, source) = fake_ytdlp("exit 0");
      let dest = dir.path().join("audio.m4a");
      assert!(source.download_audio("5NV6Rdv1a3I", &dest).await.is_err());

      std::fs::write(&dest, b"").unwrap();
      assert!(source.download_audio("5NV6Rdv1a3I", &dest).await.is_err());
    }

    #[tokio::test]
    async fn a_retry_that_writes_nothing_does_not_deliver_the_failed_attempts_fragment() {
      // The first attempt writes part of the audio and fails; the
      // embedded-client retry exits 0 without writing anything.
      let (dir, source) = fake_ytdlp(
        r#"
case " $* " in
  *" --extractor-args "*) exit 0 ;;
esac
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    shift
    printf fragment > "$1"
  fi
  shift
done
printf '%s\n' 'ERROR: HTTP Error 403: Forbidden' >&2
exit 1
"#,
      );
      let dest = dir.path().join("audio.m4a");
      std::fs::write(&dest, b"").unwrap();
      let error = source
        .download_audio("5NV6Rdv1a3I", &dest)
        .await
        .expect_err("a fragment must not count as audio");
      assert!(error
        .to_string()
        .contains("ERROR: HTTP Error 403: Forbidden"));
      let args = std::fs::read_to_string(dir.path().join("yt-dlp.args")).unwrap();
      assert!(args.lines().any(|arg| arg == EMBEDDED_PLAYER_CLIENTS));
      assert_eq!(std::fs::metadata(dest).unwrap().len(), 0);
    }

    #[tokio::test]
    async fn extra_ytdlp_options_are_passed_as_separate_arguments() {
      let (dir, mut source) = fake_ytdlp(WRITE_AUDIO);
      let options = [
        "--cookies-from-browser",
        "firefox",
        "--ffmpeg-location",
        "/a folder/ffmpeg & tools",
        "--download-archive",
        "unused-archive",
      ];
      source.extra_args = Some(serde_json::to_string(&options).unwrap().into());
      let query = "song & \"quoted\"";
      assert_eq!(source.search_videos(query).await.unwrap().len(), 1);
      let args_path = dir.path().join("yt-dlp.args");
      let search_args = std::fs::read_to_string(&args_path).unwrap();
      assert!(search_args
        .lines()
        .any(|arg| arg == format!("ytsearch{SEARCH_LIMIT}:{query}")));

      let dest = dir.path().join("audio.m4a");
      source.download_audio("5NV6Rdv1a3I", &dest).await.unwrap();
      let download_args = std::fs::read_to_string(args_path).unwrap();
      for args in [search_args, download_args] {
        let args: Vec<_> = args.lines().collect();
        assert_eq!(args[0], "--ignore-config");
        assert_eq!(&args[1..=options.len()], &options);
        assert_eq!(args[options.len() + 1], "--no-download-archive");
      }
    }

    #[tokio::test]
    async fn invalid_extra_ytdlp_options_fail_before_spawning() {
      let (dir, mut source) = fake_ytdlp(WRITE_AUDIO);
      for value in ["--proxy", r#"[1]"#, r#"["--"]"#, r#"["\u0000"]"#] {
        source.extra_args = Some(value.into());
        let error = source.search_videos("song").await.unwrap_err();
        assert!(matches!(
          error.downcast_ref::<YtdlpError>(),
          Some(YtdlpError::InvalidArgs)
        ));
        assert!(!dir.path().join("yt-dlp.args").exists());
      }
    }
  }

  /// Live search against real YouTube through yt-dlp. Ignored by default
  /// (network + binary); run with:
  /// `cargo test --features youtube -- --ignored live_search`
  #[tokio::test]
  #[ignore = "requires yt-dlp on PATH and hits live YouTube"]
  async fn live_search_returns_playable_rows() {
    let source = YouTubeSource::new(None);
    let videos = source
      .search_videos("daft punk get lucky")
      .await
      .expect("search should succeed");
    assert!(!videos.is_empty(), "search should match videos");
    for v in &videos {
      let row = video_to_track_info(v);
      let uri = row.uri.expect("row must carry a uri");
      assert!(is_youtube_uri(&uri));
      video_id_from_uri(&uri).expect("id must round-trip");
    }
  }

  /// Live download + decode + play through the shared sink. Ignored (network,
  /// yt-dlp, and an audio output device); run:
  /// `cargo test --features youtube -- --ignored live_download`
  #[tokio::test(flavor = "multi_thread")]
  #[ignore = "requires yt-dlp on PATH, network, AND an audio output device"]
  async fn live_download_and_play_through_sink() {
    let source = YouTubeSource::new(None);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    source
      .download_audio("5NV6Rdv1a3I", tmp.path())
      .await
      .expect("download should succeed");
    let len = std::fs::metadata(tmp.path()).unwrap().len();
    assert!(
      len > 100_000,
      "audio file should be non-trivial, got {len}B"
    );

    let player = Arc::new(LocalPlayer::new().expect("open default output device"));
    let path = tmp.path().to_path_buf();
    let decode_player = Arc::clone(&player);
    tokio::task::spawn_blocking(move || decode_player.play_file(&path))
      .await
      .unwrap()
      .expect("m4a should decode and play");

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
      player.position() >= Duration::from_millis(500),
      "playback position should advance, got {:?}",
      player.position()
    );
    player.stop();
  }
}
