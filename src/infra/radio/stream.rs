//! ICY-aware streaming reader for internet-radio playback.
//!
//! An internet-radio stream is **infinite**, so the Subsonic
//! download-to-tempfile approach cannot work — the download never finishes.
//! Instead [`open_radio_stream`] connects with `stream-download`, which
//! prefetches the live stream on the tokio runtime into a bounded in-memory
//! ring buffer and exposes it behind a blocking `Read + Seek` adapter that
//! rodio can decode (non-seekably) on the audio thread.
//!
//! ## ICY now-playing metadata
//!
//! The request carries `Icy-MetaData: 1`; when the server answers with an
//! `icy-metaint` header, in-band `StreamTitle` metadata blocks are interleaved
//! with the audio at that interval. [`IcyMetadataReader`] strips them out of
//! the byte stream (so the decoder never sees them) and publishes each title
//! into a shared cell the playbar reads every frame.
//!
//! The HTTP and ICY reader stack stays inside the radio module.

use std::error::Error;
use std::fmt;
use std::io::{Read, Seek};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use icy_metadata::{IcyHeaders, IcyMetadataReader};
use stream_download::http::{reqwest, HttpStream, HttpStreamError};
use tokio::time::{timeout_at, Instant};

use super::buffer::{self, StartupBuffer};
use super::playlist::{self, ResponseBody};
use crate::core::i18n::status_infra::{InfraStatusStrings, EN};
use crate::infra::audio::{LocalPlayer, PreparedStream};

pub(super) type HttpRadioStream = HttpStream<reqwest::Client>;
pub(super) type RadioChunk = <HttpRadioStream as futures::TryStream>::Ok;

/// The bounds [`LocalPlayer::prepare_stream`](crate::infra::audio::LocalPlayer::prepare_stream)
/// requires, as one nameable trait so the reader stack can be boxed.
pub trait StreamReader: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> StreamReader for T {}

/// Cap on establishing the TCP+TLS connection to the station. A station that
/// never completes the handshake fails fast instead of hanging the serial pump.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Cap on the format probe and startup buffer. rodio's probe
/// scans for a start-of-stream marker it recognises, and a live stream has no
/// end to stop it: a station whose codec symphonia does not register — MPEG-2
/// ADTS AAC, which it does not, is common on European radio — leaves it
/// scanning forever.
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Cap on the connect + header-wait phase (`HttpStream::new`). A station that
/// accepts the connection then withholds response headers would otherwise hang
/// the pump forever. This bounds only the tune-in handshake — NOT the audio body,
/// which is an infinite stream and must never be subject to a request timeout.
const HEADER_TIMEOUT: Duration = Duration::from_secs(15);
const TUNE_IN_TIMEOUT: Duration = HEADER_TIMEOUT.saturating_add(PROBE_TIMEOUT);

#[derive(Debug)]
pub(super) enum RadioOpenError {
  InvalidHttpResponse,
  Playlist,
  Hls,
  ProbeTimeout,
}

impl RadioOpenError {
  pub(super) fn message(&self, strings: &InfraStatusStrings) -> &'static str {
    match self {
      Self::InvalidHttpResponse => strings.radio_invalid_http_response,
      Self::Playlist => strings.radio_playlist_unresolved,
      Self::Hls => strings.radio_hls_unsupported,
      Self::ProbeTimeout => strings.radio_probe_timeout,
    }
  }
}

impl fmt::Display for RadioOpenError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.message(&EN))
  }
}

impl Error for RadioOpenError {}

struct CancelDownload(Option<Box<dyn FnOnce() + Send>>);

impl Drop for CancelDownload {
  fn drop(&mut self) {
    if let Some(cancel) = self.0.take() {
      cancel();
    }
  }
}

/// A successfully opened radio stream, ready to hand to
/// [`LocalPlayer::prepare_stream`](crate::infra::audio::LocalPlayer::prepare_stream).
pub struct OpenedStream {
  /// The decodable audio byte stream (ICY metadata already stripped).
  pub reader: Box<dyn StreamReader>,
  /// Stops the background download, which is how a probe that will never
  /// finish is made to let go of the stream.
  ///
  /// It has to be the *download* that stops, not the reader: a probe waiting
  /// for bytes parks inside `read`, so a flag it only checks between reads
  /// would never be seen. Cancelling marks the stream done and wakes every
  /// waiter, so the read returns, the probe hits end-of-stream and gives up,
  /// and the thread and its download go away together.
  cancel: Box<dyn FnOnce() + Send>,
  /// Live now-playing title (`StreamTitle`), updated by the reader as metadata
  /// blocks arrive. Stays `None` for streams without ICY metadata.
  pub now_playing: Arc<Mutex<Option<String>>>,
  /// `type/subtype` from the response Content-Type (e.g. `"audio/mpeg"`),
  /// used to prime rodio's format probe — a live stream has no file extension.
  pub content_type: Option<String>,
  /// Station name self-reported via the `icy-name` header.
  pub station_name: Option<String>,
  startup_buffer: StartupBuffer,
  deadline: Instant,
}

