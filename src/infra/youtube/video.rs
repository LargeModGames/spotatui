//! Video-only yt-dlp download for the TUI YouTube video view.

use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use tempfile::NamedTempFile;
use tokio::sync::{watch, Mutex};
use tokio::time::Instant;

use super::{
  discard_partial_download, is_nonempty_file, run_with_embedded_fallback, video_id_from_uri,
  DownloadKind, YouTubeSource, EMBEDDED_PLAYER_CLIENTS,
};
use crate::core::app::App;
use crate::core::video::{
  download_timeout, VideoClass, VideoFailure, VideoFetchOutcome, VideoMeta,
};

const VIDEO_FORMAT_SELECTOR: &str =
  "bv[fps<=30][vcodec^=avc1][protocol=https]/bv[fps<=30][vcodec^=vp9][protocol=https]/bv[protocol=https]/bv";

const VIDEO_METADATA_TEMPLATE: &str = "%(.{vcodec,width,height,fps,is_live})j";

const CLEANUP_RETRY_ATTEMPTS: usize = 25;
const CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(20);

#[derive(Debug)]
enum VideoDownloadError {
  NoVideoFile,
  TimedOut(u64),
}

impl fmt::Display for VideoDownloadError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::NoVideoFile => f.write_str("yt-dlp did not produce a video file"),
      Self::TimedOut(secs) => write!(f, "video download timed out after {secs}s"),
    }
  }
}

impl std::error::Error for VideoDownloadError {}

#[derive(Deserialize)]
struct RawVideoMeta {
  vcodec: Option<String>,
  width: Option<u32>,
  height: Option<u32>,
  fps: Option<f64>,
  #[serde(default)]
  is_live: Option<bool>,
}

#[derive(Debug)]
enum DownloadResult {
  Ready(Option<VideoMeta>),
  NoVideo,
  Failed(VideoFailure),
  Cancelled,
}

/// Build yt-dlp arguments for one video-only download attempt; the watch URL is always last.
pub(crate) fn video_download_args<'a>(
  dest: &'a str,
  url: &'a str,
  res_sort: &'a str,
  embedded_fallback: bool,
) -> Vec<&'a str> {
  let mut args: Vec<&str> = Vec::new();
  if embedded_fallback {
    args.extend_from_slice(&["--extractor-args", EMBEDDED_PLAYER_CLIENTS]);
  }
  args.extend_from_slice(&[
    "--no-simulate",
    "--print",
    VIDEO_METADATA_TEMPLATE,
    "--match-filter",
    "!is_live",
    "-S",
    res_sort,
    "-f",
    VIDEO_FORMAT_SELECTOR,
    "--no-playlist",
    "--force-overwrites",
    "--no-part",
    "--no-warnings",
    "--no-progress",
    "--quiet",
    "-o",
    dest,
    url,
  ]);
  args
}

/// Parse the last valid `--print` JSON metadata object from yt-dlp stdout.
pub(crate) fn parse_video_metadata(stdout: &str) -> Option<VideoMeta> {
  stdout
    .lines()
    .rev()
    .filter_map(|line| serde_json::from_str::<RawVideoMeta>(line.trim()).ok())
    .next()
    .map(|raw| VideoMeta {
      vcodec: raw.vcodec,
      width: raw.width,
      height: raw.height,
      fps: raw.fps,
      is_live: raw.is_live.unwrap_or(false),
    })
}

fn is_cancelled(cancel: &watch::Receiver<()>) -> bool {
  cancel.has_changed().is_err()
}

async fn wait_cancelled(cancel: &mut watch::Receiver<()>) {
  while cancel.changed().await.is_ok() {}
}

fn has_no_video(meta: &Option<VideoMeta>) -> bool {
  meta
    .as_ref()
    .is_some_and(|m| m.is_live || m.vcodec.as_deref() == Some("none"))
}

/// True when a yt-dlp error reports that no matching video format exists.
fn is_unavailable_format_error(err: &anyhow::Error) -> bool {
  if err
    .downcast_ref::<VideoDownloadError>()
    .is_some_and(|e| matches!(e, VideoDownloadError::NoVideoFile))
  {
    return true;
  }
  let text = err.to_string().to_ascii_lowercase();
  text.contains("requested format is not available") || text.contains("no video formats found")
}

