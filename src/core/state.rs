//! Persisted runtime state and app-managed mutable data.
//!
//! This is the machine-owned counterpart to `config.yml`. It holds values that
//! change as the app runs, or data the app manages directly, so ordinary config
//! edits do not churn every time volume, source, pane sizes, announcements, or
//! radio stations or playlist pins change.

use crate::core::{
  gui_layout::GuiLayout,
  limits::MAX_PLAYBAR_ROWS,
  pane::{Pane, PaneNode},
  sort::SidebarPlaylistOrder,
  source::Source,
};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
  collections::BTreeMap,
  path::{Path, PathBuf},
};

const FILE_NAME: &str = "state.yml";
pub(crate) const MAX_PINNED_PLAYLISTS: usize = 100;

/// A pin patch would exceed the latest saved list's capacity.
#[derive(Debug)]
pub(crate) struct PlaylistPinLimitReached;

impl std::fmt::Display for PlaylistPinLimitReached {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(
      formatter,
      "You can pin up to {MAX_PINNED_PLAYLISTS} playlists"
    )
  }
}

impl std::error::Error for PlaylistPinLimitReached {}

/// A scheduled save should retry because another writer holds the state lock.
#[derive(Debug)]
pub(crate) struct StateLockBusy;

impl std::fmt::Display for StateLockBusy {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter.write_str("runtime state is being saved by another writer")
  }
}

impl std::error::Error for StateLockBusy {}

/// One saved internet-radio station: a display name plus the direct stream URL.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioStationConfig {
  pub name: String,
  pub url: String,
}

/// The Qobuz web-player constants, cached by bundle version (public values only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QobuzBundleCache {
  pub bundle_version: String,
  pub app_id: String,
  pub app_secret: String,
  pub oauth_key: String,
}

impl QobuzBundleCache {
  fn is_complete(&self) -> bool {
    !self.bundle_version.is_empty()
      && !self.app_id.is_empty()
      && !self.app_secret.is_empty()
      && !self.oauth_key.is_empty()
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioStationAddOutcome {
  Added,
  AlreadyExists,
}

/// Live runtime/app-managed state.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeState {
  pub first_run_complete: bool,
  pub volume_percent: u8,
  pub shuffle_enabled: bool,
  pub active_source: Source,
  pub playlist_sidebar_order: SidebarPlaylistOrder,
  /// Locally pinned Spotify playlist URIs, in the order they were pinned.
  pub pinned_playlists: Vec<String>,
  /// Account that created each pin. Missing ownership never permits pruning.
  pub playlist_pin_accounts: BTreeMap<String, String>,
  pub seen_announcement_ids: Vec<String>,
  pub dismissed_announcements: Vec<String>,
  pub sidebar_width_percent: u8,
  pub playbar_height_rows: u16,
  pub library_height_percent: u8,
  pub pane_layout: PaneNode,
  pub gui_pane_layout: GuiLayout,
  /// Whether `V` last picked the Spotify pitch view rather than a style.
  pub pitch_view_chosen: bool,
  pub radio_stations: Vec<RadioStationConfig>,
  /// Whether the one-time community-playlist-pin prompt has been shown.
  pub community_pin_prompt_shown: bool,
  /// The Spotify Connect device playback goes to by default.
  pub spotify_device_id: Option<String>,
}

impl Default for RuntimeState {
  fn default() -> Self {
    Self {
      first_run_complete: false,
      volume_percent: 100,
      shuffle_enabled: false,
      active_source: Source::default(),
      playlist_sidebar_order: SidebarPlaylistOrder::Spotify,
      pinned_playlists: Vec::new(),
      playlist_pin_accounts: BTreeMap::new(),
      seen_announcement_ids: Vec::new(),
      dismissed_announcements: Vec::new(),
      sidebar_width_percent: 20,
      playbar_height_rows: 6,
      library_height_percent: 30,
      pane_layout: PaneNode::default(),
      gui_pane_layout: GuiLayout::default(),
      pitch_view_chosen: true,
      radio_stations: Vec::new(),
      community_pin_prompt_shown: false,
      spotify_device_id: None,
    }
  }
}

impl RuntimeState {
  pub fn apply_persisted(&mut self, state: &PersistedRuntimeState) {
    if let Some(complete) = state.first_run_complete {
      self.first_run_complete = complete;
    } else if state.active_source.is_some() {
      self.first_run_complete = true;
    }
    if let Some(volume_percent) = state.volume_percent {
      self.volume_percent = volume_percent.min(100);
    }
    if let Some(shuffle_enabled) = state.shuffle_enabled {
      self.shuffle_enabled = shuffle_enabled;
    }
    if let Some(active_source) = state.active_source {
      self.active_source = active_source;
    }
    if let Some(playlist_sidebar_order) = state.playlist_sidebar_order {
      self.playlist_sidebar_order = playlist_sidebar_order;
    }
    if let Some(pinned_playlists) = &state.pinned_playlists {
      self.pinned_playlists = sanitized_pins(pinned_playlists);
    }
    if let Some(accounts) = &state.playlist_pin_accounts {
      self.playlist_pin_accounts = sanitized_pin_accounts(accounts, &self.pinned_playlists);
    }
    if let Some(seen_announcement_ids) = &state.seen_announcement_ids {
      self.seen_announcement_ids = sanitized_ids(seen_announcement_ids);
    }
    if let Some(dismissed_announcements) = &state.dismissed_announcements {
      self.dismissed_announcements = sanitized_ids(dismissed_announcements);
    }
    if let Some(sidebar_width_percent) = state.sidebar_width_percent {
      self.sidebar_width_percent = sidebar_width_percent.min(100);
    }
    if let Some(playbar_height_rows) = state.playbar_height_rows {
      self.playbar_height_rows = playbar_height_rows.min(MAX_PLAYBAR_ROWS);
    }
    if let Some(library_height_percent) = state.library_height_percent {
      self.library_height_percent = library_height_percent.min(100);
    }
    if let Some(mut pane_layout) = state.pane_layout.as_ref().and_then(PaneNode::sanitized) {
      pane_layout.close(Pane::NowPlaying);
      self.pane_layout = pane_layout;
    }
    if let Some(gui_pane_layout) = &state.gui_pane_layout {
      self.gui_pane_layout = gui_pane_layout.sanitized();
    }
    if let Some(pitch_view_chosen) = state.pitch_view_chosen {
      self.pitch_view_chosen = pitch_view_chosen;
    }
    if let Some(radio_stations) = &state.radio_stations {
      self.radio_stations = sanitized_radio_stations(radio_stations);
    }
    if let Some(community_pin_prompt_shown) = state.community_pin_prompt_shown {
      self.community_pin_prompt_shown = community_pin_prompt_shown;
    }
    if let Some(device_id) = sanitized_device_id(state.spotify_device_id.as_deref()) {
      self.spotify_device_id = Some(device_id);
    }
  }

  #[cfg(test)]
  pub fn to_persisted(&self) -> PersistedRuntimeState {
    PersistedRuntimeState {
      first_run_complete: Some(self.first_run_complete),
      volume_percent: Some(self.volume_percent.min(100)),
      shuffle_enabled: Some(self.shuffle_enabled),
      active_source: Some(self.active_source),
      playlist_sidebar_order: Some(self.playlist_sidebar_order),
      pinned_playlists: Some(sanitized_pins(&self.pinned_playlists)),
      playlist_pin_accounts: Some(sanitized_pin_accounts(
        &self.playlist_pin_accounts,
        &self.pinned_playlists,
      )),
      seen_announcement_ids: Some(sanitized_ids(&self.seen_announcement_ids)),
      dismissed_announcements: Some(sanitized_ids(&self.dismissed_announcements)),
      sidebar_width_percent: Some(self.sidebar_width_percent.min(100)),
      playbar_height_rows: Some(self.playbar_height_rows.min(MAX_PLAYBAR_ROWS)),
      library_height_percent: Some(self.library_height_percent.min(100)),
      pane_layout: self.pane_layout.sanitized(),
      gui_pane_layout: Some(self.gui_pane_layout.sanitized()),
      pitch_view_chosen: Some(self.pitch_view_chosen),
      radio_stations: Some(sanitized_radio_stations(&self.radio_stations)),
      community_pin_prompt_shown: Some(self.community_pin_prompt_shown),
      qobuz_bundle_cache: None,
      spotify_device_id: sanitized_device_id(self.spotify_device_id.as_deref()),
    }
  }

  pub fn add_radio_station(
    &mut self,
    name: impl AsRef<str>,
    url: impl AsRef<str>,
  ) -> Result<RadioStationAddOutcome> {
    let name = name.as_ref().trim();
    let url = url.as_ref().trim();

    if name.is_empty() {
      return Err(anyhow!("Radio station name is empty"));
    }
    if url.is_empty() {
      return Err(anyhow!("Radio station URL is empty"));
    }

    if self
      .radio_stations
      .iter()
      .any(|station| station.url.trim() == url)
    {
      return Ok(RadioStationAddOutcome::AlreadyExists);
    }

    self.radio_stations.push(RadioStationConfig {
      name: name.to_string(),
      url: url.to_string(),
    });

    Ok(RadioStationAddOutcome::Added)
  }