impl OpenedStream {
  pub(super) async fn prepare(self) -> Result<PreparedStream> {
    let cancel = CancelDownload(Some(self.cancel));
    let deadline = self.deadline.min(Instant::now() + PROBE_TIMEOUT);
    if Instant::now() >= deadline {
      return Err(RadioOpenError::ProbeTimeout.into());
    }
    let prepare = async {
      let prepared = tokio::task::spawn_blocking(move || {
        LocalPlayer::prepare_stream(self.reader, self.content_type.as_deref(), None)
      })
      .await??;
      self.startup_buffer.wait().await?;
      Ok::<_, anyhow::Error>(prepared)
    };
    let result = timeout_at(deadline, prepare).await;
    if Instant::now() >= deadline {
      return Err(RadioOpenError::ProbeTimeout.into());
    }
    let prepared = result.map_err(|_| RadioOpenError::ProbeTimeout)??;
    // Keep cancellation armed so retiring the player wakes a blocked reader.
    Ok(prepared.with_cancel(move || drop(cancel)))
  }
}

/// Connect to a radio stream URL and start buffering it.
///
/// Async (the prefetch task runs on the current tokio runtime) and slow on bad
/// networks — await it **without** holding the `App` lock. Dropping the
/// returned reader cancels the background download, so teardown is just
/// "stop the sink" (rodio drops the decoder, the decoder drops the reader).
pub async fn open_radio_stream(url: &str) -> Result<OpenedStream> {
  open_until(url, Instant::now() + TUNE_IN_TIMEOUT).await
}