/// Close and delete a cancelled or failed tempfile, retrying briefly while OS handles unwind.
async fn cleanup_tempfile(tmp: NamedTempFile) {
  let temp_path = tmp.into_temp_path();
  for _ in 0..CLEANUP_RETRY_ATTEMPTS {
    match tokio::fs::remove_file(&temp_path).await {
      Ok(()) => return,
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
      Err(_) => tokio::time::sleep(CLEANUP_RETRY_DELAY).await,
    }
  }
  // Final attempt runs inside `TempPath::drop`.
}

/// Download a video-only stream into `dest` under one overall deadline and cancel signal.
async fn download_video_with<F, Fut>(
  dest: &Path,
  url: &str,
  class: VideoClass,
  total_timeout: Duration,
  mut cancel: watch::Receiver<()>,
  mut run_attempt: F,
) -> DownloadResult
where
  F: FnMut(Vec<String>, Duration) -> Fut,
  Fut: Future<Output = Result<String>>,
{
  if is_cancelled(&cancel) {
    return DownloadResult::Cancelled;
  }
  let Some(dest_str) = dest.to_str() else {
    return DownloadResult::Failed(VideoFailure::YtdlpFailed(
      "Non-UTF-8 tempfile path".to_string(),
    ));
  };
  let res_sort = format!("res:{}", class.max_height());
  let total_secs = total_timeout.as_secs();
  let deadline = Instant::now() + total_timeout;

  let work = run_with_embedded_fallback(DownloadKind::Video, |embedded| {
    let args: Vec<String> = video_download_args(dest_str, url, &res_sort, embedded)
      .into_iter()
      .map(str::to_string)
      .collect();
    let remaining = deadline.saturating_duration_since(Instant::now());
    let fut = (!remaining.is_zero()).then(|| run_attempt(args, remaining));
    async move {
      let Some(fut) = fut else {
        return Err(VideoDownloadError::TimedOut(total_secs).into());
      };
      discard_partial_download(dest_str).await?;
      let stdout = fut.await?;
      let meta = parse_video_metadata(&stdout);
      if has_no_video(&meta) {
        return Ok(DownloadResult::NoVideo);
      }
      if !is_nonempty_file(dest_str).await? {
        return Err(VideoDownloadError::NoVideoFile.into());
      }
      Ok(DownloadResult::Ready(meta))
    }
  });

  let timed = tokio::time::timeout_at(deadline, work);
  let result = tokio::select! {
    biased;
    _ = wait_cancelled(&mut cancel) => return DownloadResult::Cancelled,
    res = timed => res,
  };

  match result {
    Err(_) => DownloadResult::Failed(VideoFailure::DownloadTimeout(total_secs)),
    Ok(Ok(outcome)) => outcome,
    Ok(Err(err)) => {
      if let Some(VideoDownloadError::TimedOut(secs)) = err.downcast_ref::<VideoDownloadError>() {
        DownloadResult::Failed(VideoFailure::DownloadTimeout(*secs))
      } else if is_unavailable_format_error(&err) {
        DownloadResult::NoVideo
      } else {
        let detail = err.to_string();
        if detail.contains("install yt-dlp") {
          DownloadResult::Failed(VideoFailure::YtdlpMissing(detail))
        } else {
          DownloadResult::Failed(VideoFailure::YtdlpFailed(detail))
        }
      }
    }
  }
}

/// Download the video-only file for `uri` into a fresh `.mp4` tempfile; `None` when cancelled.
pub(crate) async fn download_video(
  source: &YouTubeSource,
  uri: &str,
  duration_ms: u64,
  class: VideoClass,
  cancel: watch::Receiver<()>,
) -> Option<VideoFetchOutcome> {
  if is_cancelled(&cancel) {
    return None;
  }
  let video_id = match video_id_from_uri(uri) {
    Ok(id) => id.to_string(),
    Err(err) => {
      return Some(VideoFetchOutcome::Failed(VideoFailure::YtdlpFailed(
        err.to_string(),
      )))
    }
  };
  let tmp = match NamedTempFile::with_suffix(".mp4") {
    Ok(tmp) => tmp,
    Err(err) => {
      return Some(VideoFetchOutcome::Failed(VideoFailure::YtdlpFailed(
        format!("creating video tempfile: {err}"),
      )))
    }
  };
  let url = format!("https://www.youtube.com/watch?v={video_id}");
  let total_timeout = download_timeout(duration_ms);

  let outcome = download_video_with(
    tmp.path(),
    &url,
    class,
    total_timeout,
    cancel,
    |args, timeout| async move {
      let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
      source.run(&arg_refs, timeout).await
    },
  )
  .await;

  match outcome {
    DownloadResult::Ready(meta) => Some(VideoFetchOutcome::Ready {
      file: Arc::new(tmp.into_temp_path()),
      meta,
    }),
    DownloadResult::NoVideo => {
      cleanup_tempfile(tmp).await;
      Some(VideoFetchOutcome::NoVideo)
    }
    DownloadResult::Failed(msg) => {
      cleanup_tempfile(tmp).await;
      Some(VideoFetchOutcome::Failed(msg))
    }
    DownloadResult::Cancelled => {
      cleanup_tempfile(tmp).await;
      None
    }
  }
}

