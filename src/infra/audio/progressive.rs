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

/// The longest jump forward that reads the bytes on its way: from one fragment of
/// ten seconds to the next, at 256 kbit/s. Many new requests are slower.
const SHORT_JUMP: u64 = 256 * 1024;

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
/// unused box, so there is nothing to wait for. A file whose audio starts at its
/// end is read without a change.
pub struct QuickOpen<R> {
  inner: R,
  /// Where the first fragment starts.
  audio: u64,
  length: u64,
  at: u64,
  is_hidden: bool,
  was_skipped: bool,
}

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
      match target.checked_sub(self.at) {
        Some(jump @ 1..=SHORT_JUMP) => {
          io::copy(&mut self.inner.by_ref().take(jump), &mut io::sink())?;
        }
        _ => {
          self.inner.seek(SeekFrom::Start(target))?;
        }
      }
    }
    self.at = target;
    Ok(target)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A download that needs a new request for a jump past its loaded part.
  struct Download {
    file: io::Cursor<Vec<u8>>,
    loaded: u64,
    requests: usize,
  }

  impl Read for Download {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
      let count = self.file.read(buffer)?;
      self.loaded = self.loaded.max(self.file.position());
      Ok(count)
    }
  }

  impl Seek for Download {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
      let target = self.file.seek(position)?;
      if target > self.loaded {
        self.requests += 1;
        self.loaded = target;
      }
      Ok(target)
    }
  }

  fn open_download(length: u32) -> QuickOpen<Download> {
    let data = (0..length).map(|n| (n % 251) as u8).collect();
    let download = Download {
      file: io::Cursor::new(data),
      loaded: 0,
      requests: 1,
    };
    QuickOpen::new(download, u64::from(length), u64::from(length))
  }

  #[test]
  fn a_walk_over_the_fragments_stays_in_one_request() {
    let mut reader = open_download(6_400_000);
    // Ten seconds at 256 kbit/s. The decoder reads 64 KiB of each fragment.
    for fragment in 1..20u64 {
      reader.read_exact(&mut [0; 65_536]).unwrap();
      let at = reader.seek(SeekFrom::Current(320_000 - 65_536)).unwrap();
      assert_eq!(at, fragment * 320_000);
    }
    let mut byte = [0];
    reader.read_exact(&mut byte).unwrap();
    assert_eq!(u64::from(byte[0]), 19 * 320_000 % 251);
    assert_eq!(reader.inner.requests, 1);
  }

  #[test]
  fn a_long_jump_does_not_load_what_it_passes() {
    let mut reader = open_download(3_000_000);
    reader.seek(SeekFrom::Start(2_000_000)).unwrap();
    assert_eq!(reader.inner.requests, 2);
    reader.seek(SeekFrom::Start(100)).unwrap();
    assert_eq!(reader.inner.requests, 2);
    let mut byte = [0];
    reader.read_exact(&mut byte).unwrap();
    assert_eq!(byte[0], 100);
  }
}
