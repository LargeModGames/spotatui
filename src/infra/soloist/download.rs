//! Gets the official Soloist build for this system from Spotify's CDN when the user asks.
//! spotatui never hosts or bundles the binary.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::core::app::App;
use crate::core::user_config::UserConfig;

const CDN: &str = "https://soloist-builds.spotifycdn.com/";
const BUILD_MARKER: &str = ".spotatui-managed-download";
const RETIRED_PREFIX: &str = ".spotatui-retired-";
/// A cap on the archive, far above a real build, so a bad response cannot fill the disk.
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const BINARY: &str = if cfg!(windows) {
  "soloist.exe"
} else {
  "soloist"
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
  /// Spotify publishes no build for this OS and CPU.
  NoBuild,
  Failed(String),
}

fn failed(error: impl std::error::Error) -> Failure {
  let mut message = error.to_string();
  let mut source = error.source();
  while let Some(cause) = source {
    message.push_str(": ");
    message.push_str(&cause.to_string());
    source = cause.source();
  }
  Failure::Failed(message)
}

/// The archive Spotify publishes for `os` and `arch`, in `std::env::consts` names.
pub fn archive_name(os: &str, arch: &str) -> Option<&'static str> {
  match (os, arch) {
    ("linux", "x86_64") => Some("soloist_release_x86_64.tar.gz"),
    ("linux", "aarch64") => Some("soloist_release_arm64.tar.gz"),
    ("linux", "arm") => Some("soloist_release_arm32.tar.gz"),
    ("macos", "aarch64") => Some("soloist_release_osx_arm64.tar.gz"),
    ("windows", "x86_64") => Some("soloist_release_windows_x86_64.zip"),
    _ => None,
  }
}

/// The share of `total` in whole percent; `None` when the size is unknown.
fn percent(received: u64, total: Option<u64>) -> Option<u8> {
  let total = total.filter(|total| *total > 0)?;
  Some((received.min(total) * 100 / total) as u8)
}

/// The binary in an extracted archive, at most three folders down.
fn find_binary(dir: &Path, depth: u8) -> Option<PathBuf> {
  let entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
  if let Some(entry) = entries
    .iter()
    .find(|entry| entry.file_name() == BINARY && entry.path().is_file())
  {
    return Some(entry.path());
  }
  if depth == 0 {
    return None;
  }
  entries
    .iter()
    .filter(|entry| entry.path().is_dir())
    .find_map(|entry| find_binary(&entry.path(), depth - 1))
}

/// Download, extract, and return the new binary; the App then saves its path.
pub async fn run(app: Arc<Mutex<App>>) {
  let result = install(&app).await;
  if let Err(Failure::Failed(error)) = &result {
    log::warn!("soloist: download failed: {error}");
  }
  let start = app.lock().await.soloist_download_finished(result);
  if let Some(start) = start {
    super::startup::deferred_soloist_startup(app, start);
  }
}

async fn install(app: &Arc<Mutex<App>>) -> Result<PathBuf, Failure> {
  let name = archive_name(std::env::consts::OS, std::env::consts::ARCH).ok_or(Failure::NoBuild)?;
  let root = crate::core::paths::soloist_bin_dir()
    .ok_or_else(|| Failure::Failed("no state directory".to_string()))?;
  let stamp = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|since| since.as_secs())
    .unwrap_or_default();
  let url = format!("{CDN}{name}");
  install_from(&root, name, stamp, async |archive| {
    fetch(app, &url, archive).await
  })
  .await
}