/// Service-lane handler for `IoEvent::FetchYouTubeVideo`.
pub(crate) async fn handle_fetch(
  app: Arc<Mutex<App>>,
  uri: String,
  generation: u64,
  duration_ms: u64,
  class: VideoClass,
  cancel: watch::Receiver<()>,
) {
  if is_cancelled(&cancel) {
    return;
  }
  let ytdlp_path = {
    let guard = app.lock().await;
    guard.user_config.behavior.ytdlp_path.clone()
  };
  let source = YouTubeSource::new(ytdlp_path);
  let Some(outcome) = download_video(&source, &uri, duration_ms, class, cancel).await else {
    return;
  };
  let mut guard = app.lock().await;
  guard.video_fetched(generation, outcome);
}

#[cfg(test)]
mod tests {
  use super::*;
  use anyhow::anyhow;
  use std::sync::atomic::{AtomicUsize, Ordering};

  #[test]
  fn video_download_args_place_watch_url_last_and_toggle_embedded_retry() {
    let url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
    let first = video_download_args("/tmp/v.mp4", url, "res:360", false);
    assert_eq!(first.last().copied(), Some(url));
    assert!(first.windows(2).any(|w| w == ["-S", "res:360"]));
    assert!(first
      .windows(2)
      .any(|w| w == ["--match-filter", "!is_live"]));
    assert!(!first.contains(&"--extractor-args"));

    let retry = video_download_args("/tmp/v.mp4", url, "res:480", true);
    assert_eq!(retry.last().copied(), Some(url));
    assert!(retry.windows(2).any(|w| w == ["-S", "res:480"]));
    assert!(retry
      .windows(2)
      .any(|w| w == ["--extractor-args", EMBEDDED_PLAYER_CLIENTS]));
  }

  #[test]
  fn parse_video_metadata_reads_normal_live_no_video_and_skips_noise() {
    let stdout = "WARNING: noise\n{\"format_id\":\"134\",\"vcodec\":\"avc1.4d401e\",\"width\":640,\"height\":360,\"fps\":25.0,\"duration\":213.0,\"is_live\":false}\n";
    let meta = parse_video_metadata(stdout).expect("valid json");
    assert_eq!(meta.vcodec.as_deref(), Some("avc1.4d401e"));
    assert_eq!(meta.width, Some(640));
    assert_eq!(meta.height, Some(360));
    assert_eq!(meta.fps, Some(25.0));
    assert!(!meta.is_live);

    let live = parse_video_metadata("{\"is_live\":true,\"vcodec\":\"avc1\"}").unwrap();
    assert!(live.is_live);
    assert!(has_no_video(&Some(live)));

    let audio_only = parse_video_metadata("{\"vcodec\":\"none\"}").unwrap();
    assert!(has_no_video(&Some(audio_only)));

    assert!(parse_video_metadata("not json at all").is_none());
  }

