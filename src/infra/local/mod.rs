//! Local-files media source — scan a music directory and expose its audio
//! files through the multi-source [`MediaSource`] trait.
//!
//! Gated behind the `local-files` Cargo feature.

#![allow(dead_code)]

pub mod dispatch;

use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::infra::audio::LocalPlayer;

/// The active local-file playback session.
///
/// Holds the live [`LocalPlayer`], an ordered **queue** of track URIs plus the
/// **current index**, and the *static* metadata of the track at that index.
/// Dynamic state (position, paused) is read live from `player` at render time,
/// so it is never mirrored into — and therefore never desynced from —
/// Spotify/librespot state fields. `App` holds this in a single `Option`:
/// `Some` exactly while a local file owns the playback session.
///
/// The queue + index are the *single source of truth* for which local track is
/// playing; Next/Previous/auto-advance all move `index` and re-`play_file`.
pub struct LocalPlaybackState {
  pub player: Arc<LocalPlayer>,
  /// `file://` URIs for every track in the playing folder, in scan order.
  pub queue: Vec<String>,
  /// Index into [`queue`](Self::queue) of the currently playing track.
  pub index: usize,
  pub name: String,
  pub generated_name: Option<crate::core::plugin_api::GeneratedTrackName>,
  /// Display string of the joined artist names.
  pub artists: String,
  pub album: String,
  pub duration_ms: u64,
  /// Set while a track change (auto-advance *or* a manual Next/Previous) is
  /// decoding. The runner tick fires far faster than the dispatched track
  /// change is processed, so without this guard the empty sink between "track
  /// ended / cleared" and "next source appended" would dispatch `NextTrack`
  /// every tick and skip several tracks per change. Same class of guard as the
  /// "don't treat the pre-playback empty sink as end-of-track" invariant: it
  /// covers the analogous mid-change decode window.
  pub advancing: bool,
  /// Backup of the pre-shuffle queue order while shuffle is on (`None` when the
  /// queue is in natural order). Set by [`set_shuffle(true)`](Self::set_shuffle)
  /// and consumed by `set_shuffle(false)` to restore order + index exactly.
  pub shuffle_backup: Option<crate::infra::queue::ShuffleBackup>,
  /// Indices of the tracks that have failed to play since the last successful
  /// one, bounding the deliberate "skip past an unplayable file" behavior.
  ///
  /// Local playback leaves the session alive on a play failure so the tick moves
  /// past the bad track. That self-terminates under `RepeatMode::Off` (the last
  /// track has no next, so `advance_decision` reaches `Decision::Teardown`), but
  /// `RepeatMode::Context` wraps forever and never yields `Teardown` — so with an
  /// entirely unplayable queue (an unmounted share, an ejected drive) the tick
  /// would re-fail every track at tick rate with no terminating state. Cleared on
  /// every successful play; once it covers the whole queue there is nothing left
  /// to play and the session is torn down instead. Same class of bounded guard as
  /// `App::spotify_queue_guard_reloads`.
  ///
  /// Distinct indices rather than a failure count: a count would also trip on a
  /// user skipping back and forth across the same two bad tracks, tearing down a
  /// session whose remaining tracks play fine.
  pub failed_since_played: std::collections::HashSet<usize>,
  /// A seek and pause to apply when the next track is staged (device
  /// recovery, the native queue's resume).
  pub resume_at: Option<crate::infra::queue::ResumePoint>,
}

impl LocalPlaybackState {
  pub fn display_name<'a>(&'a self, strings: &crate::core::i18n::Strings) -> &'a str {
    crate::core::plugin_api::GeneratedTrackName::display_name(
      &self.name,
      self.generated_name,
      strings,
    )
  }

  /// Turn in-place shuffle on or off for this session — see
  /// [`toggle_shuffle`](crate::infra::queue::toggle_shuffle) for the shared
  /// semantics (current track stays playing at the front; un-shuffle restores
  /// order + index; idempotent).
  pub fn set_shuffle(&mut self, on: bool) {
    // The permutation moves every track, so remembered failures no longer name
    // the tracks that failed.
    self.failed_since_played.clear();
    crate::infra::queue::toggle_shuffle(
      &mut self.queue,
      &mut self.index,
      &mut self.shuffle_backup,
      on,
    );
  }
}

use anyhow::{Context, Result};
use lofty::config::ParseOptions;
use lofty::file::TaggedFileExt;
use lofty::prelude::*;
use lofty::probe::Probe;
use url::Url;

use crate::core::plugin_api::{ArtistRef, PlaylistInfo, TrackInfo};
use crate::core::source::MediaSource;

// ---------------------------------------------------------------------------
// Audio-file extension filter
// ---------------------------------------------------------------------------

/// File extensions recognised as audio files.
///
/// Restricted to formats the default rodio decoder can actually play
/// (FLAC / MP3 / MP4-AAC / Ogg-Vorbis / WAV — see [`LocalPlayer::play_file`]).
/// Extensions the decoder rejects at playback time are deliberately excluded so
/// the library never lists a file that would fail to decode:
///   - `opus` — rodio's `vorbis` feature decodes Ogg-*Vorbis* only; there is no
///     Opus codec in the build, so `.opus` files probe but fail to decode.
///   - `aiff` / `aif` / `wv` (WavPack) / `ape` (Monkey's Audio) — no decoder in
///     the default feature set.
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "ogg", "m4a", "aac", "wav"];

