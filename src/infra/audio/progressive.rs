//! Progressive delivery: a track plays while it downloads.
//!
//! `stream-download` writes the bytes of a source's stream into the session's
//! tempfile ([`TempfileStorage`]), blocks the decoder's reads until they exist,
//! and stops the download when the reader is dropped. The session keeps the
//! `NamedTempFile`, so a finished file outlives the reader (repeat-one); a
//! dropped reader leaves it partial, and [`Completion`] tells the two apart.

use std::convert::Infallible;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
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

/// Opens a fragmented MP4 file before all of it is there.
///
/// The decoder looks at each fragment of a file that can seek before it plays.
/// Until it goes back to the start, this reader shows all the audio as one
/// unused box, so there is nothing to wait for.
#[cfg(feature = "youtube-music")]
pub struct QuickOpen<R> {
  inner: R,
  /// Where the first fragment starts.
  audio: u64,
  length: u64,
  at: u64,
  is_hidden: bool,
  was_skipped: bool,
}

#[cfg(feature = "youtube-music")]
impl<R> QuickOpen<R> {
  pub fn new(inner: R, audio: u64, length: u64) -> Self {
    let fits = length > audio + 8 && u32::try_from(length - audio).is_ok();
    Self {
      inner,
      audio,
      length,
      at: 0,
      is_hidden: fits,
      was_skipped: false,
    }
  }
}

#[cfg(feature = "youtube-music")]
impl<R: Read> Read for QuickOpen<R> {
  fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
    if self.is_hidden && self.at >= self.audio {
      self.was_skipped = true;
      let size = (self.length - self.audio) as u32;
      let mut header = [0; 8];
      header[..4].copy_from_slice(&size.to_be_bytes());
      header[4..].copy_from_slice(b"free");
      let rest = usize::try_from(self.length.saturating_sub(self.at)).unwrap_or(usize::MAX);
      let count = buffer.len().min(rest);
      let offset = (self.at - self.audio) as usize;
      for (index, byte) in buffer[..count].iter_mut().enumerate() {
        *byte = header.get(offset + index).copied().unwrap_or(0);
      }
      self.at += count as u64;
      return Ok(count);
    }
    let limit = if self.is_hidden {
      buffer.len().min((self.audio - self.at) as usize)
    } else {
      buffer.len()
    };
    let count = self.inner.read(&mut buffer[..limit])?;
    self.at += count as u64;
    Ok(count)
  }
}

#[cfg(feature = "youtube-music")]
impl<R: Read + Seek> Seek for QuickOpen<R> {
  fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
    let target = match position {
      SeekFrom::Start(target) => Some(target),
      SeekFrom::Current(change) => self.at.checked_add_signed(change),
      SeekFrom::End(change) => self.length.checked_add_signed(change),
    };
    let target = target.ok_or(io::ErrorKind::InvalidInput)?;
    if self.was_skipped && target < self.audio {
      self.is_hidden = false;
    }
    if !self.is_hidden || target < self.audio {
      self.inner.seek(SeekFrom::Start(target))?;
    }
    self.at = target;
    Ok(target)
  }
}