async fn open_until(url: &str, deadline: Instant) -> Result<OpenedStream> {
  let mut parsed: reqwest::Url = url
    .parse()
    .with_context(|| format!("invalid radio stream URL: {url}"))?;
  let mut headers = reqwest::header::HeaderMap::new();
  // Ask the server to interleave ICY metadata into the stream.
  icy_metadata::add_icy_metadata_header(&mut headers);
  let client = reqwest::Client::builder()
    // radio-browser.info asks clients to identify themselves; icecast servers
    // occasionally reject UA-less requests too.
    .user_agent(concat!("spotatui/", env!("CARGO_PKG_VERSION")))
    .default_headers(headers)
    // Bound the connect phase so a station that never completes the handshake
    // fails fast. Deliberately NO blanket `.timeout()`: the audio body is an
    // infinite stream, and a request timeout would kill playback mid-song. Only
    // the connect + header phase is bounded (via `HEADER_TIMEOUT` below).
    .connect_timeout(CONNECT_TIMEOUT)
    .build()
    .context("building radio stream HTTP client")?;

  let mut followed_playlist = false;
  let (stream, content_type, prefix, started) = loop {
    let mut stream = timeout_at(
      deadline.min(Instant::now() + HEADER_TIMEOUT),
      HttpStream::new(client.clone(), parsed.clone()),
    )
    .await
    .map_err(|_| anyhow!("timed out waiting for radio stream headers"))?
    .map_err(|e| connect_error(e, &parsed))?;
    let content_type = stream
      .content_type()
      .as_ref()
      .map(|ct| format!("{}/{}", ct.r#type, ct.subtype));
    let started = Instant::now();
    match playlist::inspect(
      &mut stream,
      content_type.as_deref(),
      deadline.min(started + HEADER_TIMEOUT),
      followed_playlist,
    )
    .await?
    {
      ResponseBody::Audio(prefix) => break (stream, content_type, prefix, started),
      ResponseBody::Playlist(next) => {
        parsed = next;
        followed_playlist = true;
      }
    }
  };

  let icy_headers = IcyHeaders::parse_from_headers(stream.headers());
  let station_name = icy_headers.name().map(str::to_owned);
  let (download, startup_buffer) = buffer::open(
    stream,
    prefix,
    icy_headers.metadata_interval(),
    icy_headers.bitrate(),
    started,
  )
  .await?;
  let cancel = Box::new(download.cancel());

  let now_playing: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
  let reader: Box<dyn StreamReader> = match icy_headers.metadata_interval() {
    Some(metaint) => {
      let cell = Arc::clone(&now_playing);
      Box::new(IcyMetadataReader::new(
        download,
        Some(metaint),
        move |meta| {
          // Parse errors on one metadata block are transient — keep the last
          // good title rather than blanking the playbar.
          if let Ok(meta) = meta {
            let title = clean_stream_title(meta.stream_title());
            if let Ok(mut np) = cell.lock() {
              *np = title;
            }
          }
        },
      ))
    }
    // No `icy-metaint`: a plain audio stream, pass it through untouched.
    None => Box::new(download),
  };

  Ok(OpenedStream {
    reader,
    cancel,
    now_playing,
    content_type,
    station_name,
    startup_buffer,
    deadline,
  })
}

fn connect_error(error: HttpStreamError<reqwest::Client>, url: &reqwest::Url) -> anyhow::Error {
  if let HttpStreamError::FetchFailure(ref fetch) = error {
    let mut cause = fetch.source();
    while let Some(current) = cause {
      // reqwest exposes the parse failure through its error chain, without a
      // typed status-line error or access to the original bytes.
      if current.to_string() == "invalid HTTP version parsed" {
        return RadioOpenError::InvalidHttpResponse.into();
      }
      cause = current.source();
    }
  }
  anyhow!("connecting to radio stream {url}: {error}")
}

fn clean_stream_title(raw: Option<&str>) -> Option<String> {
  let title = raw?.trim();
  if title.chars().all(|c| c == '-' || c.is_whitespace()) {
    None
  } else {
    Some(title.to_string())
  }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tune_in_tests;

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn blank_stream_titles_clear_to_none() {
    for raw in [None, Some(""), Some("   "), Some("-"), Some(" - ")] {
      assert_eq!(clean_stream_title(raw), None, "{raw:?}");
    }
  }

  #[test]
  fn real_stream_titles_are_trimmed_and_kept() {
    assert_eq!(
      clean_stream_title(Some("  Daft Punk - Get Lucky ")),
      Some("Daft Punk - Get Lucky".to_string())
    );
  }

  /// Spike/smoke test for the load-bearing seam: request ICY metadata through
  /// `stream-download`, read `icy-metaint` off its response headers, and pull
  /// actual audio bytes through the `IcyMetadataReader` stack. SomaFM Groove
  /// Salad is a stable public 128 kbps MP3 ICY stream. Ignored (network); run:
  /// `cargo test --features internet-radio -- --ignored live_stream_opens`
  #[tokio::test(flavor = "multi_thread")]
  #[ignore = "hits the live SomaFM stream"]
  async fn live_stream_opens_with_icy_metadata() {
    let opened = open_radio_stream("https://ice1.somafm.com/groovesalad-128-mp3")
      .await
      .expect("stream should open");

    assert_eq!(
      opened.content_type.as_deref(),
      Some("audio/mpeg"),
      "SomaFM serves MP3"
    );
    assert!(
      opened.station_name.is_some(),
      "SomaFM sends an icy-name header"
    );

    // Reading must yield audio bytes with ICY metadata removed.
    let mut reader = opened.reader;
    let bytes = tokio::task::spawn_blocking(move || {
      let mut buf = vec![0u8; 32 * 1024];
      let mut filled = 0;
      while filled < buf.len() {
        let n = reader.read(&mut buf[filled..]).expect("read stream bytes");
        assert!(n > 0, "live stream must not EOF");
        filled += n;
      }
      buf
    })
    .await
    .unwrap();
    // MP3 audio with the ICY blocks stripped: an ID3 tag or an MPEG frame sync
    // somewhere near the start (frame boundaries need not align with byte 0).
    let looks_like_mp3 = bytes.starts_with(b"ID3")
      || bytes
        .windows(2)
        .take(4096)
        .any(|w| w[0] == 0xFF && (w[1] & 0xE0) == 0xE0);
    assert!(looks_like_mp3, "expected MP3 data after ICY stripping");
  }

  /// End-to-end: open the live stream and decode it through the shared rodio
  /// sink, asserting playback advances and ICY now-playing arrives. Ignored
  /// (needs network **and** an audio output device); run:
  /// `cargo test --features internet-radio -- --ignored live_stream_plays`
  #[tokio::test(flavor = "multi_thread")]
  #[ignore = "hits the live SomaFM stream AND requires an audio output device"]
  async fn live_stream_plays_through_sink() {
    use crate::infra::audio::LocalPlayer;
    use std::time::Duration;

    let opened = open_radio_stream("https://ice1.somafm.com/groovesalad-128-mp3")
      .await
      .expect("stream should open");
    let now_playing = Arc::clone(&opened.now_playing);

    let player = Arc::new(LocalPlayer::new().expect("open default output device"));
    let decode_player = Arc::clone(&player);
    let prepared = opened.prepare().await.expect("stream should decode");
    tokio::task::spawn_blocking(move || {
      decode_player
        .play_prepared(prepared)
        .expect("stream should play");
    })
    .await
    .expect("decode task should not panic");

    assert!(!player.is_paused(), "should be playing after play_prepared");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
      player.position() >= Duration::from_millis(500),
      "live playback position should advance, got {:?}",
      player.position()
    );
    assert!(
      !player.is_finished(),
      "an infinite stream must not report finished"
    );

    // SomaFM interleaves StreamTitle at short intervals; give it a few seconds.
    let mut got_title = false;
    for _ in 0..20 {
      if now_playing.lock().unwrap().is_some() {
        got_title = true;
        break;
      }
      tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(got_title, "ICY StreamTitle should arrive while playing");

    player.stop();
    assert!(player.is_finished(), "stop should clear the sink");
  }
}