async fn install_from(
  root: &Path,
  name: &str,
  stamp: u64,
  fetch_archive: impl AsyncFnOnce(&Path) -> Result<(), Failure>,
) -> Result<PathBuf, Failure> {
  let dir = reserve_build_dir(root, stamp).await.map_err(failed)?;
  let archive = dir.join(format!(".{name}"));
  let result = async {
    fetch_archive(&archive).await?;
    extract(&archive, &dir).await?;
    let binary =
      find_binary(&dir, 3).ok_or_else(|| Failure::Failed(format!("no {BINARY} in {name}")))?;
    // Mark a build only after extraction and binary discovery have succeeded.
    tokio::fs::OpenOptions::new()
      .write(true)
      .create_new(true)
      .open(dir.join(BUILD_MARKER))
      .await
      .map_err(failed)?;
    Ok(binary)
  }
  .await;
  let _ = tokio::fs::remove_file(&archive).await;
  match &result {
    Ok(binary) => {
      log::info!("soloist: downloaded {name} to {}", binary.display());
    }
    Err(_) => {
      let _ = tokio::fs::remove_dir_all(&dir).await;
    }
  }
  result
}

fn build_stamp(name: &OsStr) -> Option<u64> {
  let name = name.to_str()?;
  let stamp: u64 = name.parse().ok()?;
  (name == stamp.to_string()).then_some(stamp)
}

/// Reserve a fresh path newer than the builds already on disk, even if the clock went back.
async fn reserve_build_dir(root: &Path, now: u64) -> std::io::Result<PathBuf> {
  tokio::fs::create_dir_all(root).await?;
  // The state directory can have a symlinked ancestor. Save the same path
  // spelling that the managed-build check uses later.
  let root = tokio::fs::canonicalize(root).await?;
  let mut entries = tokio::fs::read_dir(&root).await?;
  let mut stamp = now;
  while let Some(entry) = entries.next_entry().await? {
    if let Some(existing) = build_stamp(&entry.file_name()) {
      stamp = stamp.max(existing.saturating_add(1));
    }
  }
  loop {
    let dir = root.join(stamp.to_string());
    match tokio::fs::create_dir(&dir).await {
      Ok(()) => return Ok(dir),
      Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
        stamp = stamp.checked_add(1).ok_or(error)?;
      }
      Err(error) => return Err(error),
    }
  }
}

async fn fetch(app: &Arc<Mutex<App>>, url: &str, to: &Path) -> Result<(), Failure> {
  let client = reqwest::Client::builder()
    .user_agent(concat!("spotatui/", env!("CARGO_PKG_VERSION")))
    .connect_timeout(Duration::from_secs(15))
    .read_timeout(Duration::from_secs(30))
    // The archive is wanted as it is, also when another crate turns `gzip` on.
    .no_gzip()
    .build()
    .map_err(failed)?;
  let mut response = client
    .get(url)
    .send()
    .await
    .and_then(reqwest::Response::error_for_status)
    .map_err(failed)?;
  let total = response.content_length();
  let too_large = || {
    Failure::Failed(format!(
      "the archive is larger than {MAX_ARCHIVE_BYTES} bytes"
    ))
  };
  if total.is_some_and(|total| total > MAX_ARCHIVE_BYTES) {
    return Err(too_large());
  }
  let mut file = tokio::fs::File::create(to).await.map_err(failed)?;
  let mut received = 0;
  let mut shown = 0;
  while let Some(chunk) = response.chunk().await.map_err(failed)? {
    received += chunk.len() as u64;
    if received > MAX_ARCHIVE_BYTES {
      return Err(too_large());
    }
    file.write_all(&chunk).await.map_err(failed)?;
    if let Some(now) = percent(received, total).filter(|now| *now >= shown + 10) {
      shown = now;
      app.lock().await.soloist_download_progress(now);
    }
  }
  file.flush().await.map_err(failed)
}