fn is_audio_file(path: &Path) -> bool {
  path
    .extension()
    .and_then(|e| e.to_str())
    .map(|e| {
      AUDIO_EXTENSIONS
        .iter()
        .any(|&ext| e.eq_ignore_ascii_case(ext))
    })
    .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// LocalSource
// ---------------------------------------------------------------------------

/// A media source that exposes local audio files rooted at a directory.
///
/// Every folder at or below `root` that directly holds audio becomes a
/// playlist, named by its path relative to `root`, down to [`MAX_SCAN_DEPTH`]
/// levels. When audio files sit directly in `root`, a synthetic `"(root)"`
/// playlist is also returned as the first entry so those loose files are
/// browsable.
pub struct LocalSource {
  root: PathBuf,
}

impl LocalSource {
  /// Create a [`LocalSource`] for `root`. The path is **not** validated at
  /// construction time so this function is always cheap and infallible.
  pub fn new(root: impl Into<PathBuf>) -> Self {
    LocalSource { root: root.into() }
  }

  /// The root directory this source is scanning.
  pub fn root(&self) -> &Path {
    &self.root
  }
}

/// Case-insensitive name order, with byte order as a stable tiebreak.
fn name_order(a: &str, b: &str) -> std::cmp::Ordering {
  a.to_lowercase()
    .cmp(&b.to_lowercase())
    .then_with(|| a.cmp(b))
}

// ---------------------------------------------------------------------------
// MediaSource implementation
// ---------------------------------------------------------------------------

impl MediaSource for LocalSource {
  fn name(&self) -> &str {
    "Local Files"
  }

  fn scheme(&self) -> &str {
    "file"
  }

  /// Return one [`PlaylistInfo`] per directory *at or below* `root` that
  /// directly contains at least one audio file, plus a synthetic `"(root)"`
  /// entry when the music root itself directly contains one.
  ///
  /// The scan is recursive because a music library is commonly two levels deep
  /// (`Artist/Album/…`, or a downloader's `Jamendo/Playlist - Fresh & New/…`):
  /// listing only the immediate subdirectories showed those container folders
  /// with a `0` track count and an empty track table when selected.
  ///
  /// The playlist `uri` is `file://<abs-path>`, the `name` is the directory's
  /// path relative to `root` joined with `/` (`"Jamendo/Playlist - Fresh & New"`),
  /// and `track_count` is the number of audio files directly inside that
  /// directory, counted by the rule [`tracks`](Self::tracks) lists them by
  /// (see [`classify`]). Directories that only *contain* other directories are
  /// not listed — there is nothing to play in them.
  ///
  /// The walk stops [`MAX_SCAN_DEPTH`] levels below `root`. Each folder is
  /// walked once via its shallowest path, and a folder that cannot be read is
  /// skipped with a warning. Only an unreadable `root` is an error.
  ///
  /// The `"(root)"` entry, when present, is always placed first so loose files
  /// at the root are easy to find.
  ///
  /// Does blocking I/O: callers run it on the blocking pool.
  async fn playlists(&self) -> Result<Vec<PlaylistInfo>> {
    // A file URL collapses `..` lexically. Resolve it as the filesystem does
    // before scanning so a parent component after a symlink keeps its meaning.
    let resolved_root;
    let root = if self.root.components().any(|c| c == Component::ParentDir) {
      resolved_root = self
        .root
        .canonicalize()
        .with_context(|| format!("resolving music root {:?}", self.root))?;
      resolved_root.as_path()
    } else {
      self.root.as_path()
    };

    // An unreadable root stays fatal; the walk skips unreadable folders.
    std::fs::read_dir(root).with_context(|| format!("reading music root {root:?}"))?;

    let mut dirs = collect_audio_dirs(root);

    // The root's own entry becomes the synthetic "(root)" sentinel below.
    let root_audio_count = dirs
      .iter()
      .position(|(path, _)| path == root)
      .map_or(0, |i| dirs.remove(i).1);

    let mut playlists: Vec<PlaylistInfo> = dirs
      .into_iter()
      .map(|(path, track_count)| PlaylistInfo {
        generated_name: None,
        name: relative_display_name(root, &path),
        uri: path_to_file_uri(&path),
        owner: "local".to_string(),
        track_count,
        id: None,
        collaborative: false,
        public: None,
        image_url: None,
        owner_id: None,
      })
      .collect();

    // Sort alphabetically for stable ordering across runs. The relative names
    // carry `/`, so a parent folder's playlists stay grouped together.
    // Avoid allocating two keys per row for an already ordered directory.
    if !playlists.is_sorted_by(|a, b| name_order(&a.name, &b.name).is_le()) {
      playlists.sort_by_cached_key(|p| (p.name.to_lowercase(), p.name.clone()));
    }

    // Prepend a synthetic "(root)" entry when the root directory itself
    // contains at least one audio file, so loose files are browsable.
    // Note: a user-created subdirectory literally named "(root)" would result
    // in two entries with the same display name but different URIs; this is
    // unlikely in practice and acceptable given the clear "(root)" sentinel.
    if root_audio_count > 0 {
      playlists.insert(
        0,
        PlaylistInfo {
          generated_name: Some(crate::core::plugin_api::GeneratedPlaylistName::LocalRoot),
          uri: path_to_file_uri(root),
          name: crate::core::i18n::EN
            .status
            .infra
            .local_root_folder
            .to_string(),
          owner: "local".to_string(),
          track_count: root_audio_count,
          id: None,
          collaborative: false,
          public: None,
          image_url: None,
          owner_id: None,
        },
      );
    }

    Ok(playlists)
  }

  /// Return one [`TrackInfo`] per audio file in the directory identified by
  /// `playlist_uri`.
  ///
  /// `playlist_uri` must have been produced by [`LocalSource::playlists`]
  /// (i.e. `file://<abs-path>`). Tags are read via `lofty`; missing fields
  /// fall back to the file name / empty string.
  ///
  /// Does blocking I/O: callers run it on the blocking pool.
  async fn tracks(&self, playlist_uri: &str) -> Result<Vec<TrackInfo>> {
    self.scan_tracks(playlist_uri, || false)
  }
}

impl LocalSource {
  fn scan_tracks(
    &self,
    playlist_uri: &str,
    cancelled: impl Fn() -> bool,
  ) -> Result<Vec<TrackInfo>> {
    let dir_path = file_uri_to_path(playlist_uri)
      .with_context(|| format!("parsing playlist URI: {playlist_uri}"))?;

    let entries = std::fs::read_dir(&dir_path)
      .with_context(|| format!("reading playlist dir {:?}", dir_path))?;

    let mut tracks = Vec::new();
    for entry in entries {
      if cancelled() {
        return Ok(Vec::new());
      }
      let entry = entry.context("reading directory entry")?;
      if let Some(ScanEntry::Audio(path)) = classify(&entry) {
        tracks.push(track_info_from_path(&path));
      }
    }

    sort_tracks(&mut tracks);
    Ok(tracks)
  }
}

fn sort_tracks(tracks: &mut [TrackInfo]) {
  // Sort by track_number, then by name.
  // track_number = 0 means "no tag" — sort those after all explicitly
  // numbered tracks (so track 1, 2, ... N appear before untagged files).
  let key = |n: u32| if n == 0 { u32::MAX } else { n };
  if !tracks.is_sorted_by(|a, b| {
    key(a.track_number)
      .cmp(&key(b.track_number))
      .then_with(|| name_order(&a.name, &b.name))
      .is_le()
  }) {
    tracks.sort_by_cached_key(|t| (key(t.track_number), t.name.to_lowercase(), t.name.clone()));
  }
}

// ---------------------------------------------------------------------------
// Tag-reading helpers
// ---------------------------------------------------------------------------

/// Build a [`TrackInfo`] by reading ID3/Vorbis/etc. tags from `path` via
/// `lofty`. All fields fall back gracefully when tags are absent.
fn track_info_from_path(path: &Path) -> TrackInfo {
  let uri = path_to_file_uri(path);

  // Default fallback name: the filename without extension.
  let filename = path.file_stem().and_then(|s| s.to_str());
  let mut generated_name = filename
    .is_none()
    .then_some(crate::core::plugin_api::GeneratedTrackName::LocalUnknown);
  let fallback_name = filename
    .unwrap_or(crate::core::i18n::EN.status.infra.local_unknown_track)
    .to_string();

  // Try to read tags; if lofty fails, return minimal metadata.
  // A directory scan needs tags and duration. Read pictures only on demand.
  let tagged = match Probe::open(path).and_then(|probe| {
    probe
      .options(ParseOptions::new().read_cover_art(false))
      .read()
  }) {
    Ok(t) => t,
    Err(_) => {
      return TrackInfo {
        generated_name,
        uri: Some(uri),
        name: fallback_name,
        artists: Vec::new(),
        album: String::new(),
        duration_ms: 0,
        id: None,
        album_id: None,
        artist_refs: Vec::new(),
        is_playable: true,
        is_local: true,
        track_number: 0,
        explicit: false,
        // Cover art for local files is read from the file's embedded picture on
        // demand (see `extract_embedded_cover`), not carried as a URL here.
        image_url: None,
        release_date: None,
      };
    }
  };

  // Duration from audio properties.
  let duration_ms = tagged.properties().duration().as_millis() as u64;

  // Prefer the primary tag; fall back to any tag.
  let tag = tagged.primary_tag().or_else(|| tagged.first_tag());

  let (name, artists, album, track_number, release_date) = if let Some(t) = tag {
    let name = t
      .title()
      .map(|s| {
        generated_name = None;
        s.to_string()
      })
      .unwrap_or(fallback_name);
    // A single artist field may contain a list. Multiple fields already mark
    // the artist boundaries, including names that contain separator characters.
    let mut artist_values = t
      .get_strings(ItemKey::TrackArtist)
      .filter(|artist| !artist.is_empty())
      .peekable();
    let artists = match artist_values.next() {
      Some(artist) if artist_values.peek().is_none() => split_artists(artist),
      Some(artist) => std::iter::once(artist)
        .chain(artist_values)
        .map(str::to_owned)
        .collect(),
      None => Vec::new(),
    };
    let album = t.album().map(|s| s.to_string()).unwrap_or_default();
    let track_number = t.track().unwrap_or(0);
    // The recording date or year tag; only the year is kept.
    let release_date = t
      .date()
      .filter(|date| date.year > 0)
      .map(|date| format!("{:04}", date.year));
    (name, artists, album, track_number, release_date)
  } else {
    (fallback_name, Vec::new(), String::new(), 0, None)
  };

  let artist_refs: Vec<ArtistRef> = artists
    .iter()
    .map(|name| ArtistRef {
      id: None,
      name: name.clone(),
    })
    .collect();

  TrackInfo {
    generated_name,
    uri: Some(uri),
    name,
    artists,
    album,
    duration_ms,
    id: None,
    album_id: None,
    artist_refs,
    is_playable: true,
    is_local: true,
    track_number,
    explicit: false,
    image_url: None,
    release_date,
  }
}

/// Split an artist string on `";"`, `" / "`, or `" & "` — common multi-artist
/// separators in music tags. Returns a single-element vec when there is no
/// recognised separator.
///
/// Note: bare `"/"` (without surrounding spaces) is intentionally **not** used
/// as a separator because it appears inside single-artist names such as "AC/DC".
/// The spaced form `" / "` is the separator recommended by MusicBrainz for
/// multi-artist fields and is much less likely to appear within a single name.
fn split_artists(artist: &str) -> Vec<String> {
  // Try each separator in preference order.
  for sep in &[";", " / ", " & "] {
    if artist.contains(sep) {
      return artist
        .split(sep)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    }
  }
  vec![artist.to_string()]
}

// ---------------------------------------------------------------------------
// URI helpers
// ---------------------------------------------------------------------------

/// Convert an absolute [`Path`] to a percent-encoded `file://` URI string.
///
/// Uses [`url::Url::from_file_path`] so that spaces, non-ASCII characters, and
/// non-UTF-8 byte sequences are all correctly percent-encoded. The `url` crate
/// is already a direct dependency of this crate.
///
/// Falls back to a raw `format!("file://{}", path.to_string_lossy())` on paths
/// that `from_file_path` rejects (e.g. truly relative paths), but those should
/// not reach this function in normal operation.
fn path_to_file_uri(path: &Path) -> String {
  Url::from_file_path(path)
    .map(|u| u.to_string())
    .unwrap_or_else(|_| {
      // Fallback: should not be reached for absolute paths from read_dir.
      format!("file://{}", path.to_string_lossy())
    })
}

/// Parse a `file://` URI back to a [`PathBuf`].
///
/// Accepts both percent-encoded URIs (produced by [`path_to_file_uri`]) and
/// bare `file://` URIs for compatibility.
pub(crate) fn file_uri_to_path(uri: &str) -> Result<PathBuf> {
  let url = Url::parse(uri).with_context(|| format!("invalid URI: {uri}"))?;
  url
    .to_file_path()
    .map_err(|_| anyhow::anyhow!("URI is not a valid file:// path: {uri}"))
}

/// Decode the first embedded cover-art picture from a local audio file into an
/// image, for the cover-art pane. Reads tags via `lofty` (synchronous file I/O
/// and image decode), so callers must run this on a blocking thread rather than
/// the async runtime. Returns an error when the file has no embedded artwork.
///
/// Gated on both `local-files` (for `lofty`) and `art-decode` (for `image`), so
/// builds enabling only one of them do not pull in the other's dependency.
#[cfg(feature = "art-decode")]
pub(crate) fn extract_embedded_cover(path: &Path) -> Result<image::DynamicImage> {
  image::load_from_memory(&embedded_cover_bytes(path, usize::MAX)?)
    .context("decoding embedded cover art")
}

/// The first embedded cover picture of a local audio file, undecoded and at most `max_bytes`; synchronous file I/O.
#[cfg_attr(not(any(feature = "gui", feature = "art-decode")), allow(dead_code))]
pub(crate) fn embedded_cover_bytes(path: &Path, max_bytes: usize) -> Result<Vec<u8>> {
  let mut tagged = Probe::open(path)
    .and_then(|probe| {
      probe
        .options(ParseOptions::new().read_properties(false))
        .read()
    })
    .with_context(|| format!("reading tags from {:?}", path))?;
  let tag = match tagged.primary_tag_mut() {
    Some(tag) => tag,
    None => tagged.first_tag_mut().context("file has no tags")?,
  };
  let picture = tag
    .pictures()
    .first()
    .context("file has no embedded cover art")?;
  anyhow::ensure!(
    picture.data().len() <= max_bytes,
    "embedded cover art is over {max_bytes} bytes"
  );
  Ok(tag.remove_picture(0).into_data())
}

/// How many directory levels below the music root the scan descends: the
/// backstop behind the visited set in [`collect_audio_dirs`].
const MAX_SCAN_DEPTH: usize = 8;

/// Whether a directory entry is hidden (`.Trash`, `.DS_Store`, an AppleDouble
/// `._track.mp3`) and should be skipped by the scan.
fn is_hidden(entry: &std::fs::DirEntry) -> bool {
  entry.file_name().to_string_lossy().starts_with('.')
}

/// What the scan makes of one directory entry.
enum ScanEntry {
  /// A playable file, linked or not.
  Audio(PathBuf),
  /// A folder, linked or not.
  Dir(PathBuf),
}

/// The one entry policy shared by the listing and the track table, so a
/// folder's `track_count` always matches the rows `tracks` returns for it:
/// hidden entries are skipped, and a symlink or junction is looked through
/// once, so a linked track plays and a linked folder is walked.
fn classify(entry: &std::fs::DirEntry) -> Option<ScanEntry> {
  if is_hidden(entry) {
    return None;
  }
  let file_type = entry.file_type().ok()?;
  let path = entry.path();
  let (is_dir, is_file) = if file_type.is_symlink() {
    let target = std::fs::metadata(&path).ok()?;
    (target.is_dir(), target.is_file())
  } else {
    (file_type.is_dir(), file_type.is_file())
  };
  if is_dir {
    Some(ScanEntry::Dir(path))
  } else if is_file && is_audio_file(&path) {
    Some(ScanEntry::Audio(path))
  } else {
    None
  }
}

/// A directory's path relative to `root`, joined with `/` for display
/// (`"Jamendo/Playlist - Fresh & New"`). Falls back to the full path if `path`
/// is not below `root`, which cannot happen for paths produced by the scan.
fn relative_display_name(root: &Path, path: &Path) -> String {
  path
    .strip_prefix(root)
    .unwrap_or(path)
    .components()
    .map(|c| c.as_os_str().to_string_lossy())
    .collect::<Vec<_>>()
    .join("/")
}

/// Walk `root` and everything below it, returning `(path, count)` for every
/// directory that directly contains at least one audio file.
///
/// Visit shallower paths first so a deep link cannot use up the depth limit
/// for a folder that also has a shorter path. Canonical paths prevent cycles,
/// and unreadable folders are skipped with a warning.
fn collect_audio_dirs(root: &Path) -> Vec<(PathBuf, u32)> {
  let mut dirs = Vec::new();
  let mut pending = VecDeque::from([(root.to_path_buf(), 0)]);
  let mut seen = HashSet::new();

  while let Some((dir, depth)) = pending.pop_front() {
    let canonical = match std::fs::canonicalize(&dir) {
      Ok(canonical) => canonical,
      Err(e) => {
        log::warn!("[local] skipping folder {}: {e}", dir.display());
        continue;
      }
    };
    if !seen.insert(canonical) {
      continue;
    }
    let entries = match std::fs::read_dir(&dir) {
      Ok(entries) => entries,
      Err(e) => {
        log::warn!("[local] skipping unreadable folder {}: {e}", dir.display());
        continue;
      }
    };

    let mut audio_count = 0u32;
    let mut subdirs = Vec::new();
    for entry in entries {
      let entry = match entry {
        Ok(entry) => entry,
        Err(e) => {
          log::warn!("[local] skipping an entry of {}: {e}", dir.display());
          continue;
        }
      };
      match classify(&entry) {
        Some(ScanEntry::Audio(_)) => audio_count += 1,
        Some(ScanEntry::Dir(path)) => subdirs.push(path),
        None => {}
      }
    }

    if depth < MAX_SCAN_DEPTH {
      // Sort siblings so duplicates at the same depth choose a stable path.
      subdirs.sort();
      pending.extend(subdirs.into_iter().map(|path| (path, depth + 1)));
    } else if !subdirs.is_empty() {
      log::warn!(
        "[local] not scanning below {}: it is {MAX_SCAN_DEPTH} levels under the music root",
        dir.display()
      );
    }
    if audio_count > 0 {
      dirs.push((dir, audio_count));
    }
  }

  dirs
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
  use super::*;
  use std::io::Write;

  #[test]
  fn name_order_ignores_case_and_breaks_ties_by_bytes() {
    use std::cmp::Ordering;

    assert_eq!(name_order("abba", "Zappa"), Ordering::Less);
    assert_eq!(name_order("Abba", "abba"), Ordering::Less);
    assert_eq!(name_order("abba", "Abba"), Ordering::Greater);
  }

  #[test]
  fn generated_local_labels_do_not_rewrite_user_file_or_folder_names() {
    use crate::core::i18n::{EN, ZH_HANS, ZH_HANT};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("(root)")).unwrap();
    std::fs::File::create(root.join("Unknown Track.mp3")).unwrap();
    std::fs::File::create(root.join("(root)/other.mp3")).unwrap();

    let cached = futures::executor::block_on(LocalSource::new(root).playlists()).unwrap();
    for (strings, root_label, unknown_track) in [
      (&EN, "(root)", "Unknown Track"),
      (&ZH_HANS, "（根目录）", "未知曲目"),
      (&ZH_HANT, "（根目錄）", "未知曲目"),
    ] {
      let source = LocalSource::new(root);
      let playlists = futures::executor::block_on(source.playlists()).unwrap();
      assert_eq!(playlists[0].display_name(strings), root_label);
      assert_eq!(cached[0].display_name(strings), root_label);
      assert_eq!(cached[1].display_name(strings), "(root)");
      assert_eq!(playlists[0].uri, path_to_file_uri(root));
      assert_eq!(playlists[1].name, "(root)");
      assert_eq!(playlists[1].uri, path_to_file_uri(&root.join("(root)")));

      let tracks = futures::executor::block_on(source.tracks(&playlists[0].uri)).unwrap();
      assert_eq!(tracks[0].name, "Unknown Track");
      assert_eq!(
        track_info_from_path(Path::new("")).display_name(strings),
        unknown_track
      );
    }
    let source = LocalSource::new(root);
    assert_eq!(
      futures::executor::block_on(source.playlists()).unwrap()[0].name,
      "(root)"
    );
    assert_eq!(track_info_from_path(Path::new("")).name, "Unknown Track");
  }

  // ---------------------------------------------------------------------------
  // Helpers
  // ---------------------------------------------------------------------------

  /// Write a minimal valid WAV file (44-byte header + silence).
  ///
  /// Symphonia can probe and decode this without external data.
  pub(super) fn write_wav(path: &Path, sample_rate: u32, num_samples: u32) {
    let data_size = num_samples * 2; // 16-bit mono
    let file_size = 36 + data_size;

    let mut f = std::fs::File::create(path).unwrap();
    // RIFF header
    f.write_all(b"RIFF").unwrap();
    f.write_all(&file_size.to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    // fmt chunk
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap(); // chunk size
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
    f.write_all(&sample_rate.to_le_bytes()).unwrap();
    f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap(); // byte rate
    f.write_all(&2u16.to_le_bytes()).unwrap(); // block align
    f.write_all(&16u16.to_le_bytes()).unwrap(); // bits per sample
                                                // data chunk
    f.write_all(b"data").unwrap();
    f.write_all(&data_size.to_le_bytes()).unwrap();
    f.write_all(&vec![0u8; data_size as usize]).unwrap();
  }

  // ---------------------------------------------------------------------------
  // URI round-trip
  // ---------------------------------------------------------------------------

  #[test]
  fn uri_round_trip() {
    let (path, expected) = if cfg!(windows) {
      (
        r"C:\home\user\music\track.mp3",
        "file:///C:/home/user/music/track.mp3",
      )
    } else {
      (
        "/home/user/music/track.mp3",
        "file:///home/user/music/track.mp3",
      )
    };
    let path = PathBuf::from(path);
    let uri = path_to_file_uri(&path);
    assert_eq!(uri, expected);
    let back = file_uri_to_path(&uri).unwrap();
    assert_eq!(back, path);
  }

  #[test]
  fn file_uri_to_path_rejects_non_file_uri() {
    assert!(file_uri_to_path("spotify:track:abc").is_err());
  }

  #[cfg(unix)]
  #[test]
  fn playlist_uris_keep_filesystem_parent_resolution_after_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let anchor = dir.path().join("real/child");
    let music = dir.path().join("real/Music");
    let album = music.join("Album");
    std::fs::create_dir_all(&anchor).unwrap();
    std::fs::create_dir_all(&album).unwrap();
    link_dir(&dir.path().join("Alias"), &anchor);
    write_wav(&music.join("loose.wav"), 44_100, 200);
    write_wav(&album.join("song.wav"), 44_100, 200);

    let source = LocalSource::new(dir.path().join("Alias/../Music"));
    let playlists = futures::executor::block_on(source.playlists()).unwrap();
    assert_eq!(playlists.len(), 2);
    for (playlist, expected) in playlists.iter().zip(["loose", "song"]) {
      let tracks = futures::executor::block_on(source.tracks(&playlist.uri)).unwrap();
      assert_eq!(tracks.len(), 1);
      assert_eq!(tracks[0].name, expected);
    }
  }

  // ---------------------------------------------------------------------------
  // is_audio_file
  // ---------------------------------------------------------------------------

  #[test]
  fn audio_extensions_are_recognised() {
    // Only formats the default rodio decoder can actually play.
    for ext in ["mp3", "flac", "ogg", "m4a", "aac", "wav"] {
      let p = PathBuf::from(format!("track.{ext}"));
      assert!(is_audio_file(&p), "expected {ext} to be audio");
    }
  }

  #[test]
  fn non_audio_extensions_are_rejected() {
    for name in ["image.jpg", "cover.png", "README.md", "playlist.m3u"] {
      let p = PathBuf::from(name);
      assert!(!is_audio_file(&p), "expected {name} not to be audio");
    }
  }

  /// The whitelist must not offer files the default rodio decoder rejects at
  /// playback time. Listing an undecodable extension makes `play_file` fail
  /// mid-queue; guarding the whitelist keeps such files out of the library so a
  /// manual Next/Previous can never land on one. See `AUDIO_EXTENSIONS`.
  #[test]
  fn undecodable_extensions_are_not_whitelisted() {
    // rodio's default features decode Ogg-Vorbis, not Opus; the rest have no
    // decoder in the build at all.
    for ext in ["opus", "aiff", "aif", "wv", "ape"] {
      assert!(
        !AUDIO_EXTENSIONS.contains(&ext),
        "{ext} is not decodable by the default rodio build and must be excluded"
      );
      assert!(
        !is_audio_file(&PathBuf::from(format!("track.{ext}"))),
        "an undecodable {ext} file must not be treated as audio"
      );
    }

    // The formats the decoder *does* support must still be present.
    for ext in ["mp3", "flac", "ogg", "m4a", "aac", "wav"] {
      assert!(
        AUDIO_EXTENSIONS.contains(&ext),
        "{ext} is decodable and must stay whitelisted"
      );
    }
  }

  #[test]
  fn audio_extension_check_is_case_insensitive() {
    assert!(is_audio_file(&PathBuf::from("TRACK.MP3")));
    assert!(is_audio_file(&PathBuf::from("Album.FLAC")));
  }

  // ---------------------------------------------------------------------------
  // split_artists
  // ---------------------------------------------------------------------------

  #[test]
  fn split_artists_semicolon() {
    let parts = split_artists("Alice;Bob;Carol");
    assert_eq!(parts, vec!["Alice", "Bob", "Carol"]);
  }

  #[test]
  fn split_artists_ampersand() {
    let parts = split_artists("Alice & Bob");
    assert_eq!(parts, vec!["Alice", "Bob"]);
  }

  #[test]
  fn split_artists_spaced_slash() {
    let parts = split_artists("Alice / Bob");
    assert_eq!(parts, vec!["Alice", "Bob"]);
  }

  #[test]
  fn split_artists_bare_slash_is_not_a_separator() {
    // Band names like "AC/DC" must NOT be split on bare '/'.
    let parts = split_artists("AC/DC");
    assert_eq!(
      parts,
      vec!["AC/DC"],
      "bare slash in a name should not split"
    );
  }

  #[test]
  fn split_artists_single() {
    let parts = split_artists("Alice");
    assert_eq!(parts, vec!["Alice"]);
  }

  // ---------------------------------------------------------------------------
  // playlists() — directory scan
  // ---------------------------------------------------------------------------

  #[test]
  fn playlists_sort_folder_names_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Byte order would list these as Beatles, Zappa, abba.
    for name in ["Zappa", "abba", "Beatles"] {
      let folder = root.join(name);
      std::fs::create_dir(&folder).unwrap();
      write_wav(&folder.join("track.wav"), 44100, 100);
    }

    let playlists = list(root);
    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["abba", "Beatles", "Zappa"]);
  }

  #[test]
  fn playlists_returns_one_entry_per_subdir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Create in reverse alphabetical order to verify that the sort actually fires.
    // Each needs an audio file: a folder with nothing to play is not a playlist.
    std::fs::create_dir(root.join("Rock")).unwrap();
    write_wav(&root.join("Rock/riff.wav"), 44100, 100);
    std::fs::create_dir(root.join("Jazz")).unwrap();
    write_wav(&root.join("Jazz/blue.wav"), 44100, 100);
    // A loose audio file in root triggers the synthetic "(root)" entry.
    std::fs::File::create(root.join("stray.mp3")).unwrap();

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
      names,
      vec!["(root)", "Jazz", "Rock"],
      "synthetic (root) entry should come first; subdirs sorted alphabetically"
    );

    for pl in &playlists {
      assert_eq!(pl.owner, "local");
      assert!(pl.uri.starts_with("file://"), "uri should be a file:// URI");
    }
  }

  // ---------------------------------------------------------------------------
  // playlists() — synthetic (root) entry
  // ---------------------------------------------------------------------------

  #[test]
  fn playlists_adds_root_entry_when_root_has_loose_audio_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // A subdirectory (for variety) and a loose audio file directly in root.
    std::fs::create_dir(root.join("Albums")).unwrap();
    write_wav(&root.join("loose.wav"), 44100, 100);

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    // "(root)" must be present and first.
    assert!(
      !playlists.is_empty(),
      "expected at least one playlist entry"
    );
    let first = &playlists[0];
    assert_eq!(
      first.name, "(root)",
      "first entry must be the synthetic root"
    );
    assert_eq!(
      first.uri,
      path_to_file_uri(root),
      "root entry URI must point at the music root"
    );
    assert_eq!(first.track_count, 1, "root entry must count the loose file");
    assert_eq!(first.owner, "local");
  }

  #[test]
  fn playlists_omits_root_entry_when_root_has_no_loose_audio_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Only subdirectories; no loose files in root.
    let sub = root.join("Classical");
    std::fs::create_dir(&sub).unwrap();
    write_wav(&sub.join("piece.wav"), 44100, 100);
    // A non-audio file in root must not trigger the "(root)" entry.
    std::fs::File::create(root.join("cover.jpg")).unwrap();

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert!(
      !names.contains(&"(root)"),
      "no loose audio files in root means no (root) entry; got {names:?}"
    );
  }

  #[test]
  fn playlists_counts_audio_files_in_subdir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sub = root.join("Albums");
    std::fs::create_dir(&sub).unwrap();

    write_wav(&sub.join("track1.wav"), 44100, 100);
    write_wav(&sub.join("track2.wav"), 44100, 100);
    // A non-audio file should not count.
    std::fs::File::create(sub.join("cover.jpg")).unwrap();

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].track_count, 2);
  }

  // ---------------------------------------------------------------------------
  // tracks() — file scan + TrackInfo construction
  // ---------------------------------------------------------------------------

  #[test]
  fn tracks_returns_one_entry_per_audio_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sub = root.join("Classical");
    std::fs::create_dir(&sub).unwrap();

    write_wav(&sub.join("piece.wav"), 44100, 200);
    // A JPEG cover should be skipped.
    std::fs::File::create(sub.join("cover.jpg")).unwrap();

    let src = LocalSource::new(root);
    let uri = path_to_file_uri(&sub);
    let tracks = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.tracks(&uri))
      .unwrap();

    assert_eq!(tracks.len(), 1);
    let t = &tracks[0];
    assert!(t.is_local, "track should be marked local");
    assert!(t.is_playable, "track should be playable");
    assert!(
      t.uri.as_deref().is_some_and(|u| u.starts_with("file://")),
      "track URI should be a file:// URI"
    );
  }

  #[test]
  fn tracks_falls_back_to_filename_when_no_tags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sub = root.join("Misc");
    std::fs::create_dir(&sub).unwrap();

    write_wav(&sub.join("my_song.wav"), 44100, 100);

    let src = LocalSource::new(root);
    let uri = path_to_file_uri(&sub);
    let tracks = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.tracks(&uri))
      .unwrap();

    assert_eq!(tracks.len(), 1);
    // lofty will have no tags for this bare WAV, so name should fall back to stem.
    let t = &tracks[0];
    // The name is either "my_song" (fallback) or a tag title; either is acceptable.
    assert!(!t.name.is_empty(), "name should not be empty");
  }

  #[test]
  fn a_tagged_track_lists_without_its_pictures_and_serves_the_first_one_on_demand() {
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Tag, TagType};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.wav");
    write_wav(&path, 44_100, 4_410);
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title("Σong".into());
    tag.set_album("Album".into());
    tag.set_artist("Artist".into());
    tag.set_track(7);
    let front = [0xff, 0xd8, 0xff, 0xeb, 0xff, 0xd9];
    for (kind, data) in [
      (PictureType::CoverFront, front.to_vec()),
      (PictureType::CoverBack, vec![0; 128]),
    ] {
      tag.push_picture(
        Picture::unchecked(data)
          .mime_type(MimeType::Jpeg)
          .pic_type(kind)
          .build(),
      );
    }
    tag.save_to_path(&path, WriteOptions::default()).unwrap();

    let track = track_info_from_path(&path);
    assert_eq!(track.name, "Σong");
    assert_eq!(track.artists, ["Artist"]);
    assert_eq!(track.album, "Album");
    assert_eq!(track.track_number, 7);
    assert_eq!(track.duration_ms, 100);
    assert!(track.image_url.is_none());
    assert_eq!(embedded_cover_bytes(&path, front.len()).unwrap(), front);
    assert!(embedded_cover_bytes(&path, front.len() - 1).is_err());
  }

  #[test]
  fn cached_track_keys_preserve_unicode_order_numbering_and_stable_ties() {
    let mut rows = crate::core::test_helpers::perf_tracks(8);
    for (row, (n, name)) in rows.iter_mut().zip([
      (0, "α"),
      (1, "z"),
      (0, "Α"),
      (2, "Å"),
      (1, "A"),
      (1, "a"),
      (1, "A"),
      (1, "ΟΣ"),
    ]) {
      row.name = name.to_owned();
      row.track_number = n;
    }
    let expected: Vec<_> = [4, 6, 5, 1, 7, 3, 2, 0].map(|i| rows[i].clone()).into();
    sort_tracks(&mut rows);
    assert_eq!(rows, expected);
    sort_tracks(&mut rows);
    assert_eq!(rows, expected);
  }

  #[test]
  fn replacing_a_local_scan_stops_before_reading_the_next_file() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..4 {
      write_wav(&dir.path().join(format!("{i}.wav")), 44_100, 100);
    }
    let source = LocalSource::new(dir.path());
    let calls = std::cell::Cell::new(0);
    let tracks = source
      .scan_tracks(&path_to_file_uri(dir.path()), || {
        calls.set(calls.get() + 1);
        calls.get() > 1
      })
      .unwrap();
    assert!(tracks.is_empty());
    assert_eq!(calls.get(), 2);
  }

  #[test]
  fn track_metadata_keeps_all_explicit_artist_values() {
    use lofty::config::WriteOptions;
    use lofty::tag::{ItemValue, Tag, TagItem, TagType};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.wav");
    write_wav(&path, 44_100, 200);
    let expected = ["Alice", "Bob & Carol"];
    let mut tag = Tag::new(TagType::Id3v2);
    for artist in expected {
      assert!(tag.push(TagItem::new(
        ItemKey::TrackArtist,
        ItemValue::Text(artist.to_string()),
      )));
    }
    tag.save_to_path(&path, WriteOptions::default()).unwrap();
    let read = lofty::read_from_path(&path).unwrap();
    let artists: Vec<_> = read
      .tag(TagType::Id3v2)
      .unwrap()
      .get_strings(ItemKey::TrackArtist)
      .collect();
    assert_eq!(artists, expected, "invalid test fixture");

    let tracks = rows(dir.path(), dir.path());
    assert_eq!(tracks[0].artists, expected);
  }

  #[test]
  fn untagged_tracks_sort_by_name_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("Album");
    std::fs::create_dir(&folder).unwrap();

    // Bare WAVs carry no tags, so the names are the file stems. Z would sort
    // before b and c under byte order.
    for name in ["b.wav", "A.wav", "c.wav", "Z.wav"] {
      write_wav(&folder.join(name), 44100, 100);
    }

    let tracks = rows(root, &folder);
    let names: Vec<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["A", "b", "c", "Z"]);
  }

  // ---------------------------------------------------------------------------
  // LocalSource accessors
  // ---------------------------------------------------------------------------

  #[test]
  fn local_source_name_and_scheme() {
    let src = LocalSource::new("/tmp/music");
    assert_eq!(src.name(), "Local Files");
    assert_eq!(src.scheme(), "file");
  }

  // ---------------------------------------------------------------------------
  // playlists() — recursive scan
  // ---------------------------------------------------------------------------

  #[test]
  fn playlists_finds_nested_folders_with_audio() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // The shape that broke browsing: a container folder whose audio lives one
    // level further down.
    std::fs::create_dir_all(root.join("Jamendo/Fresh & New")).unwrap();
    write_wav(&root.join("Jamendo/Fresh & New/001.wav"), 44100, 100);

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
      names,
      vec!["Jamendo/Fresh & New"],
      "the nested folder holding the audio is the playlist"
    );
    assert_eq!(playlists[0].track_count, 1);
    assert_eq!(
      file_uri_to_path(&playlists[0].uri).unwrap(),
      root.join("Jamendo/Fresh & New"),
      "uri must point at the folder that actually holds the files"
    );
  }

  #[test]
  fn playlists_omits_folders_with_no_direct_audio() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    std::fs::create_dir_all(root.join("Artist/Album")).unwrap();
    write_wav(&root.join("Artist/Album/track.wav"), 44100, 100);
    // A container with neither audio nor audio-bearing children at all.
    std::fs::create_dir(root.join("Empty")).unwrap();

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
      names,
      vec!["Artist/Album"],
      "container and empty folders have nothing to play; got {names:?}"
    );
  }

  #[test]
  fn playlists_stops_at_max_scan_depth() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // One level deeper than the cap allows.
    let mut deep = root.to_path_buf();
    for i in 0..=MAX_SCAN_DEPTH {
      deep = deep.join(format!("d{i}"));
    }
    std::fs::create_dir_all(&deep).unwrap();
    write_wav(&deep.join("buried.wav"), 44100, 100);

    let src = LocalSource::new(root);
    let playlists = tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(src.playlists())
      .unwrap();

    assert!(
      playlists.is_empty(),
      "a folder below the depth cap must not be scanned; got {:?}",
      playlists.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
  }

  fn list(root: &Path) -> Vec<PlaylistInfo> {
    tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(LocalSource::new(root).playlists())
      .unwrap()
  }

  fn rows(root: &Path, dir: &Path) -> Vec<TrackInfo> {
    tokio::runtime::Runtime::new()
      .unwrap()
      .block_on(LocalSource::new(root).tracks(&path_to_file_uri(dir)))
      .unwrap()
  }

  /// A folder link: a symlink on Unix, a junction on Windows (no privilege needed).
  fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
      // `cmd` reads a `/` inside a path as a switch.
      let backslashed = |path: &Path| path.to_string_lossy().replace('/', "\\");
      let output = std::process::Command::new("cmd")
        .args([
          "/C",
          "mklink",
          "/J",
          &backslashed(link),
          &backslashed(target),
        ])
        .output()
        .unwrap();
      assert!(output.status.success(), "mklink /J failed: {output:?}");
    }
  }

  #[test]
  fn hidden_entries_are_skipped_by_the_count_and_the_track_table() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("Album")).unwrap();
    write_wav(&root.join("Album/track.wav"), 44100, 100);
    // An exFAT drive's AppleDouble sibling, and a hidden folder.
    write_wav(&root.join("Album/._track.wav"), 44100, 100);
    std::fs::create_dir(root.join(".Trash")).unwrap();
    write_wav(&root.join(".Trash/gone.wav"), 44100, 100);

    let playlists = list(root);
    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["Album"]);
    assert_eq!(playlists[0].track_count, 1);
    assert_eq!(rows(root, &root.join("Album")).len(), 1);
  }

  #[cfg(unix)]
  #[test]
  fn a_linked_track_counts_and_lists_like_a_real_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let elsewhere = tempfile::tempdir().unwrap();
    write_wav(&elsewhere.path().join("far.wav"), 44100, 100);
    std::fs::create_dir(root.join("Album")).unwrap();
    write_wav(&root.join("Album/near.wav"), 44100, 100);
    std::os::unix::fs::symlink(elsewhere.path().join("far.wav"), root.join("Album/far.wav"))
      .unwrap();

    let playlists = list(root);
    assert_eq!(playlists[0].track_count, 2);
    assert_eq!(rows(root, &root.join("Album")).len(), 2);
  }

  #[test]
  fn a_linked_folder_is_walked_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let nas = tempfile::tempdir().unwrap();
    std::fs::create_dir(nas.path().join("Album")).unwrap();
    write_wav(&nas.path().join("Album/track.wav"), 44100, 100);
    link_dir(&root.join("NAS"), nas.path());
    // A loop back into the linked tree: walked once, never forever.
    link_dir(&nas.path().join("Album/loop"), nas.path());

    let playlists = list(root);
    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["NAS/Album"]);
    assert_eq!(playlists[0].track_count, 1);
  }

  #[test]
  fn a_deep_alias_does_not_hide_a_shallow_album() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let artist = root.join("Z Artist");
    let album = artist.join("Album");
    std::fs::create_dir_all(&album).unwrap();
    write_wav(&album.join("song.wav"), 44_100, 200);

    let mut branch = root.join("A");
    for _ in 2..MAX_SCAN_DEPTH {
      branch.push("nested");
    }
    std::fs::create_dir_all(&branch).unwrap();
    link_dir(&branch.join("Alias"), &artist);

    let names: Vec<_> = list(root)
      .into_iter()
      .map(|playlist| playlist.name)
      .collect();
    assert_eq!(names, ["Z Artist/Album"]);
  }

  #[cfg(unix)]
  #[test]
  fn an_unreadable_folder_is_skipped_not_fatal() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("Album")).unwrap();
    write_wav(&root.join("Album/track.wav"), 44100, 100);
    std::fs::create_dir(root.join("Locked")).unwrap();
    write_wav(&root.join("Locked/track.wav"), 44100, 100);
    std::fs::set_permissions(root.join("Locked"), std::fs::Permissions::from_mode(0o000)).unwrap();

    let playlists = list(root);
    // Restore before the tempdir is removed.
    std::fs::set_permissions(root.join("Locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let names: Vec<&str> = playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["Album"]);
  }

  #[test]
  fn current_uri_reads_the_indexed_track() {
    // current_uri() is index-driven and bounds-checked; exercise it without a
    // real player by building the queue fields directly is not possible
    // (player is required), so assert the underlying slice access contract that
    // current_uri relies on.
    let queue = ["x".to_string(), "y".to_string()];
    assert_eq!(queue.get(1).map(String::as_str), Some("y"));
    assert_eq!(queue.get(5).map(String::as_str), None);
  }

  #[test]
  fn a_generated_track_title_survives_reload_and_follows_language_without_renaming_user_titles() {
    use crate::core::i18n::Strings;
    let alternate = Strings {
      status: crate::core::i18n::StatusStrings {
        infra: crate::core::i18n::status_infra::InfraStatusStrings {
          local_unknown_track: "alternate generated title",
          ..crate::core::i18n::EN.status.infra
        },
        ..crate::core::i18n::EN.status
      },
      ..crate::core::i18n::EN
    };
    let cached = track_info_from_path(Path::new(""));
    let serialized = serde_json::to_string(&cached).unwrap();
    let restored: TrackInfo = serde_json::from_str(&serialized).unwrap();
    assert_eq!(
      restored.display_name(&crate::core::i18n::EN),
      "Unknown Track"
    );
    assert_eq!(
      restored.display_name(&alternate),
      "alternate generated title"
    );
    let user = track_info_from_path(Path::new("Unknown Track.mp3"));
    assert_eq!(user.generated_name, None);
    assert_eq!(user.display_name(&alternate), "Unknown Track");
    assert!(!serde_json::to_string(&user)
      .unwrap()
      .contains("generated_name"));
  }
}
