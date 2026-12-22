//! The audio file of a track as a stream for [`crate::infra::audio::progressive`].

use std::convert::Infallible;
use std::io;
use std::ops::Range;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};

use anyhow::Context as _;
use bytes::Bytes;
use futures::Stream;
use stream_download::source::{ContentLength, SourceStream, StreamOutcome};
use tempfile::NamedTempFile;
use ytmusic::playback::ByteStream;
use ytmusic::YtMusic;

use crate::infra::audio::progressive::{self, Completion, Failure};
use crate::infra::progressive_playback::OpenTrack;

/// Two seconds of audio, so the first sound does not wait for more.
const PREFETCH_BYTES: u64 = 32 * 1024;

/// Open the track at `uri` for the progressive session. The lookup and the
/// audio never carry the account.
pub async fn open_track(client: &YtMusic, uri: &str) -> anyhow::Result<OpenTrack> {
  let id = super::video_id(uri).context("not a YouTube Music track")?;
  let playback = client.playback(&id).await?;
  let format = playback
    .best_aac(None)
    .ok_or_else(|| ytmusic::Error::Unplayable {
      reason: ytmusic::UnplayableReason::NoOpenFile,
    })?;
  let file = NamedTempFile::new().context("creating temp file for the YouTube Music stream")?;
  let audio = client.stream(&id, format);
  let length = audio.len();
  let stream = FileStream::new(length, move |range| audio.read(range));
  Ok(OpenTrack {
    failure: stream.failure(),
    complete: stream.completion(),
    reader: progressive::open(stream, &file, PREFETCH_BYTES).await?,
    file,
    mime: "audio/mp4",
    length,
    fragments: format.index_range.as_ref().map(|range| range.end),
    quality: Some(format!("AAC {}", format.bitrate / 1000)),
  })
}

/// Opens a byte range of the file. It retries and renews the address itself.
type OpenRange = Box<dyn Fn(Range<u64>) -> ByteStream + Send + Sync>;

pub struct FileStream {
  open: OpenRange,
  length: u64,
  /// The next byte, and the end of the range in work.
  at: u64,
  end: u64,
  /// Never locked: the player asks for a type that threads can share.
  bytes: Mutex<Option<ByteStream>>,
  failure: Failure,
  complete: Completion,
}

impl FileStream {
  pub fn new(length: u64, open: impl Fn(Range<u64>) -> ByteStream + Send + Sync + 'static) -> Self {
    Self {
      open: Box::new(open),
      length,
      at: 0,
      end: length,
      bytes: Mutex::new(None),
      failure: Failure::default(),
      complete: Completion::default(),
    }
  }

  pub fn failure(&self) -> Failure {
    Arc::clone(&self.failure)
  }

  pub fn completion(&self) -> Completion {
    Arc::clone(&self.complete)
  }

  fn restart(&mut self, start: u64, end: u64) -> io::Result<()> {
    if let Some(message) = self.failure.get() {
      return Err(io::Error::other(message.clone()));
    }
    self.at = start;
    self.end = end.min(self.length);
    self.bytes = Mutex::new(None);
    Ok(())
  }
}

impl Stream for FileStream {
  type Item = ytmusic::Result<Bytes>;

  fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
    let this = &mut *self;
    if this.failure.get().is_some() || this.at >= this.end {
      return Poll::Ready(None);
    }
    let bytes = this
      .bytes
      .get_mut()
      .unwrap()
      .get_or_insert_with(|| (this.open)(this.at..this.end));
    let item = ready!(bytes.as_mut().poll_next(cx));
    match &item {
      Some(Ok(chunk)) => this.at += chunk.len() as u64,
      Some(Err(error)) => {
        log::warn!("[ytmusic] stream stopped at byte {}: {error}", this.at);
        let _ = this.failure.set(error.to_string());
      }
      None => {
        let _ = this.failure.set("the audio ended too early".to_string());
      }
    }
    Poll::Ready(item)
  }
}