  pub fn remove_radio_station_by_url(
    &mut self,
    url: impl AsRef<str>,
  ) -> Result<Option<RadioStationConfig>> {
    let url = url.as_ref().trim();
    if url.is_empty() {
      return Err(anyhow!("Radio station URL is empty"));
    }

    let Some(index) = self
      .radio_stations
      .iter()
      .position(|station| station.url.trim() == url)
    else {
      return Ok(None);
    };

    Ok(Some(self.radio_stations.remove(index)))
  }

  pub fn mark_announcement_seen(&mut self, announcement_id: impl Into<String>) {
    let id = announcement_id.into();
    if id.is_empty() {
      return;
    }

    if !self.seen_announcement_ids.iter().any(|seen| seen == &id) {
      self.seen_announcement_ids.push(id);
    }
  }
}

/// Optional state fields exactly as stored in `state.yml`.
///
/// Fields are optional so sparse or older `state.yml` files can overlay only the
/// values they contain onto runtime defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedRuntimeState {
  /// Missing in older releases; a saved source then counts as completed setup.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub first_run_complete: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub volume_percent: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub shuffle_enabled: Option<bool>,
  #[serde(
    skip_serializing_if = "Option::is_none",
    serialize_with = "source_config::serialize_option",
    deserialize_with = "source_config::deserialize_option"
  )]
  pub active_source: Option<Source>,
  #[serde(
    skip_serializing_if = "Option::is_none",
    deserialize_with = "deserialize_playlist_sidebar_order"
  )]
  pub playlist_sidebar_order: Option<SidebarPlaylistOrder>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub pinned_playlists: Option<Vec<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub playlist_pin_accounts: Option<BTreeMap<String, String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub seen_announcement_ids: Option<Vec<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub dismissed_announcements: Option<Vec<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub sidebar_width_percent: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub playbar_height_rows: Option<u16>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub library_height_percent: Option<u8>,
  /// A layout this build cannot read (for example a pane from a newer release) loads as `None`.
  #[serde(
    skip_serializing_if = "Option::is_none",
    deserialize_with = "deserialize_pane_layout"
  )]
  pub pane_layout: Option<PaneNode>,
  #[serde(
    skip_serializing_if = "Option::is_none",
    deserialize_with = "deserialize_gui_pane_layout"
  )]
  pub gui_pane_layout: Option<GuiLayout>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub pitch_view_chosen: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub radio_stations: Option<Vec<RadioStationConfig>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub community_pin_prompt_shown: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub qobuz_bundle_cache: Option<QobuzBundleCache>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub spotify_device_id: Option<String>,
}

impl PersistedRuntimeState {
  pub fn volume_percent(volume_percent: u8) -> Self {
    Self {
      volume_percent: Some(volume_percent.min(100)),
      ..Default::default()
    }
  }

  pub fn shuffle_enabled(shuffle_enabled: bool) -> Self {
    Self {
      shuffle_enabled: Some(shuffle_enabled),
      ..Default::default()
    }
  }

  pub fn active_source(active_source: Source) -> Self {
    Self {
      active_source: Some(active_source),
      ..Default::default()
    }
  }

  pub fn playlist_sidebar_order(playlist_sidebar_order: SidebarPlaylistOrder) -> Self {
    Self {
      playlist_sidebar_order: Some(playlist_sidebar_order),
      ..Default::default()
    }
  }

  /// Add one pin. Save immediately so a delayed patch cannot undo an unpin.
  pub fn pinned_playlist(uri: &str) -> Self {
    let pins = sanitized_pins(&[uri.to_string()]);
    Self {
      pinned_playlists: (!pins.is_empty()).then_some(pins),
      ..Default::default()
    }
  }

  pub fn announcements(
    seen_announcement_ids: &[String],
    dismissed_announcements: &[String],
  ) -> Self {
    Self {
      seen_announcement_ids: Some(sanitized_ids(seen_announcement_ids)),
      dismissed_announcements: Some(sanitized_ids(dismissed_announcements)),
      ..Default::default()
    }
  }

  pub fn sidebar_width_percent(sidebar_width_percent: u8) -> Self {
    Self {
      sidebar_width_percent: Some(sidebar_width_percent.min(100)),
      ..Default::default()
    }
  }

  pub fn playbar_height_rows(playbar_height_rows: u16) -> Self {
    Self {
      playbar_height_rows: Some(playbar_height_rows.min(MAX_PLAYBAR_ROWS)),
      ..Default::default()
    }
  }

  pub fn library_height_percent(library_height_percent: u8) -> Self {
    Self {
      library_height_percent: Some(library_height_percent.min(100)),
      ..Default::default()
    }
  }

  pub fn pane_layout(pane_layout: &PaneNode) -> Self {
    Self {
      pane_layout: pane_layout.sanitized(),
      ..Default::default()
    }
  }

  #[cfg_attr(not(feature = "gui"), allow(dead_code))]
  pub fn gui_pane_layout(gui_pane_layout: &GuiLayout) -> Self {
    Self {
      gui_pane_layout: Some(gui_pane_layout.sanitized()),
      ..Default::default()
    }
  }

  pub fn pitch_view_chosen(pitch_view_chosen: bool) -> Self {
    Self {
      pitch_view_chosen: Some(pitch_view_chosen),
      ..Default::default()
    }
  }

  pub fn radio_station(radio_station: RadioStationConfig) -> Self {
    Self {
      radio_stations: Some(vec![radio_station]),
      ..Default::default()
    }
  }

  pub fn community_pin_prompt_shown(community_pin_prompt_shown: bool) -> Self {
    Self {
      community_pin_prompt_shown: Some(community_pin_prompt_shown),
      ..Default::default()
    }
  }

  #[cfg_attr(not(feature = "qobuz"), allow(dead_code))]
  pub fn qobuz_bundle_cache(qobuz_bundle_cache: QobuzBundleCache) -> Self {
    Self {
      qobuz_bundle_cache: Some(qobuz_bundle_cache),
      ..Default::default()
    }
  }

  #[cfg_attr(not(feature = "spotify-session"), allow(dead_code))]
  pub fn spotify_device_id(device_id: &str) -> Self {
    Self {
      spotify_device_id: sanitized_device_id(Some(device_id)),
      ..Default::default()
    }
  }

  pub fn merge_patch(&mut self, patch: &Self) {
    merge_state_patch(self, patch);
  }

  pub fn is_empty(&self) -> bool {
    self.first_run_complete.is_none()
      && self.volume_percent.is_none()
      && self.shuffle_enabled.is_none()
      && self.active_source.is_none()
      && self.playlist_sidebar_order.is_none()
      && self.pinned_playlists.is_none()
      && self.playlist_pin_accounts.is_none()
      && self.seen_announcement_ids.is_none()
      && self.dismissed_announcements.is_none()
      && self.sidebar_width_percent.is_none()
      && self.playbar_height_rows.is_none()
      && self.library_height_percent.is_none()
      && self.pane_layout.is_none()
      && self.gui_pane_layout.is_none()
      && self.pitch_view_chosen.is_none()
      && self.radio_stations.is_none()
      && self.community_pin_prompt_shown.is_none()
      && self.qobuz_bundle_cache.is_none()
      && self.spotify_device_id.is_none()
  }
}

/// Location of the app runtime-state file: `<state dir>/state.yml`.
pub fn default_state_path() -> Result<PathBuf> {
  crate::core::paths::app_state_dir()
    .map(|dir| dir.join(FILE_NAME))
    .ok_or_else(|| anyhow!("cannot resolve the spotatui state directory"))
}

/// Outcome of reading `state.yml` off disk, before deciding how to react to a
/// bad file. Loading (startup) surfaces a malformed file as an error, while
/// saving heals it; both share this classification so the read logic lives in
/// one place.
enum StateRead {
  /// The file is absent or blank; treat as empty state.
  Empty,
  /// The typed state and the original bytes for preserving an unreadable layout.
  Parsed(Box<PersistedRuntimeState>, Vec<u8>),
  /// The file was readable but its contents did not parse.
  Malformed(anyhow::Error),
  /// The file could not be read (permissions, other I/O error).
  Unreadable(anyhow::Error),
}

fn read_state(path: &Path) -> StateRead {
  // Read raw bytes so non-UTF-8 contents count as a corrupt file we can heal on
  // save, not an I/O error to propagate. `read_to_string` would fold invalid
  // UTF-8 (e.g. a write truncated mid-multibyte-character) into `ErrorKind`,
  // leaving it wedged forever.
  let bytes = match std::fs::read(path) {
    Ok(bytes) => bytes,
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return StateRead::Empty,
    Err(error) => {
      return StateRead::Unreadable(
        anyhow::Error::new(error).context(format!("reading {}", path.display())),
      )
    }
  };

  let contents = match std::str::from_utf8(&bytes) {
    Ok(contents) => contents,
    Err(error) => {
      return StateRead::Malformed(
        anyhow::Error::new(error)
          .context(format!("malformed runtime state file: {}", path.display())),
      )
    }
  };

  if contents.trim().is_empty() {
    return StateRead::Empty;
  }

  match serde_yaml::from_str::<PersistedRuntimeState>(contents) {
    Ok(state) => StateRead::Parsed(Box::new(sanitized_persisted_state(&state)), bytes),
    Err(error) => StateRead::Malformed(
      anyhow::Error::new(error)
        .context(format!("malformed runtime state file: {}", path.display())),
    ),
  }
}

