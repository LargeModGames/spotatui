//! Progressive delivery: a track plays while it downloads.
//!
//! `stream-download` writes the bytes of a source's stream into the session's
//! tempfile ([`TempfileStorage`]), blocks the decoder's reads until they exist,
//! and stops the download when the reader is dropped. The session keeps the
//! `NamedTempFile`, so a finished file outlives the reader (repeat-one); a
//! dropped reader leaves it partial, and [`Completion`] tells the two apart.

use std::convert::Infallible;
use std::fs::File;
use std::io::{self, BufReader};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, Context as _, Result};
use stream_download::source::SourceStream;
use stream_download::storage::StorageProvider;
use stream_download::{Settings, StreamDownload};
use tempfile::NamedTempFile;

/// Time without a chunk before `stream-download` asks for a reconnect. Above
/// the HTTP client's request timeout, so a stalled request fails there first
/// and counts as an attempt.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The reader the decoder pulls from; dropping it cancels the download.
pub type TrackReader = StreamDownload<TempfileStorage>;

/// The error of a stream that ran out of attempts. The reader only reports a
/// failed download, so the caller reads the cause here.
pub type Failure = Arc<OnceLock<String>>;

/// Set once every byte of the track is in the tempfile.
pub type Completion = Arc<AtomicBool>;

/// Start the download into `file` and return the decoder's reader, which gives
/// its first byte after `prefetch` bytes.
pub async fn open<S>(stream: S, file: &NamedTempFile, prefetch: u64) -> Result<TrackReader>
where
  S: SourceStream<StreamCreationError = Infallible>,
  S::Error: std::fmt::Debug + Send,
{
  let storage = TempfileStorage::new(file).context("reopening stream file")?;
  let settings = Settings::default()
    .prefetch_bytes(prefetch)
    .retry_timeout(STALL_TIMEOUT);
  StreamDownload::from_stream(stream, storage, settings)
    .await
    .map_err(|e| anyhow!("{e}"))
}

/// Storage over the session's own tempfile: one reopened handle for the
/// download's writes and one for the decoder's reads.
pub struct TempfileStorage {
  reader: File,
  writer: File,
}

impl TempfileStorage {
  fn new(file: &NamedTempFile) -> io::Result<Self> {
    Ok(Self {
      reader: file.reopen()?,
      writer: file.reopen()?,
    })
  }
}

impl StorageProvider for TempfileStorage {
  type Reader = BufReader<File>;
  type Writer = File;

  fn into_reader_writer(
    self,
    _content_length: Option<u64>,
  ) -> io::Result<(Self::Reader, Self::Writer)> {
    Ok((BufReader::new(self.reader), self.writer))
  }
}