/// The system tar reads both archive kinds: Windows 10 and later ship bsdtar, which reads zip.
async fn extract(archive: &Path, into: &Path) -> Result<(), Failure> {
  // A GNU tar earlier on PATH (Git for Windows) cannot read zip.
  #[cfg(windows)]
  let program = std::env::var_os("SystemRoot")
    .map(|root| Path::new(&root).join("System32").join("tar.exe"))
    .unwrap_or_else(|| PathBuf::from("tar"));
  // The system tar first, so a `tar` earlier on PATH does not see the archive; NixOS has none there.
  #[cfg(not(windows))]
  let program = ["/usr/bin/tar", "/bin/tar"]
    .iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
    .unwrap_or_else(|| PathBuf::from("tar"));
  let mut command = tokio::process::Command::new(program);
  command
    .arg("-xf")
    .arg(archive)
    .arg("-C")
    .arg(into)
    .stdin(Stdio::null())
    .kill_on_drop(true);
  #[cfg(windows)]
  command.creation_flags(super::supervisor::CREATE_NO_WINDOW);
  let output = command.output().await.map_err(failed)?;
  if output.status.success() {
    return Ok(());
  }
  let stderr = String::from_utf8_lossy(&output.stderr);
  Err(Failure::Failed(format!("tar: {}", stderr.trim())))
}

/// A download does not retire the binary the supervisor can still restart.
pub(super) async fn prune_after_start(
  app: Arc<Mutex<App>>,
  root: PathBuf,
  binary: PathBuf,
  link: Arc<super::SoloistLink>,
) {
  if let Err(error) = tokio::task::spawn_blocking(move || {
    let (config_path, config_revision) = {
      let app = app.blocking_lock();
      if !is_selected(&app, &binary, &link) {
        return;
      }
      let Some(paths) = &app.user_config.path_to_config else {
        return;
      };
      (
        paths.config_file_path.clone(),
        app.user_config.config_save_revision(),
      )
    };

    let Ok(real_root) = root.canonicalize() else {
      return;
    };
    let Some(current) = current_managed_build(&root, &real_root, &binary) else {
      return;
    };
    if UserConfig::saved_soloist_path(&config_path)
      .as_deref()
      .map(Path::new)
      != Some(&binary)
    {
      return;
    }

    sweep_retired_builds(&real_root);
    let older = older_managed_builds(&real_root, current);
    if older.is_empty() {
      return;
    }

    // Reserve a sibling directory so retirement never overwrites another path.
    let retired = real_root.join(format!("{RETIRED_PREFIX}{:016x}", rand::random::<u64>()));
    if let Err(error) = std::fs::create_dir(&retired) {
      log::warn!("soloist: could not stage old builds for cleanup: {error}");
      return;
    }
    for dir in older {
      let app = app.blocking_lock();
      if !is_selected(&app, &binary, &link)
        || app.user_config.config_save_revision() != config_revision
        || !app
          .user_config
          .path_to_config
          .as_ref()
          .is_some_and(|paths| paths.config_file_path == config_path)
      {
        break;
      }
      if managed_build_dir(&dir) {
        let name = dir.file_name().expect("a child of soloist-bin has a name");
        if let Err(error) = std::fs::rename(&dir, retired.join(name)) {
          log::debug!("soloist: could not retire {}: {error}", dir.display());
        }
      }
    }
    // Settings may take the App lock again while the retired files are removed.
    remove_retired_builds(&retired);
  })
  .await
  {
    log::warn!("soloist: build cleanup task failed: {error}");
  }
}

fn is_selected(app: &App, binary: &Path, link: &Arc<super::SoloistLink>) -> bool {
  app.is_current_soloist(link)
    && app.soloist_engine_selected()
    && app
      .user_config
      .behavior
      .soloist_path
      .as_deref()
      .map(Path::new)
      == Some(binary)
}

fn current_managed_build(root: &Path, real_root: &Path, binary: &Path) -> Option<u64> {
  if binary.file_name() != Some(OsStr::new(BINARY)) {
    return None;
  }
  let (current, relative) = build_location(root, real_root, binary)?;
  // A configured symlink may depend on older directories along its chain.
  if binary.canonicalize().ok()? != real_root.join(relative)
    || !managed_build_dir(&real_root.join(current.to_string()))
  {
    return None;
  }
  Some(current)
}

fn older_managed_builds(root: &Path, current: u64) -> Vec<PathBuf> {
  let Ok(entries) = std::fs::read_dir(root) else {
    return Vec::new();
  };
  entries
    .flatten()
    .filter(|entry| build_stamp(&entry.file_name()).is_some_and(|stamp| stamp < current))
    .map(|entry| entry.path())
    .filter(|dir| managed_build_dir(dir))
    .collect()
}