/// Load state. A missing file means empty state; malformed state is returned as
/// an error so callers can log and continue with config/default values.
pub fn load(path: &Path) -> Result<PersistedRuntimeState> {
  match read_state(path) {
    StateRead::Empty => Ok(PersistedRuntimeState::default()),
    StateRead::Parsed(state, _) => Ok(*state),
    StateRead::Malformed(error) | StateRead::Unreadable(error) => Err(error),
  }
}

/// Load existing state for a read-modify-write save, healing a corrupt file.
///
/// `save` re-reads `state.yml` before merging, so a malformed file would
/// otherwise wedge every future save forever and surface a UI error on each
/// runtime change (volume nudge, layout tweak). Mirror the `config.yml`
/// fallback: move the unreadable file aside to `state.yml.bak` (best effort),
/// warn, and continue from empty state. A genuine read failure is still
/// propagated so a transient error never discards good data by overwriting it
/// with defaults.
fn load_for_save(path: &Path) -> Result<(PersistedRuntimeState, Vec<u8>)> {
  match read_state(path) {
    StateRead::Empty => Ok(Default::default()),
    StateRead::Parsed(state, contents) => Ok((*state, contents)),
    StateRead::Malformed(error) => {
      let backup = path.with_extension("yml.bak");
      match std::fs::rename(path, &backup) {
        Ok(()) => log::warn!(
          "[state] {error:#}; backed up to {} and starting from defaults",
          backup.display()
        ),
        Err(rename_error) => log::warn!(
          "[state] {error:#}; could not back up to {} ({rename_error}); overwriting with defaults",
          backup.display()
        ),
      }
      Ok(Default::default())
    }
    StateRead::Unreadable(error) => Err(error),
  }
}

/// Save a state patch atomically and privately.
///
/// Runtime saves are intentionally read-modify-write: most save call sites only
/// own one field, so blindly writing a whole in-memory snapshot would clobber
/// updates made by another running instance.
pub fn save(path: &Path, state: &PersistedRuntimeState) -> Result<()> {
  save_with_lock(path, state, true)
}

pub(crate) fn save_with_lock(
  path: &Path,
  state: &PersistedRuntimeState,
  wait_for_lock: bool,
) -> Result<()> {
  update_state(path, wait_for_lock, |merged| {
    merge_state_patch(merged, state);
    if let Some(pins) = &state.pinned_playlists {
      let accepted = merged.pinned_playlists.as_deref().unwrap_or(&[]);
      if sanitized_pins(pins)
        .iter()
        .any(|uri| !accepted.contains(uri))
      {
        return Err(PlaylistPinLimitReached.into());
      }
    }
    Ok(())
  })
}

/// Create the initial state without replacing state another launch saved first.
pub(crate) fn save_initial(path: &Path, state: &PersistedRuntimeState) -> Result<()> {
  with_state_lock(path, true, |target| {
    write_state(
      target,
      state,
      &[],
      crate::core::auth::write_private_file_if_absent,
    )
  })
}

/// Remove one pin from the latest saved list.
pub fn save_removing_pinned_playlist(path: &Path, uri: &str) -> Result<()> {
  save_removing_pinned_playlists(path, &[uri.to_string()], None)
}

/// Remove a batch in one sparse update. Pruning must still own each saved pin.
pub fn save_removing_pinned_playlists(
  path: &Path,
  uris: &[String],
  account: Option<&str>,
) -> Result<()> {
  update_state(path, true, |merged| {
    let accounts = merged.playlist_pin_accounts.as_ref();
    let removed: Vec<_> = uris
      .iter()
      .filter(|uri| {
        account.is_none_or(|account| {
          accounts
            .and_then(|accounts| accounts.get(uri.as_str()))
            .is_some_and(|owner| owner == account)
        })
      })
      .collect();
    if let Some(pins) = &mut merged.pinned_playlists {
      pins.retain(|pin| !removed.iter().any(|uri| pin == uri.trim()));
      *pins = sanitized_pins(pins);
    } else {
      merged.pinned_playlists = Some(Vec::new());
    }
    if let Some(accounts) = &mut merged.playlist_pin_accounts {
      for uri in removed {
        accounts.remove(uri.trim());
      }
    }
    Ok(())
  })
}

/// Remove a radio station without sending a stale full station list.
pub fn save_removing_radio_station(path: &Path, url: &str) -> Result<()> {
  update_state(path, true, |merged| {
    if let Some(stations) = &mut merged.radio_stations {
      let url = url.trim();
      stations.retain(|station| station.url.trim() != url);
      *stations = sanitized_radio_stations(stations);
    } else {
      merged.radio_stations = Some(Vec::new());
    }
    Ok(())
  })
}

fn update_state(
  path: &Path,
  wait_for_lock: bool,
  update: impl FnOnce(&mut PersistedRuntimeState) -> Result<()>,
) -> Result<()> {
  with_state_lock(path, wait_for_lock, |target| {
    let (mut state, contents) = load_for_save(target)?;
    update(&mut state)?;
    write_state(
      target,
      &state,
      &contents,
      crate::core::auth::write_private_file_atomic,
    )
  })
}

fn with_state_lock(
  path: &Path,
  wait_for_lock: bool,
  write: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
  let target = crate::core::auth::resolve_file_target(path)?;
  if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
    crate::core::paths::ensure_private_dir(dir)
      .with_context(|| format!("preparing to write {}", path.display()))?;
  }

  // The lock stays on a separate file across renames of the state file. Use
  // the resolved target so writers through symlinks take the same lock.
  let mut lock_path = target.as_os_str().to_os_string();
  lock_path.push(".lock");
  let mut options = std::fs::File::options();
  options.write(true).create(true).truncate(false);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
  }
  let lock = options
    .open(lock_path)
    .with_context(|| format!("opening state lock for {}", target.display()))?;
  let acquired = if wait_for_lock {
    lock.lock()
  } else {
    match lock.try_lock() {
      Ok(()) => Ok(()),
      Err(std::fs::TryLockError::WouldBlock) => return Err(StateLockBusy.into()),
      Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
  };
  acquired.with_context(|| format!("locking {}", target.display()))?;

  write(&target)
}