impl SourceStream for FileStream {
  type Params = Self;
  type StreamCreationError = Infallible;

  async fn create(params: Self) -> Result<Self, Infallible> {
    Ok(params)
  }

  fn content_length(&self) -> ContentLength {
    ContentLength::Static(self.length)
  }

  async fn seek_range(&mut self, start: u64, end: Option<u64>) -> io::Result<()> {
    self.restart(start, end.unwrap_or(self.length))
  }

  async fn reconnect(&mut self, current_position: u64) -> io::Result<()> {
    self.restart(current_position, self.end)
  }

  fn supports_seek(&self) -> bool {
    true
  }

  /// `stream-download` reports `Ok` only after it filled every skipped range.
  async fn on_finish(&mut self, result: io::Result<()>, outcome: StreamOutcome) -> io::Result<()> {
    if result.is_ok() && matches!(outcome, StreamOutcome::Completed) {
      self.complete.store(true, Ordering::Release);
    }
    result
  }
}

#[cfg(test)]
mod tests {
  use std::io::{Read, Seek, SeekFrom};

  use futures::StreamExt;

  use super::*;

  fn data() -> Vec<u8> {
    (0..300_000u32).map(|n| (n % 251) as u8).collect()
  }

  /// A server that sends `limit` bytes, and then nothing more until a new request.
  fn stream_with_gate(limit: usize) -> (FileStream, Arc<Mutex<Vec<Range<u64>>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let stream = FileStream::new(data().len() as u64, move |range| {
      log.lock().unwrap().push(range.clone());
      let part = data()[range.start as usize..range.end as usize].to_vec();
      let part = part[..part.len().min(limit)].to_vec();
      let chunks: Vec<_> = part
        .chunks(10_000)
        .map(|c| Ok(Bytes::copy_from_slice(c)))
        .collect();
      Box::pin(futures::stream::iter(chunks).chain(futures::stream::pending()))
    });
    (stream, asked)
  }

  #[tokio::test(flavor = "multi_thread")]
  async fn a_read_to_the_end_completes_the_file() {
    let (stream, _) = stream_with_gate(usize::MAX);
    let complete = stream.completion();
    let file = NamedTempFile::new().unwrap();
    let mut reader = progressive::open(stream, &file, 1_000).await.unwrap();
    let read = tokio::task::spawn_blocking(move || {
      let mut all = Vec::new();
      reader.read_to_end(&mut all).unwrap();
      all
    });
    assert_eq!(read.await.unwrap(), data());
    assert!(complete.load(Ordering::Acquire));
    assert_eq!(std::fs::read(file.path()).unwrap(), data());
  }

  #[tokio::test(flavor = "multi_thread")]
  async fn a_seek_past_the_loaded_part_asks_for_that_part() {
    let (stream, asked) = stream_with_gate(50_000);
    let file = NamedTempFile::new().unwrap();
    let mut reader = progressive::open(stream, &file, 1_000).await.unwrap();
    let read = tokio::task::spawn_blocking(move || {
      let mut part = [0; 100];
      reader.seek(SeekFrom::Start(200_000)).unwrap();
      reader.read_exact(&mut part).unwrap();
      part.to_vec()
    });
    assert_eq!(read.await.unwrap(), data()[200_000..200_100]);
    assert_eq!(asked.lock().unwrap().last().unwrap().start, 200_000);
  }

  #[tokio::test]
  async fn a_failed_stream_keeps_its_cause_and_stops() {
    let mut stream = FileStream::new(100, |_| {
      let failed = ytmusic::Error::Unplayable {
        reason: ytmusic::UnplayableReason::Private,
      };
      Box::pin(futures::stream::iter([Err(failed)]))
    });
    let failure = stream.failure();
    assert!(stream.next().await.unwrap().is_err());
    assert!(stream.next().await.is_none());
    assert!(failure.get().unwrap().contains("private"));
    assert!(stream.reconnect(0).await.is_err());
  }
}