fn sweep_retired_builds(root: &Path) {
  let Ok(entries) = std::fs::read_dir(root) else {
    return;
  };
  for entry in entries.flatten() {
    let name = entry.file_name();
    let Some(suffix) = name
      .to_str()
      .and_then(|name| name.strip_prefix(RETIRED_PREFIX))
    else {
      continue;
    };
    if suffix.len() != 16
      || !suffix
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
      || !entry.file_type().is_ok_and(|kind| kind.is_dir())
    {
      continue;
    }
    let dir = entry.path();
    // Only numbered build directories enter retirement. A partial removal
    // may already have unlinked their markers or removed every child.
    if std::fs::read_dir(&dir).is_ok_and(|mut builds| {
      builds.all(|build| {
        build.is_ok_and(|build| {
          build_stamp(&build.file_name()).is_some()
            && build.file_type().is_ok_and(|kind| kind.is_dir())
        })
      })
    }) {
      remove_retired_builds(&dir);
    }
  }
}

fn remove_retired_builds(dir: &Path) {
  if let Err(error) = std::fs::remove_dir_all(dir) {
    if error.kind() != std::io::ErrorKind::NotFound {
      log::warn!(
        "soloist: could not remove retired builds in {}: {error}",
        dir.display()
      );
    }
  }
}

fn managed_build_dir(dir: &Path) -> bool {
  dir
    .symlink_metadata()
    .is_ok_and(|metadata| metadata.is_dir())
    && dir
      .join(BUILD_MARKER)
      .symlink_metadata()
      .is_ok_and(|metadata| metadata.is_file() && metadata.len() == 0)
    && dir.canonicalize().is_ok_and(|resolved| resolved == dir)
}