fn write_state(
  path: &Path,
  state: &PersistedRuntimeState,
  contents: &[u8],
  write: impl FnOnce(&Path, &[u8]) -> Result<()>,
) -> Result<()> {
  let state = sanitized_persisted_state(state);
  let saved_layout = if state.pane_layout.is_none() && !contents.is_empty() {
    // A newer layout can be unusable in this build. Keep its YAML until a
    // layout patch supplies a replacement.
    #[derive(Deserialize)]
    struct SavedPaneLayout {
      pane_layout: Option<serde_yaml::Value>,
    }
    serde_yaml::from_slice::<SavedPaneLayout>(contents)
      .with_context(|| format!("reading the saved pane layout from {}", path.display()))?
      .pane_layout
  } else {
    None
  };
  let yaml = if let Some(layout) = saved_layout {
    let mut values = serde_yaml::to_value(&state).context("serializing runtime state")?;
    values["pane_layout"] = layout;
    serde_yaml::to_string(&values)
  } else {
    serde_yaml::to_string(&state)
  }
  .context("serializing runtime state")?;
  write(path, yaml.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

fn sanitized_persisted_state(state: &PersistedRuntimeState) -> PersistedRuntimeState {
  PersistedRuntimeState {
    first_run_complete: state.first_run_complete,
    volume_percent: state.volume_percent.map(|volume| volume.min(100)),
    shuffle_enabled: state.shuffle_enabled,
    active_source: state.active_source,
    playlist_sidebar_order: state.playlist_sidebar_order,
    pinned_playlists: state.pinned_playlists.as_deref().map(sanitized_pins),
    playlist_pin_accounts: state.playlist_pin_accounts.as_ref().map(|accounts| {
      sanitized_pin_accounts(accounts, state.pinned_playlists.as_deref().unwrap_or(&[]))
    }),
    seen_announcement_ids: state.seen_announcement_ids.as_deref().map(sanitized_ids),
    dismissed_announcements: state.dismissed_announcements.as_deref().map(sanitized_ids),
    sidebar_width_percent: state.sidebar_width_percent.map(|width| width.min(100)),
    playbar_height_rows: state
      .playbar_height_rows
      .map(|rows| rows.min(MAX_PLAYBAR_ROWS)),
    library_height_percent: state.library_height_percent.map(|height| height.min(100)),
    pane_layout: state.pane_layout.as_ref().and_then(PaneNode::sanitized),
    gui_pane_layout: state.gui_pane_layout.as_ref().map(GuiLayout::sanitized),
    pitch_view_chosen: state.pitch_view_chosen,
    radio_stations: state
      .radio_stations
      .as_deref()
      .map(sanitized_radio_stations),
    community_pin_prompt_shown: state.community_pin_prompt_shown,
    qobuz_bundle_cache: state
      .qobuz_bundle_cache
      .clone()
      .filter(QobuzBundleCache::is_complete),
    spotify_device_id: sanitized_device_id(state.spotify_device_id.as_deref()),
  }
}

fn merge_state_patch(merged: &mut PersistedRuntimeState, patch: &PersistedRuntimeState) {
  if let Some(complete) = patch.first_run_complete {
    // A stale initial save must not undo a picker another instance completed.
    merged.first_run_complete = Some(merged.first_run_complete.unwrap_or(false) || complete);
  }
  if let Some(volume_percent) = patch.volume_percent {
    merged.volume_percent = Some(volume_percent.min(100));
  }
  if let Some(shuffle_enabled) = patch.shuffle_enabled {
    merged.shuffle_enabled = Some(shuffle_enabled);
  }
  if let Some(active_source) = patch.active_source {
    merged.active_source = Some(active_source);
  }
  if let Some(playlist_sidebar_order) = patch.playlist_sidebar_order {
    merged.playlist_sidebar_order = Some(playlist_sidebar_order);
  }
  if let Some(pinned_playlists) = &patch.pinned_playlists {
    let pins = merged.pinned_playlists.get_or_insert_with(Vec::new);
    pins.extend(pinned_playlists.iter().cloned());
    *pins = sanitized_pins(pins);
  }
  if let Some(accounts) = &patch.playlist_pin_accounts {
    let owners = merged
      .playlist_pin_accounts
      .get_or_insert_with(BTreeMap::new);
    for (uri, account) in
      sanitized_pin_accounts(accounts, merged.pinned_playlists.as_deref().unwrap_or(&[]))
    {
      owners.entry(uri).or_insert(account);
    }
  }
  if let Some(seen_announcement_ids) = &patch.seen_announcement_ids {
    merged.seen_announcement_ids = Some(merged_ids(
      merged.seen_announcement_ids.as_deref().unwrap_or(&[]),
      seen_announcement_ids,
    ));
  }
  if let Some(dismissed_announcements) = &patch.dismissed_announcements {
    merged.dismissed_announcements = Some(merged_ids(
      merged.dismissed_announcements.as_deref().unwrap_or(&[]),
      dismissed_announcements,
    ));
  }
  if let Some(sidebar_width_percent) = patch.sidebar_width_percent {
    merged.sidebar_width_percent = Some(sidebar_width_percent.min(100));
  }
  if let Some(playbar_height_rows) = patch.playbar_height_rows {
    merged.playbar_height_rows = Some(playbar_height_rows.min(MAX_PLAYBAR_ROWS));
  }
  if let Some(library_height_percent) = patch.library_height_percent {
    merged.library_height_percent = Some(library_height_percent.min(100));
  }
  if let Some(pane_layout) = patch.pane_layout.as_ref().and_then(PaneNode::sanitized) {
    merged.pane_layout = Some(pane_layout);
  }
  if let Some(gui_pane_layout) = &patch.gui_pane_layout {
    merged.gui_pane_layout = Some(gui_pane_layout.sanitized());
  }
  if let Some(pitch_view_chosen) = patch.pitch_view_chosen {
    merged.pitch_view_chosen = Some(pitch_view_chosen);
  }
  if let Some(radio_stations) = &patch.radio_stations {
    merged.radio_stations = Some(merged_radio_stations(
      merged.radio_stations.as_deref().unwrap_or(&[]),
      radio_stations,
    ));
  }
  if let Some(community_pin_prompt_shown) = patch.community_pin_prompt_shown {
    merged.community_pin_prompt_shown = Some(community_pin_prompt_shown);
  }
  if let Some(qobuz_bundle_cache) = &patch.qobuz_bundle_cache {
    merged.qobuz_bundle_cache = Some(qobuz_bundle_cache.clone());
  }
  if let Some(device_id) = sanitized_device_id(patch.spotify_device_id.as_deref()) {
    merged.spotify_device_id = Some(device_id);
  }
}

fn sanitized_pin_accounts(
  accounts: &BTreeMap<String, String>,
  pins: &[String],
) -> BTreeMap<String, String> {
  sanitized_pins(pins)
    .into_iter()
    .filter_map(|uri| {
      accounts
        .get(&uri)
        .filter(|account| !account.trim().is_empty())
        .map(|account| (uri, account.clone()))
    })
    .collect()
}

fn deserialize_playlist_sidebar_order<'de, D>(
  deserializer: D,
) -> Result<Option<SidebarPlaylistOrder>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  deserialize_lenient(deserializer, "playlist_sidebar_order", Some)
}

fn deserialize_pane_layout<'de, D>(deserializer: D) -> Result<Option<PaneNode>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  deserialize_lenient(deserializer, "pane_layout", |layout: PaneNode| {
    layout.sanitized()
  })
}

fn deserialize_gui_pane_layout<'de, D>(deserializer: D) -> Result<Option<GuiLayout>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  deserialize_lenient(deserializer, "gui_pane_layout", |layout: GuiLayout| {
    Some(layout.sanitized())
  })
}

/// Reads an optional field that falls back to None when it does not parse.
fn deserialize_lenient<'de, D, T>(
  deserializer: D,
  field: &str,
  sanitize: impl FnOnce(T) -> Option<T>,
) -> Result<Option<T>, D::Error>
where
  D: serde::Deserializer<'de>,
  T: serde::de::DeserializeOwned,
{
  let value = Option::<serde_yaml::Value>::deserialize(deserializer)?;
  Ok(
    value.and_then(|value| match serde_yaml::from_value::<T>(value) {
      Ok(parsed) => sanitize(parsed),
      Err(e) => {
        log::warn!("[state] ignoring an unreadable {field}: {e}");
        None
      }
    }),
  )
}

fn sanitized_device_id(device_id: Option<&str>) -> Option<String> {
  device_id
    .map(str::trim)
    .filter(|id| !id.is_empty())
    .map(str::to_string)
}

pub(crate) fn sanitized_pins(pins: &[String]) -> Vec<String> {
  let mut seen = std::collections::HashSet::new();
  pins
    .iter()
    .filter_map(|uri| {
      let uri = uri.trim();
      let id = crate::core::app::account_playlist_uri_id(uri)?;
      let is_id_byte = |byte: u8| {
        byte.is_ascii_alphanumeric() || (uri.starts_with("ytmusic:") && matches!(byte, b'-' | b'_'))
      };
      if id.is_empty() || !id.bytes().all(is_id_byte) {
        return None;
      }
      if !seen.insert(uri.to_string()) {
        return None;
      }
      Some(uri.to_string())
    })
    .take(MAX_PINNED_PLAYLISTS)
    .collect()
}

fn sanitized_ids(ids: &[String]) -> Vec<String> {
  ids
    .iter()
    .map(|id| id.trim().to_string())
    .filter(|id| !id.is_empty())
    .collect()
}

fn merged_ids(existing: &[String], incoming: &[String]) -> Vec<String> {
  let mut seen = std::collections::HashSet::new();
  existing
    .iter()
    .chain(incoming.iter())
    .filter_map(|id| {
      let id = id.trim();
      if id.is_empty() || !seen.insert(id.to_string()) {
        return None;
      }
      Some(id.to_string())
    })
    .collect()
}

pub(crate) fn sanitized_radio_stations(stations: &[RadioStationConfig]) -> Vec<RadioStationConfig> {
  let mut seen_urls = std::collections::HashSet::new();

  stations
    .iter()
    .filter_map(|station| {
      let name = station.name.trim();
      let url = station.url.trim();
      if name.is_empty() || url.is_empty() {
        return None;
      }

      let url = url.to_string();
      if !seen_urls.insert(url.clone()) {
        return None;
      }

      Some(RadioStationConfig {
        name: name.to_string(),
        url,
      })
    })
    .collect()
}

pub(crate) fn merged_radio_stations(
  existing: &[RadioStationConfig],
  incoming: &[RadioStationConfig],
) -> Vec<RadioStationConfig> {
  let mut stations = sanitized_radio_stations(existing);
  let mut seen_urls = stations
    .iter()
    .map(|station| station.url.clone())
    .collect::<std::collections::HashSet<_>>();

  for station in sanitized_radio_stations(incoming) {
    if seen_urls.insert(station.url.clone()) {
      stations.push(station);
    }
  }

  stations
}

mod source_config {
  use super::Source;
  use serde::{Deserialize, Deserializer, Serializer};