  #[tokio::test]
  async fn cancelled_before_dispatch_never_invokes_runner() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (tx, rx) = watch::channel(());
    drop(tx);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        async { Ok(String::new()) }
      },
    )
    .await;

    assert!(matches!(outcome, DownloadResult::Cancelled));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
  }

  #[tokio::test(start_paused = true)]
  async fn cancel_during_primary_or_fallback_stops_immediately() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (tx, rx) = watch::channel(());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);
    tokio::spawn(async move {
      tokio::time::sleep(Duration::from_millis(50)).await;
      drop(tx);
    });

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        async {
          tokio::time::sleep(Duration::from_secs(10)).await;
          Err(anyhow!("slow failure"))
        }
      },
    )
    .await;
    assert!(matches!(outcome, DownloadResult::Cancelled));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let tmp2 = NamedTempFile::with_suffix(".mp4").unwrap();
    let (tx2, rx2) = watch::channel(());
    let calls2 = Arc::new(AtomicUsize::new(0));
    let calls2_ref = Arc::clone(&calls2);
    let mut tx2 = Some(tx2);

    let outcome2 = download_video_with(
      tmp2.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx2,
      move |_, _| {
        let attempt = calls2_ref.fetch_add(1, Ordering::SeqCst);
        let cancel_sender = (attempt == 1).then(|| tx2.take()).flatten();
        async move {
          if attempt == 0 {
            Err(anyhow!("403"))
          } else {
            tokio::spawn(async move {
              tokio::time::sleep(Duration::from_millis(20)).await;
              drop(cancel_sender);
            });
            tokio::time::sleep(Duration::from_secs(10)).await;
            Ok(String::new())
          }
        }
      },
    )
    .await;
    assert!(matches!(outcome2, DownloadResult::Cancelled));
    assert_eq!(calls2.load(Ordering::SeqCst), 2);
  }

  #[tokio::test(start_paused = true)]
  async fn overall_timeout_bounds_entire_retry_sequence() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (_tx, rx) = watch::channel(());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        async {
          tokio::time::sleep(Duration::from_secs(200)).await;
          Err(anyhow!("never reached"))
        }
      },
    )
    .await;

    assert!(
      matches!(
        outcome,
        DownloadResult::Failed(VideoFailure::DownloadTimeout(180))
      ),
      "{outcome:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
  }

  #[tokio::test]
  async fn partial_bytes_from_failed_primary_are_truncated_before_empty_retry() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let path = tmp.path().to_path_buf();
    let (_tx, rx) = watch::channel(());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        let attempt = calls_ref.fetch_add(1, Ordering::SeqCst);
        let path = path.clone();
        async move {
          if attempt == 0 {
            tokio::fs::write(&path, b"partial-corrupt-bytes")
              .await
              .unwrap();
            Err(anyhow!("network reset"))
          } else {
            let len = tokio::fs::metadata(&path).await.unwrap().len();
            assert_eq!(len, 0);
            Ok("{\"format_id\":\"134\",\"vcodec\":\"avc1\",\"is_live\":false}\n".to_string())
          }
        }
      },
    )
    .await;

    assert!(matches!(outcome, DownloadResult::Failed(_)));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
  }

  #[tokio::test]
  async fn empty_output_on_both_attempts_reports_no_video() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (_tx, rx) = watch::channel(());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        async { Ok(String::new()) }
      },
    )
    .await;

    assert!(matches!(outcome, DownloadResult::NoVideo));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
  }

  #[tokio::test]
  async fn a_video_retry_can_recover_after_empty_primary_output() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let dest = tmp.path();
    let (_tx, rx) = watch::channel(());

    let outcome = download_video_with(
      dest,
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      |args, _| async move {
        if args.iter().any(|arg| arg == EMBEDDED_PLAYER_CLIENTS) {
          tokio::fs::write(dest, b"mock video").await?;
        }
        Ok("{\"vcodec\":\"avc1\",\"is_live\":false}\n".to_string())
      },
    )
    .await;

    assert!(matches!(outcome, DownloadResult::Ready(_)), "{outcome:?}");
    assert_eq!(tokio::fs::read(dest).await.unwrap(), b"mock video");
  }

  #[tokio::test]
  async fn unavailable_format_maps_to_no_video_while_network_error_stays_failed() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (_tx, rx) = watch::channel(());
    let unavailable = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      |_, _| async {
        Err(anyhow!(
          "yt-dlp failed (exit code: 1): ERROR: [youtube] Requested format is not available."
        ))
      },
    )
    .await;
    assert!(matches!(unavailable, DownloadResult::NoVideo));

    let (_tx2, rx2) = watch::channel(());
    let network_err = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx2,
      |_, _| async {
        Err(anyhow!(
          "yt-dlp failed (exit code: 1): ERROR: Unable to download webpage: HTTP Error 403"
        ))
      },
    )
    .await;
    assert!(matches!(network_err, DownloadResult::Failed(_)));
  }

  #[tokio::test]
  async fn live_metadata_returns_no_video_without_retrying() {
    let tmp = NamedTempFile::with_suffix(".mp4").unwrap();
    let (_tx, rx) = watch::channel(());
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let outcome = download_video_with(
      tmp.path(),
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      VideoClass::Sixel,
      Duration::from_secs(180),
      rx,
      move |_, _| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        async { Ok("{\"vcodec\":\"avc1\",\"is_live\":true}\n".to_string()) }
      },
    )
    .await;

    assert!(matches!(outcome, DownloadResult::NoVideo));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
  }
}