fn build_location<'a>(root: &Path, real_root: &Path, binary: &'a Path) -> Option<(u64, &'a Path)> {
  // Joining onto a canonical (verbatim) Windows path can fold '..' and hide
  // that the first build number does not match the binary that actually ran.
  if binary.components().any(|part| part == Component::ParentDir) {
    return None;
  }
  let relative = binary
    .strip_prefix(root)
    .or_else(|_| binary.strip_prefix(real_root))
    .ok()?;
  let mut components = relative.components();
  let stamp = build_stamp(components.next()?.as_os_str())?;
  components.next()?;
  Some((stamp, relative))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn build(root: &Path, number: &str, managed: bool) -> PathBuf {
    let dir = root.join(number);
    std::fs::create_dir(&dir).unwrap();
    if managed {
      std::fs::File::create_new(dir.join(BUILD_MARKER)).unwrap();
    }
    let binary = dir.join(BINARY);
    std::fs::write(&binary, number).unwrap();
    binary
  }

  /// A stand-in for reqwest's error chain: prints only its label and hides the
  /// inner error in `source()`, like reqwest::Error does.
  #[derive(Debug)]
  struct Context<E>(&'static str, E);

  impl<E: std::error::Error + 'static> std::fmt::Display for Context<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
      f.write_str(self.0)
    }
  }

  impl<E: std::error::Error + 'static> std::error::Error for Context<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
      Some(&self.1)
    }
  }

  #[test]
  fn failed_includes_every_level_of_the_error_chain() {
    let error = Context(
      "error decoding response body",
      Context(
        "error reading a body from connection",
        std::io::Error::new(
          std::io::ErrorKind::ConnectionReset,
          "connection reset by peer",
        ),
      ),
    );
    assert_eq!(
      failed(error),
      Failure::Failed(
        "error decoding response body: error reading a body from connection: connection reset by peer"
          .to_string()
      )
    );
  }

  #[test]
  fn failed_without_a_source_keeps_the_message_alone() {
    assert_eq!(
      failed(std::io::Error::other("disk full")),
      Failure::Failed("disk full".to_string())
    );
  }

  #[test]
  fn each_published_build_maps_to_its_archive() {
    assert_eq!(
      archive_name("windows", "x86_64"),
      Some("soloist_release_windows_x86_64.zip")
    );
    assert_eq!(
      archive_name("macos", "aarch64"),
      Some("soloist_release_osx_arm64.tar.gz")
    );
    assert_eq!(
      archive_name("linux", "arm"),
      Some("soloist_release_arm32.tar.gz")
    );
    assert_eq!(archive_name("macos", "x86_64"), None);
    assert_eq!(archive_name("windows", "aarch64"), None);
  }

  #[test]
  fn progress_needs_a_known_size_and_stops_at_one_hundred() {
    assert_eq!(percent(50, Some(200)), Some(25));
    assert_eq!(percent(300, Some(200)), Some(100));
    assert_eq!(percent(50, None), None);
    assert_eq!(percent(50, Some(0)), None);
  }

  #[test]
  fn the_binary_is_found_at_the_top_or_in_a_folder() {
    let top = tempfile::tempdir().unwrap();
    std::fs::write(top.path().join("CHANGELOG.md"), "").unwrap();
    std::fs::write(top.path().join(BINARY), "").unwrap();
    assert_eq!(find_binary(top.path(), 3), Some(top.path().join(BINARY)));

    let nested = tempfile::tempdir().unwrap();
    let folder = nested.path().join("soloist_release_x86_64");
    std::fs::create_dir(&folder).unwrap();
    std::fs::create_dir(nested.path().join(BINARY)).unwrap();
    std::fs::write(folder.join(BINARY), "").unwrap();
    assert_eq!(find_binary(nested.path(), 3), Some(folder.join(BINARY)));
    assert_eq!(find_binary(nested.path(), 0), None);
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn starting_a_managed_build_prunes_only_older_build_directories() {
    let root = tempfile::tempdir().unwrap();
    build(root.path(), "100", true);
    let current = build(root.path(), "200", true);
    build(root.path(), "300", true);
    build(root.path(), "custom", false);
    std::fs::write(root.path().join("50"), "keep").unwrap();

    prune_saved_selection(root.path(), &current).await;

    assert!(!root.path().join("100").exists());
    assert!(current.is_file());
    assert!(root.path().join("300").is_dir());
    assert!(root.path().join("custom").is_dir());
    assert!(root.path().join("50").is_file());
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn starting_a_managed_build_keeps_unmarked_numeric_directories() {
    let root = tempfile::tempdir().unwrap();
    let unmarked = build(root.path(), "100", false);
    let current = build(root.path(), "200", true);

    prune_saved_selection(root.path(), &current).await;

    assert!(unmarked.is_file(), "a manually placed binary must survive");
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn starting_a_managed_build_sweeps_retired_builds_even_without_older_downloads() {
    let root = tempfile::tempdir().unwrap();
    let current = build(root.path(), "200", true);
    let manual = build(root.path(), "100", false);
    let retired = root.path().join(".spotatui-retired-0000000000000001");
    let empty = root.path().join(".spotatui-retired-0000000000000002");
    let unrelated = root.path().join(".spotatui-retired-backup");
    let unrelated_contents = root.path().join(".spotatui-retired-0000000000000003");
    for dir in [&retired, &empty, &unrelated, &unrelated_contents] {
      std::fs::create_dir(dir).unwrap();
    }
    build(&retired, "50", true);
    build(&retired, "75", false); // Removal already reached this build's marker.
    let backup = unrelated_contents.join("backup");
    std::fs::write(&backup, "keep").unwrap();
    #[cfg(unix)]
    let symlink = {
      let symlink = root.path().join(".spotatui-retired-0000000000000004");
      std::os::unix::fs::symlink(&unrelated, &symlink).unwrap();
      symlink
    };

    prune_saved_selection(root.path(), &current).await;

    assert!(!retired.exists());
    assert!(!empty.exists());
    assert!(current.is_file());
    assert!(manual.is_file());
    assert!(unrelated.is_dir());
    assert!(backup.is_file());
    #[cfg(unix)]
    assert!(symlink.is_symlink());
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn starting_an_unmarked_numeric_build_leaves_managed_downloads_alone() {
    let root = tempfile::tempdir().unwrap();
    let older = build(root.path(), "100", true);
    let current = build(root.path(), "200", false);

    prune_saved_selection(root.path(), &current).await;

    assert!(older.is_file(), "a custom binary must not trigger cleanup");
  }

  #[test]
  fn a_parent_component_prevents_selecting_a_build_to_prune() {
    let root = Path::new("soloist-bin");
    let binary = root.join("200").join("..").join("100").join(BINARY);

    assert_eq!(build_location(root, root, &binary), None);
  }

  #[cfg(windows)]
  #[tokio::test]
  async fn starting_through_a_parent_component_leaves_newer_downloads_alone() {
    let root = tempfile::tempdir().unwrap();
    let selected = build(root.path(), "100", true);
    let newer = build(root.path(), "150", true);
    build(root.path(), "200", true);
    let binary = root.path().join(r"200\..\100").join(BINARY);
    assert_eq!(
      binary.canonicalize().unwrap(),
      selected.canonicalize().unwrap()
    );

    prune_saved_selection(root.path(), &binary).await;

    assert!(selected.is_file());
    assert!(newer.is_file());
  }

  #[tokio::test]
  async fn new_build_paths_do_not_reuse_existing_paths_when_the_clock_goes_back() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let previous = reserve_build_dir(&root, 200).await.unwrap();
    let newer = reserve_build_dir(&root, 100).await.unwrap();
    assert_eq!(previous, root.join("200"));
    assert_eq!(newer, root.join("201"));
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn reserving_a_build_through_a_symlink_uses_the_canonical_root() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().canonicalize().unwrap().join("real");
    let alias = root.path().join("alias");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &alias).unwrap();

    let build = reserve_build_dir(&alias.join("soloist-bin"), 200)
      .await
      .unwrap();

    assert_eq!(build, real.join("soloist-bin/200"));
  }

  #[cfg(all(unix, not(all(target_os = "macos", target_arch = "x86_64"))))]
  #[tokio::test]
  async fn a_symlinked_binary_leaves_older_directories_along_its_path() {
    let root = tempfile::tempdir().unwrap();
    let earlier = build(root.path(), "100", true);
    let actual = build(root.path(), "200", true);
    let configured = build(root.path(), "300", true);
    std::fs::remove_file(&earlier).unwrap();
    std::fs::remove_file(&configured).unwrap();
    std::os::unix::fs::symlink(&actual, &earlier).unwrap();
    std::os::unix::fs::symlink(&earlier, &configured).unwrap();

    prune_saved_selection(root.path(), &configured).await;

    assert_eq!(std::fs::read_to_string(configured).unwrap(), "200");
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  fn app_with_selection(
    config_path: PathBuf,
    selected: &Path,
  ) -> (App, Arc<super::super::SoloistLink>) {
    let mut app = App::default();
    app.user_config.path_to_config = Some(crate::core::user_config::UserConfigPaths {
      config_file_path: config_path,
    });
    app.user_config.behavior.playback_engine = crate::core::user_config::PlaybackEngine::Soloist;
    app.user_config.behavior.soloist_path = Some(selected.to_str().unwrap().to_string());
    let (link, _rx) = super::super::SoloistLink::test_pair("soloist");
    app.install_soloist_link(link.clone());
    (app, link)
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  async fn prune_saved_selection(root: &Path, binary: &Path) {
    let (app, link) = app_with_selection(root.join("config.yml"), binary);
    app.user_config.save_config().unwrap();
    prune_after_start(
      Arc::new(Mutex::new(app)),
      root.to_path_buf(),
      binary.to_path_buf(),
      link,
    )
    .await;
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn pruning_waits_until_the_connected_build_is_selected_and_saved() {
    let root = tempfile::tempdir().unwrap();
    let selected = build(root.path(), "100", true);
    let running = build(root.path(), "200", true);
    let (app, link) = app_with_selection(root.path().join("config.yml"), &selected);
    app.user_config.save_config().unwrap();
    let app = Arc::new(Mutex::new(app));
    let prune = || {
      prune_after_start(
        app.clone(),
        root.path().to_path_buf(),
        running.clone(),
        link.clone(),
      )
    };

    prune().await;
    assert!(selected.is_file());

    app.lock().await.user_config.behavior.soloist_path =
      Some(running.to_str().unwrap().to_string());
    prune().await;
    assert!(selected.is_file());

    app.lock().await.user_config.save_config().unwrap();
    prune().await;
    assert!(!selected.exists());
    assert!(running.is_file());
  }

  #[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]
  #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
  async fn reading_saved_selection_does_not_lock_the_app() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let root = tempfile::tempdir().unwrap();
    let older = build(root.path(), "100", true);
    let running = build(root.path(), "200", true);
    let fifo = root.path().join("config.yml");
    assert!(std::process::Command::new("mkfifo")
      .arg(&fifo)
      .status()
      .unwrap()
      .success());

    let (app, link) = app_with_selection(fifo.clone(), &running);
    let app = Arc::new(Mutex::new(app));
    let pruning = tokio::spawn(prune_after_start(
      app.clone(),
      root.path().to_path_buf(),
      running.clone(),
      link,
    ));
    // A nonblocking writer opens only once the reader reaches the pipe. Until
    // the writer sends the config, the read cannot finish.
    let mut writer = tokio::time::timeout(Duration::from_secs(5), async {
      loop {
        match std::fs::OpenOptions::new()
          .write(true)
          .custom_flags(libc::O_NONBLOCK)
          .open(&fifo)
        {
          Ok(writer) => break writer,
          Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {
            tokio::time::sleep(Duration::from_millis(5)).await;
          }
          Err(error) => panic!("opening the config fixture: {error}"),
        }
      }
    })
    .await
    .expect("pruning did not attempt to read the saved selection");
    let changed_selection = if let Ok(mut app) = app.try_lock() {
      app.user_config.behavior.soloist_path = Some(older.to_str().unwrap().to_string());
      true
    } else {
      false
    };
    writeln!(writer, "behavior:\n  soloist_path: '{}'", running.display()).unwrap();
    drop(writer);
    pruning.await.unwrap();

    assert!(changed_selection, "reading the config held the App lock");
    assert!(older.is_file(), "pruning must recheck a changed selection");
  }

  #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
  #[tokio::test]
  async fn starting_a_custom_binary_outside_the_managed_root_does_not_prune_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("soloist-bin");
    std::fs::create_dir(&root).unwrap();
    let old = build(&root, "100", true);
    let custom = dir.path().join(BINARY);
    std::fs::write(&custom, "custom build").unwrap();

    prune_saved_selection(&root, &custom).await;

    assert!(old.is_file());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn downloading_an_update_keeps_the_previous_binary_available_for_restart() {
    let fixture = tempfile::tempdir().unwrap();
    std::fs::write(fixture.path().join(BINARY), "updated binary").unwrap();
    let archive = fixture.path().join("build.tar.gz");
    let packed = std::process::Command::new("tar")
      .arg("-czf")
      .arg(&archive)
      .arg("-C")
      .arg(fixture.path())
      .arg(BINARY)
      .status()
      .unwrap();
    assert!(packed.success());
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let previous = build(&root, "100", true);

    let installed = install_from(&root, "build.tar.gz", 200, async |to| {
      tokio::fs::copy(&archive, to).await.map_err(failed)?;
      Ok(())
    })
    .await
    .unwrap();

    assert_eq!(
      std::fs::read_to_string(&installed).unwrap(),
      "updated binary"
    );
    assert_eq!(std::fs::read_to_string(previous).unwrap(), "100");
    assert!(managed_build_dir(installed.parent().unwrap()));
  }
}