  pub(super) fn serialize_option<S>(
    source: &Option<Source>,
    serializer: S,
  ) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    match source {
      Some(source) => serializer.serialize_some(source.to_config_str()),
      None => serializer.serialize_none(),
    }
  }

  pub(super) fn deserialize_option<'de, D>(deserializer: D) -> Result<Option<Source>, D::Error>
  where
    D: Deserializer<'de>,
  {
    Option::<String>::deserialize(deserializer)
      .map(|source| source.map(|source| Source::from_config_str(&source)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::pane::{Pane, SplitAxis};

  #[test]
  fn first_run_completion_survives_sparse_state_saves() {
    for complete in [false, true] {
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path().join("state.yml");
      let initial = PersistedRuntimeState {
        first_run_complete: Some(complete),
        active_source: Some(Source::Spotify),
        ..Default::default()
      };
      assert!(!initial.is_empty());
      save(&path, &initial).unwrap();
      save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();
      save(&path, &PersistedRuntimeState::active_source(Source::Local)).unwrap();
      save_removing_radio_station(&path, "https://example.com/radio").unwrap();

      let saved = load(&path).unwrap();
      assert_eq!(saved.first_run_complete, Some(complete));
      assert_eq!(saved.volume_percent, Some(42));
      let mut runtime = RuntimeState::default();
      runtime.apply_persisted(&saved);
      runtime.apply_persisted(&PersistedRuntimeState::volume_percent(50));
      assert_eq!(runtime.first_run_complete, complete);
      assert_eq!(runtime.to_persisted().first_run_complete, Some(complete));
    }
  }

  #[test]
  fn a_stale_initial_save_cannot_undo_completed_setup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let initial = RuntimeState::default().to_persisted();
    save(
      &path,
      &PersistedRuntimeState {
        first_run_complete: Some(true),
        ..PersistedRuntimeState::active_source(Source::Local)
      },
    )
    .unwrap();
    save_initial(&path, &initial).unwrap();
    let saved = load(&path).unwrap();
    assert_eq!(saved.first_run_complete, Some(true));
    assert_eq!(saved.active_source, Some(Source::Local));
  }

  fn lyrics_beside_main() -> PaneNode {
    let mut layout = PaneNode::default();
    layout.detach(Pane::Main, Pane::Lyrics, SplitAxis::Horizontal);
    layout
  }

  #[test]
  fn the_pane_layout_saves_as_a_sparse_patch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();

    save(
      &path,
      &PersistedRuntimeState::pane_layout(&lyrics_beside_main()),
    )
    .unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.volume_percent, Some(42));
    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&loaded);
    assert_eq!(runtime.pane_layout, lyrics_beside_main());
  }

  #[test]
  fn an_unreadable_pane_layout_loads_as_none_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    std::fs::write(
      &path,
      "volume_percent: 42\npane_layout:\n  axis: vertical\n  percent: 50\n  first: main\n  second: hologram\n",
    )
    .unwrap();

    let loaded = load(&path).unwrap();

    assert_eq!(loaded.volume_percent, Some(42));
    assert_eq!(loaded.pane_layout, None);
  }

  #[test]
  fn an_unrelated_patch_preserves_an_unrecognized_pane_layout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let yaml = "volume_percent: 20\npane_layout:\n  axis: vertical\n  percent: 50\n  first: main\n  second: future_pane\n";
    std::fs::write(&path, yaml).unwrap();
    let previous: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
    assert!(load(&path).unwrap().pane_layout.is_none());

    save(&path, &PersistedRuntimeState::volume_percent(30)).unwrap();

    let current: serde_yaml::Value =
      serde_yaml::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(current["volume_percent"].as_u64(), Some(30));
    assert_eq!(current["pane_layout"], previous["pane_layout"]);

    let layout = lyrics_beside_main();
    save(&path, &PersistedRuntimeState::pane_layout(&layout)).unwrap();
    assert_eq!(load(&path).unwrap().pane_layout, Some(layout));
  }

  #[test]
  fn a_now_playing_leaf_in_the_tui_layout_is_dropped_on_load() {
    let mut layout = lyrics_beside_main();
    layout.detach(Pane::Lyrics, Pane::NowPlaying, SplitAxis::Vertical);
    let persisted = PersistedRuntimeState::pane_layout(&layout);

    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&persisted);

    assert_eq!(runtime.pane_layout, lyrics_beside_main());
  }

  #[test]
  fn missing_file_loads_as_empty_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    assert_eq!(load(&path).unwrap(), PersistedRuntimeState::default());
  }

  #[test]
  fn missing_or_older_state_defaults_playlist_sidebar_order_to_spotify() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let mut runtime = RuntimeState::default();

    assert_eq!(
      runtime.playlist_sidebar_order,
      SidebarPlaylistOrder::Spotify
    );
    let missing = load(&path).unwrap();
    assert_eq!(missing.playlist_sidebar_order, None);
    runtime.apply_persisted(&missing);
    assert_eq!(
      runtime.playlist_sidebar_order,
      SidebarPlaylistOrder::Spotify
    );

    std::fs::write(&path, "volume_percent: 42\nshuffle_enabled: true\n").unwrap();
    let older = load(&path).unwrap();
    assert_eq!(older.playlist_sidebar_order, None);
    runtime.apply_persisted(&older);
    assert_eq!(
      runtime.playlist_sidebar_order,
      SidebarPlaylistOrder::Spotify
    );
    assert_eq!(runtime.volume_percent, 42);
    assert!(runtime.shuffle_enabled);
  }

  #[test]
  fn playlist_sidebar_order_round_trips_all_modes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    for (order, token) in [
      (SidebarPlaylistOrder::Spotify, "spotify"),
      (SidebarPlaylistOrder::RecentlyPlayed, "recently_played"),
      (SidebarPlaylistOrder::Name, "name"),
    ] {
      let runtime = RuntimeState {
        playlist_sidebar_order: order,
        ..RuntimeState::default()
      };
      save(&path, &runtime.to_persisted()).unwrap();

      let yaml = std::fs::read_to_string(&path).unwrap();
      assert!(yaml.contains(&format!("playlist_sidebar_order: {token}\n")));
      let loaded = load(&path).unwrap();
      assert_eq!(loaded.playlist_sidebar_order, Some(order));
      let mut restored = RuntimeState::default();
      restored.apply_persisted(&loaded);
      assert_eq!(restored, runtime);
    }
  }

  #[test]
  fn unreadable_playlist_sidebar_order_keeps_other_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    for value in ["future_order", "null", "42", "[spotify]", "{new: mode}"] {
      std::fs::write(
        &path,
        format!("volume_percent: 42\nplaylist_sidebar_order: {value}\n"),
      )
      .unwrap();

      let loaded = load(&path).unwrap();
      assert_eq!(loaded.playlist_sidebar_order, None);
      assert_eq!(loaded.volume_percent, Some(42));
      let mut runtime = RuntimeState::default();
      runtime.apply_persisted(&loaded);
      assert_eq!(
        runtime.playlist_sidebar_order,
        SidebarPlaylistOrder::Spotify
      );
      assert_eq!(runtime.volume_percent, 42);
    }
  }

  #[test]
  fn playlist_sidebar_order_sparse_save_preserves_concurrent_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(
      &path,
      &PersistedRuntimeState {
        volume_percent: Some(20),
        active_source: Some(Source::Radio),
        ..Default::default()
      },
    )
    .unwrap();
    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&load(&path).unwrap());

    // Another instance updates the file after this runtime loaded its state.
    save(
      &path,
      &PersistedRuntimeState {
        volume_percent: Some(73),
        shuffle_enabled: Some(true),
        ..Default::default()
      },
    )
    .unwrap();
    runtime.playlist_sidebar_order = SidebarPlaylistOrder::Name;
    save(
      &path,
      &PersistedRuntimeState::playlist_sidebar_order(runtime.playlist_sidebar_order),
    )
    .unwrap();

    assert_eq!(
      load(&path).unwrap(),
      PersistedRuntimeState {
        volume_percent: Some(73),
        shuffle_enabled: Some(true),
        active_source: Some(Source::Radio),
        playlist_sidebar_order: Some(SidebarPlaylistOrder::Name),
        ..Default::default()
      }
    );
  }

  #[test]
  fn unrelated_sparse_saves_preserve_playlist_sidebar_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    for order in [
      SidebarPlaylistOrder::RecentlyPlayed,
      SidebarPlaylistOrder::Name,
    ] {
      save(&path, &PersistedRuntimeState::playlist_sidebar_order(order)).unwrap();
      let mut runtime = RuntimeState {
        playlist_sidebar_order: order,
        ..RuntimeState::default()
      };

      for patch in [
        PersistedRuntimeState::volume_percent(42),
        PersistedRuntimeState::active_source(Source::Radio),
        PersistedRuntimeState::shuffle_enabled(true),
      ] {
        runtime.apply_persisted(&patch);
        assert_eq!(runtime.playlist_sidebar_order, order);
        save(&path, &patch).unwrap();
        assert_eq!(load(&path).unwrap().playlist_sidebar_order, Some(order));
      }
    }
  }

  #[test]
  fn playlist_sidebar_order_patches_merge_and_restore_spotify() {
    let mut merged = PersistedRuntimeState::default();
    assert!(merged.is_empty());

    for order in [
      SidebarPlaylistOrder::RecentlyPlayed,
      SidebarPlaylistOrder::Name,
      SidebarPlaylistOrder::Spotify,
    ] {
      let patch = PersistedRuntimeState::playlist_sidebar_order(order);
      assert!(!patch.is_empty());
      assert_eq!(
        patch,
        PersistedRuntimeState {
          playlist_sidebar_order: Some(order),
          ..Default::default()
        }
      );
      merged.merge_patch(&patch);
      assert_eq!(merged, patch);
    }
  }

  #[test]
  fn pinned_playlists_round_trip_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let runtime = RuntimeState {
      pinned_playlists: vec![
        "spotify:playlist:second".to_string(),
        "spotify:playlist:first".to_string(),
      ],
      playlist_pin_accounts: [
        ("spotify:playlist:second".into(), "account-b".into()),
        ("spotify:playlist:first".into(), "account-a".into()),
      ]
      .into(),
      ..Default::default()
    };

    save(&path, &runtime.to_persisted()).unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(
      loaded.pinned_playlists,
      Some(runtime.pinned_playlists.clone())
    );
    let mut restored = RuntimeState::default();
    restored.apply_persisted(&loaded);
    assert_eq!(restored, runtime);
  }

  #[test]
  fn pin_accounts_merge_without_reassigning_another_accounts_pin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let mut first = PersistedRuntimeState::pinned_playlist("spotify:playlist:first");
    first.playlist_pin_accounts =
      Some([("spotify:playlist:first".into(), "account-a".into())].into());
    save(&path, &first).unwrap();
    let mut second = PersistedRuntimeState::pinned_playlist("spotify:playlist:second");
    second.playlist_pin_accounts = Some(
      [
        ("spotify:playlist:first".into(), "account-b".into()),
        ("spotify:playlist:second".into(), "account-b".into()),
        ("spotify:playlist:notpinned".into(), "account-b".into()),
      ]
      .into(),
    );
    save(&path, &second).unwrap();
    assert_eq!(
      load(&path).unwrap().playlist_pin_accounts.unwrap(),
      [
        ("spotify:playlist:first".into(), "account-a".into()),
        ("spotify:playlist:second".into(), "account-b".into()),
      ]
      .into()
    );
  }

  #[test]
  fn batch_pruning_rechecks_pin_accounts_and_preserves_other_saved_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let pins: Vec<String> = ["first", "second", "other", "unknown"]
      .map(|id| format!("spotify:playlist:{id}"))
      .into();
    save(
      &path,
      &PersistedRuntimeState {
        pinned_playlists: Some(pins.clone()),
        playlist_pin_accounts: Some(
          [
            (pins[0].clone(), "account-a".into()),
            (pins[1].clone(), "account-a".into()),
            (pins[2].clone(), "account-b".into()),
          ]
          .into(),
        ),
        volume_percent: Some(73),
        ..Default::default()
      },
    )
    .unwrap();
    // Another instance removes and re-pins a URI under B after A's snapshot.
    save_removing_pinned_playlist(&path, &pins[1]).unwrap();
    let mut repinned = PersistedRuntimeState::pinned_playlist(&pins[1]);
    repinned.playlist_pin_accounts = Some([(pins[1].clone(), "account-b".into())].into());
    save(&path, &repinned).unwrap();
    save_removing_pinned_playlists(&path, &pins, Some("account-a")).unwrap();
    let saved = load(&path).unwrap();
    assert_eq!(
      saved.pinned_playlists.unwrap(),
      [pins[2].clone(), pins[3].clone(), pins[1].clone()]
    );
    assert_eq!(
      saved.playlist_pin_accounts.unwrap(),
      [
        (pins[1].clone(), "account-b".into()),
        (pins[2].clone(), "account-b".into()),
      ]
      .into()
    );
    assert_eq!(saved.volume_percent, Some(73));
  }

  #[test]
  fn a_pin_patch_appends_to_pins_written_by_another_instance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:first"),
    )
    .unwrap();
    let mut stale_runtime = RuntimeState::default();
    stale_runtime.apply_persisted(&load(&path).unwrap());

    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:second"),
    )
    .unwrap();
    save(&path, &PersistedRuntimeState::volume_percent(73)).unwrap();

    stale_runtime
      .pinned_playlists
      .push("spotify:playlist:third".to_string());
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist(&stale_runtime.pinned_playlists[1]),
    )
    .unwrap();
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:first"),
    )
    .unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.volume_percent, Some(73));
    assert_eq!(
      loaded.pinned_playlists.unwrap(),
      [
        "spotify:playlist:first",
        "spotify:playlist:second",
        "spotify:playlist:third"
      ]
    );
  }

  #[test]
  fn a_stale_instance_cannot_add_a_pin_after_another_instance_fills_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(
      &path,
      &PersistedRuntimeState {
        volume_percent: Some(42),
        active_source: Some(Source::Radio),
        shuffle_enabled: Some(true),
        pinned_playlists: Some(
          (0..99)
            .map(|id| format!("spotify:playlist:pin{id}"))
            .collect(),
        ),
        radio_stations: Some(vec![RadioStationConfig {
          name: "Alpha".to_string(),
          url: "https://example.test/alpha".to_string(),
        }]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut stale_runtime = RuntimeState::default();
    stale_runtime.apply_persisted(&load(&path).unwrap());
    assert_eq!(stale_runtime.pinned_playlists.len(), 99);

    // A second instance fills the last slot and updates an unrelated field.
    let mut other_instance = PersistedRuntimeState::pinned_playlist("spotify:playlist:pin99");
    other_instance.volume_percent = Some(73);
    save(&path, &other_instance).unwrap();
    let full_state = load(&path).unwrap();
    assert_eq!(full_state.pinned_playlists.as_ref().unwrap().len(), 100);
    assert_eq!(full_state.volume_percent, Some(73));
    let saved_bytes = std::fs::read(&path).unwrap();

    stale_runtime
      .pinned_playlists
      .push("spotify:playlist:pin100".to_string());
    let mut patch = PersistedRuntimeState::pinned_playlist(&stale_runtime.pinned_playlists[99]);
    patch.volume_percent = Some(11);
    patch.active_source = Some(Source::Local);
    let error = save(&path, &patch).unwrap_err();

    assert!(error.downcast_ref::<PlaylistPinLimitReached>().is_some());
    assert_eq!(std::fs::read(&path).unwrap(), saved_bytes);
    assert_eq!(load(&path).unwrap(), full_state);
  }

  #[test]
  fn a_partially_accepted_pin_batch_is_rejected_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(
      &path,
      &PersistedRuntimeState {
        pinned_playlists: Some(
          (0..99)
            .map(|id| format!("spotify:playlist:pin{id}"))
            .collect(),
        ),
        ..Default::default()
      },
    )
    .unwrap();
    let saved_bytes = std::fs::read(&path).unwrap();

    let error = save(
      &path,
      &PersistedRuntimeState {
        pinned_playlists: Some(vec![
          "spotify:playlist:pin99".to_string(),
          "spotify:playlist:pin100".to_string(),
        ]),
        ..Default::default()
      },
    )
    .unwrap_err();

    assert!(error.downcast_ref::<PlaylistPinLimitReached>().is_some());
    assert_eq!(std::fs::read(&path).unwrap(), saved_bytes);
  }

  #[test]
  fn a_full_pin_list_accepts_existing_empty_invalid_and_absent_pin_patches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let pins: Vec<_> = (0..100)
      .map(|id| format!("spotify:playlist:pin{id}"))
      .collect();
    save(
      &path,
      &PersistedRuntimeState {
        pinned_playlists: Some(pins.clone()),
        ..Default::default()
      },
    )
    .unwrap();

    for incoming in [
      Some(vec![
        " spotify:playlist:pin0 ".to_string(),
        "spotify:playlist:pin0".to_string(),
      ]),
      Some(Vec::new()),
      Some(vec![
        " ".to_string(),
        "spotify:playlist:".to_string(),
        "spotify:track:other".to_string(),
      ]),
      None,
    ] {
      save(
        &path,
        &PersistedRuntimeState {
          pinned_playlists: incoming,
          volume_percent: Some(42),
          ..Default::default()
        },
      )
      .unwrap();
      let loaded = load(&path).unwrap();
      assert_eq!(loaded.pinned_playlists.as_ref(), Some(&pins));
      assert_eq!(loaded.volume_percent, Some(42));
    }
  }

  #[test]
  fn an_immediate_pin_then_unpin_stays_removed_after_later_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:first"),
    )
    .unwrap();
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:second"),
    )
    .unwrap();

    save_removing_pinned_playlist(&path, "spotify:playlist:first").unwrap();
    save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:third"),
    )
    .unwrap();
    assert_eq!(
      load(&path).unwrap().pinned_playlists.unwrap(),
      ["spotify:playlist:second", "spotify:playlist:third"]
    );

    // Explicitly pinning it again moves it to the end of the block.
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:first"),
    )
    .unwrap();
    assert_eq!(
      load(&path).unwrap().pinned_playlists.unwrap(),
      [
        "spotify:playlist:second",
        "spotify:playlist:third",
        "spotify:playlist:first"
      ]
    );
  }

  #[test]
  fn save_removing_pinned_playlist_removes_only_that_uri() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let yaml = "volume_percent: 55\n\
      pinned_playlists: [spotify:playlist:first, spotify:playlist:second, spotify:playlist:third]\n\
      radio_stations: [{name: Alpha, url: 'https://example.test/alpha'}]\n";
    std::fs::write(&path, yaml).unwrap();

    save_removing_pinned_playlist(&path, " spotify:playlist:second ").unwrap();

    let mut expected: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
    expected["pinned_playlists"] =
      serde_yaml::to_value(["spotify:playlist:first", "spotify:playlist:third"]).unwrap();
    let actual: serde_yaml::Value =
      serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(actual, expected);
  }

  #[test]
  fn pins_are_sanitized_on_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let mut pins = [
      " spotify:playlist:first ",
      "spotify:playlist:first",
      "",
      " ",
      "spotify:playlist:",
      "spotify:album:album",
      "local:playlist:local",
      "https://open.spotify.com/playlist/playlist",
      "spotify:playlist:bad id",
      "spotify:playlist:id:tracks",
      "spotify:playlist:id?query",
      "spotify:playlist:播放列表",
      "ytmusic:playlist:PL_mix-1",
      "ytmusic:playlist:PL?mix",
      "ytmusic:album:MPREb_1",
    ]
    .map(str::to_string)
    .to_vec();
    pins.extend((0..105).map(|id| format!("spotify:playlist:pin{id}")));
    std::fs::write(
      &path,
      serde_yaml::to_string(&PersistedRuntimeState {
        volume_percent: Some(42),
        pinned_playlists: Some(pins),
        ..Default::default()
      })
      .unwrap(),
    )
    .unwrap();

    let loaded = load(&path).unwrap();
    let mut expected = vec![
      "spotify:playlist:first".to_string(),
      "ytmusic:playlist:PL_mix-1".to_string(),
    ];
    expected.extend((0..98).map(|id| format!("spotify:playlist:pin{id}")));
    assert_eq!(loaded.volume_percent, Some(42));
    assert_eq!(loaded.pinned_playlists.as_ref().unwrap().len(), 100);
    assert_eq!(loaded.pinned_playlists, Some(expected));
  }

  #[test]
  fn pins_are_sanitized_when_applied_snapshotted_and_merged() {
    let pins = [
      " spotify:playlist:first ",
      "spotify:track:other",
      "spotify:playlist:first",
    ]
    .map(str::to_string)
    .to_vec();
    let persisted = PersistedRuntimeState {
      pinned_playlists: Some(pins.clone()),
      ..Default::default()
    };
    let expected = Some(vec!["spotify:playlist:first".to_string()]);
    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&persisted);
    assert_eq!(runtime.pinned_playlists, ["spotify:playlist:first"]);

    runtime.pinned_playlists = pins;
    assert_eq!(runtime.to_persisted().pinned_playlists, expected);
    let mut merged = PersistedRuntimeState::default();
    merged.merge_patch(&persisted);
    assert_eq!(merged.pinned_playlists, expected);

    runtime.apply_persisted(&PersistedRuntimeState::default());
    assert!(!runtime.pinned_playlists.is_empty());
    runtime.apply_persisted(&PersistedRuntimeState {
      pinned_playlists: Some(Vec::new()),
      ..Default::default()
    });
    assert!(runtime.pinned_playlists.is_empty());
  }

  #[test]
  fn pin_patches_are_sparse_and_do_not_clear_existing_pins() {
    let patch = PersistedRuntimeState::pinned_playlist(" spotify:playlist:first ");
    assert!(!patch.is_empty());
    assert_eq!(
      patch,
      PersistedRuntimeState {
        pinned_playlists: Some(vec!["spotify:playlist:first".to_string()]),
        ..Default::default()
      }
    );
    for uri in ["", " ", "spotify:playlist:", "spotify:track:other"] {
      assert!(PersistedRuntimeState::pinned_playlist(uri).is_empty());
    }

    let mut merged = patch;
    merged.merge_patch(&PersistedRuntimeState {
      pinned_playlists: Some(Vec::new()),
      ..Default::default()
    });
    assert_eq!(merged.pinned_playlists.unwrap(), ["spotify:playlist:first"]);
  }

  #[test]
  fn pin_patch_merges_keep_the_first_hundred_uris() {
    let expected: Vec<_> = (0..100)
      .map(|id| format!("spotify:playlist:pin{id}"))
      .collect();
    let mut merged = PersistedRuntimeState {
      pinned_playlists: Some(expected.clone()),
      ..Default::default()
    };
    merged.merge_patch(&PersistedRuntimeState::pinned_playlist(
      "spotify:playlist:extra",
    ));
    assert_eq!(merged.pinned_playlists, Some(expected));
  }

  #[test]
  fn an_old_state_file_without_pins_loads_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    std::fs::write(&path, "volume_percent: 42\n").unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.pinned_playlists, None);
    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&loaded);
    assert_eq!(runtime.volume_percent, 42);
    assert!(runtime.pinned_playlists.is_empty());
  }

  #[test]
  fn pruning_pins_removes_only_requested_uris_from_the_latest_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    for uri in [
      "spotify:playlist:kept",
      "spotify:playlist:stale1",
      "spotify:playlist:stale2",
    ] {
      save(&path, &PersistedRuntimeState::pinned_playlist(uri)).unwrap();
    }
    // Another instance pins a playlist after the prune caller loaded its list.
    save(
      &path,
      &PersistedRuntimeState::pinned_playlist("spotify:playlist:added"),
    )
    .unwrap();
    for uri in ["spotify:playlist:stale1", "spotify:playlist:stale2"] {
      save_removing_pinned_playlist(&path, uri).unwrap();
    }
    save(&path, &PersistedRuntimeState::shuffle_enabled(true)).unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.shuffle_enabled, Some(true));
    assert_eq!(
      loaded.pinned_playlists.unwrap(),
      ["spotify:playlist:kept", "spotify:playlist:added"]
    );
  }

  #[test]
  fn removing_an_absent_pin_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    for _ in 0..2 {
      save_removing_pinned_playlist(&path, "spotify:playlist:absent").unwrap();
      assert_eq!(load(&path).unwrap().pinned_playlists, Some(Vec::new()));
    }
  }

  #[test]
  fn state_round_trips_all_runtime_attributes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("spotatui").join("state.yml");
    let state = PersistedRuntimeState {
      first_run_complete: Some(true),
      volume_percent: Some(42),
      shuffle_enabled: Some(true),
      active_source: Some(Source::Radio),
      playlist_sidebar_order: Some(SidebarPlaylistOrder::RecentlyPlayed),
      pinned_playlists: Some(vec!["spotify:playlist:first".to_string()]),
      playlist_pin_accounts: Some([("spotify:playlist:first".into(), "account-a".into())].into()),
      seen_announcement_ids: Some(vec!["a".to_string(), "b".to_string()]),
      dismissed_announcements: Some(vec!["old".to_string()]),
      sidebar_width_percent: Some(25),
      playbar_height_rows: Some(7),
      library_height_percent: Some(35),
      pane_layout: Some(lyrics_beside_main()),
      gui_pane_layout: Some(GuiLayout::default()),
      pitch_view_chosen: Some(false),
      radio_stations: Some(vec![RadioStationConfig {
        name: "Station".to_string(),
        url: "https://example.test/stream".to_string(),
      }]),
      community_pin_prompt_shown: Some(true),
      qobuz_bundle_cache: Some(QobuzBundleCache {
        bundle_version: "8.2.0-b034".to_string(),
        app_id: "123456789".to_string(),
        app_secret: "s".repeat(32),
        oauth_key: "k".to_string(),
      }),
      spotify_device_id: Some("device-a".to_string()),
    };

    save(&path, &state).unwrap();

    let yaml = std::fs::read_to_string(&path).unwrap();
    assert!(yaml.contains("active_source: Radio"));
    assert_eq!(load(&path).unwrap(), state);

    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let dir_mode = std::fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
      let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
      assert_eq!(dir_mode, 0o700);
      assert_eq!(file_mode, 0o600);
    }
  }

  #[test]
  fn the_spotify_device_id_saves_as_a_sparse_patch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();

    save(
      &path,
      &PersistedRuntimeState::spotify_device_id(" device-a "),
    )
    .unwrap();

    let saved = load(&path).unwrap();
    assert_eq!(saved.spotify_device_id.as_deref(), Some("device-a"));
    assert_eq!(saved.volume_percent, Some(42));
  }

  #[test]
  fn a_later_spotify_device_id_replaces_the_earlier_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    save(&path, &PersistedRuntimeState::spotify_device_id("device-a")).unwrap();
    save(&path, &PersistedRuntimeState::spotify_device_id("device-b")).unwrap();

    assert_eq!(
      load(&path).unwrap().spotify_device_id.as_deref(),
      Some("device-b")
    );
  }

  #[test]
  fn a_blank_spotify_device_id_is_no_patch() {
    let patch = PersistedRuntimeState::spotify_device_id("   ");
    assert!(patch.is_empty());

    let mut runtime = RuntimeState {
      spotify_device_id: Some("kept".to_string()),
      ..RuntimeState::default()
    };
    runtime.apply_persisted(&patch);
    assert_eq!(runtime.spotify_device_id.as_deref(), Some("kept"));
  }

  #[test]
  fn an_old_state_file_with_key_tiers_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    std::fs::write(
      &path,
      "volume_percent: 30\nclient_key_tiers:\n  abc: restricted2026\n",
    )
    .unwrap();

    assert_eq!(load(&path).unwrap().volume_percent, Some(30));
  }
  #[test]
  fn community_pin_prompt_shown_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    save(
      &path,
      &PersistedRuntimeState::community_pin_prompt_shown(true),
    )
    .unwrap();

    assert_eq!(load(&path).unwrap().community_pin_prompt_shown, Some(true));
  }

  #[test]
  fn incomplete_qobuz_bundle_cache_is_dropped_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    save(
      &path,
      &PersistedRuntimeState::qobuz_bundle_cache(QobuzBundleCache {
        bundle_version: "8.2.0-b034".to_string(),
        app_id: String::new(),
        app_secret: "s".to_string(),
        oauth_key: "k".to_string(),
      }),
    )
    .unwrap();

    assert_eq!(load(&path).unwrap().qobuz_bundle_cache, None);
  }

  #[test]
  fn state_load_and_save_caps_playbar_height_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    std::fs::write(
      &path,
      format!("playbar_height_rows: {}\n", MAX_PLAYBAR_ROWS + 10),
    )
    .unwrap();

    assert_eq!(
      load(&path).unwrap().playbar_height_rows,
      Some(MAX_PLAYBAR_ROWS)
    );

    save(
      &path,
      &PersistedRuntimeState {
        volume_percent: Some(40),
        ..Default::default()
      },
    )
    .unwrap();

    assert_eq!(
      load(&path).unwrap().playbar_height_rows,
      Some(MAX_PLAYBAR_ROWS)
    );
  }

  #[test]
  fn state_save_merges_sparse_patches_without_clobbering_unmentioned_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    let existing = PersistedRuntimeState {
      volume_percent: Some(20),
      active_source: Some(Source::Radio),
      seen_announcement_ids: Some(vec!["first".to_string()]),
      radio_stations: Some(vec![RadioStationConfig {
        name: "Alpha".to_string(),
        url: "https://example.test/alpha".to_string(),
      }]),
      ..Default::default()
    };
    save(&path, &existing).unwrap();

    let patch = PersistedRuntimeState {
      shuffle_enabled: Some(true),
      seen_announcement_ids: Some(vec!["second".to_string()]),
      radio_stations: Some(vec![RadioStationConfig {
        name: "Beta".to_string(),
        url: "https://example.test/beta".to_string(),
      }]),
      ..Default::default()
    };
    save(&path, &patch).unwrap();

    assert_eq!(
      load(&path).unwrap(),
      PersistedRuntimeState {
        volume_percent: Some(20),
        shuffle_enabled: Some(true),
        active_source: Some(Source::Radio),
        seen_announcement_ids: Some(vec!["first".to_string(), "second".to_string()]),
        radio_stations: Some(vec![
          RadioStationConfig {
            name: "Alpha".to_string(),
            url: "https://example.test/alpha".to_string(),
          },
          RadioStationConfig {
            name: "Beta".to_string(),
            url: "https://example.test/beta".to_string(),
          },
        ]),
        ..Default::default()
      }
    );
  }

  #[test]
  fn concurrent_saves_preserve_both_disjoint_patches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    // A larger state file increases the chance that the two saves overlap.
    save(
      &path,
      &PersistedRuntimeState {
        seen_announcement_ids: Some((0..16_384).map(|n| format!("notice-{n}")).collect()),
        ..Default::default()
      },
    )
    .unwrap();
    let start = std::sync::Barrier::new(2);

    std::thread::scope(|scope| {
      let volume = scope.spawn(|| {
        start.wait();
        save(&path, &PersistedRuntimeState::volume_percent(42))
      });
      let shuffle = scope.spawn(|| {
        start.wait();
        save(&path, &PersistedRuntimeState::shuffle_enabled(true))
      });
      volume.join().unwrap().unwrap();
      shuffle.join().unwrap().unwrap();
    });

    let saved = load(&path).unwrap();
    assert_eq!(saved.volume_percent, Some(42));
    assert_eq!(saved.shuffle_enabled, Some(true));
  }

  #[test]
  fn save_heals_a_malformed_state_file_and_keeps_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    let garbage = "this: is: not: valid: yaml: [\n";
    std::fs::write(&path, garbage).unwrap();

    // A malformed file makes `load` fail, but `save` must still succeed.
    assert!(load(&path).is_err());
    save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();

    // The corrupt bytes are preserved next to the healed file, untouched.
    let backup = path.with_extension("yml.bak");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), garbage);

    // The rewritten file parses and reflects the patch, starting from defaults.
    assert_eq!(
      load(&path).unwrap(),
      PersistedRuntimeState {
        volume_percent: Some(42),
        ..Default::default()
      }
    );
  }

  #[test]
  fn save_heals_a_non_utf8_state_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");
    // A write truncated mid-multibyte-character leaves invalid UTF-8 on disk.
    let garbage = b"volume_percent: 5\xff\xfe";
    std::fs::write(&path, garbage).unwrap();

    assert!(load(&path).is_err());
    save(&path, &PersistedRuntimeState::volume_percent(42)).unwrap();

    let backup = path.with_extension("yml.bak");
    assert_eq!(std::fs::read(&backup).unwrap(), garbage);
    assert_eq!(
      load(&path).unwrap(),
      PersistedRuntimeState {
        volume_percent: Some(42),
        ..Default::default()
      }
    );
  }

  #[test]
  fn save_leaves_no_temporary_files_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    save(&path, &PersistedRuntimeState::volume_percent(30)).unwrap();

    let has_temp = std::fs::read_dir(dir.path())
      .unwrap()
      .filter_map(Result::ok)
      .any(|entry| entry.file_name().to_string_lossy().contains(".tmp"));
    assert!(!has_temp, "atomic save left a temporary file behind");
  }

  #[test]
  fn radio_station_removal_preserves_other_runtime_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.yml");

    save(
      &path,
      &PersistedRuntimeState {
        volume_percent: Some(55),
        radio_stations: Some(vec![
          RadioStationConfig {
            name: "Alpha".to_string(),
            url: "https://example.test/alpha".to_string(),
          },
          RadioStationConfig {
            name: "Beta".to_string(),
            url: "https://example.test/beta".to_string(),
          },
        ]),
        ..Default::default()
      },
    )
    .unwrap();

    save_removing_radio_station(&path, " https://example.test/alpha ").unwrap();

    assert_eq!(
      load(&path).unwrap(),
      PersistedRuntimeState {
        volume_percent: Some(55),
        radio_stations: Some(vec![RadioStationConfig {
          name: "Beta".to_string(),
          url: "https://example.test/beta".to_string(),
        }]),
        ..Default::default()
      }
    );
  }

  #[test]
  fn persisted_runtime_state_builds_sparse_patches() {
    let mut patch = PersistedRuntimeState::volume_percent(120);
    patch.merge_patch(&PersistedRuntimeState::active_source(Source::Subsonic));
    patch.merge_patch(&PersistedRuntimeState::playbar_height_rows(
      MAX_PLAYBAR_ROWS + 10,
    ));

    assert_eq!(
      patch,
      PersistedRuntimeState {
        volume_percent: Some(100),
        active_source: Some(Source::Subsonic),
        playbar_height_rows: Some(MAX_PLAYBAR_ROWS),
        ..Default::default()
      }
    );
  }

  #[test]
  fn applying_a_persisted_device_id_trims_it_and_keeps_an_absent_one() {
    let mut runtime = RuntimeState {
      spotify_device_id: Some("existing".to_string()),
      ..RuntimeState::default()
    };

    runtime.apply_persisted(&PersistedRuntimeState::default());
    assert_eq!(runtime.spotify_device_id.as_deref(), Some("existing"));

    runtime.apply_persisted(&PersistedRuntimeState {
      spotify_device_id: Some(" new ".to_string()),
      ..PersistedRuntimeState::default()
    });
    assert_eq!(runtime.spotify_device_id.as_deref(), Some("new"));
    assert_eq!(
      runtime.to_persisted().spotify_device_id.as_deref(),
      Some("new")
    );
  }
  #[test]
  fn runtime_state_applies_and_sanitizes_persisted_values() {
    let state = PersistedRuntimeState {
      volume_percent: Some(150),
      active_source: Some(Source::Subsonic),
      seen_announcement_ids: Some(vec![" seen ".to_string(), " ".to_string()]),
      sidebar_width_percent: Some(120),
      playbar_height_rows: Some(MAX_PLAYBAR_ROWS + 10),
      library_height_percent: Some(101),
      radio_stations: Some(vec![
        RadioStationConfig {
          name: " Good ".to_string(),
          url: " https://example.test ".to_string(),
        },
        RadioStationConfig {
          name: "Duplicate".to_string(),
          url: "https://example.test".to_string(),
        },
        RadioStationConfig {
          name: "Broken".to_string(),
          url: " ".to_string(),
        },
      ]),
      ..Default::default()
    };

    let mut runtime = RuntimeState::default();
    runtime.apply_persisted(&state);

    assert_eq!(runtime.volume_percent, 100);
    assert_eq!(runtime.active_source, Source::Subsonic);
    assert_eq!(runtime.seen_announcement_ids, vec!["seen"]);
    assert_eq!(runtime.sidebar_width_percent, 100);
    assert_eq!(runtime.playbar_height_rows, MAX_PLAYBAR_ROWS);
    assert_eq!(runtime.library_height_percent, 100);
    assert_eq!(
      runtime.radio_stations,
      vec![RadioStationConfig {
        name: "Good".to_string(),
        url: "https://example.test".to_string(),
      }]
    );
  }

  #[test]
  fn radio_station_helpers_trim_dedupe_and_remove() {
    let mut runtime = RuntimeState::default();

    assert_eq!(
      runtime
        .add_radio_station(" Groove ", " https://example.test/stream ")
        .unwrap(),
      RadioStationAddOutcome::Added
    );
    assert_eq!(runtime.radio_stations[0].name, "Groove");
    assert_eq!(runtime.radio_stations[0].url, "https://example.test/stream");
    assert_eq!(
      runtime
        .add_radio_station("Duplicate", "https://example.test/stream")
        .unwrap(),
      RadioStationAddOutcome::AlreadyExists
    );

    let removed = runtime
      .remove_radio_station_by_url(" https://example.test/stream ")
      .unwrap();
    assert_eq!(
      removed.map(|station| station.name),
      Some("Groove".to_string())
    );
    assert!(runtime.radio_stations.is_empty());
  }
}
