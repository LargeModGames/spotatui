use crate::core::format::Template;
use crate::core::input::{Arrow, Key};
use crate::core::state::{sanitized_radio_stations, RadioStationConfig};
// Re-exported so existing `crate::core::user_config::{Theme, ...}` importers
// keep working now that the theme types live in `core/theme.rs`.
pub use crate::core::theme::{color_to_string, parse_theme_item, Theme, ThemePreset};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::{fs, path::PathBuf};
#[cfg(feature = "soloist")]
use std::{
  path::Path,
  sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
  },
};

const FILE_NAME: &str = "config.yml";
pub(crate) const IS_PHONE: bool = cfg!(any(target_os = "android", target_os = "ios"));
const DEFAULT_MOBILE_LOOK: &str = "glass";
pub(crate) const MOBILE_LOOKS: &[&str] = &[DEFAULT_MOBILE_LOOK, "terminal"];

/// The Connect name of a fresh install; on Android with the phone's model, so a
/// phone and a desktop spotatui on one account have different names.
fn default_device_name() -> String {
  #[cfg(target_os = "android")]
  if let Some(model) = android_model() {
    return format!("spotatui ({model})");
  }
  "spotatui".to_string()
}

/// The preset of a fresh install: Amber on a phone, where the Terminal look draws with it.
fn default_preset(phone: bool) -> ThemePreset {
  if phone {
    ThemePreset::Amber
  } else {
    ThemePreset::Default
  }
}

#[cfg(target_os = "android")]
fn android_model() -> Option<String> {
  let mut value = [0 as libc::c_char; libc::PROP_VALUE_MAX as usize];
  // SAFETY: the buffer holds PROP_VALUE_MAX bytes, the most the call writes.
  let len =
    unsafe { libc::__system_property_get(c"ro.product.model".as_ptr(), value.as_mut_ptr()) };
  let bytes = value[..usize::try_from(len).ok()?]
    .iter()
    .map(|&c| c as u8)
    .collect();
  String::from_utf8(bytes)
    .ok()
    .filter(|model| !model.trim().is_empty())
}

pub const DEFAULT_TICK_RATE_MILLISECONDS: u64 = 250;
pub const DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS: u64 = 16;
pub const MAX_TICK_RATE_MILLISECONDS: u64 = 999;
#[cfg(feature = "art-decode")]
pub const MIN_PLAYBAR_COVER_ART_SIZE_PERCENT: u16 = 25;
#[cfg(feature = "art-decode")]
pub const MAX_PLAYBAR_COVER_ART_SIZE_PERCENT: u16 = 200;

#[cfg(feature = "art-decode")]
pub fn clamp_playbar_cover_art_size_percent(value: u16) -> u16 {
  value.clamp(
    MIN_PLAYBAR_COVER_ART_SIZE_PERCENT,
    MAX_PLAYBAR_COVER_ART_SIZE_PERCENT,
  )
}

#[cfg(feature = "cover-art")]
pub fn normalize_cover_art_dither_algorithm(value: &str) -> &'static str {
  match value {
    "bayer8x8" => "bayer8x8",
    "atkinson" => "atkinson",
    _ => "stucki",
  }
}

#[cfg(feature = "cover-art")]
pub(crate) fn normalize_cover_art_dither_pixel_scale(value: i64) -> u8 {
  value.clamp(1, 3) as u8
}

// Only the settings arm for the playbar size (a render-side setting) calls
// this, so it follows `cover-art` while its `clamp` sibling stays with the
// decode half for config loading.
#[cfg(feature = "cover-art")]
pub fn normalize_playbar_cover_art_size_percent(value: i64) -> u16 {
  value.clamp(
    MIN_PLAYBAR_COVER_ART_SIZE_PERCENT as i64,
    MAX_PLAYBAR_COVER_ART_SIZE_PERCENT as i64,
  ) as u16
}

pub fn validate_tick_rate_milliseconds(value: u64, label: &str) -> Result<u64> {
  if (1..=MAX_TICK_RATE_MILLISECONDS).contains(&value) {
    Ok(value)
  } else {
    Err(anyhow!("{label} must be between 1 and 999 milliseconds"))
  }
}

pub fn normalize_tick_rate_milliseconds(value: i64) -> u64 {
  value.clamp(1, MAX_TICK_RATE_MILLISECONDS as i64) as u64
}

/// The Qobuz `format_id` values, in the order of [`QOBUZ_QUALITY_LABELS`].
const QOBUZ_QUALITY_IDS: [u8; 4] = [5, 6, 7, 27];
/// Settings-screen labels for the Qobuz qualities, in [`QOBUZ_QUALITY_IDS`] order.
#[cfg_attr(not(feature = "qobuz"), allow(dead_code))]
pub const QOBUZ_QUALITY_LABELS: &[&str] = &["MP3 320", "FLAC 16/44.1", "FLAC 24/96", "FLAC 24/192"];
/// The default quality (FLAC 16/44.1) as an index into both tables.
const QOBUZ_QUALITY_DEFAULT_INDEX: usize = 1;
const QOBUZ_QUALITY_DEFAULT: u8 = QOBUZ_QUALITY_IDS[QOBUZ_QUALITY_DEFAULT_INDEX];

/// The settings label of a Qobuz `format_id` (unknown ids read as the default).
#[cfg_attr(not(feature = "qobuz"), allow(dead_code))]
pub fn qobuz_quality_label(quality: u8) -> &'static str {
  let index = QOBUZ_QUALITY_IDS
    .iter()
    .position(|&id| id == quality)
    .unwrap_or(QOBUZ_QUALITY_DEFAULT_INDEX);
  QOBUZ_QUALITY_LABELS[index]
}

/// The Qobuz `format_id` behind a settings label (unknown labels read as the default).
#[cfg_attr(not(feature = "qobuz"), allow(dead_code))]
pub fn qobuz_quality_from_label(label: &str) -> u8 {
  let index = QOBUZ_QUALITY_LABELS
    .iter()
    .position(|&l| l == label)
    .unwrap_or(QOBUZ_QUALITY_DEFAULT_INDEX);
  QOBUZ_QUALITY_IDS[index]
}

/// A configured Qobuz quality, or the default for an unknown id.
/// The native streaming bitrates librespot offers, in kbps.
pub const STREAMING_BITRATES: &[&str] = &["96", "160", "320"];
const STREAMING_BITRATE_DEFAULT: u16 = 320;

pub fn streaming_bitrate_or_default(bitrate: u16) -> u16 {
  if STREAMING_BITRATES.contains(&bitrate.to_string().as_str()) {
    bitrate
  } else {
    STREAMING_BITRATE_DEFAULT
  }
}

fn qobuz_quality_or_default(quality: u8) -> u8 {
  if QOBUZ_QUALITY_IDS.contains(&quality) {
    quality
  } else {
    QOBUZ_QUALITY_DEFAULT
  }
}

/// Parse a human-readable update delay into seconds.
/// Accepts: "0", "30s", "10m", "2h", "7d", or a bare second count.
pub fn parse_update_delay_secs(value: &str) -> Result<u64, String> {
  let value = value.trim();
  if value == "0" || value.is_empty() {
    return Ok(0);
  }

  for (suffix, multiplier, label) in [
    ("d", 86400_u64, "days"),
    ("h", 3600_u64, "hours"),
    ("m", 60_u64, "minutes"),
    ("s", 1_u64, "seconds"),
  ] {
    if let Some(amount) = value.strip_suffix(suffix) {
      let amount = amount
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("Invalid {label} value"))?;
      return amount
        .checked_mul(multiplier)
        .ok_or_else(|| format!("Invalid {label} value: delay is too large"));
    }
  }

  value
    .parse::<u64>()
    .map_err(|_| "Invalid numeric value or unknown suffix".to_string())
}

/// Parse an audio cache limit in bytes, with optional binary K, M or G units.
/// Empty values and zero (with or without a unit) mean unlimited.
pub fn parse_audio_cache_limit(value: &str) -> Result<Option<u64>, String> {
  let value = value.trim();
  if value.is_empty() {
    return Ok(None);
  }

  let (amount, multiplier) = match value.as_bytes().last() {
    Some(b'K' | b'k') => (&value[..value.len() - 1], 1024_u64),
    Some(b'M' | b'm') => (&value[..value.len() - 1], 1024_u64.pow(2)),
    Some(b'G' | b'g') => (&value[..value.len() - 1], 1024_u64.pow(3)),
    _ => (value, 1_u64),
  };
  if amount.is_empty() || !amount.bytes().all(|digit| digit.is_ascii_digit()) {
    return Err("Use a byte count or a K, M or G suffix".to_string());
  }

  let bytes = amount
    .bytes()
    .try_fold(0_u64, |size, digit| {
      size
        .checked_mul(10)
        .and_then(|size| size.checked_add(u64::from(digit - b'0')))
    })
    .and_then(|size| size.checked_mul(multiplier))
    .ok_or_else(|| "Size is too large".to_string())?;
  Ok(Some(bytes).filter(|&size| size != 0))
}

#[cfg(feature = "self-update")]
pub fn format_update_delay_secs(secs: u64) -> String {
  if secs >= 86400 {
    format!("{}d", secs / 86400)
  } else if secs >= 3600 {
    format!("{}h", secs / 3600)
  } else if secs >= 60 {
    format!("{}m", secs / 60)
  } else {
    format!("{}s", secs)
  }
}

pub(crate) fn default_app_config_dir() -> Option<PathBuf> {
  crate::core::paths::app_config_dir()
}

fn config_paths_in(app_config_dir: PathBuf) -> Result<UserConfigPaths> {
  // Restrict only the app directory, which can hold plaintext credentials.
  // Its parent (for example ~/.config) is shared with other applications.
  crate::core::paths::ensure_private_dir(&app_config_dir)?;
  Ok(UserConfigPaths {
    config_file_path: app_config_dir.join(FILE_NAME),
  })
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct UserTheme {
  pub preset: Option<String>,
  #[cfg(feature = "cover-art")]
  #[serde(skip_serializing_if = "Option::is_none")]
  pub cover_art_dither_color: Option<String>,
  pub active: Option<String>,
  pub banner: Option<String>,
  pub error_border: Option<String>,
  pub error_text: Option<String>,
  pub hint: Option<String>,
  pub hovered: Option<String>,
  pub inactive: Option<String>,
  pub playbar_background: Option<String>,
  pub playbar_progress: Option<String>,
  pub playbar_progress_text: Option<String>,
  pub playbar_text: Option<String>,
  pub selected: Option<String>,
  pub text: Option<String>,
  pub background: Option<String>,
  pub header: Option<String>,
  pub highlighted_lyrics: Option<String>,
}

// `Theme`, `ThemePreset`, `parse_theme_item` and `color_to_string` moved to
// `core/theme.rs` (re-exported above).

/// Available audio visualizer styles
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub enum VisualizerStyle {
  /// Cava mode: cava's engine and mirrored stereo layout drawn in eighth blocks
  ///
  /// Note: Older configs may contain `Equalizer` (a removed style) or `Classic`
  /// (its even older name); both are accepted as aliases so existing config
  /// files keep loading and roll over to Cava.
  #[default]
  #[serde(alias = "Classic", alias = "Equalizer")]
  Cava,
  /// BarGraph mode: Uses tui-bar-graph with Braille patterns for high-resolution display
  BarGraph,
  /// Head Unit mode: a 2000s car-stereo VFD spectrum in perspective, with
  /// peak caps, a level meter and a segment-digit clock
  HeadUnit,
  /// Analog VU: two backlit 1970s hi-fi needle meters, left and right
  AnalogVu,
  /// Winamp: the classic player's scanlined bars, peak caps and scope strip
  Winamp,
  /// Phosphor Scope: a green CRT oscilloscope with phosphor trails
  PhosphorScope,
  /// Outrun: synthwave sun, spectrum skyline and a scrolling neon grid
  Outrun,
  /// Rack EQ: an 80s rack-unit analyzer with left/right LED ladders
  RackEq,
  /// Cassette Deck: turning reels, LED level bars and a tape counter
  Cassette,
}

impl VisualizerStyle {
  pub fn all() -> &'static [VisualizerStyle] {
    &[
      VisualizerStyle::Cava,
      VisualizerStyle::BarGraph,
      VisualizerStyle::HeadUnit,
      VisualizerStyle::AnalogVu,
      VisualizerStyle::Winamp,
      VisualizerStyle::PhosphorScope,
      VisualizerStyle::Outrun,
      VisualizerStyle::RackEq,
      VisualizerStyle::Cassette,
    ]
  }

  pub fn next(&self) -> Self {
    let styles = Self::all();
    let current_idx = styles.iter().position(|s| s == self).unwrap_or(0);
    let next_idx = (current_idx + 1) % styles.len();
    styles[next_idx]
  }
}

/// What the desktop app draws behind its player bar while this computer plays.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerBarVisualizer {
  Off,
  #[default]
  Spectrum,
  Waveform,
}

// The settings row exists only where the desktop app captures.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))]
impl PlayerBarVisualizer {
  pub fn name(self) -> &'static str {
    match self {
      PlayerBarVisualizer::Off => "Off",
      PlayerBarVisualizer::Spectrum => "Spectrum",
      PlayerBarVisualizer::Waveform => "Waveform",
    }
  }

  pub fn options() -> &'static [&'static str] {
    &["Off", "Spectrum", "Waveform"]
  }

  pub fn from_name(name: &str) -> Self {
    match name {
      "Off" => PlayerBarVisualizer::Off,
      "Waveform" => PlayerBarVisualizer::Waveform,
      _ => PlayerBarVisualizer::Spectrum,
    }
  }
}

/// What the desktop app makes of the playing cover behind every page.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkBackground {
  Off,
  Static,
  #[default]
  Ambient,
}

impl ArtworkBackground {
  pub fn name(self) -> &'static str {
    match self {
      ArtworkBackground::Off => "Off",
      ArtworkBackground::Static => "Static",
      ArtworkBackground::Ambient => "Ambient",
    }
  }

  pub fn options() -> &'static [&'static str] {
    &["Off", "Static", "Ambient"]
  }

  pub fn from_name(name: &str) -> Self {
    match name {
      "Off" => ArtworkBackground::Off,
      "Static" => ArtworkBackground::Static,
      _ => ArtworkBackground::Ambient,
    }
  }
}

/// Controls the playback state on startup, both for Spotify and for a persisted
/// session (local/Subsonic/radio/YouTube or a queued Spotify song) that spotatui
/// resumes on launch.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupBehavior {
  /// Restore the last state: leave other Spotify playback as-is, and resume a persisted
  /// session to the exact play/pause state it had when spotatui last
  /// closed (a track playing at exit resumes playing). This is the default.
  #[default]
  Continue,
  /// Always start playing on launch (Spotify, or the restored session).
  Play,
  /// Always pause on launch (Spotify, or the restored session).
  Pause,
}

impl StartupBehavior {
  pub fn name(self) -> &'static str {
    match self {
      StartupBehavior::Continue => "Continue",
      StartupBehavior::Play => "Play",
      StartupBehavior::Pause => "Pause",
    }
  }

  pub fn options() -> &'static [&'static str] {
    &["Continue", "Play", "Pause"]
  }

  pub fn from_name(name: &str) -> Self {
    match name {
      "Play" => StartupBehavior::Play,
      "Pause" => StartupBehavior::Pause,
      _ => StartupBehavior::Continue,
    }
  }
}

/// What plays the audio behind spotatui's own Connect device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackEngine {
  #[default]
  Librespot,
  /// Spotify Soloist, a binary the user downloads from Spotify.
  Soloist,
}

#[cfg(feature = "soloist")]
impl PlaybackEngine {
  pub fn name(self) -> &'static str {
    match self {
      PlaybackEngine::Librespot => "librespot",
      PlaybackEngine::Soloist => "Soloist",
    }
  }

  pub fn options() -> &'static [&'static str] {
    &["librespot", "Soloist"]
  }

  pub fn from_name(name: &str) -> Self {
    match name {
      "Soloist" => PlaybackEngine::Soloist,
      _ => PlaybackEngine::Librespot,
    }
  }
}

/// The stream quality Soloist asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoloistQuality {
  Normal,
  High,
  VeryHigh,
  #[default]
  Lossless,
}

#[cfg(feature = "soloist")]
impl SoloistQuality {
  pub fn name(self) -> &'static str {
    match self {
      SoloistQuality::Normal => "Normal",
      SoloistQuality::High => "High",
      SoloistQuality::VeryHigh => "Very high",
      SoloistQuality::Lossless => "Lossless",
    }
  }

  pub fn options() -> &'static [&'static str] {
    &["Normal", "High", "Very high", "Lossless"]
  }

  pub fn from_name(name: &str) -> Self {
    match name {
      "Normal" => SoloistQuality::Normal,
      "High" => SoloistQuality::High,
      "Very high" => SoloistQuality::VeryHigh,
      _ => SoloistQuality::Lossless,
    }
  }

  /// Spotify's `audio.play_bitrate_enumeration`; only 5 (FLAC) is measured on Soloist.
  pub fn enumeration(self) -> u8 {
    match self {
      SoloistQuality::Normal => 2,
      SoloistQuality::High => 3,
      SoloistQuality::VeryHigh => 4,
      SoloistQuality::Lossless => 5,
    }
  }

  /// The level in the device's server settings; lossless is what the mobile app stores there.
  pub fn server_level(self) -> u8 {
    match self {
      SoloistQuality::Normal => 2,
      SoloistQuality::High => 3,
      SoloistQuality::VeryHigh => 4,
      SoloistQuality::Lossless => 6,
    }
  }
}

fn parse_key(key: String) -> Result<Key> {
  // "ctrl" with no dash and "ctrl-" with nothing after the dash are config
  // typos; they must surface as config errors naming the binding, never a
  // panic before the UI starts (#441).
  fn modifier_char(key: &str, sections: &[&str]) -> Result<char> {
    let mut chars = sections
      .get(1)
      .map(|section| section.chars())
      .ok_or_else(|| {
        anyhow!(
          "The shortcut \"{}\" is missing its key, e.g. \"ctrl-a\"",
          key
        )
      })?;
    match (chars.next(), chars.next()) {
      (Some(c), None) => Ok(c),
      _ => Err(anyhow!(
        "The shortcut \"{}\" must combine the modifier with exactly one key, e.g. \"ctrl-a\"",
        key
      )),
    }
  }

  let mut chars = key.chars();
  if let (Some(c), None) = (chars.next(), chars.next()) {
    return Ok(Key::Char(c));
  }

  // Split on the first dash only: the key after a modifier may be '-' itself
  // ("ctrl--"). modifier_char rejects a longer suffix ("ctrl-a-b").
  let sections: Vec<&str> = key.splitn(2, '-').collect();
  let is_modifier = matches!(sections[0].to_lowercase().as_str(), "ctrl" | "alt");

  if sections.len() > 1 && !is_modifier {
    return Err(anyhow!(
      "Only ctrl and alt combine with another key, \"{}\" does not",
      key
    ));
  }

  match sections[0].to_lowercase().as_str() {
    "ctrl" => Ok(Key::Ctrl(modifier_char(&key, &sections)?)),
    "alt" => match sections.get(1).and_then(|rest| alt_arrow_key(rest)) {
      Some(arrow_key) => Ok(arrow_key),
      None => Ok(Key::Alt(modifier_char(&key, &sections)?)),
    },
    "left" => Ok(Key::Left),
    "right" => Ok(Key::Right),
    "up" => Ok(Key::Up),
    "down" => Ok(Key::Down),
    "backspace" | "delete" => Ok(Key::Backspace),
    "del" => Ok(Key::Delete),
    "esc" | "escape" => Ok(Key::Esc),
    "pageup" => Ok(Key::PageUp),
    "pagedown" => Ok(Key::PageDown),
    "space" => Ok(Key::Char(' ')),
    "enter" => Ok(Key::Enter),
    "tab" => Ok(Key::Tab),
    "home" => Ok(Key::Home),
    "end" => Ok(Key::End),
    "ins" | "insert" => Ok(Key::Ins),
    "f0" => Ok(Key::F0),
    "f1" => Ok(Key::F1),
    "f2" => Ok(Key::F2),
    "f3" => Ok(Key::F3),
    "f4" => Ok(Key::F4),
    "f5" => Ok(Key::F5),
    "f6" => Ok(Key::F6),
    "f7" => Ok(Key::F7),
    "f8" => Ok(Key::F8),
    "f9" => Ok(Key::F9),
    "f10" => Ok(Key::F10),
    "f11" => Ok(Key::F11),
    "f12" => Ok(Key::F12),
    _ => Err(anyhow!("The key \"{}\" is unknown.", sections[0])),
  }
}

/// `left` or `shift-left` (any arrow) after `alt-`.
fn alt_arrow_key(rest: &str) -> Option<Key> {
  let rest = rest.to_lowercase();
  let (shift, name) = match rest.strip_prefix("shift-") {
    Some(name) => (true, name),
    None => (false, rest.as_str()),
  };
  let arrow = [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down]
    .into_iter()
    .find(|arrow| arrow.name() == name)?;
  Some(if shift {
    Key::AltShiftArrow(arrow)
  } else {
    Key::AltArrow(arrow)
  })
}

/// Public version of parse_key for use in app.rs
pub fn parse_key_public(key: String) -> Result<Key> {
  parse_key(key)
}

/// Convert a Key to its config file string representation
pub fn key_to_config_string(key: &Key) -> String {
  match key {
    Key::Char(c) if *c == ' ' => "space".to_string(),
    Key::Char(c) => c.to_string(),
    Key::Ctrl(c) => format!("ctrl-{}", c),
    Key::Alt(c) => format!("alt-{}", c),
    Key::AltArrow(arrow) => format!("alt-{}", arrow.name()),
    Key::AltShiftArrow(arrow) => format!("alt-shift-{}", arrow.name()),
    Key::Enter => "enter".to_string(),
    Key::Esc => "esc".to_string(),
    Key::Backspace => "backspace".to_string(),
    Key::Delete => "del".to_string(),
    Key::Left => "left".to_string(),
    Key::Right => "right".to_string(),
    Key::Up => "up".to_string(),
    Key::Down => "down".to_string(),
    Key::PageUp => "pageup".to_string(),
    Key::PageDown => "pagedown".to_string(),
    Key::Home => "home".to_string(),
    Key::End => "end".to_string(),
    Key::Tab => "tab".to_string(),
    Key::Ins => "ins".to_string(),
    Key::F0 => "f0".to_string(),
    Key::F1 => "f1".to_string(),
    Key::F2 => "f2".to_string(),
    Key::F3 => "f3".to_string(),
    Key::F4 => "f4".to_string(),
    Key::F5 => "f5".to_string(),
    Key::F6 => "f6".to_string(),
    Key::F7 => "f7".to_string(),
    Key::F8 => "f8".to_string(),
    Key::F9 => "f9".to_string(),
    Key::F10 => "f10".to_string(),
    Key::F11 => "f11".to_string(),
    Key::F12 => "f12".to_string(),
    Key::Unknown => "unknown".to_string(),
  }
}

fn check_reserved_keys(key: Key) -> Result<()> {
  let reserved = [
    Key::Char('H'),
    Key::Char('L'),
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Backspace,
    Key::Enter,
  ];
  for item in reserved.iter() {
    if key == *item {
      return Err(anyhow!(
        "The key {} is reserved and cannot be remapped",
        key_to_config_string(&key)
      ));
    }
  }
  Ok(())
}

/// Public version of check_reserved_keys for use in handlers
pub fn check_reserved_keys_public(key: Key) -> Result<()> {
  check_reserved_keys(key)
}

#[derive(Clone)]
pub struct UserConfigPaths {
  pub config_file_path: PathBuf,
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyBindingsString {
  back: Option<String>,
  move_up: Option<String>,
  move_down: Option<String>,
  move_left: Option<String>,
  move_right: Option<String>,
  next_page: Option<String>,
  previous_page: Option<String>,
  jump_to_start: Option<String>,
  jump_to_end: Option<String>,
  jump_to_album: Option<String>,
  #[cfg(feature = "ai-dj")]
  dj_open: Option<String>,
  #[cfg(feature = "ai-dj")]
  dj_toggle_auto_queue: Option<String>,
  #[cfg(feature = "ai-dj")]
  dj_vibe_shift: Option<String>,
  #[cfg(feature = "ai-dj")]
  dj_toggle_fresh_only: Option<String>,
  #[cfg(feature = "ai-dj")]
  dj_pick_model: Option<String>,
  jump_to_artist_album: Option<String>,
  jump_to_context: Option<String>,
  manage_devices: Option<String>,
  reconnect_native_streaming: Option<String>,
  decrease_volume: Option<String>,
  increase_volume: Option<String>,
  toggle_playback: Option<String>,
  seek_backwards: Option<String>,
  seek_forwards: Option<String>,
  next_track: Option<String>,
  previous_track: Option<String>,
  force_previous_track: Option<String>,
  help: Option<String>,
  shuffle: Option<String>,
  repeat: Option<String>,
  search: Option<String>,
  submit: Option<String>,
  copy_song_url: Option<String>,
  copy_album_url: Option<String>,
  audio_analysis: Option<String>,
  #[cfg(feature = "milkdrop")]
  milkdrop: Option<String>,
  #[cfg(feature = "youtube-video")]
  video_view: Option<String>,
  #[serde(alias = "basic_view")]
  lyrics_view: Option<String>,
  miniplayer_view: Option<String>,
  cover_art_view: Option<String>,
  add_item_to_queue: Option<String>,
  show_queue: Option<String>,
  remove_from_queue: Option<String>,
  open_settings: Option<String>,
  save_settings: Option<String>,
  listening_party: Option<String>,
  like_track: Option<String>,
  pin_playlist: Option<String>,
  generate_recap: Option<String>,
  detach_pane: Option<String>,
  close_pane: Option<String>,
  focus_pane_left: Option<String>,
  focus_pane_down: Option<String>,
  focus_pane_up: Option<String>,
  focus_pane_right: Option<String>,
  move_pane_left: Option<String>,
  move_pane_down: Option<String>,
  move_pane_up: Option<String>,
  move_pane_right: Option<String>,
  rotate_pane: Option<String>,
  grow_pane: Option<String>,
  shrink_pane: Option<String>,
  reset_panes: Option<String>,
}

#[derive(Clone, PartialEq)]
pub struct KeyBindings {
  pub back: Key,
  pub move_up: Key,
  pub move_down: Key,
  pub move_left: Key,
  pub move_right: Key,
  pub next_page: Key,
  pub previous_page: Key,
  pub jump_to_start: Key,
  pub jump_to_end: Key,
  pub jump_to_album: Key,
  /// Open the AI DJ screen. A global binding rather than only a sidebar row: the
  /// Library panel is not drawn for non-Spotify sources, so the row alone would
  /// make the DJ unreachable there.
  #[cfg(feature = "ai-dj")]
  pub dj_open: Key,
  #[cfg(feature = "ai-dj")]
  pub dj_toggle_auto_queue: Key,
  #[cfg(feature = "ai-dj")]
  pub dj_vibe_shift: Key,
  /// Toggle "only tracks I do not already have" for DJ recommendations.
  #[cfg(feature = "ai-dj")]
  pub dj_toggle_fresh_only: Key,
  /// Reopen the "which AI, which model" picker. Which brain the DJ uses is the one
  /// setting that costs money (or quota) per turn, so it has to be changeable
  /// without hand-editing YAML.
  #[cfg(feature = "ai-dj")]
  pub dj_pick_model: Key,
  pub jump_to_artist_album: Key,
  pub jump_to_context: Key,
  pub manage_devices: Key,
  pub reconnect_native_streaming: Key,
  pub decrease_volume: Key,
  pub increase_volume: Key,
  pub toggle_playback: Key,
  pub seek_backwards: Key,
  pub seek_forwards: Key,
  pub next_track: Key,
  pub previous_track: Key,
  pub force_previous_track: Key,
  pub help: Key,
  pub shuffle: Key,
  pub repeat: Key,
  pub search: Key,
  pub submit: Key,
  pub copy_song_url: Key,
  pub copy_album_url: Key,
  pub audio_analysis: Key,
  #[cfg(feature = "milkdrop")]
  pub milkdrop: Key,
  #[cfg(feature = "youtube-video")]
  pub video_view: Key,
  pub lyrics_view: Key,
  pub miniplayer_view: Key,
  pub cover_art_view: Key,
  pub add_item_to_queue: Key,
  pub show_queue: Key,
  pub remove_from_queue: Key,
  pub open_settings: Key,
  pub save_settings: Key,
  pub listening_party: Key,
  pub like_track: Key,
  pub pin_playlist: Key,
  pub generate_recap: Key,
  pub detach_pane: Key,
  pub close_pane: Key,
  pub focus_pane_left: Key,
  pub focus_pane_down: Key,
  pub focus_pane_up: Key,
  pub focus_pane_right: Key,
  pub move_pane_left: Key,
  pub move_pane_down: Key,
  pub move_pane_up: Key,
  pub move_pane_right: Key,
  pub rotate_pane: Key,
  pub grow_pane: Key,
  pub shrink_pane: Key,
  pub reset_panes: Key,
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BehaviorConfigString {
  pub language: Option<crate::core::i18n::Language>,
  pub seek_milliseconds: Option<u32>,
  pub volume_increment: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub volume_percent: Option<u8>,
  pub tick_rate_milliseconds: Option<u64>,
  pub animation_tick_rate_milliseconds: Option<u64>,
  pub enable_text_emphasis: Option<bool>,
  pub banner_gradient: Option<bool>,
  pub show_loading_indicator: Option<bool>,
  pub enforce_wide_search_bar: Option<bool>,
  pub group_folders_first: Option<bool>,
  pub enable_global_song_count: Option<bool>,
  pub disable_mouse_inputs: Option<bool>,
  pub enable_discord_rpc: Option<bool>,
  pub discord_rpc_client_id: Option<String>,
  pub enable_announcements: Option<bool>,
  pub enable_lyrics: Option<bool>,
  pub announcement_feed_url: Option<String>,
  pub enable_monthly_recap_prompt: Option<bool>,
  pub now_playing_panel_on_startup: Option<bool>,
  pub pin_community_playlist: Option<bool>,
  pub liked_icon: Option<String>,
  pub shuffle_icon: Option<String>,
  pub repeat_track_icon: Option<String>,
  pub repeat_context_icon: Option<String>,
  pub playing_icon: Option<String>,
  pub paused_icon: Option<String>,
  pub set_window_title: Option<bool>,
  pub visualizer_style: Option<VisualizerStyle>,
  pub minimal_visualizer: Option<bool>,
  pub player_bar_visualizer: Option<PlayerBarVisualizer>,
  pub artwork_background: Option<ArtworkBackground>,
  pub artwork_background_intensity: Option<u8>,
  pub artwork_background_audio: Option<bool>,
  pub relay_server_url: Option<String>,
  pub stop_after_current_track: Option<bool>,
  pub startup_behavior: Option<StartupBehavior>,
  pub disable_auto_update: Option<bool>,
  pub auto_update_delay: Option<String>,
  #[cfg(feature = "art-decode")]
  pub draw_cover_art: Option<bool>,
  #[cfg(feature = "art-decode")]
  pub draw_cover_art_forced: Option<bool>,
  #[cfg(feature = "art-decode")]
  pub playbar_cover_art_size_percent: Option<u16>,
  #[cfg(feature = "art-decode")]
  pub cover_art_theme: Option<bool>,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither: Option<bool>,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither_algorithm: Option<String>,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither_pixel_scale: Option<i64>,
  #[cfg(feature = "mcp-server")]
  pub mcp_enabled: Option<bool>,
  #[cfg(feature = "ai-dj")]
  pub dj_backend: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_agent_command: Option<Vec<String>>,
  #[cfg(feature = "ai-dj")]
  pub dj_agent_prompt_via: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_agent_timeout_secs: Option<u64>,
  #[cfg(feature = "ai-dj")]
  pub dj_agent_model: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_model: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_base_url: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_api_key: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_max_tokens: Option<u32>,
  #[cfg(feature = "ai-dj")]
  pub dj_batch_size: Option<usize>,
  #[cfg(feature = "ai-dj")]
  pub dj_history_period: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_avoid_library: Option<bool>,
  #[cfg(feature = "ai-dj")]
  pub dj_configured: Option<bool>,
  pub keepawake_enabled: Option<bool>,
  pub enable_media_keys: Option<bool>,
  pub enable_streaming: Option<bool>,
  pub streaming_device_name: Option<String>,
  pub streaming_bitrate: Option<u16>,
  pub streaming_audio_cache: Option<bool>,
  pub streaming_audio_cache_limit: Option<String>,
  pub streaming_autoplay: Option<bool>,
  pub sync_token: Option<String>,
  pub local_music_path: Option<String>,
  pub subsonic_url: Option<String>,
  pub subsonic_username: Option<String>,
  pub subsonic_password: Option<String>,
  pub ytdlp_path: Option<String>,
  pub playback_engine: Option<PlaybackEngine>,
  pub soloist_path: Option<String>,
  pub soloist_audio_quality: Option<SoloistQuality>,
  pub qobuz_quality: Option<u8>,
  pub ytmusic_history: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub radio_stations: Option<Vec<RadioStationConfig>>,
  // --- Phase 2: icons / glyphs / labels (defaults = today's glyphs) ---
  pub gauge_filled_icon: Option<String>,
  pub gauge_unfilled_icon: Option<String>,
  pub active_source_icon: Option<String>,
  pub episode_played_icon: Option<String>,
  pub sort_ascending_icon: Option<String>,
  pub sort_descending_icon: Option<String>,
  pub list_highlight_icon: Option<String>,
  pub playbar_control_labels: Option<HashMap<String, String>>,
  // --- Phase 3: behavior constants / startup / sort ---
  pub status_message_ttl_percent: Option<u16>,
  pub playback_poll_seconds: Option<u64>,
  pub table_scroll_padding: Option<u16>,
  pub like_animation_frames: Option<u8>,
  pub startup_route: Option<String>,
  pub default_sort_playlist_tracks: Option<String>,
  pub default_sort_saved_albums: Option<String>,
  pub default_sort_saved_artists: Option<String>,
  pub default_sort_recently_played: Option<String>,
  // --- Phase 6: layout arrangement ---
  pub sidebar_position: Option<String>,
  pub playbar_position: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub mobile_look: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub sidebar_width_percent: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub playbar_height_rows: Option<u16>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub library_height_percent: Option<u8>,
  pub small_terminal_width: Option<u16>,
  pub small_terminal_height: Option<u16>,
}

#[derive(Clone)]
pub struct BehaviorConfig {
  pub language: crate::core::i18n::Language,
  pub seek_milliseconds: u32,
  pub volume_increment: u8,
  /// User-configured initial volume default. It seeds `state.yml` only when
  /// runtime state has no saved volume yet; later runtime volume changes stay
  /// authoritative.
  pub volume_percent: Option<u8>,
  pub tick_rate_milliseconds: u64,
  pub animation_tick_rate_milliseconds: u64,
  pub enable_text_emphasis: bool,
  /// When false, the home banner is drawn in the theme's banner color instead
  /// of the animated RGB gradient, so ANSI palettes (e.g. pywal) restyle it live.
  pub banner_gradient: bool,
  pub show_loading_indicator: bool,
  pub enforce_wide_search_bar: bool,
  pub group_folders_first: bool,
  pub enable_global_song_count: bool,
  pub disable_mouse_inputs: bool,
  pub enable_discord_rpc: bool,
  pub discord_rpc_client_id: Option<String>,
  pub enable_announcements: bool,
  pub enable_lyrics: bool,
  pub announcement_feed_url: Option<String>,
  pub enable_monthly_recap_prompt: bool,
  /// Open the terminal app's now playing panel (Enter on the playbar) at
  /// startup instead of leaving it closed.
  pub now_playing_panel_on_startup: bool,
  /// Pin the public "spotatui community" playlist to the top of the Spotify
  /// playlists sidebar.
  pub pin_community_playlist: bool,
  pub liked_icon: String,
  pub shuffle_icon: String,
  pub repeat_track_icon: String,
  pub repeat_context_icon: String,
  pub playing_icon: String,
  pub paused_icon: String,
  pub set_window_title: bool,
  pub visualizer_style: VisualizerStyle,
  pub minimal_visualizer: bool,
  pub player_bar_visualizer: PlayerBarVisualizer,
  pub artwork_background: ArtworkBackground,
  /// Percent.
  pub artwork_background_intensity: u8,
  pub artwork_background_audio: bool,
  pub relay_server_url: String,
  pub stop_after_current_track: bool,
  pub startup_behavior: StartupBehavior,
  pub disable_auto_update: bool,
  pub auto_update_delay: String,
  #[cfg(feature = "art-decode")]
  pub draw_cover_art: bool,
  #[cfg(feature = "art-decode")]
  pub draw_cover_art_forced: bool,
  #[cfg(feature = "art-decode")]
  pub playbar_cover_art_size_percent: u16,
  /// Recolor the UI accents from the current track's cover art, fading on
  /// track change. Off by default so a chosen preset stays untouched.
  #[cfg(feature = "art-decode")]
  pub cover_art_theme: bool,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither: bool,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither_algorithm: String,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither_pixel_scale: u8,
  /// Whether to open the local MCP control socket so `spotatui mcp` (and through
  /// it Claude Code, Codex, or any MCP client) can drive playback.
  ///
  /// Off by default. Opening a socket that can control the player and read
  /// listening history is a security-posture change, so it is a deliberate act;
  /// the socket binds loopback-only and requires the token from
  /// `~/.config/spotatui/mcp.json`.
  #[cfg(feature = "mcp-server")]
  pub mcp_enabled: bool,
  /// Which DJ brain to use: `agent_cli`, `anthropic`, or `openai_compat`.
  #[cfg(feature = "ai-dj")]
  pub dj_backend: String,
  /// argv for the `agent_cli` backend. A config field rather than a hardcoded
  /// table so any headless agent works and spotatui never tracks their flags.
  #[cfg(feature = "ai-dj")]
  pub dj_agent_command: Vec<String>,
  /// How the prompt reaches that CLI: `stdin` or `arg`.
  ///
  /// `None` means "unset: the preset decides". It has to be optional, because a
  /// resolved `String` here can never fall through to the preset's own mode, and
  /// getting it wrong is not cosmetic: `agy` ignores stdin entirely, so a prompt
  /// written there is silently dropped and the DJ answers something else.
  #[cfg(feature = "ai-dj")]
  pub dj_agent_prompt_via: Option<String>,
  #[cfg(feature = "ai-dj")]
  pub dj_agent_timeout_secs: u64,
  /// Model for the `agent_cli` backend, passed as that CLI's own model flag
  /// (`claude --model haiku`).
  ///
  /// Separate from [`Self::dj_model`] on purpose: they are different namespaces.
  /// `dj_model` is an API model id billed per token; this is a CLI alias spent
  /// against the subscription the CLI is already logged into. One field would make
  /// `claude-haiku-4-5` and `haiku` interchangeable, and they are not.
  #[cfg(feature = "ai-dj")]
  pub dj_agent_model: Option<String>,
  /// Model id for the API backends (`anthropic`, `openai_compat`).
  #[cfg(feature = "ai-dj")]
  pub dj_model: Option<String>,
  /// Base URL for `openai_compat`. Defaults to Ollama's local endpoint.
  #[cfg(feature = "ai-dj")]
  pub dj_base_url: Option<String>,
  /// API key for the HTTP backends.
  ///
  /// **Stored in plaintext in the YAML config** — prefer the
  /// `SPOTATUI_DJ_API_KEY` environment variable, which overrides this field at
  /// request time and is never written to disk. The config directory is `0700`
  /// on unix and carries a `.gitignore`, but a plaintext secret is still a
  /// plaintext secret.
  #[cfg(feature = "ai-dj")]
  pub dj_api_key: Option<String>,
  /// Per-step completion token budget for the HTTP backends (`anthropic`,
  /// `openai_compat`). Reasoning models spend tokens on chain-of-thought before
  /// producing the reply JSON, so raising this prevents empty `length`-truncated
  /// responses.
  #[cfg(feature = "ai-dj")]
  pub dj_max_tokens: u32,
  /// How many tracks the DJ queues per round. Clamped to the resolver's cap.
  #[cfg(feature = "ai-dj")]
  pub dj_batch_size: usize,
  /// History window the taste brief summarises: `7d`, `30d`, `month`, `year`,
  /// `all`.
  #[cfg(feature = "ai-dj")]
  pub dj_history_period: String,
  /// Start the DJ in "only tracks I do not already have" mode: reject anything in
  /// Liked Songs or the listener's own playlists instead of recommending it.
  ///
  /// Only the starting value; the DJ screen toggles it per session, because which
  /// mode is wanted depends on the ask. Turning it on costs one crawl of every
  /// playlist the first time it is used in a session.
  #[cfg(feature = "ai-dj")]
  pub dj_avoid_library: bool,
  /// Whether the DJ's backend and model have ever been chosen deliberately.
  ///
  /// `Option<bool>`, not `bool`. Key *presence* cannot be the signal: `save_config`
  /// writes every `dj_*` key unconditionally as `Some(...)`, and it saves from hot
  /// paths (volume, shuffle, sidebar resize, shutdown, first run), so every install
  /// that has ever changed its volume already has the whole `dj_*` block on disk.
  /// A bare `bool` is worse still: the first unrelated save would write `false` and
  /// pin it there forever. Only the `Option` fields survive `build_behavior`
  /// untouched, so this round-trips as `null` until the picker sets it.
  #[cfg(feature = "ai-dj")]
  pub dj_configured: Option<bool>,
  pub keepawake_enabled: bool,
  /// When false, spotatui ignores OS media-control commands (headphone
  /// play/pause/skip buttons, media keys, MPRIS/SMTC/Now Playing, playerctl).
  /// It still publishes track metadata to the OS; it just stops reacting.
  pub enable_media_keys: bool,
  /// Register spotatui as a Spotify Connect device and play through librespot.
  pub enable_streaming: bool,
  /// The Connect device name other Spotify apps show.
  pub streaming_device_name: String,
  /// Native streaming bitrate in kbps: 96, 160 or 320.
  pub streaming_bitrate: u16,
  /// Keep played audio in the cache directory.
  pub streaming_audio_cache: bool,
  /// Maximum size of the native streaming audio cache, e.g. "1G". Empty or "0" means unlimited.
  pub streaming_audio_cache_limit: String,
  /// Play related songs when a list ends. Spotify keeps this per device,
  /// so librespot cannot read it from the account.
  pub streaming_autoplay: bool,
  pub sync_token: Option<String>,
  /// Filesystem path to the local music library root (browsed by the Local
  /// Files screen). Defaults to the OS music directory; `None` if unavailable.
  pub local_music_path: Option<String>,
  /// Base URL of the Subsonic/OpenSubsonic server (e.g.
  /// `https://demo.navidrome.org`). `None` until configured.
  pub subsonic_url: Option<String>,
  /// Subsonic account username.
  pub subsonic_username: Option<String>,
  /// Subsonic account password. **Stored in plaintext in the YAML config** —
  /// prefer the `SPOTATUI_SUBSONIC_PASSWORD` environment variable, which
  /// overrides this field at connection time and is never written to disk.
  pub subsonic_password: Option<String>,
  /// Path to the `yt-dlp` binary used by the YouTube source. `None` resolves
  /// plain `yt-dlp` through `$PATH`.
  pub ytdlp_path: Option<String>,
  /// What plays behind the Native Streaming device; a change in Settings switches at once.
  pub playback_engine: PlaybackEngine,
  /// Path to the Soloist binary the user downloaded from Spotify.
  pub soloist_path: Option<String>,
  pub soloist_audio_quality: SoloistQuality,
  /// Qobuz stream quality: 5 (MP3 320), 6 (FLAC 16/44.1), 7 (FLAC 24/96),
  /// 27 (FLAC 24/192). Default 6.
  pub qobuz_quality: u8,
  /// Add finished YouTube Music plays to the history of the account.
  pub ytmusic_history: bool,
  /// User-authored stations shown alongside stations saved at runtime.
  /// In-app favorite/remove actions mutate `state.yml`, not this list.
  pub radio_stations: Vec<RadioStationConfig>,
  // --- Phase 2: icons / glyphs / labels ---
  pub gauge_filled_icon: String,
  pub gauge_unfilled_icon: String,
  pub active_source_icon: String,
  pub episode_played_icon: String,
  pub sort_ascending_icon: String,
  pub sort_descending_icon: String,
  pub list_highlight_icon: String,
  /// Optional override of playbar control button labels, keyed by
  /// `prev`/`play_pause`/`next`/`shuffle`/`repeat`/`like`/`vol_down`/`vol_up`.
  pub playbar_control_labels: HashMap<String, String>,
  // --- Phase 3: behavior constants / startup / sort ---
  pub status_message_ttl_percent: u16,
  pub playback_poll_seconds: u64,
  pub table_scroll_padding: u16,
  pub like_animation_frames: u8,
  pub startup_route: String,
  pub default_sort_playlist_tracks: String,
  pub default_sort_saved_albums: String,
  pub default_sort_saved_artists: String,
  pub default_sort_recently_played: String,
  // --- Phase 6: layout arrangement ---
  pub sidebar_position: String,
  pub playbar_position: String,
  /// The look of the phone app: `glass` or `terminal`.
  pub mobile_look: String,
  /// User-configured initial pane-size defaults. They seed `state.yml` only
  /// when runtime state has no saved sizes yet; later runtime resize changes
  /// stay authoritative.
  pub sidebar_width_percent: Option<u8>,
  pub playbar_height_rows: Option<u16>,
  pub library_height_percent: Option<u8>,
  pub small_terminal_width: u16,
  pub small_terminal_height: u16,
}

/// The DJ brains a config may name. Module-level rather than a local `const` in
/// the load validator so the validator, the picker and [`BehaviorConfig::dj_is_configured`]
/// cannot drift apart.
#[cfg(feature = "ai-dj")]
pub const DJ_BACKENDS: [&str; 3] = ["agent_cli", "anthropic", "openai_compat"];

/// The shipped default backend. Also what "not configured" compares against.
#[cfg(feature = "ai-dj")]
pub const DEFAULT_DJ_BACKEND: &str = "agent_cli";

/// The shipped default `agent_cli` argv.
///
/// A function rather than a `const` because it allocates, and one source of truth
/// because [`BehaviorConfig::dj_is_configured`] asks "is this still the value
/// spotatui shipped?" — a second copy would answer that question wrongly the first
/// time either changed.
#[cfg(feature = "ai-dj")]
pub fn default_dj_agent_command() -> Vec<String> {
  vec!["claude".to_string(), "-p".to_string()]
}

impl BehaviorConfig {
  // `emphasis` moved to `tui/theme.rs::EmphasisExt` (it returns a terminal
  // `Modifier` type, which core no longer names).

  /// Has the DJ already been set up, by the picker or by hand?
  ///
  /// Two signals, and both are needed. The marker covers "the picker ran, or the
  /// user dismissed it". Value-differs-from-default covers the user who configured
  /// the DJ in their YAML before the picker existed: those values can only have
  /// been typed, because `save_config` writes the defaults back verbatim.
  ///
  /// Deliberately absent: `dj_batch_size`, `dj_history_period`, `dj_avoid_library`,
  /// `dj_max_tokens` and the timeout are tuning, not a choice of AI. So is `dj_agent_prompt_via`,
  /// and that one is the trap — `save_config` already wrote `stdin` into every
  /// existing install, so counting it would mean nobody is ever asked, including
  /// the Claude Pro users this picker exists for.
  #[cfg(feature = "ai-dj")]
  pub fn dj_is_configured(&self) -> bool {
    if self.dj_configured == Some(true) {
      return true;
    }
    self.dj_backend != DEFAULT_DJ_BACKEND
      || self.dj_agent_command != default_dj_agent_command()
      || self.dj_agent_model.is_some()
      || self.dj_model.is_some()
      || self.dj_api_key.is_some()
      || self.dj_base_url.is_some()
  }
}

// ===== Phase 4: format templates =====

/// Placeholder keys available to every format template, in index order.
pub const FORMAT_KEYS: &[&str] = &[
  "state", "device", "source", "queue", "shuffle", "repeat", "volume", "party",
];

/// On-disk format config: all templates optional, defaulting to today's output.
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormatConfigString {
  pub playbar_status: Option<String>,
  pub playbar_status_source: Option<String>,
  pub window_title: Option<String>,
}

/// Parsed format templates. Defaults reproduce today's `format!` output
/// byte-for-byte.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatConfig {
  /// Spotify playbar title: `"{state} ({device} | Shuffle: {shuffle} | Repeat: {repeat} | Volume: {volume}%){party}"`
  pub playbar_status: Template,
  /// Local-source playbar title: `"{state} ({source}{queue}{shuffle}{repeat} | Volume: {volume}%)"`.
  /// The `{shuffle}` / `{repeat}` placeholders carry their own ` | Label: value`
  /// prefix (like `{artist}` in the window title) and render empty for sources
  /// without the controls (internet radio, native queue slots), so their labels
  /// never leak as blank controls.
  pub playbar_status_source: Template,
  /// Window title: `"{state}: {artist} - {title}"`
  pub window_title: Template,
}

impl FormatConfig {
  /// Today's hardcoded Spotify playbar format string.
  pub const DEFAULT_PLAYBAR_STATUS: &'static str =
    "{state} ({device} | Shuffle: {shuffle} | Repeat: {repeat} | Volume: {volume}%){party}";
  /// Today's hardcoded local-source playbar format string. `{shuffle}` and
  /// `{repeat}` include their own ` | Label: value` prefix so they can render
  /// empty (hiding the whole segment) for sources without those controls.
  pub const DEFAULT_PLAYBAR_STATUS_SOURCE: &'static str =
    "{state} ({source}{queue}{shuffle}{repeat} | Volume: {volume}%)";
  /// Today's hardcoded window-title format string: `"{title} — {artist}"`.
  /// (The artist segment is composed by the call site and omitted when empty.)
  pub const DEFAULT_WINDOW_TITLE: &'static str = "{title}{artist}";

  /// The keys valid for window-title templates (a subset: artist/title are
  /// resolved at the call site, not via FORMAT_KEYS).
  pub const WINDOW_TITLE_KEYS: &'static [&'static str] = &["title", "artist"];

  pub fn default_templates() -> Self {
    Self {
      playbar_status: Template::parse(Self::DEFAULT_PLAYBAR_STATUS, FORMAT_KEYS)
        .expect("default playbar_status template must parse"),
      playbar_status_source: Template::parse(Self::DEFAULT_PLAYBAR_STATUS_SOURCE, FORMAT_KEYS)
        .expect("default playbar_status_source template must parse"),
      window_title: Template::parse(Self::DEFAULT_WINDOW_TITLE, Self::WINDOW_TITLE_KEYS)
        .expect("default window_title template must parse"),
    }
  }
}

impl Default for FormatConfig {
  fn default() -> Self {
    Self::default_templates()
  }
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserConfigString {
  keybindings: Option<KeyBindingsString>,
  behavior: Option<BehaviorConfigString>,
  theme: Option<UserTheme>,
  plugin_commands: Option<HashMap<String, String>>,
  format: Option<FormatConfigString>,
  tables: Option<TablesConfigString>,
}

/// Puts back the `behavior`, `keybindings` and `theme` keys this build does not compile,
/// so a save from a build without a feature keeps that feature's settings.
fn keep_keys_this_build_lacks(content: &mut serde_yaml::Value, on_disk: &serde_yaml::Value) {
  for (section, known) in [
    ("behavior", field_names::<BehaviorConfigString>()),
    ("keybindings", field_names::<KeyBindingsString>()),
    ("theme", field_names::<UserTheme>()),
  ] {
    let (Some(saved), Some(target)) = (
      on_disk.get(section).and_then(serde_yaml::Value::as_mapping),
      content
        .get_mut(section)
        .and_then(serde_yaml::Value::as_mapping_mut),
    ) else {
      continue;
    };
    for (key, value) in saved {
      if key.as_str().is_some_and(|key| !known.contains(&key)) && !target.contains_key(key) {
        target.insert(key.clone(), value.clone());
      }
    }
  }
}

/// The field names serde derive lists for a struct in this build.
fn field_names<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
  use serde::de::{Error, Visitor};
  use serde::forward_to_deserialize_any;
  use std::cell::Cell;

  struct Recorder<'a>(&'a Cell<&'static [&'static str]>);

  impl<'de> serde::Deserializer<'de> for Recorder<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
      Err(Error::custom("only the field names are read"))
    }

    fn deserialize_struct<V: Visitor<'de>>(
      self,
      _: &'static str,
      fields: &'static [&'static str],
      _: V,
    ) -> Result<V::Value, Self::Error> {
      self.0.set(fields);
      Err(Error::custom("only the field names are read"))
    }

    forward_to_deserialize_any! {
      bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
      option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
  }

  let fields = Cell::new(&[][..]);
  let _ = T::deserialize(Recorder(&fields));
  fields.get()
}

// ===== Phase 5: table columns =====

/// A single on-disk column spec. `header` overrides the default display text.
/// Exactly one of `width_percent` / `width` may be set; both set (or neither
/// for a column that expects a fixed default) — specifying both is a hard
/// error. When neither is set, the column's built-in default width applies.
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnSpec {
  /// Defaulted so an entry missing `id` fails that table's resolution (a
  /// recoverable, warn-level error) instead of failing the whole YAML parse.
  #[serde(default)]
  pub id: String,
  pub header: Option<String>,
  pub width_percent: Option<f32>,
  pub width: Option<u16>,
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TablesConfigString {
  pub songs: Option<Vec<ColumnSpec>>,
  pub album_tracks: Option<Vec<ColumnSpec>>,
  pub albums: Option<Vec<ColumnSpec>>,
  pub podcasts: Option<Vec<ColumnSpec>>,
  pub episodes: Option<Vec<ColumnSpec>>,
  pub recently_played: Option<Vec<ColumnSpec>>,
}

/// Validated (but not yet render-bound) per-table column lists. Defaults are
/// represented as empty `Vec`s; the rendering layer substitutes the built-in
/// default columns when a table is empty. This keeps `core` free of `tui`
/// dependencies — the column registry lives in `tui::ui::columns`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TablesConfig {
  pub songs: Vec<ColumnSpec>,
  pub album_tracks: Vec<ColumnSpec>,
  pub albums: Vec<ColumnSpec>,
  pub podcasts: Vec<ColumnSpec>,
  pub episodes: Vec<ColumnSpec>,
  pub recently_played: Vec<ColumnSpec>,
}

#[derive(Clone)]
pub struct UserConfig {
  pub keys: KeyBindings,
  pub theme: Theme,
  pub current_preset: ThemePreset,
  pub custom_theme: Theme,
  #[cfg(feature = "cover-art")]
  pub cover_art_dither_color: Option<crate::core::theme::Color>,
  pub behavior: BehaviorConfig,
  pub path_to_config: Option<UserConfigPaths>,
  #[cfg(feature = "soloist")]
  config_save_revision: Arc<AtomicU64>,
  /// Keybindings for plugin commands: key -> command name.
  pub plugin_command_keys: HashMap<Key, String>,
  /// Whether the config named `reconnect_native_streaming` itself. The F8
  /// default must yield to bindings that predate it (see `load_keybindings`);
  /// an explicitly configured key must not be moved.
  reconnect_key_explicit: bool,
  /// Parsed format templates (Phase 4).
  pub format: FormatConfig,
  /// Resolved per-table column layouts (Phase 5).
  pub tables: TablesConfig,
}

impl UserConfig {
  /// Get the spotatui app config directory.
  /// Returns None if neither an absolute XDG config directory nor $HOME is set.
  #[cfg(feature = "self-update")]
  pub fn get_app_config_dir() -> Option<PathBuf> {
    default_app_config_dir()
  }

  pub fn new() -> UserConfig {
    // Detect platform for platform-specific defaults
    #[cfg(target_os = "macos")]
    let is_macos = true;
    #[cfg(not(target_os = "macos"))]
    let is_macos = false;

    let preset = default_preset(IS_PHONE);

    UserConfig {
      theme: preset.to_theme(),
      current_preset: preset,
      custom_theme: Default::default(),
      #[cfg(feature = "cover-art")]
      cover_art_dither_color: None,
      keys: KeyBindings {
        back: Key::Char('q'),
        move_up: Key::Char('k'),
        move_down: Key::Char('j'),
        move_left: Key::Char('h'),
        move_right: Key::Char('l'),
        next_page: Key::Ctrl('d'),
        previous_page: Key::Ctrl('u'),
        jump_to_start: Key::Ctrl('a'),
        jump_to_end: Key::Ctrl('e'),
        jump_to_album: Key::Char('a'),
        #[cfg(feature = "ai-dj")]
        dj_open: Key::Ctrl('j'),
        #[cfg(feature = "ai-dj")]
        dj_toggle_auto_queue: Key::Ctrl('t'),
        #[cfg(feature = "ai-dj")]
        dj_vibe_shift: Key::Ctrl('y'),
        // Ctrl+O for "only new". The readline-ish keys the DJ prompt implements
        // (Ctrl+A/B/D/E/F/H/U) are all spoken for, and this has to work while the
        // prompt has focus.
        #[cfg(feature = "ai-dj")]
        dj_toggle_fresh_only: Key::Ctrl('o'),
        // Ctrl+G, chosen because it is the only unused modifier key that also
        // survives the DJ prompt: Ctrl+L is the macOS settings alias, Ctrl+N is
        // `down_event` for every list in the app, and Ctrl+K / Ctrl+W kill a line in
        // the search input. Needs a modifier at all because the DJ prompt takes
        // every bare character.
        #[cfg(feature = "ai-dj")]
        dj_pick_model: Key::Ctrl('g'),
        jump_to_artist_album: Key::Char('A'),
        jump_to_context: Key::Char('o'),
        manage_devices: Key::Char('d'),
        reconnect_native_streaming: Key::F8,
        decrease_volume: Key::Char('-'),
        increase_volume: Key::Char('+'),
        toggle_playback: Key::Char(' '),
        seek_backwards: Key::Char('<'),
        seek_forwards: Key::Char('>'),
        next_track: Key::Char('n'),
        previous_track: Key::Char('p'),
        force_previous_track: Key::Char('P'),
        help: Key::Char('?'),
        shuffle: Key::Ctrl('s'),
        repeat: Key::Ctrl('r'),
        search: Key::Char('/'),
        submit: Key::Enter,
        copy_song_url: Key::Char('c'),
        copy_album_url: Key::Char('C'),
        audio_analysis: Key::Char('v'),
        #[cfg(feature = "milkdrop")]
        milkdrop: Key::Char('m'),
        #[cfg(feature = "youtube-video")]
        video_view: Key::Char('Y'),
        lyrics_view: Key::Char('B'),
        miniplayer_view: Key::Char('T'),
        cover_art_view: Key::Char('G'),
        add_item_to_queue: Key::Char('z'),
        show_queue: Key::Char('Q'),
        remove_from_queue: Key::Char('x'),
        // On macOS, use Ctrl+, for settings since Alt+, produces ≤ on most keyboard layouts
        // On other platforms, keep Alt+, for consistency with many apps
        open_settings: if is_macos {
          Key::Ctrl(',')
        } else {
          Key::Alt(',')
        },
        save_settings: Key::Alt('s'),
        listening_party: Key::Ctrl('p'),
        like_track: Key::Char('F'),
        pin_playlist: Key::Char('t'),
        generate_recap: Key::Char('R'),
        detach_pane: Key::Alt('d'),
        close_pane: Key::Alt('x'),
        focus_pane_left: Key::Alt('h'),
        focus_pane_down: Key::Alt('j'),
        focus_pane_up: Key::Alt('k'),
        focus_pane_right: Key::Alt('l'),
        move_pane_left: Key::Alt('H'),
        move_pane_down: Key::Alt('J'),
        move_pane_up: Key::Alt('K'),
        move_pane_right: Key::Alt('L'),
        rotate_pane: Key::Alt('r'),
        grow_pane: Key::Alt('='),
        shrink_pane: Key::Alt('-'),
        reset_panes: Key::Alt('0'),
      },
      plugin_command_keys: HashMap::new(),
      reconnect_key_explicit: false,
      behavior: BehaviorConfig {
        language: crate::core::i18n::Language::Auto,
        seek_milliseconds: 5 * 1000,
        volume_increment: 10,
        volume_percent: None,
        tick_rate_milliseconds: DEFAULT_TICK_RATE_MILLISECONDS,
        animation_tick_rate_milliseconds: DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
        enable_text_emphasis: true,
        banner_gradient: true,
        show_loading_indicator: true,
        enforce_wide_search_bar: false,
        group_folders_first: false,
        enable_global_song_count: true,
        disable_mouse_inputs: false,
        enable_discord_rpc: true,
        discord_rpc_client_id: None,
        enable_announcements: true,
        enable_lyrics: true,
        announcement_feed_url: None,
        enable_monthly_recap_prompt: true,
        now_playing_panel_on_startup: false,
        pin_community_playlist: true,
        liked_icon: "♥".to_string(),
        shuffle_icon: "🔀".to_string(),
        repeat_track_icon: "🔂".to_string(),
        repeat_context_icon: "🔁".to_string(),
        playing_icon: "▶".to_string(),
        paused_icon: "⏸".to_string(),
        set_window_title: true,
        visualizer_style: VisualizerStyle::default(),
        minimal_visualizer: false,
        player_bar_visualizer: PlayerBarVisualizer::default(),
        artwork_background: ArtworkBackground::default(),
        artwork_background_intensity: 80,
        artwork_background_audio: false,
        relay_server_url: "wss://spotatui-party.spotatui.workers.dev/ws".to_string(),
        stop_after_current_track: false,
        startup_behavior: StartupBehavior::Continue,
        disable_auto_update: false,
        auto_update_delay: "0".to_string(),
        #[cfg(feature = "art-decode")]
        draw_cover_art: true,
        #[cfg(feature = "art-decode")]
        draw_cover_art_forced: false,
        #[cfg(feature = "art-decode")]
        playbar_cover_art_size_percent: 100,
        #[cfg(feature = "art-decode")]
        cover_art_theme: false,
        #[cfg(feature = "cover-art")]
        cover_art_dither: false,
        #[cfg(feature = "cover-art")]
        cover_art_dither_algorithm: "stucki".to_string(),
        #[cfg(feature = "cover-art")]
        cover_art_dither_pixel_scale: 1,
        #[cfg(feature = "mcp-server")]
        mcp_enabled: false,
        #[cfg(feature = "ai-dj")]
        dj_backend: DEFAULT_DJ_BACKEND.to_string(),
        #[cfg(feature = "ai-dj")]
        dj_agent_command: default_dj_agent_command(),
        // Unset, so the preset's own delivery mode applies. Pinning "stdin" here
        // would silently break `agy`, which reads the prompt from argv only.
        #[cfg(feature = "ai-dj")]
        dj_agent_prompt_via: None,
        #[cfg(feature = "ai-dj")]
        dj_agent_timeout_secs: 90,
        #[cfg(feature = "ai-dj")]
        dj_agent_model: None,
        #[cfg(feature = "ai-dj")]
        dj_model: None,
        #[cfg(feature = "ai-dj")]
        dj_base_url: None,
        #[cfg(feature = "ai-dj")]
        dj_api_key: None,
        #[cfg(feature = "ai-dj")]
        dj_max_tokens: crate::infra::dj::brain::DEFAULT_MAX_TOKENS,
        #[cfg(feature = "ai-dj")]
        dj_batch_size: crate::infra::dj::DEFAULT_BATCH,
        #[cfg(feature = "ai-dj")]
        dj_history_period: "30d".to_string(),
        // Off by default: the filter costs a playlist crawl, and "more like this"
        // is a perfectly reasonable thing to want from a DJ.
        #[cfg(feature = "ai-dj")]
        dj_avoid_library: false,
        #[cfg(feature = "ai-dj")]
        dj_configured: None,
        keepawake_enabled: true,
        enable_media_keys: true,
        enable_streaming: cfg!(feature = "streaming"),
        streaming_device_name: default_device_name(),
        streaming_bitrate: STREAMING_BITRATE_DEFAULT,
        streaming_audio_cache: false,
        streaming_audio_cache_limit: String::new(),
        streaming_autoplay: true,
        sync_token: None,
        local_music_path: dirs::audio_dir().map(|p| p.to_string_lossy().to_string()),
        subsonic_url: None,
        subsonic_username: None,
        subsonic_password: None,
        ytdlp_path: None,
        playback_engine: PlaybackEngine::Librespot,
        soloist_path: None,
        soloist_audio_quality: SoloistQuality::Lossless,
        qobuz_quality: QOBUZ_QUALITY_DEFAULT,
        ytmusic_history: true,
        radio_stations: Vec::new(),
        // --- Phase 2: icons / glyphs / labels (defaults = today's glyphs) ---
        gauge_filled_icon: "⣿".to_string(),
        gauge_unfilled_icon: "⣉".to_string(),
        active_source_icon: "●".to_string(),
        episode_played_icon: "✔".to_string(),
        sort_ascending_icon: "↑".to_string(),
        sort_descending_icon: "↓".to_string(),
        list_highlight_icon: "▶".to_string(),
        playbar_control_labels: HashMap::new(),
        // --- Phase 3: behavior constants / startup / sort ---
        status_message_ttl_percent: 100,
        playback_poll_seconds: 5,
        table_scroll_padding: 5,
        like_animation_frames: 10,
        startup_route: "home".to_string(),
        default_sort_playlist_tracks: "default".to_string(),
        default_sort_saved_albums: "default".to_string(),
        default_sort_saved_artists: "default".to_string(),
        default_sort_recently_played: "default".to_string(),
        // --- Phase 6: layout arrangement ---
        sidebar_position: "left".to_string(),
        playbar_position: "bottom".to_string(),
        mobile_look: DEFAULT_MOBILE_LOOK.to_string(),
        sidebar_width_percent: None,
        playbar_height_rows: None,
        library_height_percent: None,
        small_terminal_width: 150,
        small_terminal_height: 45,
      },
      path_to_config: None,
      #[cfg(feature = "soloist")]
      config_save_revision: Arc::default(),
      // Phase 4 / 5: parsed templates + resolved columns default to today's
      // built-in output (empty TablesConfig == built-in default columns).
      format: FormatConfig::default_templates(),
      tables: TablesConfig::default(),
    }
  }

  pub fn get_or_build_paths(&mut self) -> Result<()> {
    match default_app_config_dir() {
      Some(app_config_dir) => {
        self.path_to_config = Some(config_paths_in(app_config_dir)?);
        Ok(())
      }
      None => Err(anyhow!("No $HOME directory found for client config")),
    }
  }

  pub fn load_keybindings(&mut self, keybindings: KeyBindingsString) -> Result<()> {
    // Set below, only once a reconnect value actually parses.
    self.reconnect_key_explicit = false;
    macro_rules! to_keys {
      ($name: ident) => {
        if let Some(key_string) = keybindings.$name {
          match parse_key(key_string) {
            Ok(key) => self.keys.$name = key,
            // One typo'd binding must not stop the app from launching:
            // warn and keep that binding's default, like the rest of the
            // config validation (#441).
            Err(e) => log::warn!(
              "[config] keybindings.{}: {e}; keeping the default",
              stringify!($name)
            ),
          }
        }
      };
    }

    to_keys!(back);
    to_keys!(move_up);
    to_keys!(move_down);
    to_keys!(move_left);
    to_keys!(move_right);
    to_keys!(next_page);
    to_keys!(previous_page);
    to_keys!(jump_to_start);
    to_keys!(jump_to_end);
    to_keys!(jump_to_album);
    #[cfg(feature = "ai-dj")]
    to_keys!(dj_open);
    #[cfg(feature = "ai-dj")]
    to_keys!(dj_toggle_auto_queue);
    #[cfg(feature = "ai-dj")]
    to_keys!(dj_vibe_shift);
    #[cfg(feature = "ai-dj")]
    to_keys!(dj_toggle_fresh_only);
    #[cfg(feature = "ai-dj")]
    to_keys!(dj_pick_model);
    to_keys!(jump_to_artist_album);
    to_keys!(jump_to_context);
    to_keys!(manage_devices);
    // Not `to_keys!`: explicit only once a value is applied.
    if let Some(key_string) = keybindings.reconnect_native_streaming {
      match parse_key(key_string) {
        Ok(key) => {
          self.keys.reconnect_native_streaming = key;
          self.reconnect_key_explicit = true;
        }
        Err(e) => {
          log::warn!("[config] keybindings.reconnect_native_streaming: {e}; keeping the default")
        }
      }
    }
    to_keys!(decrease_volume);
    to_keys!(increase_volume);
    to_keys!(toggle_playback);
    to_keys!(seek_backwards);
    to_keys!(seek_forwards);
    to_keys!(next_track);
    to_keys!(previous_track);
    to_keys!(force_previous_track);
    to_keys!(help);
    to_keys!(shuffle);
    to_keys!(repeat);
    to_keys!(search);
    to_keys!(submit);
    to_keys!(copy_song_url);
    to_keys!(copy_album_url);
    to_keys!(audio_analysis);
    #[cfg(feature = "milkdrop")]
    to_keys!(milkdrop);
    #[cfg(feature = "youtube-video")]
    to_keys!(video_view);
    to_keys!(lyrics_view);
    to_keys!(miniplayer_view);
    to_keys!(cover_art_view);
    to_keys!(add_item_to_queue);
    to_keys!(show_queue);
    to_keys!(remove_from_queue);
    to_keys!(open_settings);
    to_keys!(save_settings);
    to_keys!(listening_party);
    to_keys!(like_track);
    to_keys!(pin_playlist);
    to_keys!(generate_recap);
    to_keys!(detach_pane);
    to_keys!(close_pane);
    to_keys!(focus_pane_left);
    to_keys!(focus_pane_down);
    to_keys!(focus_pane_up);
    to_keys!(focus_pane_right);
    to_keys!(move_pane_left);
    to_keys!(move_pane_down);
    to_keys!(move_pane_up);
    to_keys!(move_pane_right);
    to_keys!(rotate_pane);
    to_keys!(grow_pane);
    to_keys!(shrink_pane);
    to_keys!(reset_panes);

    // The reconnect default is F8, a key an older config may already bind
    // (help is the obvious one). Handler order would silently shadow that
    // binding, so a defaulted reconnect key yields to an unused function
    // key instead; an explicitly configured reconnect key is left alone.
    // No free function key: disable rather than shadow the older binding.
    if !self.reconnect_key_explicit && self.keys.reconnect_native_streaming == Key::F8 {
      let named = self.named_action_keys();
      if named.iter().filter(|key| **key == Key::F8).count() > 1 {
        match Self::reconnect_fallback_key(&named) {
          Some(fallback) => {
            log::warn!(
              "[config] keybindings.reconnect_native_streaming: f8 is already bound; \
               using {} for native streaming reconnect",
              key_to_config_string(&fallback)
            );
            self.keys.reconnect_native_streaming = fallback;
          }
          None => {
            log::warn!(
              "[config] keybindings.reconnect_native_streaming: f8 is already bound and no \
               function key is free; disabling native streaming reconnect \
               (bind reconnect_native_streaming to re-enable it)"
            );
            self.keys.reconnect_native_streaming = Key::Unknown;
          }
        }
      }
    }

    Ok(())
  }

  pub fn load_theme(&mut self, theme: UserTheme) -> Result<()> {
    #[cfg(feature = "cover-art")]
    {
      self.cover_art_dither_color = match theme.cover_art_dither_color.as_deref() {
        None => None,
        Some(value) if value.trim().eq_ignore_ascii_case("auto") => None,
        Some(value) => match parse_theme_item(value) {
          Ok(dither_color) => Some(dither_color),
          Err(e) => {
            log::warn!("[config] cover_art_dither_color: {e}; keeping the default");
            None
          }
        },
      };
    }
    // Individual color fields populate the custom_theme — they only
    // become the active theme when current_preset is Custom.
    macro_rules! to_theme_item {
      ($name: ident) => {
        if let Some(theme_item) = theme.$name {
          match parse_theme_item(&theme_item) {
            Ok(theme) => self.custom_theme.$name = theme,
            // An invalid theme config should not inhibit launch:
            // warn and fall back on a default. (#547)
            Err(e) => log::warn!(
              "[config] theme.{}: {e}; keeping the default",
              stringify!($name)
            ),
          }
        }
      };
    }
    // Check if any colour values exist in config already`
    let has_color_values = theme.active.is_some()
      || theme.banner.is_some()
      || theme.error_border.is_some()
      || theme.error_text.is_some()
      || theme.hint.is_some()
      || theme.hovered.is_some()
      || theme.inactive.is_some()
      || theme.playbar_background.is_some()
      || theme.playbar_progress.is_some()
      || theme.playbar_progress_text.is_some()
      || theme.playbar_text.is_some()
      || theme.selected.is_some()
      || theme.text.is_some()
      || theme.background.is_some()
      || theme.header.is_some()
      || theme.highlighted_lyrics.is_some();

    to_theme_item!(active);
    to_theme_item!(banner);
    to_theme_item!(error_border);
    to_theme_item!(error_text);
    to_theme_item!(hint);
    to_theme_item!(hovered);
    to_theme_item!(inactive);
    to_theme_item!(playbar_background);
    to_theme_item!(playbar_progress);
    to_theme_item!(playbar_progress_text);
    to_theme_item!(playbar_text);
    to_theme_item!(selected);
    to_theme_item!(text);
    to_theme_item!(background);
    to_theme_item!(header);
    to_theme_item!(highlighted_lyrics);

    // If the preset value exists in the config, we load it
    if let Some(preset_name) = theme.preset {
      self.current_preset = ThemePreset::from_name(&preset_name);
    } else if has_color_values {
      // If there is no preset value, or it is malformed,
      // and if the config exists and has some theme colours set:
      // we handle backwards compatibility for old theme configs.
      // Set to Custom on first load after the upgrade.
      self.current_preset = ThemePreset::Custom;
    }

    self.theme = match self.current_preset {
      ThemePreset::Custom => self.custom_theme,
      preset => preset.to_theme(),
    };

    Ok(())
  }

  /// Resolve the effective banner-gradient state once both the behavior and
  /// theme sections have loaded: an explicit `banner_gradient` in the config
  /// always wins; otherwise the theme preset decides (the Terminal preset
  /// defaults to a solid banner so it can follow the terminal palette).
  fn resolve_banner_gradient(&mut self, explicit: Option<bool>) {
    self.behavior.banner_gradient =
      explicit.unwrap_or_else(|| self.current_preset.default_banner_gradient());
  }

  pub fn load_behaviorconfig(&mut self, behavior_config: BehaviorConfigString) -> Result<()> {
    if let Some(language) = behavior_config.language {
      self.behavior.language = language;
    }
    if let Some(behavior_string) = behavior_config.seek_milliseconds {
      self.behavior.seek_milliseconds = behavior_string;
    }

    if let Some(behavior_string) = behavior_config.volume_increment {
      if behavior_string > 100 {
        return Err(anyhow!(
          "Volume increment must be between 0 and 100, is {}",
          behavior_string,
        ));
      }
      self.behavior.volume_increment = behavior_string;
    }

    if let Some(volume) = behavior_config.volume_percent {
      self.behavior.volume_percent = Some(volume.min(100));
    }

    let loaded_tick_rate = behavior_config.tick_rate_milliseconds;
    let loaded_animation_tick_rate = behavior_config.animation_tick_rate_milliseconds;

    if let Some(tick_rate) = loaded_tick_rate {
      let tick_rate = validate_tick_rate_milliseconds(tick_rate, "Tick rate")?;
      // Before animation ticks existed, save_config wrote the old 16ms default
      // into user configs. Treat the legacy 16ms normal tick as the old default
      // when animation ticks are absent or still equal to the animation default,
      // so upgraded users get the new normal UI cadence without manual edits.
      self.behavior.tick_rate_milliseconds = if tick_rate
        == DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS
        && loaded_animation_tick_rate
          .map(|animation_tick_rate| {
            animation_tick_rate == DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS
          })
          .unwrap_or(true)
      {
        DEFAULT_TICK_RATE_MILLISECONDS
      } else {
        tick_rate
      };
    }

    if let Some(tick_rate) = loaded_animation_tick_rate {
      self.behavior.animation_tick_rate_milliseconds =
        validate_tick_rate_milliseconds(tick_rate, "Animation tick rate")?;
    }

    if let Some(text_emphasis) = behavior_config.enable_text_emphasis {
      self.behavior.enable_text_emphasis = text_emphasis;
    }

    if let Some(banner_gradient) = behavior_config.banner_gradient {
      self.behavior.banner_gradient = banner_gradient;
    }

    if let Some(loading_indicator) = behavior_config.show_loading_indicator {
      self.behavior.show_loading_indicator = loading_indicator;
    }

    if let Some(wide_search_bar) = behavior_config.enforce_wide_search_bar {
      self.behavior.enforce_wide_search_bar = wide_search_bar;
    }

    if let Some(group_folders_first) = behavior_config.group_folders_first {
      self.behavior.group_folders_first = group_folders_first;
    }

    if let Some(liked_icon) = behavior_config.liked_icon {
      self.behavior.liked_icon = liked_icon;
    }

    if let Some(paused_icon) = behavior_config.paused_icon {
      self.behavior.paused_icon = paused_icon;
    }

    if let Some(shuffle_icon) = behavior_config.shuffle_icon {
      self.behavior.shuffle_icon = shuffle_icon;
    }

    if let Some(repeat_track_icon) = behavior_config.repeat_track_icon {
      self.behavior.repeat_track_icon = repeat_track_icon;
    }

    if let Some(repeat_context_icon) = behavior_config.repeat_context_icon {
      self.behavior.repeat_context_icon = repeat_context_icon;
    }

    if let Some(set_window_title) = behavior_config.set_window_title {
      self.behavior.set_window_title = set_window_title;
    }

    if let Some(enable_global_song_count) = behavior_config.enable_global_song_count {
      self.behavior.enable_global_song_count = enable_global_song_count;
    }

    if let Some(disable_mouse_inputs) = behavior_config.disable_mouse_inputs {
      self.behavior.disable_mouse_inputs = disable_mouse_inputs;
    }

    if let Some(enable_discord_rpc) = behavior_config.enable_discord_rpc {
      self.behavior.enable_discord_rpc = enable_discord_rpc;
    }

    if let Some(enable_announcements) = behavior_config.enable_announcements {
      self.behavior.enable_announcements = enable_announcements;
    }

    if let Some(enable_lyrics) = behavior_config.enable_lyrics {
      self.behavior.enable_lyrics = enable_lyrics;
    }

    if let Some(enable_monthly_recap_prompt) = behavior_config.enable_monthly_recap_prompt {
      self.behavior.enable_monthly_recap_prompt = enable_monthly_recap_prompt;
    }

    if let Some(now_playing_panel_on_startup) = behavior_config.now_playing_panel_on_startup {
      self.behavior.now_playing_panel_on_startup = now_playing_panel_on_startup;
    }

    if let Some(pin_community_playlist) = behavior_config.pin_community_playlist {
      self.behavior.pin_community_playlist = pin_community_playlist;
    }

    if let Some(announcement_feed_url) = behavior_config.announcement_feed_url {
      let trimmed = announcement_feed_url.trim();
      self.behavior.announcement_feed_url = if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.to_string())
      };
    }

    if let Some(discord_rpc_client_id) = behavior_config.discord_rpc_client_id {
      // A blank id is unset, so presence falls back to the built-in app id.
      let trimmed = discord_rpc_client_id.trim();
      self.behavior.discord_rpc_client_id = if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.to_string())
      };
    }

    if let Some(visualizer_style) = behavior_config.visualizer_style {
      self.behavior.visualizer_style = visualizer_style;
    }

    if let Some(minimal_visualizer) = behavior_config.minimal_visualizer {
      self.behavior.minimal_visualizer = minimal_visualizer;
    }

    if let Some(relay_server_url) = behavior_config.relay_server_url {
      let trimmed = relay_server_url.trim();
      if !trimmed.is_empty() {
        self.behavior.relay_server_url = trimmed.to_string();
      }
    }
    if let Some(sync_token) = behavior_config.sync_token {
      let trimmed = sync_token.trim();
      if trimmed.is_empty() {
        self.behavior.sync_token = None;
      } else {
        self.behavior.sync_token = Some(trimmed.to_string());
      }
    }
    if let Some(stop_after_current_track) = behavior_config.stop_after_current_track {
      self.behavior.stop_after_current_track = stop_after_current_track;
    }

    if let Some(radio_stations) = behavior_config.radio_stations {
      self.behavior.radio_stations = sanitized_radio_stations(&radio_stations);
    }

    if let Some(sidebar_width_percent) = behavior_config.sidebar_width_percent {
      self.behavior.sidebar_width_percent = Some(sidebar_width_percent.min(100));
    }

    if let Some(playbar_height_rows) = behavior_config.playbar_height_rows {
      self.behavior.playbar_height_rows = Some(playbar_height_rows);
    }

    if let Some(library_height_percent) = behavior_config.library_height_percent {
      self.behavior.library_height_percent = Some(library_height_percent.min(100));
    }

    if let Some(startup_behavior) = behavior_config.startup_behavior {
      self.behavior.startup_behavior = startup_behavior;
    }

    if let Some(player_bar_visualizer) = behavior_config.player_bar_visualizer {
      self.behavior.player_bar_visualizer = player_bar_visualizer;
    }

    if let Some(artwork_background) = behavior_config.artwork_background {
      self.behavior.artwork_background = artwork_background;
    }

    if let Some(intensity) = behavior_config.artwork_background_intensity {
      self.behavior.artwork_background_intensity = intensity.min(100);
    }

    if let Some(artwork_background_audio) = behavior_config.artwork_background_audio {
      self.behavior.artwork_background_audio = artwork_background_audio;
    }

    if let Some(disable_auto_update) = behavior_config.disable_auto_update {
      self.behavior.disable_auto_update = disable_auto_update;
    }

    if let Some(auto_update_delay) = behavior_config.auto_update_delay {
      parse_update_delay_secs(&auto_update_delay)
        .map_err(|e| anyhow!("Invalid auto-update delay: {e}"))?;
      self.behavior.auto_update_delay = auto_update_delay;
    }

    #[cfg(feature = "art-decode")]
    if let Some(draw_cover_art) = behavior_config.draw_cover_art {
      self.behavior.draw_cover_art = draw_cover_art;
    }

    #[cfg(feature = "art-decode")]
    if let Some(draw_cover_art_forced) = behavior_config.draw_cover_art_forced {
      self.behavior.draw_cover_art_forced = draw_cover_art_forced;
    }
    #[cfg(feature = "art-decode")]
    if let Some(playbar_cover_art_size_percent) = behavior_config.playbar_cover_art_size_percent {
      self.behavior.playbar_cover_art_size_percent =
        clamp_playbar_cover_art_size_percent(playbar_cover_art_size_percent);
    }
    #[cfg(feature = "art-decode")]
    if let Some(cover_art_theme) = behavior_config.cover_art_theme {
      self.behavior.cover_art_theme = cover_art_theme;
    }
    #[cfg(feature = "cover-art")]
    {
      if let Some(value) = behavior_config.cover_art_dither {
        self.behavior.cover_art_dither = value;
      }
      if let Some(value) = behavior_config.cover_art_dither_algorithm {
        self.behavior.cover_art_dither_algorithm =
          normalize_cover_art_dither_algorithm(&value).to_string();
      }
      if let Some(value) = behavior_config.cover_art_dither_pixel_scale {
        self.behavior.cover_art_dither_pixel_scale = normalize_cover_art_dither_pixel_scale(value);
      }
    }
    #[cfg(feature = "mcp-server")]
    if let Some(mcp_enabled) = behavior_config.mcp_enabled {
      self.behavior.mcp_enabled = mcp_enabled;
    }
    #[cfg(feature = "ai-dj")]
    {
      if let Some(dj_backend) = behavior_config.dj_backend {
        let normalized = dj_backend.trim().to_ascii_lowercase();
        if DJ_BACKENDS.contains(&normalized.as_str()) {
          self.behavior.dj_backend = normalized;
        } else {
          log::warn!(
            "behavior.dj_backend '{dj_backend}' is not one of {DJ_BACKENDS:?}; keeping '{}'",
            self.behavior.dj_backend
          );
        }
      }
      if let Some(dj_agent_command) = behavior_config.dj_agent_command {
        // Only argv[0] has to be a real word: it is the program to exec, and a
        // blank one reaches `spawn` as a confusing ENOENT. Later arguments are
        // left alone, since a CLI can legitimately take an empty one.
        if dj_agent_command
          .first()
          .is_some_and(|program| !program.trim().is_empty())
        {
          self.behavior.dj_agent_command = dj_agent_command;
        } else {
          log::warn!("behavior.dj_agent_command has no program to run; keeping the default");
        }
      }
      if let Some(dj_agent_prompt_via) = behavior_config.dj_agent_prompt_via {
        match crate::infra::dj::brain::agent_cli::PromptDelivery::from_config_str(
          &dj_agent_prompt_via,
        ) {
          // Store the canonical form, so `arg`/`argv`/`last-arg` all read back the
          // same way.
          Some(delivery) => {
            self.behavior.dj_agent_prompt_via = Some(delivery.to_config_str().to_string())
          }
          None => log::warn!(
            "behavior.dj_agent_prompt_via '{dj_agent_prompt_via}' is not 'stdin' or 'arg';              keeping '{}'",
            self
              .behavior
              .dj_agent_prompt_via
              .as_deref()
              .unwrap_or("unset")
          ),
        }
      }
      if let Some(secs) = behavior_config.dj_agent_timeout_secs {
        // A sub-second timeout would kill every agent before it started.
        self.behavior.dj_agent_timeout_secs = secs.clamp(5, 600);
      }
      if let Some(dj_agent_model) = behavior_config.dj_agent_model {
        self.behavior.dj_agent_model =
          Some(dj_agent_model).filter(|model| !model.trim().is_empty());
      }
      if let Some(dj_model) = behavior_config.dj_model {
        self.behavior.dj_model = Some(dj_model).filter(|model| !model.trim().is_empty());
      }
      if let Some(dj_base_url) = behavior_config.dj_base_url {
        self.behavior.dj_base_url = Some(dj_base_url).filter(|url| !url.trim().is_empty());
      }
      if let Some(dj_api_key) = behavior_config.dj_api_key {
        self.behavior.dj_api_key = Some(dj_api_key).filter(|key| !key.trim().is_empty());
      }
      if let Some(dj_max_tokens) = behavior_config.dj_max_tokens {
        self.behavior.dj_max_tokens = dj_max_tokens.clamp(
          crate::infra::dj::brain::MAX_TOKENS_MIN,
          crate::infra::dj::brain::MAX_TOKENS_MAX,
        );
      }
      if let Some(dj_batch_size) = behavior_config.dj_batch_size {
        self.behavior.dj_batch_size = dj_batch_size.clamp(1, crate::infra::dj::MAX_BATCH);
      }
      if let Some(dj_history_period) = behavior_config.dj_history_period {
        const PERIODS: [&str; 5] = ["7d", "30d", "month", "year", "all"];
        let normalized = dj_history_period.trim().to_ascii_lowercase();
        if PERIODS.contains(&normalized.as_str()) {
          self.behavior.dj_history_period = normalized;
        } else {
          log::warn!(
            "behavior.dj_history_period '{dj_history_period}' is not one of {PERIODS:?};              keeping '{}'",
            self.behavior.dj_history_period
          );
        }
      }
      if let Some(dj_avoid_library) = behavior_config.dj_avoid_library {
        self.behavior.dj_avoid_library = dj_avoid_library;
      }
      // No validation to do: the only value that means anything is `true`, and a
      // config that says `false` is telling us the picker has not run yet.
      if let Some(dj_configured) = behavior_config.dj_configured {
        self.behavior.dj_configured = Some(dj_configured);
      }
    }
    if let Some(keepawake_enabled) = behavior_config.keepawake_enabled {
      self.behavior.keepawake_enabled = keepawake_enabled;
    }
    if let Some(enable_media_keys) = behavior_config.enable_media_keys {
      self.behavior.enable_media_keys = enable_media_keys;
    }
    if let Some(enable_streaming) = behavior_config.enable_streaming {
      // A phone always runs the player and has no row to turn it back on.
      self.behavior.enable_streaming = enable_streaming || IS_PHONE;
    }
    if let Some(name) = behavior_config.streaming_device_name {
      let name = name.trim();
      if !name.is_empty() {
        self.behavior.streaming_device_name = name.to_string();
      }
    }
    if let Some(bitrate) = behavior_config.streaming_bitrate {
      self.behavior.streaming_bitrate = streaming_bitrate_or_default(bitrate);
    }
    if let Some(audio_cache) = behavior_config.streaming_audio_cache {
      self.behavior.streaming_audio_cache = audio_cache;
    }
    if let Some(limit) = behavior_config.streaming_audio_cache_limit {
      // Invalid values warn and fall back to unlimited, like most settings.
      self.behavior.streaming_audio_cache_limit = match parse_audio_cache_limit(&limit) {
        Ok(_) => limit.trim().to_string(),
        Err(e) => {
          log::warn!(
            "[config] behavior.streaming_audio_cache_limit: {e}; using no cache size limit"
          );
          String::new()
        }
      };
    }
    if let Some(autoplay) = behavior_config.streaming_autoplay {
      self.behavior.streaming_autoplay = autoplay;
    }
    if let Some(local_music_path) = behavior_config.local_music_path {
      let trimmed = local_music_path.trim();
      self.behavior.local_music_path = if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.to_string())
      };
    }
    // Subsonic server config: trim-to-None so blank keys read as unset.
    let trim_to_none = |value: Option<String>| -> Option<String> {
      value.and_then(|v| {
        let trimmed = v.trim();
        if trimmed.is_empty() {
          None
        } else {
          Some(trimmed.to_string())
        }
      })
    };
    if let Some(subsonic_url) = trim_to_none(behavior_config.subsonic_url) {
      self.behavior.subsonic_url = Some(subsonic_url);
    }
    if let Some(subsonic_username) = trim_to_none(behavior_config.subsonic_username) {
      self.behavior.subsonic_username = Some(subsonic_username);
    }
    if let Some(subsonic_password) = trim_to_none(behavior_config.subsonic_password) {
      self.behavior.subsonic_password = Some(subsonic_password);
    }
    if let Some(ytdlp_path) = trim_to_none(behavior_config.ytdlp_path) {
      self.behavior.ytdlp_path = Some(ytdlp_path);
    }
    if let Some(playback_engine) = behavior_config.playback_engine {
      self.behavior.playback_engine = playback_engine;
    }
    if let Some(soloist_path) = trim_to_none(behavior_config.soloist_path) {
      self.behavior.soloist_path = Some(soloist_path);
    }
    if let Some(quality) = behavior_config.soloist_audio_quality {
      self.behavior.soloist_audio_quality = quality;
    }
    if let Some(qobuz_quality) = behavior_config.qobuz_quality {
      self.behavior.qobuz_quality = qobuz_quality_or_default(qobuz_quality);
    }
    if let Some(ytmusic_history) = behavior_config.ytmusic_history {
      self.behavior.ytmusic_history = ytmusic_history;
    }

    // ===== Phase 2: icons / glyphs / labels =====
    // Width-restricted glyphs (column math depends on them) are validated to
    // exactly one terminal column; free-form labels are accepted as-is.
    // A bad glyph degrades to the built-in default with a warning rather than
    // failing config load (the app must stay launchable on a typo).
    let load_width1_icon = |dest: &mut String, value: Option<String>, field: &str| {
      if let Some(icon) = value {
        let icon = icon.trim().to_string();
        if icon.is_empty() {
          log::warn!("[config] {field} must not be empty; using default");
          return;
        }
        let width: usize = unicode_width::UnicodeWidthStr::width(icon.as_str());
        if width != 1 {
          log::warn!(
            "[config] {field} must be exactly one terminal column wide (got {width} columns): {icon}; using default"
          );
          return;
        }
        *dest = icon;
      }
    };
    load_width1_icon(
      &mut self.behavior.gauge_filled_icon,
      behavior_config.gauge_filled_icon,
      "gauge_filled_icon",
    );
    load_width1_icon(
      &mut self.behavior.gauge_unfilled_icon,
      behavior_config.gauge_unfilled_icon,
      "gauge_unfilled_icon",
    );
    // playing_icon prefixes the title cell of the playing row (padded to two
    // columns in padded_playing_icon), so it must be exactly one column wide.
    load_width1_icon(
      &mut self.behavior.playing_icon,
      behavior_config.playing_icon,
      "playing_icon",
    );
    // active_source_icon, list_highlight_icon render in free space, not a
    // fixed-width column → accept any non-empty glyph.
    if let Some(icon) = behavior_config.active_source_icon {
      let icon = icon.trim().to_string();
      if !icon.is_empty() {
        self.behavior.active_source_icon = icon;
      }
    }
    if let Some(icon) = behavior_config.list_highlight_icon {
      let icon = icon.trim().to_string();
      if !icon.is_empty() {
        self.behavior.list_highlight_icon = icon;
      }
    }
    // episode_played_icon renders in a width-2 "played" column (tables.rs),
    // so it must be exactly one column wide (the leading space is added at
    // the call site).
    load_width1_icon(
      &mut self.behavior.episode_played_icon,
      behavior_config.episode_played_icon,
      "episode_played_icon",
    );
    // sort direction icons render in a width-1 column.
    load_width1_icon(
      &mut self.behavior.sort_ascending_icon,
      behavior_config.sort_ascending_icon,
      "sort_ascending_icon",
    );
    load_width1_icon(
      &mut self.behavior.sort_descending_icon,
      behavior_config.sort_descending_icon,
      "sort_descending_icon",
    );
    // playbar control labels: free-form strings keyed by control id. Keep only
    // the known keys so typos don't silently no-op; empty values are dropped
    // (falling back to the built-in label).
    if let Some(labels) = behavior_config.playbar_control_labels {
      let allowed = [
        "prev",
        "play_pause",
        "next",
        "shuffle",
        "repeat",
        "like",
        "vol_down",
        "vol_up",
      ];
      let mut kept = HashMap::new();
      for (key, val) in labels {
        let key = key.trim().to_string();
        let val = val.trim().to_string();
        if !allowed.contains(&key.as_str()) {
          log::warn!(
            "[config] playbar_control_labels: skipping unknown key '{key}' (allowed: {})",
            allowed.join(", ")
          );
          continue;
        }
        if val.is_empty() {
          // empty == reset to default; drop the override
          continue;
        }
        kept.insert(key, val);
      }
      self.behavior.playbar_control_labels = kept;
    }

    // ===== Phase 3: behavior constants / startup / sort =====
    if let Some(pct) = behavior_config.status_message_ttl_percent {
      self.behavior.status_message_ttl_percent = pct.clamp(10, 1000);
    }
    if let Some(secs) = behavior_config.playback_poll_seconds {
      if secs < 1 {
        return Err(anyhow!(
          "playback_poll_seconds must be at least 1, is {secs}"
        ));
      }
      self.behavior.playback_poll_seconds = secs;
    }
    if let Some(padding) = behavior_config.table_scroll_padding {
      self.behavior.table_scroll_padding = padding;
    }
    if let Some(frames) = behavior_config.like_animation_frames {
      if frames < 1 {
        return Err(anyhow!(
          "like_animation_frames must be at least 1, is {frames}"
        ));
      }
      self.behavior.like_animation_frames = frames;
    }
    if let Some(route) = behavior_config.startup_route {
      let route = route.trim().to_string();
      if !route.is_empty() {
        // Validation of the route id happens in App::apply_startup_route();
        // store the raw string here so an unknown value degrades to Home + warn
        // rather than failing config load.
        self.behavior.startup_route = route;
      }
    }
    // Per-context default sort: "<field>" or "<field>:desc". Validate against
    // the context's available fields; a typo degrades to the default order
    // with a warning rather than failing config load.
    let load_sort_default = |dest: &mut String,
                             value: Option<String>,
                             ctx: crate::core::sort::SortContext,
                             field: &str| {
      if let Some(spec) = value {
        let spec = spec.trim().to_string();
        if spec.is_empty() {
          return;
        }
        match crate::core::sort::SortState::parse(&spec, ctx) {
          Ok(_) => *dest = spec,
          Err(e) => log::warn!("[config] {field}: {e}; using default sort"),
        }
      }
    };
    load_sort_default(
      &mut self.behavior.default_sort_playlist_tracks,
      behavior_config.default_sort_playlist_tracks,
      crate::core::sort::SortContext::PlaylistTracks,
      "default_sort_playlist_tracks",
    );
    load_sort_default(
      &mut self.behavior.default_sort_saved_albums,
      behavior_config.default_sort_saved_albums,
      crate::core::sort::SortContext::SavedAlbums,
      "default_sort_saved_albums",
    );
    load_sort_default(
      &mut self.behavior.default_sort_saved_artists,
      behavior_config.default_sort_saved_artists,
      crate::core::sort::SortContext::SavedArtists,
      "default_sort_saved_artists",
    );
    load_sort_default(
      &mut self.behavior.default_sort_recently_played,
      behavior_config.default_sort_recently_played,
      crate::core::sort::SortContext::RecentlyPlayed,
      "default_sort_recently_played",
    );

    // ===== Phase 6: layout arrangement =====
    if let Some(pos) = behavior_config.sidebar_position {
      let pos = pos.trim().to_string();
      match pos.as_str() {
        "left" | "right" | "hidden" => self.behavior.sidebar_position = pos,
        _ => log::warn!(
          "[config] sidebar_position '{pos}' is invalid (expected left|right|hidden); using left"
        ),
      }
    }
    if let Some(pos) = behavior_config.playbar_position {
      let pos = pos.trim().to_string();
      match pos.as_str() {
        "bottom" | "top" => self.behavior.playbar_position = pos,
        _ => log::warn!(
          "[config] playbar_position '{pos}' is invalid (expected bottom|top); using bottom"
        ),
      }
    }
    if let Some(look) = behavior_config.mobile_look.as_deref().map(str::trim) {
      if MOBILE_LOOKS.contains(&look) {
        self.behavior.mobile_look = look.to_string();
      } else {
        log::warn!("[config] invalid mobile_look '{look}'; keeping the default");
      }
    }
    if let Some(w) = behavior_config.small_terminal_width {
      self.behavior.small_terminal_width = w.max(1);
    }
    if let Some(h) = behavior_config.small_terminal_height {
      self.behavior.small_terminal_height = h.max(1);
    }
    Ok(())
  }

  /// The first function key not in `taken`, for a displaced reconnect default.
  fn reconnect_fallback_key(taken: &[Key]) -> Option<Key> {
    [
      Key::F9,
      Key::F10,
      Key::F11,
      Key::F12,
      Key::F7,
      Key::F6,
      Key::F5,
      Key::F4,
      Key::F3,
      Key::F2,
      Key::F1,
    ]
    .into_iter()
    .find(|candidate| !taken.contains(candidate))
  }

  fn named_action_keys(&self) -> Vec<Key> {
    let k = &self.keys;
    vec![
      k.back,
      k.move_up,
      k.move_down,
      k.move_left,
      k.move_right,
      k.next_page,
      k.previous_page,
      k.jump_to_start,
      k.jump_to_end,
      k.jump_to_album,
      #[cfg(feature = "ai-dj")]
      k.dj_open,
      #[cfg(feature = "ai-dj")]
      k.dj_toggle_auto_queue,
      #[cfg(feature = "ai-dj")]
      k.dj_vibe_shift,
      #[cfg(feature = "ai-dj")]
      k.dj_toggle_fresh_only,
      #[cfg(feature = "ai-dj")]
      k.dj_pick_model,
      k.jump_to_artist_album,
      k.jump_to_context,
      k.manage_devices,
      k.reconnect_native_streaming,
      k.decrease_volume,
      k.increase_volume,
      k.toggle_playback,
      k.seek_backwards,
      k.seek_forwards,
      k.next_track,
      k.previous_track,
      k.force_previous_track,
      k.help,
      k.shuffle,
      k.repeat,
      k.search,
      k.submit,
      k.copy_song_url,
      k.copy_album_url,
      k.audio_analysis,
      #[cfg(feature = "milkdrop")]
      k.milkdrop,
      #[cfg(feature = "youtube-video")]
      k.video_view,
      k.lyrics_view,
      k.miniplayer_view,
      k.cover_art_view,
      k.add_item_to_queue,
      k.show_queue,
      k.remove_from_queue,
      k.open_settings,
      k.save_settings,
      k.listening_party,
      k.like_track,
      k.pin_playlist,
      k.generate_recap,
      k.detach_pane,
      k.close_pane,
      k.focus_pane_left,
      k.focus_pane_down,
      k.focus_pane_up,
      k.focus_pane_right,
      k.move_pane_left,
      k.move_pane_down,
      k.move_pane_up,
      k.move_pane_right,
      k.rotate_pane,
      k.grow_pane,
      k.shrink_pane,
      k.reset_panes,
    ]
  }

  pub fn load_plugin_commands(&mut self, entries: HashMap<String, String>) {
    let mut named_keys = self.named_action_keys();
    let mut result: HashMap<Key, String> = HashMap::new();
    for (cmd_name, key_str) in entries {
      let key = match parse_key(key_str.clone()) {
        Ok(k) => k,
        Err(e) => {
          log::warn!(
            "[config] plugin_commands: skipping '{cmd_name}': invalid key '{key_str}': {e}"
          );
          continue;
        }
      };
      if let Err(e) = check_reserved_keys(key) {
        log::warn!("[config] plugin_commands: skipping '{cmd_name}': {e}");
        continue;
      }
      if named_keys.contains(&key) {
        // A plugin predating the reconnect default keeps its key: only a
        // defaulted (never an explicitly configured) reconnect key, and
        // only when it is the sole named holder, yields.
        let yield_reconnect = !self.reconnect_key_explicit
          && key == self.keys.reconnect_native_streaming
          && named_keys.iter().filter(|k| **k == key).count() == 1;
        let mut taken = named_keys.clone();
        taken.extend(result.keys().copied());
        match yield_reconnect
          .then(|| Self::reconnect_fallback_key(&taken))
          .flatten()
        {
          Some(fallback) => {
            log::warn!(
              "[config] plugin_commands: '{cmd_name}' keeps '{key_str}'; \
               using {} for native streaming reconnect",
              key_to_config_string(&fallback)
            );
            self.keys.reconnect_native_streaming = fallback;
            if let Some(slot) = named_keys.iter_mut().find(|k| **k == key) {
              *slot = fallback;
            }
          }
          None if yield_reconnect => {
            log::warn!(
              "[config] plugin_commands: '{cmd_name}' keeps '{key_str}'; disabling native \
               streaming reconnect (no function key is free)"
            );
            self.keys.reconnect_native_streaming = Key::Unknown;
            if let Some(slot) = named_keys.iter_mut().find(|k| **k == key) {
              *slot = Key::Unknown;
            }
          }
          None => {
            log::warn!(
              "[config] plugin_commands: skipping '{cmd_name}': key '{key_str}' collides with a named action"
            );
            continue;
          }
        }
      }
      result.insert(key, cmd_name);
    }
    self.plugin_command_keys = result;
  }

  /// Load settings and return the user's explicit song-counter choice, if any.
  pub fn load_config(&mut self) -> Result<Option<bool>> {
    let paths = match &self.path_to_config {
      Some(path) => path,
      None => {
        self.get_or_build_paths()?;
        self.path_to_config.as_ref().unwrap()
      }
    };
    if paths.config_file_path.exists() {
      let config_string = fs::read_to_string(&paths.config_file_path)?;
      // serde fails if file is empty
      if config_string.trim().is_empty() {
        return Ok(None);
      }

      let config_yml: UserConfigString = serde_yaml::from_str(&config_string)?;

      if let Some(keybindings) = config_yml.keybindings {
        self.load_keybindings(keybindings)?;
      }

      let explicit_banner_gradient = config_yml
        .behavior
        .as_ref()
        .and_then(|behavior| behavior.banner_gradient);
      let song_counter_answer = config_yml
        .behavior
        .as_ref()
        .and_then(|behavior| behavior.enable_global_song_count);
      if let Some(behavior) = config_yml.behavior {
        self.load_behaviorconfig(behavior)?;
      }
      if let Some(theme) = config_yml.theme {
        self.load_theme(theme)?;
      }
      self.resolve_banner_gradient(explicit_banner_gradient);
      if let Some(plugin_commands) = config_yml.plugin_commands {
        self.load_plugin_commands(plugin_commands);
      }
      if let Some(format) = config_yml.format {
        self.load_formatconfig(format);
      }
      if let Some(tables) = config_yml.tables {
        self.load_tablesconfig(tables);
      }

      Ok(song_counter_answer)
    } else {
      Ok(None)
    }
  }

  /// Validate and apply format templates (Phase 4). Each template is parsed
  /// against `FORMAT_KEYS` (or the window-title subset); a parse error
  /// degrades that template to the built-in default with a warning listing
  /// the valid keys, so a typo never blocks app launch.
  pub fn load_formatconfig(&mut self, format: FormatConfigString) {
    if let Some(s) = format.playbar_status {
      match Template::parse(s.trim(), FORMAT_KEYS) {
        Ok(t) => self.format.playbar_status = t,
        Err(e) => log::warn!("[config] format.playbar_status: {e}; using default"),
      }
    }
    if let Some(s) = format.playbar_status_source {
      match Template::parse(s.trim(), FORMAT_KEYS) {
        Ok(t) => self.format.playbar_status_source = t,
        Err(e) => log::warn!("[config] format.playbar_status_source: {e}; using default"),
      }
    }
    if let Some(s) = format.window_title {
      match Template::parse(s.trim(), FormatConfig::WINDOW_TITLE_KEYS) {
        Ok(t) => self.format.window_title = t,
        Err(e) => log::warn!("[config] format.window_title: {e}; using default"),
      }
    }
  }

  /// Validate and apply table column specs (Phase 5). Unknown / duplicate
  /// ids, empty lists, or both-widths-set degrade that table to its built-in
  /// default columns with a warning listing valid ids, so a typo never
  /// blocks app launch.
  pub fn load_tablesconfig(&mut self, tables: TablesConfigString) {
    // Each table is validated against its registry of valid column ids (kept
    // in the rendering layer). Empty specs are dropped (== built-in defaults).
    let load = |table: &'static str, specs: Option<Vec<ColumnSpec>>| -> Vec<ColumnSpec> {
      match resolve_table_specs(table, specs) {
        Ok(specs) => specs,
        Err(e) => {
          log::warn!("[config] {e}; using default columns");
          Vec::new()
        }
      }
    };
    self.tables.songs = load("songs", tables.songs);
    self.tables.album_tracks = load("album_tracks", tables.album_tracks);
    self.tables.albums = load("albums", tables.albums);
    self.tables.podcasts = load("podcasts", tables.podcasts);
    self.tables.episodes = load("episodes", tables.episodes);
    self.tables.recently_played = load("recently_played", tables.recently_played);
  }

  /// The path a future launch would read, which can differ after a failed save.
  #[cfg(feature = "soloist")]
  pub(crate) fn saved_soloist_path(path: &Path) -> Option<String> {
    let config: UserConfigString = serde_yaml::from_reader(fs::File::open(path).ok()?).ok()?;
    let selected_path = config.behavior?.soloist_path?;
    let selected_path = selected_path.trim();
    (!selected_path.is_empty()).then(|| selected_path.to_string())
  }

  /// Invalidates a Soloist cleanup that read the saved selection off the App lock.
  #[cfg(feature = "soloist")]
  pub(crate) fn config_save_revision(&self) -> u64 {
    self.config_save_revision.load(Ordering::Relaxed)
  }

  /// Save the current configuration to the config file
  pub fn save_config(&self) -> Result<()> {
    let paths = match &self.path_to_config {
      Some(path) => path,
      None => return Err(anyhow!("Config path not initialized")),
    };

    // Helper to build behavior config from current values
    let build_behavior = || BehaviorConfigString {
      language: Some(self.behavior.language),
      seek_milliseconds: Some(self.behavior.seek_milliseconds),
      volume_increment: Some(self.behavior.volume_increment),
      volume_percent: self.behavior.volume_percent,
      tick_rate_milliseconds: Some(self.behavior.tick_rate_milliseconds),
      animation_tick_rate_milliseconds: Some(self.behavior.animation_tick_rate_milliseconds),
      enable_text_emphasis: Some(self.behavior.enable_text_emphasis),
      banner_gradient: Some(self.behavior.banner_gradient),
      show_loading_indicator: Some(self.behavior.show_loading_indicator),
      enforce_wide_search_bar: Some(self.behavior.enforce_wide_search_bar),
      group_folders_first: Some(self.behavior.group_folders_first),
      enable_global_song_count: Some(self.behavior.enable_global_song_count),
      disable_mouse_inputs: Some(self.behavior.disable_mouse_inputs),
      enable_discord_rpc: Some(self.behavior.enable_discord_rpc),
      discord_rpc_client_id: self.behavior.discord_rpc_client_id.clone(),
      enable_announcements: Some(self.behavior.enable_announcements),
      enable_lyrics: Some(self.behavior.enable_lyrics),
      announcement_feed_url: self.behavior.announcement_feed_url.clone(),
      enable_monthly_recap_prompt: Some(self.behavior.enable_monthly_recap_prompt),
      now_playing_panel_on_startup: Some(self.behavior.now_playing_panel_on_startup),
      pin_community_playlist: Some(self.behavior.pin_community_playlist),
      liked_icon: Some(self.behavior.liked_icon.clone()),
      shuffle_icon: Some(self.behavior.shuffle_icon.clone()),
      repeat_track_icon: Some(self.behavior.repeat_track_icon.clone()),
      repeat_context_icon: Some(self.behavior.repeat_context_icon.clone()),
      playing_icon: Some(self.behavior.playing_icon.clone()),
      paused_icon: Some(self.behavior.paused_icon.clone()),
      set_window_title: Some(self.behavior.set_window_title),
      visualizer_style: Some(self.behavior.visualizer_style),
      minimal_visualizer: Some(self.behavior.minimal_visualizer),
      relay_server_url: Some(self.behavior.relay_server_url.clone()),
      sync_token: self.behavior.sync_token.clone(),
      local_music_path: self.behavior.local_music_path.clone(),
      subsonic_url: self.behavior.subsonic_url.clone(),
      subsonic_username: self.behavior.subsonic_username.clone(),
      subsonic_password: self.behavior.subsonic_password.clone(),
      ytdlp_path: self.behavior.ytdlp_path.clone(),
      playback_engine: Some(self.behavior.playback_engine),
      soloist_path: self.behavior.soloist_path.clone(),
      soloist_audio_quality: Some(self.behavior.soloist_audio_quality),
      qobuz_quality: Some(self.behavior.qobuz_quality),
      ytmusic_history: Some(self.behavior.ytmusic_history),
      radio_stations: if self.behavior.radio_stations.is_empty() {
        None
      } else {
        Some(self.behavior.radio_stations.clone())
      },
      stop_after_current_track: Some(self.behavior.stop_after_current_track),
      startup_behavior: Some(self.behavior.startup_behavior),
      player_bar_visualizer: Some(self.behavior.player_bar_visualizer),
      artwork_background: Some(self.behavior.artwork_background),
      artwork_background_intensity: Some(self.behavior.artwork_background_intensity),
      artwork_background_audio: Some(self.behavior.artwork_background_audio),
      disable_auto_update: Some(self.behavior.disable_auto_update),
      auto_update_delay: Some(self.behavior.auto_update_delay.clone()),
      #[cfg(feature = "art-decode")]
      draw_cover_art: Some(self.behavior.draw_cover_art),
      #[cfg(feature = "art-decode")]
      draw_cover_art_forced: Some(self.behavior.draw_cover_art_forced),
      #[cfg(feature = "art-decode")]
      playbar_cover_art_size_percent: Some(self.behavior.playbar_cover_art_size_percent),
      #[cfg(feature = "art-decode")]
      cover_art_theme: Some(self.behavior.cover_art_theme),
      #[cfg(feature = "cover-art")]
      cover_art_dither: Some(self.behavior.cover_art_dither),
      #[cfg(feature = "cover-art")]
      cover_art_dither_algorithm: Some(self.behavior.cover_art_dither_algorithm.clone()),
      #[cfg(feature = "cover-art")]
      cover_art_dither_pixel_scale: Some(i64::from(normalize_cover_art_dither_pixel_scale(
        i64::from(self.behavior.cover_art_dither_pixel_scale),
      ))),
      #[cfg(feature = "mcp-server")]
      mcp_enabled: Some(self.behavior.mcp_enabled),
      #[cfg(feature = "ai-dj")]
      dj_backend: Some(self.behavior.dj_backend.clone()),
      #[cfg(feature = "ai-dj")]
      dj_agent_command: Some(self.behavior.dj_agent_command.clone()),
      // Passed through rather than wrapped in `Some`: it is already an `Option`,
      // and `null` on disk is what lets the preset decide.
      #[cfg(feature = "ai-dj")]
      dj_agent_prompt_via: self.behavior.dj_agent_prompt_via.clone(),
      #[cfg(feature = "ai-dj")]
      dj_agent_timeout_secs: Some(self.behavior.dj_agent_timeout_secs),
      #[cfg(feature = "ai-dj")]
      dj_agent_model: self.behavior.dj_agent_model.clone(),
      #[cfg(feature = "ai-dj")]
      dj_model: self.behavior.dj_model.clone(),
      #[cfg(feature = "ai-dj")]
      dj_base_url: self.behavior.dj_base_url.clone(),
      #[cfg(feature = "ai-dj")]
      dj_api_key: self.behavior.dj_api_key.clone(),
      #[cfg(feature = "ai-dj")]
      dj_max_tokens: Some(self.behavior.dj_max_tokens),
      #[cfg(feature = "ai-dj")]
      dj_batch_size: Some(self.behavior.dj_batch_size),
      #[cfg(feature = "ai-dj")]
      dj_history_period: Some(self.behavior.dj_history_period.clone()),
      #[cfg(feature = "ai-dj")]
      dj_avoid_library: Some(self.behavior.dj_avoid_library),
      // Never `Some(false)`: an automatic save must not answer the picker's
      // question on the user's behalf.
      #[cfg(feature = "ai-dj")]
      dj_configured: self.behavior.dj_configured,
      keepawake_enabled: Some(self.behavior.keepawake_enabled),
      enable_media_keys: Some(self.behavior.enable_media_keys),
      enable_streaming: Some(self.behavior.enable_streaming),
      streaming_device_name: Some(self.behavior.streaming_device_name.clone()),
      streaming_bitrate: Some(self.behavior.streaming_bitrate),
      streaming_audio_cache: Some(self.behavior.streaming_audio_cache),
      streaming_audio_cache_limit: Some(self.behavior.streaming_audio_cache_limit.clone()),
      streaming_autoplay: Some(self.behavior.streaming_autoplay),
      // --- Phase 2/3/6 new fields (persist whatever the user set) ---
      gauge_filled_icon: Some(self.behavior.gauge_filled_icon.clone()),
      gauge_unfilled_icon: Some(self.behavior.gauge_unfilled_icon.clone()),
      active_source_icon: Some(self.behavior.active_source_icon.clone()),
      episode_played_icon: Some(self.behavior.episode_played_icon.clone()),
      sort_ascending_icon: Some(self.behavior.sort_ascending_icon.clone()),
      sort_descending_icon: Some(self.behavior.sort_descending_icon.clone()),
      list_highlight_icon: Some(self.behavior.list_highlight_icon.clone()),
      playbar_control_labels: if self.behavior.playbar_control_labels.is_empty() {
        None
      } else {
        Some(self.behavior.playbar_control_labels.clone())
      },
      status_message_ttl_percent: Some(self.behavior.status_message_ttl_percent),
      playback_poll_seconds: Some(self.behavior.playback_poll_seconds),
      table_scroll_padding: Some(self.behavior.table_scroll_padding),
      like_animation_frames: Some(self.behavior.like_animation_frames),
      startup_route: Some(self.behavior.startup_route.clone()),
      default_sort_playlist_tracks: Some(self.behavior.default_sort_playlist_tracks.clone()),
      default_sort_saved_albums: Some(self.behavior.default_sort_saved_albums.clone()),
      default_sort_saved_artists: Some(self.behavior.default_sort_saved_artists.clone()),
      default_sort_recently_played: Some(self.behavior.default_sort_recently_played.clone()),
      sidebar_position: Some(self.behavior.sidebar_position.clone()),
      playbar_position: Some(self.behavior.playbar_position.clone()),
      mobile_look: (self.behavior.mobile_look != DEFAULT_MOBILE_LOOK)
        .then(|| self.behavior.mobile_look.clone()),
      sidebar_width_percent: self.behavior.sidebar_width_percent,
      playbar_height_rows: self.behavior.playbar_height_rows,
      library_height_percent: self.behavior.library_height_percent,
      small_terminal_width: Some(self.behavior.small_terminal_width),
      small_terminal_height: Some(self.behavior.small_terminal_height),
    };

    // Helper to convert Key to config string
    let key_to_config_string = |key: Key| -> String { self::key_to_config_string(&key) };

    // Helper to build keybindings config from current values
    let build_keybindings = || KeyBindingsString {
      back: Some(key_to_config_string(self.keys.back)),
      move_up: Some(key_to_config_string(self.keys.move_up)),
      move_down: Some(key_to_config_string(self.keys.move_down)),
      move_left: Some(key_to_config_string(self.keys.move_left)),
      move_right: Some(key_to_config_string(self.keys.move_right)),
      next_page: Some(key_to_config_string(self.keys.next_page)),
      previous_page: Some(key_to_config_string(self.keys.previous_page)),
      jump_to_start: Some(key_to_config_string(self.keys.jump_to_start)),
      jump_to_end: Some(key_to_config_string(self.keys.jump_to_end)),
      jump_to_album: Some(key_to_config_string(self.keys.jump_to_album)),
      #[cfg(feature = "ai-dj")]
      dj_open: Some(key_to_config_string(self.keys.dj_open)),
      #[cfg(feature = "ai-dj")]
      dj_toggle_auto_queue: Some(key_to_config_string(self.keys.dj_toggle_auto_queue)),
      #[cfg(feature = "ai-dj")]
      dj_vibe_shift: Some(key_to_config_string(self.keys.dj_vibe_shift)),
      #[cfg(feature = "ai-dj")]
      dj_toggle_fresh_only: Some(key_to_config_string(self.keys.dj_toggle_fresh_only)),
      #[cfg(feature = "ai-dj")]
      dj_pick_model: Some(key_to_config_string(self.keys.dj_pick_model)),
      jump_to_artist_album: Some(key_to_config_string(self.keys.jump_to_artist_album)),
      jump_to_context: Some(key_to_config_string(self.keys.jump_to_context)),
      manage_devices: Some(key_to_config_string(self.keys.manage_devices)),
      // A disabled (Unknown) binding is implicit; don't persist "unknown".
      reconnect_native_streaming: (self.keys.reconnect_native_streaming != Key::Unknown)
        .then(|| key_to_config_string(self.keys.reconnect_native_streaming)),
      decrease_volume: Some(key_to_config_string(self.keys.decrease_volume)),
      increase_volume: Some(key_to_config_string(self.keys.increase_volume)),
      toggle_playback: Some(key_to_config_string(self.keys.toggle_playback)),
      seek_backwards: Some(key_to_config_string(self.keys.seek_backwards)),
      seek_forwards: Some(key_to_config_string(self.keys.seek_forwards)),
      next_track: Some(key_to_config_string(self.keys.next_track)),
      previous_track: Some(key_to_config_string(self.keys.previous_track)),
      force_previous_track: Some(key_to_config_string(self.keys.force_previous_track)),
      help: Some(key_to_config_string(self.keys.help)),
      shuffle: Some(key_to_config_string(self.keys.shuffle)),
      repeat: Some(key_to_config_string(self.keys.repeat)),
      search: Some(key_to_config_string(self.keys.search)),
      submit: Some(key_to_config_string(self.keys.submit)),
      copy_song_url: Some(key_to_config_string(self.keys.copy_song_url)),
      copy_album_url: Some(key_to_config_string(self.keys.copy_album_url)),
      audio_analysis: Some(key_to_config_string(self.keys.audio_analysis)),
      #[cfg(feature = "milkdrop")]
      milkdrop: Some(key_to_config_string(self.keys.milkdrop)),
      #[cfg(feature = "youtube-video")]
      video_view: Some(key_to_config_string(self.keys.video_view)),
      lyrics_view: Some(key_to_config_string(self.keys.lyrics_view)),
      miniplayer_view: Some(key_to_config_string(self.keys.miniplayer_view)),
      cover_art_view: Some(key_to_config_string(self.keys.cover_art_view)),
      add_item_to_queue: Some(key_to_config_string(self.keys.add_item_to_queue)),
      show_queue: Some(key_to_config_string(self.keys.show_queue)),
      remove_from_queue: Some(key_to_config_string(self.keys.remove_from_queue)),
      open_settings: Some(key_to_config_string(self.keys.open_settings)),
      save_settings: Some(key_to_config_string(self.keys.save_settings)),
      listening_party: Some(key_to_config_string(self.keys.listening_party)),
      like_track: Some(key_to_config_string(self.keys.like_track)),
      pin_playlist: Some(key_to_config_string(self.keys.pin_playlist)),
      generate_recap: Some(key_to_config_string(self.keys.generate_recap)),
      detach_pane: Some(key_to_config_string(self.keys.detach_pane)),
      close_pane: Some(key_to_config_string(self.keys.close_pane)),
      focus_pane_left: Some(key_to_config_string(self.keys.focus_pane_left)),
      focus_pane_down: Some(key_to_config_string(self.keys.focus_pane_down)),
      focus_pane_up: Some(key_to_config_string(self.keys.focus_pane_up)),
      focus_pane_right: Some(key_to_config_string(self.keys.focus_pane_right)),
      move_pane_left: Some(key_to_config_string(self.keys.move_pane_left)),
      move_pane_down: Some(key_to_config_string(self.keys.move_pane_down)),
      move_pane_up: Some(key_to_config_string(self.keys.move_pane_up)),
      move_pane_right: Some(key_to_config_string(self.keys.move_pane_right)),
      rotate_pane: Some(key_to_config_string(self.keys.rotate_pane)),
      grow_pane: Some(key_to_config_string(self.keys.grow_pane)),
      shrink_pane: Some(key_to_config_string(self.keys.shrink_pane)),
      reset_panes: Some(key_to_config_string(self.keys.reset_panes)),
    };

    // Helper to build theme config from current values
    let build_theme = || UserTheme {
      preset: Some(self.current_preset.name().to_string()),
      #[cfg(feature = "cover-art")]
      cover_art_dither_color: self.cover_art_dither_color.map(color_to_string),
      active: Some(color_to_string(self.custom_theme.active)),
      banner: Some(color_to_string(self.custom_theme.banner)),
      error_border: Some(color_to_string(self.custom_theme.error_border)),
      error_text: Some(color_to_string(self.custom_theme.error_text)),
      hint: Some(color_to_string(self.custom_theme.hint)),
      hovered: Some(color_to_string(self.custom_theme.hovered)),
      inactive: Some(color_to_string(self.custom_theme.inactive)),
      playbar_background: Some(color_to_string(self.custom_theme.playbar_background)),
      playbar_progress: Some(color_to_string(self.custom_theme.playbar_progress)),
      playbar_progress_text: Some(color_to_string(self.custom_theme.playbar_progress_text)),
      playbar_text: Some(color_to_string(self.custom_theme.playbar_text)),
      selected: Some(color_to_string(self.custom_theme.selected)),
      text: Some(color_to_string(self.custom_theme.text)),
      background: Some(color_to_string(self.custom_theme.background)),
      header: Some(color_to_string(self.custom_theme.header)),
      highlighted_lyrics: Some(color_to_string(self.custom_theme.highlighted_lyrics)),
    };

    // If the file exists, try to read it first to preserve keybindings
    let final_config = if paths.config_file_path.exists() {
      let config_string = fs::read_to_string(&paths.config_file_path)?;
      if !config_string.trim().is_empty() {
        let mut existing: UserConfigString = serde_yaml::from_str(&config_string)?;
        // Update behavior, theme, and keybindings
        existing.behavior = Some(build_behavior());
        existing.theme = Some(build_theme());
        existing.keybindings = Some(build_keybindings());
        existing
      } else {
        UserConfigString {
          keybindings: Some(build_keybindings()),
          behavior: Some(build_behavior()),
          theme: Some(build_theme()),
          plugin_commands: None,
          format: None,
          tables: None,
        }
      }
    } else {
      UserConfigString {
        keybindings: Some(build_keybindings()),
        behavior: Some(build_behavior()),
        theme: Some(build_theme()),
        plugin_commands: None,
        format: None,
        tables: None,
      }
    };

    // Serialize to a String/bytes first, then write via a private-file helper
    // (0o600 on Unix — this file can carry the Subsonic password in
    // cleartext, so it deserves the same protection as the Spotify token
    // cache) using a temp-file + atomic rename, so a crash mid-write can't
    // corrupt the config. Do not log `content_yml`: it may contain plaintext
    // credentials.
    let mut content = serde_yaml::to_value(&final_config)?;
    if let Some(on_disk) = fs::read_to_string(&paths.config_file_path)
      .ok()
      .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(&text).ok())
    {
      keep_keys_this_build_lacks(&mut content, &on_disk);
    }
    let content_yml = serde_yaml::to_string(&content)?;
    crate::core::auth::write_private_file_atomic(&paths.config_file_path, content_yml.as_bytes())?;
    #[cfg(feature = "soloist")]
    self.config_save_revision.fetch_add(1, Ordering::Relaxed);

    Ok(())
  }
  pub fn padded_liked_icon(&self) -> String {
    format!("{} ", self.behavior.liked_icon)
  }

  /// The configured `playing_icon` followed by a single trailing space, for
  /// prepending to the title cell of the currently-playing row. Width-2
  /// (the icon is validated to one column at load time).
  pub fn padded_playing_icon(&self) -> String {
    format!("{} ", self.behavior.playing_icon)
  }
  #[cfg(feature = "art-decode")]
  pub fn do_draw_cover_art(&self, full_image_support: bool) -> bool {
    self.behavior.draw_cover_art && (self.behavior.draw_cover_art_forced || full_image_support)
  }

  /// Whether anything needs the cover art fetched and decoded: the art pane,
  /// or the adaptive theme, which extracts its palette from the decoded image
  /// even when the pane itself is hidden (disabled, or a terminal without
  /// image support). Draw sites keep their own `do_draw_cover_art` gate.
  #[cfg(feature = "art-decode")]
  pub fn needs_cover_art(&self, full_image_support: bool) -> bool {
    self.do_draw_cover_art(full_image_support) || self.behavior.cover_art_theme
  }
}

/// Canonical valid column ids per table. This is the single source of truth
/// shared by config validation (here) and the rendering registry
/// (`tui::ui::columns`). Adding a column id means adding it here *and* to the
/// registry; the round-trip test guards the two staying in sync.
pub fn valid_column_ids(table: &str) -> &'static [&'static str] {
  match table {
    "songs" | "album_tracks" | "recently_played" => &[
      "liked", "index", "title", "artist", "album", "length", "year",
    ],
    "albums" => &["title", "artist", "date", "liked"],
    "podcasts" => &["title", "publisher"],
    "episodes" => &["played", "date", "title", "duration"],
    _ => &[],
  }
}

/// Validate a single table's column specs: unknown id, duplicate id, empty
/// list, or both widths set are hard errors. An empty/absent list yields an
/// empty `Vec` (== built-in default columns at render time).
fn resolve_table_specs(
  table: &'static str,
  specs: Option<Vec<ColumnSpec>>,
) -> Result<Vec<ColumnSpec>> {
  let Some(specs) = specs else {
    return Ok(Vec::new());
  };
  let valid = valid_column_ids(table);
  let mut seen: Vec<String> = Vec::new();
  let mut out = Vec::with_capacity(specs.len());
  for spec in specs {
    if spec.id.trim().is_empty() {
      return Err(anyhow!(
        "tables.{table}: column with empty id (valid ids: {})",
        valid.join(", ")
      ));
    }
    let id = spec.id.trim().to_string();
    if !valid.contains(&id.as_str()) {
      return Err(anyhow!(
        "tables.{table}: unknown column id '{id}' (valid: {})",
        valid.join(", ")
      ));
    }
    if seen.iter().any(|s| s == &id) {
      return Err(anyhow!("tables.{table}: duplicate column id '{id}'"));
    }
    if spec.width_percent.is_some() && spec.width.is_some() {
      return Err(anyhow!(
        "tables.{table}: column '{id}' sets both width_percent and width — pick one"
      ));
    }
    if let Some(pct) = spec.width_percent {
      if !(0.0..=100.0).contains(&pct) {
        return Err(anyhow!(
          "tables.{table}: column '{id}' width_percent {pct} out of range 0..=100"
        ));
      }
      if pct == 0.0 {
        return Err(anyhow!(
          "tables.{table}: column '{id}' has width_percent 0 (it would be invisible) — remove the column instead"
        ));
      }
    }
    if spec.width == Some(0) {
      return Err(anyhow!(
        "tables.{table}: column '{id}' has width 0 (it would be invisible) — remove the column instead"
      ));
    }
    seen.push(id.clone());
    out.push(ColumnSpec {
      id,
      header: spec
        .header
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty()),
      width_percent: spec.width_percent,
      width: spec.width,
    });
  }
  if out.is_empty() {
    return Err(anyhow!(
      "tables.{table}: column list must not be empty (omit the key to use defaults)"
    ));
  }
  let percent_sum: f32 = out.iter().filter_map(|c| c.width_percent).sum();
  if percent_sum > 100.0 {
    return Err(anyhow!(
      "tables.{table}: width_percent values sum to {percent_sum} (must be <= 100) — trailing columns would be clipped"
    ));
  }
  Ok(out)
}

#[cfg(test)]
mod tests {
  #[test]
  fn config_directory_failures_include_the_path_and_preserve_a_blocking_file() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-directory");
    std::fs::write(&blocker, "keep").unwrap();
    for path in [blocker.clone(), blocker.join("config").join("spotatui")] {
      let error = super::config_paths_in(path.clone()).err().unwrap();
      assert!(
        error.to_string().contains(&path.display().to_string()),
        "{error}"
      );
      assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "keep");
    }
  }

  #[cfg(unix)]
  #[test]
  fn creating_config_paths_restricts_only_the_app_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("config");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();

    super::config_paths_in(parent.join("spotatui")).unwrap();

    assert_eq!(
      std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
      0o755
    );
    assert_eq!(
      std::fs::metadata(parent.join("spotatui"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777,
      0o700
    );
  }

  #[test]
  fn config_paths_create_missing_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let app_config_dir = dir.path().join("missing/parents/config/spotatui");
    assert!(!app_config_dir.parent().unwrap().exists());

    let paths = super::config_paths_in(app_config_dir.clone()).unwrap();

    assert_eq!(
      paths.config_file_path,
      app_config_dir.join(super::FILE_NAME)
    );
    assert!(app_config_dir.is_dir());
  }

  #[test]
  fn update_delay_rejects_overflow_without_panicking() {
    for (suffix, multiplier) in [("d", 86400), ("h", 3600), ("m", 60)] {
      let max = u64::MAX / multiplier;
      assert_eq!(
        super::parse_update_delay_secs(&format!("{max}{suffix}")),
        Ok(max * multiplier)
      );
      let error = super::parse_update_delay_secs(&format!("{}{suffix}", max + 1))
        .expect_err("overflow must be rejected");
      assert!(error.contains("too large"), "{error}");
    }
    assert_eq!(
      super::parse_update_delay_secs(&u64::MAX.to_string()),
      Ok(u64::MAX)
    );
    assert_eq!(
      super::parse_update_delay_secs(&format!("{}s", u64::MAX)),
      Ok(u64::MAX)
    );
    let too_many_digits = (u128::from(u64::MAX) + 1).to_string();
    assert!(super::parse_update_delay_secs(&too_many_digits).is_err());
    assert!(super::parse_update_delay_secs(&format!("{too_many_digits}d")).is_err());
  }

  #[test]
  fn an_overflowing_configured_update_delay_returns_a_load_error() {
    let behavior: super::BehaviorConfigString =
      serde_yaml::from_str(&format!("auto_update_delay: '{}d'", u64::MAX)).unwrap();
    let error = super::UserConfig::new()
      .load_behaviorconfig(behavior)
      .unwrap_err();
    assert!(error.to_string().contains("Invalid auto-update delay"));
    assert!(error.to_string().contains("too large"));
  }

  #[test]
  fn the_playlist_pin_key_is_free_by_default_and_round_trips_config() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;
    let dir = tempfile::tempdir().unwrap();
    let mut config = UserConfig::new();
    assert_eq!(config.keys.pin_playlist, Key::Char('t'));
    assert_eq!(
      config
        .named_action_keys()
        .iter()
        .filter(|key| **key == Key::Char('t'))
        .count(),
      1
    );
    config.path_to_config = Some(super::UserConfigPaths {
      config_file_path: dir.path().join("config.yml"),
    });
    config
      .load_keybindings(KeyBindingsString {
        pin_playlist: Some("u".into()),
        ..Default::default()
      })
      .unwrap();
    assert_eq!(config.keys.pin_playlist, Key::Char('u'));
    config.save_config().unwrap();
    let saved: serde_yaml::Value =
      serde_yaml::from_str(&std::fs::read_to_string(dir.path().join("config.yml")).unwrap())
        .unwrap();
    assert_eq!(saved["keybindings"]["pin_playlist"].as_str(), Some("u"));
  }

  #[test]
  fn minimal_visualizer_defaults_to_false_and_round_trips_config() {
    use super::{UserConfig, UserConfigPaths, UserConfigString};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");

    let mut config = UserConfig::new();

    assert!(!config.behavior.minimal_visualizer);

    config
      .load_behaviorconfig(serde_yaml::from_str("{}").unwrap())
      .unwrap();

    assert!(!config.behavior.minimal_visualizer);

    config.path_to_config = Some(UserConfigPaths {
      config_file_path: path.clone(),
    });

    for enabled in [true, false] {
      config
        .load_behaviorconfig(
          serde_yaml::from_str(&format!("minimal_visualizer: {enabled}")).unwrap(),
        )
        .unwrap();

      assert_eq!(config.behavior.minimal_visualizer, enabled);

      config.save_config().unwrap();

      let saved: UserConfigString =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

      assert_eq!(saved.behavior.unwrap().minimal_visualizer, Some(enabled),);
    }
  }

  #[test]
  fn removed_visualizer_styles_deserialize_as_cava() {
    use super::VisualizerStyle;
    // Configs written before the Equalizer style was removed (or before it
    // was renamed from Classic) must keep loading, rolling over to Cava.
    for old_name in ["Equalizer", "Classic", "Cava"] {
      let style: VisualizerStyle = serde_yaml::from_str(old_name).unwrap();
      assert_eq!(style, VisualizerStyle::Cava, "{old_name}");
    }
    let style: VisualizerStyle = serde_yaml::from_str("BarGraph").unwrap();
    assert_eq!(style, VisualizerStyle::BarGraph);
  }

  #[test]
  fn config_string_round_trips_through_parse_key() {
    use super::{key_to_config_string, parse_key};
    use crate::core::input::Key;

    for key in [
      Key::Char(' '),
      Key::Char('a'),
      Key::Ctrl('d'),
      Key::Alt('x'),
      Key::Tab,
      Key::Home,
      Key::End,
      Key::Ins,
      Key::F0,
      Key::F5,
      Key::F12,
      Key::PageUp,
      Key::Delete,
      Key::Esc,
    ] {
      assert_eq!(parse_key(key_to_config_string(&key)).unwrap(), key);
    }
  }

  #[test]
  fn test_parse_key() {
    use super::parse_key;
    use crate::core::input::Key;
    assert_eq!(parse_key(String::from("j")).unwrap(), Key::Char('j'));
    assert_eq!(parse_key(String::from("J")).unwrap(), Key::Char('J'));
    assert_eq!(parse_key(String::from("ctrl-j")).unwrap(), Key::Ctrl('j'));
    assert_eq!(parse_key(String::from("ctrl-J")).unwrap(), Key::Ctrl('J'));
    assert_eq!(parse_key(String::from("-")).unwrap(), Key::Char('-'));
    assert_eq!(parse_key(String::from("esc")).unwrap(), Key::Esc);
    assert_eq!(parse_key(String::from("del")).unwrap(), Key::Delete);
    // Test new keys
    assert_eq!(parse_key(String::from("enter")).unwrap(), Key::Enter);
    assert_eq!(parse_key(String::from("tab")).unwrap(), Key::Tab);
    assert_eq!(parse_key(String::from("home")).unwrap(), Key::Home);
    assert_eq!(parse_key(String::from("end")).unwrap(), Key::End);
    assert_eq!(parse_key(String::from("ins")).unwrap(), Key::Ins);
    assert_eq!(parse_key(String::from("insert")).unwrap(), Key::Ins);
    assert_eq!(parse_key(String::from("f0")).unwrap(), Key::F0);
    assert_eq!(parse_key(String::from("f1")).unwrap(), Key::F1);
    assert_eq!(parse_key(String::from("f2")).unwrap(), Key::F2);
    assert_eq!(parse_key(String::from("f3")).unwrap(), Key::F3);
    assert_eq!(parse_key(String::from("f4")).unwrap(), Key::F4);
    assert_eq!(parse_key(String::from("f5")).unwrap(), Key::F5);
    assert_eq!(parse_key(String::from("f6")).unwrap(), Key::F6);
    assert_eq!(parse_key(String::from("f7")).unwrap(), Key::F7);
    assert_eq!(parse_key(String::from("f8")).unwrap(), Key::F8);
    assert_eq!(parse_key(String::from("f9")).unwrap(), Key::F9);
    assert_eq!(parse_key(String::from("f10")).unwrap(), Key::F10);
    assert_eq!(parse_key(String::from("f11")).unwrap(), Key::F11);
    assert_eq!(parse_key(String::from("f12")).unwrap(), Key::F12);
  }

  #[test]
  fn a_single_non_ascii_character_parses_as_a_char_binding() {
    use super::parse_key;
    use crate::core::input::Key;

    for key in ['ö', 'Ö', 'é', 'ß'] {
      assert_eq!(parse_key(key.to_string()).unwrap(), Key::Char(key));
    }
    assert_eq!(parse_key(String::from("ctrl-ö")).unwrap(), Key::Ctrl('ö'));
    assert!(parse_key(String::from("öö")).is_err());
  }

  #[test]
  fn malformed_modifier_bindings_error_instead_of_panicking() {
    use super::parse_key;
    // "ctrl"/"alt" without a key (with or without the dash) used to index or
    // panic out of bounds during config load, aborting before the UI started;
    // multi-character suffixes were silently truncated to their first char.
    for bad in ["ctrl", "ctrl-", "ctrl-ab", "alt", "alt-", "alt-ab"] {
      let err = parse_key(bad.to_string()).unwrap_err();
      assert!(
        err.to_string().contains(bad),
        "error for {bad:?} must name the binding: {err}"
      );
    }
    assert!(parse_key(String::new()).is_err());
  }

  #[test]
  fn a_dash_after_a_modifier_parses_as_the_key() {
    use super::parse_key;
    use crate::core::input::Key;

    assert_eq!(parse_key(String::from("ctrl--")).unwrap(), Key::Ctrl('-'));
    assert_eq!(parse_key(String::from("alt--")).unwrap(), Key::Alt('-'));
    assert_eq!(parse_key(String::from("-")).unwrap(), Key::Char('-'));
    for bad in [
      "ctrl-a-b", "ctrl---", "alt--a", "f1-a-b", "f1--", "f1-a", "left--",
    ] {
      let err = parse_key(bad.to_string()).unwrap_err();
      assert!(
        err.to_string().contains(bad),
        "error for {bad:?} must name the binding: {err}"
      );
    }
  }

  #[test]
  fn alt_arrows_parse_and_write_back_the_same_string() {
    use super::{key_to_config_string, parse_key};
    use crate::core::input::{Arrow, Key};

    for (text, key) in [
      ("alt-left", Key::AltArrow(Arrow::Left)),
      ("alt-shift-up", Key::AltShiftArrow(Arrow::Up)),
    ] {
      assert_eq!(parse_key(text.to_string()).unwrap(), key);
      assert_eq!(key_to_config_string(&key), text);
    }
  }

  #[test]
  fn a_malformed_keybinding_keeps_the_default_and_still_loads() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    let mut config = UserConfig::new();
    let default_back = config.keys.back;
    let bindings = KeyBindingsString {
      back: Some("ctrl-".to_string()),
      move_up: Some("w".to_string()),
      ..KeyBindingsString::default()
    };
    // The bad binding is warned about and skipped; the load succeeds and the
    // valid binding in the same section still applies.
    config.load_keybindings(bindings).unwrap();
    assert_eq!(config.keys.back, default_back);
    assert_eq!(config.keys.move_up, Key::Char('w'));
  }

  #[test]
  fn a_malformed_theme_color_keeps_the_default_and_still_loads() {
    use super::{UserConfig, UserTheme};
    use crate::core::theme::Color;

    let mut config = UserConfig::new();
    let theme: UserTheme =
      serde_yaml::from_str("preset: Custom\ntext: '300, 0, 0'\nactive: '1, 2, 3'\n")
        .expect("UserTheme must deserialize");

    let result = config.load_theme(theme);

    assert!(result.is_ok());
    assert_eq!(config.theme.text, UserConfig::new().theme.text);
    assert_eq!(config.theme.active, Color::Rgb(1, 2, 3))
  }

  #[test]
  fn an_unknown_theme_color_name_keeps_the_default_and_still_loads() {
    use super::{UserConfig, UserTheme};
    use crate::core::theme::Color;

    let mut config = UserConfig::new();
    let theme: UserTheme =
      serde_yaml::from_str("preset: Custom\ntext: purple\nactive: '1, 2, 3'\n")
        .expect("UserTheme must deserialize");

    let result = config.load_theme(theme);

    assert!(result.is_ok());
    assert_eq!(config.theme.text, UserConfig::new().theme.text);
    assert_eq!(config.theme.active, Color::Rgb(1, 2, 3))
  }

  #[test]
  #[cfg(feature = "cover-art")]
  fn a_malformed_cover_art_dither_color_keeps_the_default_and_still_loads() {
    use super::{UserConfig, UserTheme};

    let mut config = UserConfig::new();
    let theme: UserTheme =
      serde_yaml::from_str("preset: Custom\ncover_art_dither_color: '300, 0, 0'\n")
        .expect("UserTheme must deserialize");

    let result = config.load_theme(theme);

    assert!(result.is_ok());
    assert_eq!(config.cover_art_dither_color, None)
  }

  #[test]
  fn banner_gradient_defaults_off_for_terminal_preset_unless_explicit() {
    use super::{ThemePreset, UserConfig};

    let mut config = UserConfig::new();

    // No explicit config value: the preset decides
    config.current_preset = ThemePreset::Terminal;
    config.resolve_banner_gradient(None);
    assert!(!config.behavior.banner_gradient);

    config.current_preset = ThemePreset::Default;
    config.resolve_banner_gradient(None);
    assert!(config.behavior.banner_gradient);

    // An explicit value always wins over the preset default
    config.current_preset = ThemePreset::Terminal;
    config.resolve_banner_gradient(Some(true));
    assert!(config.behavior.banner_gradient);
  }

  /// Golden round-trip over a real-shaped `config.yml` fixture: the theme
  /// parser is hand-rolled (not serde-derived on `Color`), so moving it to
  /// `core/theme.rs` must keep the on-disk format byte-identical. Every value
  /// string in the fixture has to come back out of the real save path
  /// unchanged, and re-loading the saved file has to yield the same colors.
  #[test]
  fn theme_config_round_trips_byte_identically_through_save() {
    use super::{
      color_to_string, parse_theme_item, ThemePreset, UserConfig, UserConfigPaths,
      UserConfigString, UserTheme,
    };
    use crate::core::theme::Color;

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/theme_roundtrip.yml");
    let raw = std::fs::read_to_string(path).expect("theme fixture must exist");
    let fixture: UserConfigString =
      serde_yaml::from_str(&raw).expect("theme fixture must deserialize");
    let fixture_theme = fixture.theme.expect("fixture must carry a theme section");

    let mut config = UserConfig::new();
    config
      .load_theme(fixture_theme.clone())
      .expect("fixture theme must load");
    assert_eq!(config.current_preset, ThemePreset::Custom);

    // Spot-check the parse: named colors and both "r, g, b" triples.
    assert_eq!(config.theme.active, Color::Reset);
    assert_eq!(config.theme.banner, Color::Black);
    assert_eq!(config.theme.playbar_text, Color::Gray);
    assert_eq!(config.theme.header, Color::Rgb(23, 43, 45));
    assert_eq!(config.theme.highlighted_lyrics, Color::Rgb(255, 145, 205));

    // Save through the real path and compare the theme section field by
    // field: every string must be byte-identical to the fixture's.
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: config_path.clone(),
    });
    config.save_config().unwrap();
    let saved_raw = std::fs::read_to_string(&config_path).unwrap();
    let saved: UserConfigString = serde_yaml::from_str(&saved_raw).unwrap();
    let saved_theme = saved.theme.expect("save_config must write the theme");
    let fields = |t: &UserTheme| {
      [
        t.preset.clone(),
        t.active.clone(),
        t.banner.clone(),
        t.error_border.clone(),
        t.error_text.clone(),
        t.hint.clone(),
        t.hovered.clone(),
        t.inactive.clone(),
        t.playbar_background.clone(),
        t.playbar_progress.clone(),
        t.playbar_progress_text.clone(),
        t.playbar_text.clone(),
        t.selected.clone(),
        t.text.clone(),
        t.background.clone(),
        t.header.clone(),
        t.highlighted_lyrics.clone(),
      ]
    };
    assert_eq!(fields(&saved_theme), fields(&fixture_theme));

    // Re-loading the saved file yields the same active theme.
    let mut reloaded = UserConfig::new();
    reloaded.load_theme(saved_theme).unwrap();
    assert_eq!(reloaded.theme, config.theme);

    // The three named colors the 16 fixture fields could not carry, plus the
    // fallback for `Indexed`, which has no on-disk representation today.
    for color in [Color::LightBlue, Color::LightMagenta, Color::LightCyan] {
      assert_eq!(parse_theme_item(&color_to_string(color)).unwrap(), color);
    }
    assert_eq!(color_to_string(Color::Indexed(42)), "Reset");
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn dither_behavior_loads_clamps_and_round_trips() {
    use super::{BehaviorConfigString, UserConfig, UserConfigPaths, UserConfigString};
    let mut config = UserConfig::new();
    assert!(!config.behavior.cover_art_dither);
    assert_eq!(config.behavior.cover_art_dither_algorithm, "stucki");
    assert_eq!(config.behavior.cover_art_dither_pixel_scale, 1);
    assert_eq!(
      super::normalize_cover_art_dither_algorithm("bayer8x8"),
      "bayer8x8"
    );
    assert_eq!(
      super::normalize_cover_art_dither_algorithm("unknown"),
      "stucki"
    );
    let explicit_bayer: BehaviorConfigString =
      serde_yaml::from_str("cover_art_dither_algorithm: bayer8x8").unwrap();
    config.load_behaviorconfig(explicit_bayer).unwrap();
    assert_eq!(config.behavior.cover_art_dither_algorithm, "bayer8x8");
    let behavior: BehaviorConfigString = serde_yaml::from_str(
      "cover_art_dither: true\ncover_art_dither_algorithm: stucki\ncover_art_dither_pixel_scale: 4\n",
    ).unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert!(config.behavior.cover_art_dither);
    assert_eq!(config.behavior.cover_art_dither_algorithm, "stucki");
    assert_eq!(config.behavior.cover_art_dither_pixel_scale, 3);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: path.clone(),
    });
    config.behavior.cover_art_dither_pixel_scale = 4;
    config.save_config().unwrap();
    let saved: UserConfigString =
      serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let behavior = saved.behavior.unwrap();
    assert_eq!(behavior.cover_art_dither, Some(true));
    assert_eq!(
      behavior.cover_art_dither_algorithm.as_deref(),
      Some("stucki")
    );
    assert_eq!(behavior.cover_art_dither_pixel_scale, Some(3));
    let low: BehaviorConfigString =
      serde_yaml::from_str("cover_art_dither_pixel_scale: -3").unwrap();
    config.load_behaviorconfig(low).unwrap();
    assert_eq!(config.behavior.cover_art_dither_pixel_scale, 1);
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn dithering_does_not_bypass_terminal_cover_art_requirement() {
    use super::UserConfig;
    let mut config = UserConfig::new();
    config.behavior.cover_art_dither = true;
    assert!(!config.do_draw_cover_art(false));
    config.behavior.draw_cover_art_forced = true;
    assert!(config.do_draw_cover_art(false));
    config.behavior.draw_cover_art = false;
    assert!(!config.do_draw_cover_art(false));
  }

  #[cfg(feature = "cover-art")]
  #[test]
  fn dither_color_is_independent_of_theme_preset_and_auto_clears_it() {
    use super::{ThemePreset, UserConfig, UserTheme};
    use crate::core::theme::Color;
    let mut config = UserConfig::new();
    let theme: UserTheme =
      serde_yaml::from_str("preset: Nord\ncover_art_dither_color: '12, 34, 56'\n").unwrap();
    config.load_theme(theme).unwrap();
    assert_eq!(config.current_preset, ThemePreset::Nord);
    assert_eq!(config.cover_art_dither_color, Some(Color::Rgb(12, 34, 56)));
    let theme: UserTheme =
      serde_yaml::from_str("preset: Gruvbox Light\ncover_art_dither_color: auto\n").unwrap();
    config.load_theme(theme).unwrap();
    assert_eq!(config.current_preset, ThemePreset::GruvboxLight);
    assert_eq!(config.cover_art_dither_color, None);
  }

  #[test]
  fn test_reserved_key() {
    use super::check_reserved_keys;
    use crate::core::input::Key;

    assert!(
      check_reserved_keys(Key::Enter).is_err(),
      "Enter key should be reserved"
    );
  }

  #[test]
  fn a_reserved_key_error_names_the_key_as_config_yml_spells_it() {
    use super::check_reserved_keys;
    use crate::core::input::Key;

    assert_eq!(
      check_reserved_keys(Key::Char('H')).unwrap_err().to_string(),
      "The key H is reserved and cannot be remapped"
    );
    assert_eq!(
      check_reserved_keys(Key::Left).unwrap_err().to_string(),
      "The key left is reserved and cannot be remapped"
    );
  }

  #[test]
  fn test_startup_behavior_deserialization() {
    use super::{BehaviorConfigString, StartupBehavior};

    let config: BehaviorConfigString = serde_yaml::from_str("startup_behavior: pause").unwrap();
    assert_eq!(config.startup_behavior, Some(StartupBehavior::Pause));

    let config: BehaviorConfigString = serde_yaml::from_str("startup_behavior: play").unwrap();
    assert_eq!(config.startup_behavior, Some(StartupBehavior::Play));

    let config: BehaviorConfigString = serde_yaml::from_str("startup_behavior: continue").unwrap();
    assert_eq!(config.startup_behavior, Some(StartupBehavior::Continue));

    // Missing field defaults to None (not overriding the config default)
    let config: BehaviorConfigString = serde_yaml::from_str("{}").unwrap();
    assert_eq!(config.startup_behavior, None);
  }

  #[test]
  fn soloist_settings_parse_in_every_build() {
    use super::{BehaviorConfigString, PlaybackEngine, SoloistQuality};

    let config: BehaviorConfigString = serde_yaml::from_str(
      "playback_engine: soloist\nsoloist_path: C:/soloist.exe\nsoloist_audio_quality: very_high",
    )
    .unwrap();
    assert_eq!(config.playback_engine, Some(PlaybackEngine::Soloist));
    assert_eq!(config.soloist_path.as_deref(), Some("C:/soloist.exe"));
    assert_eq!(config.soloist_audio_quality, Some(SoloistQuality::VeryHigh));
  }

  #[test]
  fn tick_rates_load_defaults_explicit_values_and_legacy_defaults() {
    use super::{
      BehaviorConfigString, UserConfig, DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
      DEFAULT_TICK_RATE_MILLISECONDS,
    };

    for (yaml, expected_tick_rate, expected_animation_tick_rate) in [
      (
        "",
        DEFAULT_TICK_RATE_MILLISECONDS,
        DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
      ),
      (
        "tick_rate_milliseconds: 500\nanimation_tick_rate_milliseconds: 20",
        500,
        20,
      ),
      (
        "tick_rate_milliseconds: 100",
        100,
        DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
      ),
      (
        "tick_rate_milliseconds: 16",
        DEFAULT_TICK_RATE_MILLISECONDS,
        DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
      ),
      (
        "tick_rate_milliseconds: 16\nanimation_tick_rate_milliseconds: 16",
        DEFAULT_TICK_RATE_MILLISECONDS,
        DEFAULT_ANIMATION_TICK_RATE_MILLISECONDS,
      ),
    ] {
      let behavior: BehaviorConfigString = serde_yaml::from_str(yaml).unwrap();
      let mut config = UserConfig::new();
      config.load_behaviorconfig(behavior).unwrap();

      assert_eq!(config.behavior.tick_rate_milliseconds, expected_tick_rate);
      assert_eq!(
        config.behavior.animation_tick_rate_milliseconds,
        expected_animation_tick_rate
      );
    }
  }

  #[test]
  fn zero_tick_rates_are_rejected() {
    use super::{BehaviorConfigString, UserConfig};

    for yaml in [
      "tick_rate_milliseconds: 0",
      "animation_tick_rate_milliseconds: 0",
    ] {
      let behavior: BehaviorConfigString = serde_yaml::from_str(yaml).unwrap();
      let mut config = UserConfig::new();

      assert!(config.load_behaviorconfig(behavior).is_err());
    }
  }

  #[test]
  fn parse_update_delay_secs_accepts_supported_units() {
    use super::parse_update_delay_secs;

    assert_eq!(parse_update_delay_secs("0"), Ok(0));
    assert_eq!(parse_update_delay_secs(""), Ok(0));
    assert_eq!(parse_update_delay_secs("7d"), Ok(7 * 86400));
    assert_eq!(parse_update_delay_secs("2h"), Ok(2 * 3600));
    assert_eq!(parse_update_delay_secs("10m"), Ok(10 * 60));
    assert_eq!(parse_update_delay_secs("30s"), Ok(30));
    assert_eq!(parse_update_delay_secs("120"), Ok(120));
    assert!(parse_update_delay_secs("bogus").is_err());
  }

  #[test]
  fn invalid_auto_update_delay_is_rejected() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("auto_update_delay: bogus").unwrap();
    let mut config = UserConfig::new();

    assert!(config.load_behaviorconfig(behavior).is_err());
  }

  #[test]
  fn audio_cache_limit_accepts_byte_counts_and_binary_units() {
    use super::parse_audio_cache_limit;

    for (value, expected) in [
      ("1G", 1_073_741_824),
      ("512M", 536_870_912),
      ("10K", 10_240),
      ("1048576", 1_048_576),
      ("1g", 1_073_741_824),
      ("512m", 536_870_912),
      ("10k", 10_240),
      (" 1G ", 1_073_741_824),
      ("18446744073709551615", u64::MAX),
    ] {
      assert_eq!(
        parse_audio_cache_limit(value),
        Ok(Some(expected)),
        "{value}"
      );
    }
  }

  #[test]
  fn audio_cache_limit_treats_empty_and_zero_as_unlimited() {
    use super::parse_audio_cache_limit;

    for value in ["", "  ", "0", "0K", "0M", "0G", "0k", "0m", "0g"] {
      assert_eq!(parse_audio_cache_limit(value), Ok(None), "{value:?}");
    }
  }

  #[test]
  fn audio_cache_limit_rejects_invalid_sizes_and_overflow() {
    use super::parse_audio_cache_limit;

    for value in [
      "abc",
      "1.5G",
      "-1",
      "+1",
      "1T",
      "G",
      "1 G",
      "18446744073709551616",
      "18446744073709551615G",
    ] {
      assert!(parse_audio_cache_limit(value).is_err(), "{value}");
    }
  }

  #[test]
  fn audio_cache_limit_loads_and_round_trips() {
    use super::{BehaviorConfigString, UserConfig, UserConfigPaths, UserConfigString};

    let mut config = UserConfig::new();
    assert!(config.behavior.streaming_audio_cache_limit.is_empty());
    let behavior: BehaviorConfigString =
      serde_yaml::from_str("streaming_audio_cache: true\nstreaming_audio_cache_limit: 1G\n")
        .unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert!(config.behavior.streaming_audio_cache);
    assert_eq!(config.behavior.streaming_audio_cache_limit, "1G");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: path.clone(),
    });
    config.save_config().unwrap();
    let saved: UserConfigString =
      serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
      saved
        .behavior
        .unwrap()
        .streaming_audio_cache_limit
        .as_deref(),
      Some("1G")
    );

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("streaming_audio_cache_limit: ' 512M '\n").unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.streaming_audio_cache_limit, "512M");
  }

  #[test]
  fn invalid_audio_cache_limit_warns_and_falls_back_to_unlimited() {
    use super::{BehaviorConfigString, UserConfig};

    let mut config = UserConfig::new();
    let behavior: BehaviorConfigString =
      serde_yaml::from_str("streaming_audio_cache_limit: 1G").unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.streaming_audio_cache_limit, "1G");

    for cache_enabled in [false, true] {
      for invalid in ["abc", "18446744073709551616"] {
        let behavior: BehaviorConfigString = serde_yaml::from_str(&format!(
          "streaming_audio_cache: {cache_enabled}\nstreaming_audio_cache_limit: {invalid}\n"
        ))
        .unwrap();
        config.load_behaviorconfig(behavior).unwrap();
        assert!(config.behavior.streaming_audio_cache_limit.is_empty());

        // Reloading a valid value afterwards stores it again.
        let behavior: BehaviorConfigString =
          serde_yaml::from_str("streaming_audio_cache_limit: 512M").unwrap();
        config.load_behaviorconfig(behavior).unwrap();
        assert_eq!(config.behavior.streaming_audio_cache_limit, "512M");

        let behavior: BehaviorConfigString = serde_yaml::from_str(&format!(
          "streaming_audio_cache: {cache_enabled}\nstreaming_audio_cache_limit: {invalid}\n"
        ))
        .unwrap();
        config.load_behaviorconfig(behavior).unwrap();
        assert!(config.behavior.streaming_audio_cache_limit.is_empty());
        assert_eq!(config.behavior.streaming_audio_cache, cache_enabled);
      }
    }
  }

  #[cfg(feature = "art-decode")]
  #[test]
  fn missing_playbar_cover_art_size_keeps_default() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("{}").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();

    assert_eq!(config.behavior.playbar_cover_art_size_percent, 100);
  }

  #[cfg(feature = "art-decode")]
  #[test]
  fn playbar_cover_art_size_loads_from_yaml() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("playbar_cover_art_size_percent: 150").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();

    assert_eq!(config.behavior.playbar_cover_art_size_percent, 150);
  }

  #[cfg(feature = "art-decode")]
  #[test]
  fn playbar_cover_art_size_clamps_out_of_range_values() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("playbar_cover_art_size_percent: 10").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.playbar_cover_art_size_percent, 25);

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("playbar_cover_art_size_percent: 250").unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.playbar_cover_art_size_percent, 200);
  }

  /// A config written by a build *with* the DJ features must still load in a
  /// build without them, and vice versa.
  ///
  /// This is a real cross-build hazard, not a hypothetical: a user can save from
  /// the Settings screen on an `ai-dj` build and then run a slim release binary.
  /// `BehaviorConfigString` has no `deny_unknown_fields`, so serde ignores keys it
  /// does not know — this test is what keeps that true if the derive ever changes.
  #[test]
  fn unknown_behavior_keys_are_ignored_rather_than_fatal() {
    use super::{BehaviorConfigString, UserConfig};

    // Every DJ/MCP key, as an `ai-dj` + `mcp-server` build would write them,
    // alongside a key that no build has ever had.
    let yaml = "
mcp_enabled: true
dj_backend: openai_compat
dj_agent_command:
  - claude
  - -p
dj_agent_prompt_via: stdin
dj_agent_timeout_secs: 120
dj_agent_model: haiku
dj_model: some-model
dj_base_url: http://localhost:11434/v1
dj_api_key: secret
dj_max_tokens: 16384
dj_batch_size: 7
dj_history_period: 7d
dj_configured: true
a_key_from_the_future: 42
volume_increment: 5
";
    let parsed: BehaviorConfigString =
      serde_yaml::from_str(yaml).expect("unknown keys must not fail the parse");
    // The key every build does understand still came through.
    assert_eq!(parsed.volume_increment, Some(5));

    // And the merge accepts it without erroring.
    let mut config = UserConfig::new();
    config
      .load_behaviorconfig(parsed)
      .expect("loading must not fail");
    assert_eq!(config.behavior.volume_increment, 5);
  }

  /// The DJ keys a build *does* understand survive a save/load round trip.
  #[cfg(feature = "ai-dj")]
  #[test]
  fn dj_behavior_keys_round_trip_through_yaml() {
    use super::{BehaviorConfigString, UserConfig};

    let mut config = UserConfig::new();
    config.behavior.dj_backend = "openai_compat".to_string();
    config.behavior.dj_batch_size = 7;
    config.behavior.dj_history_period = "7d".to_string();
    config.behavior.dj_agent_command = vec!["codex".to_string()];
    config.behavior.dj_agent_prompt_via = Some("arg".to_string());
    config.behavior.dj_agent_model = Some("haiku".to_string());
    config.behavior.dj_agent_timeout_secs = 240;
    config.behavior.dj_model = Some("some-model".to_string());
    config.behavior.dj_base_url = Some("http://localhost:1234/v1".to_string());
    config.behavior.dj_api_key = Some("sk-not-a-real-key".to_string());
    config.behavior.dj_max_tokens = 16_384;
    config.behavior.dj_avoid_library = true;
    config.behavior.dj_configured = Some(true);

    // Mirrors what `save_config` writes, then reads it back. Every persisted DJ
    // key belongs here: one left out is one a persistence regression keeps green.
    let written = serde_yaml::to_string(&BehaviorConfigString {
      dj_backend: Some(config.behavior.dj_backend.clone()),
      dj_batch_size: Some(config.behavior.dj_batch_size),
      dj_history_period: Some(config.behavior.dj_history_period.clone()),
      dj_agent_command: Some(config.behavior.dj_agent_command.clone()),
      dj_agent_prompt_via: config.behavior.dj_agent_prompt_via.clone(),
      dj_agent_model: config.behavior.dj_agent_model.clone(),
      dj_agent_timeout_secs: Some(config.behavior.dj_agent_timeout_secs),
      dj_model: config.behavior.dj_model.clone(),
      dj_base_url: config.behavior.dj_base_url.clone(),
      dj_api_key: config.behavior.dj_api_key.clone(),
      dj_max_tokens: Some(config.behavior.dj_max_tokens),
      dj_avoid_library: Some(config.behavior.dj_avoid_library),
      dj_configured: config.behavior.dj_configured,
      ..Default::default()
    })
    .unwrap();

    let mut reloaded = UserConfig::new();
    reloaded
      .load_behaviorconfig(serde_yaml::from_str(&written).unwrap())
      .unwrap();
    assert_eq!(reloaded.behavior.dj_backend, "openai_compat");
    assert_eq!(reloaded.behavior.dj_batch_size, 7);
    assert_eq!(reloaded.behavior.dj_history_period, "7d");
    assert_eq!(reloaded.behavior.dj_agent_command, vec!["codex"]);
    assert_eq!(
      reloaded.behavior.dj_agent_prompt_via.as_deref(),
      Some("arg")
    );
    assert_eq!(reloaded.behavior.dj_agent_model.as_deref(), Some("haiku"));
    assert_eq!(reloaded.behavior.dj_agent_timeout_secs, 240);
    assert_eq!(reloaded.behavior.dj_model.as_deref(), Some("some-model"));
    assert_eq!(
      reloaded.behavior.dj_base_url.as_deref(),
      Some("http://localhost:1234/v1")
    );
    assert_eq!(
      reloaded.behavior.dj_api_key.as_deref(),
      Some("sk-not-a-real-key")
    );
    assert_eq!(reloaded.behavior.dj_max_tokens, 16_384);
    assert!(reloaded.behavior.dj_avoid_library);
    assert_eq!(reloaded.behavior.dj_configured, Some(true));
  }

  /// argv[0] is the program to exec, so a blank one is no command at all.
  #[cfg(feature = "ai-dj")]
  #[test]
  fn a_dj_agent_command_without_a_program_keeps_the_default() {
    let default = super::default_dj_agent_command();

    let config = loaded("dj_agent_command:\n  - '   '\n  - -p");
    assert_eq!(
      config.behavior.dj_agent_command, default,
      "a blank argv[0] reaches spawn as a confusing ENOENT"
    );

    // A blank *later* argument is the user's business, so it still loads.
    let config = loaded("dj_agent_command:\n  - claude\n  - ''");
    assert_eq!(config.behavior.dj_agent_command, vec!["claude", ""]);
  }

  /// The reopen binding is really registered, not just declared.
  ///
  /// Several sites have to agree for a binding to work and a miss in any of them
  /// fails silently. This covers the three that are reachable without a config file
  /// on disk: the shipped default, the rebind path, and the named-action list that
  /// stops a plugin shadowing it.
  #[cfg(feature = "ai-dj")]
  #[test]
  fn the_dj_model_picker_binding_round_trips_and_is_reserved() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    assert_eq!(config.keys.dj_pick_model, Key::Ctrl('g'));

    config
      .load_keybindings(KeyBindingsString {
        dj_pick_model: Some("ctrl-x".to_string()),
        ..Default::default()
      })
      .unwrap();
    assert_eq!(config.keys.dj_pick_model, Key::Ctrl('x'));

    // Named actions are off limits to Lua `plugin_commands`, or a plugin silently
    // steals the binding.
    let mut entries = HashMap::new();
    entries.insert("steal_it".to_string(), "ctrl-x".to_string());
    config.load_plugin_commands(entries);
    assert!(config.plugin_command_keys.is_empty());
  }

  /// The exact YAML an existing install carries: every `dj_*` key present, every
  /// one of them written by an automatic `save_config` rather than typed.
  #[cfg(feature = "ai-dj")]
  fn machine_written_dj_defaults() -> &'static str {
    "
dj_backend: agent_cli
dj_agent_command:
  - claude
  - -p
dj_agent_prompt_via: stdin
dj_agent_timeout_secs: 90
dj_max_tokens: 8192
dj_batch_size: 6
dj_history_period: 30d
dj_avoid_library: false
dj_model: null
dj_base_url: null
dj_api_key: null
"
  }

  #[cfg(feature = "ai-dj")]
  fn loaded(yaml: &str) -> super::UserConfig {
    use super::{BehaviorConfigString, UserConfig};
    let mut config = UserConfig::new();
    config
      .load_behaviorconfig(serde_yaml::from_str::<BehaviorConfigString>(yaml).unwrap())
      .unwrap();
    config
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn a_fresh_config_is_not_treated_as_a_configured_dj() {
    use super::UserConfig;
    assert!(!UserConfig::new().behavior.dj_is_configured());
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn an_install_carrying_only_machine_written_dj_defaults_is_still_asked_once() {
    // The test that keeps the predicate from silently excluding everybody: every
    // key below is present on disk today, so presence can never be the signal.
    // `dj_agent_prompt_via: stdin` in particular is the trap.
    let config = loaded(machine_written_dj_defaults());
    assert!(
      !config.behavior.dj_is_configured(),
      "a config written entirely by save_config has not chosen anything"
    );
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn the_completion_marker_makes_a_default_config_count_as_configured() {
    let yaml = format!("{}dj_configured: true\n", machine_written_dj_defaults());
    assert!(loaded(&yaml).behavior.dj_is_configured());
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn a_hand_edited_dj_backend_counts_as_configured_without_the_marker() {
    assert!(loaded("dj_backend: anthropic").behavior.dj_is_configured());
    assert!(loaded("dj_agent_command:\n  - agy")
      .behavior
      .dj_is_configured());
    assert!(loaded("dj_agent_model: haiku").behavior.dj_is_configured());
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn a_configured_api_key_counts_as_configured_without_the_marker() {
    assert!(loaded("dj_api_key: sk-whatever")
      .behavior
      .dj_is_configured());
    assert!(loaded("dj_base_url: http://localhost:11434/v1")
      .behavior
      .dj_is_configured());
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn tuning_the_dj_is_not_choosing_an_ai() {
    // Batch size and the history window are knobs, not a backend choice, so a user
    // who touched them is still owed the question.
    let config = loaded(
      "dj_batch_size: 3\ndj_history_period: 7d\ndj_avoid_library: true\ndj_max_tokens: 16384",
    );
    assert!(!config.behavior.dj_is_configured());
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn the_configured_marker_stays_null_until_something_sets_it() {
    use super::{UserConfig, UserConfigPaths, UserConfigString};

    // Through the real save path, because that is where the hazard is: `save_config`
    // runs from volume changes and shutdown, and if it wrote `false` it would answer
    // the picker's question on the user's behalf and pin the answer forever.
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let mut config = UserConfig::new();
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: config_path.clone(),
    });

    config.save_config().unwrap();
    let on_disk = |path: &std::path::Path| -> super::BehaviorConfigString {
      let raw = std::fs::read_to_string(path).unwrap();
      serde_yaml::from_str::<UserConfigString>(&raw)
        .unwrap()
        .behavior
        .unwrap()
    };
    let saved = on_disk(&config_path);
    assert_eq!(
      saved.dj_configured, None,
      "an automatic save answers nothing"
    );
    assert_eq!(
      saved.dj_agent_prompt_via, None,
      "and leaves the delivery mode for the preset to decide"
    );

    config.behavior.dj_configured = Some(true);
    config.save_config().unwrap();
    assert_eq!(on_disk(&config_path).dj_configured, Some(true));
  }

  #[test]
  fn a_save_keeps_alt_arrow_bindings() {
    use super::{UserConfig, UserConfigPaths, UserConfigString};
    use crate::core::input::{Arrow, Key};

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let mut config = UserConfig::new();
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: config_path.clone(),
    });
    config.keys.focus_pane_left = Key::AltArrow(Arrow::Left);
    config.keys.move_pane_left = Key::AltShiftArrow(Arrow::Left);

    config.save_config().unwrap();
    let raw = std::fs::read_to_string(&config_path).unwrap();
    let keys = serde_yaml::from_str::<UserConfigString>(&raw)
      .unwrap()
      .keybindings
      .unwrap();
    assert_eq!(keys.focus_pane_left.as_deref(), Some("alt-left"));
    assert_eq!(keys.move_pane_left.as_deref(), Some("alt-shift-left"));
  }

  #[test]
  fn a_save_keeps_the_settings_of_features_this_build_lacks() {
    use super::{UserConfig, UserConfigPaths};

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    std::fs::write(
      &config_path,
      "behavior:\n  future_setting: 7\n  volume_percent: 40\nkeybindings:\n  future_key: ctrl-q\n",
    )
    .unwrap();
    let mut config = UserConfig::new();
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: config_path.clone(),
    });

    config.save_config().unwrap();

    let saved: serde_yaml::Value =
      serde_yaml::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved["behavior"]["future_setting"], 7);
    assert_eq!(saved["keybindings"]["future_key"], "ctrl-q");
    assert!(
      saved["behavior"].get("volume_percent").is_none(),
      "a field this build has and left unset is not brought back"
    );
    assert!(super::field_names::<super::BehaviorConfigString>().contains(&"seek_milliseconds"));
  }

  #[cfg(feature = "ai-dj")]
  #[test]
  fn an_invalid_dj_agent_prompt_via_keeps_the_previous_value() {
    let config = loaded("dj_agent_prompt_via: carrier pigeon");
    assert_eq!(
      config.behavior.dj_agent_prompt_via, None,
      "unset stays unset, so the preset still decides"
    );

    let config = loaded("dj_agent_prompt_via: argv");
    assert_eq!(
      config.behavior.dj_agent_prompt_via.as_deref(),
      Some("arg"),
      "the canonical form is stored, not what the user typed"
    );
  }

  #[test]
  fn plugin_commands_valid_entry_lands_in_plugin_command_keys() {
    use super::UserConfig;
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    let mut entries = HashMap::new();
    // Ctrl+K rather than Ctrl+G: with `ai-dj` built in, Ctrl+G is `dj_pick_model`
    // and `load_plugin_commands` correctly refuses to shadow a named action, so the
    // old fixture would only have passed in the slim build.
    entries.insert("toggle_lyrics".to_string(), "ctrl-k".to_string());
    config.load_plugin_commands(entries);
    assert_eq!(
      config.plugin_command_keys.get(&Key::Ctrl('k')),
      Some(&"toggle_lyrics".to_string())
    );
  }

  #[test]
  fn plugin_commands_reserved_key_is_skipped() {
    use super::UserConfig;
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    let mut entries = HashMap::new();
    // Enter is a reserved key
    entries.insert("submit_action".to_string(), "enter".to_string());
    config.load_plugin_commands(entries);
    assert!(!config.plugin_command_keys.contains_key(&Key::Enter));
  }

  #[test]
  fn plugin_commands_named_action_collision_is_skipped() {
    use super::UserConfig;
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    // 'q' is the default 'back' key
    let mut entries = HashMap::new();
    entries.insert("my_cmd".to_string(), "q".to_string());
    config.load_plugin_commands(entries);
    assert!(!config.plugin_command_keys.contains_key(&Key::Char('q')));
  }

  #[test]
  fn plugin_commands_remove_from_queue_collision_is_skipped() {
    use super::UserConfig;
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    // 'x' is the default 'remove_from_queue' key; it was missing from the
    // named-action collision list, so a plugin could shadow it silently.
    let mut entries = HashMap::new();
    entries.insert("my_cmd".to_string(), "x".to_string());
    config.load_plugin_commands(entries);
    assert!(!config.plugin_command_keys.contains_key(&Key::Char('x')));
  }

  #[test]
  fn plugin_commands_cannot_shadow_the_default_or_rebound_playlist_pin_key() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;
    use std::collections::HashMap;

    for (pin_key, free_key) in [('t', 'u'), ('u', 't')] {
      let mut config = UserConfig::new();
      config
        .load_keybindings(KeyBindingsString {
          pin_playlist: Some(pin_key.to_string()),
          ..Default::default()
        })
        .unwrap();
      config.load_plugin_commands(HashMap::from([
        ("pin_collision".to_string(), pin_key.to_string()),
        ("free_command".to_string(), free_key.to_string()),
      ]));

      assert!(!config.plugin_command_keys.contains_key(&Key::Char(pin_key)));
      assert_eq!(
        config.plugin_command_keys.get(&Key::Char(free_key)),
        Some(&"free_command".to_string())
      );
    }
  }

  #[test]
  fn loading_a_navigation_key_on_t_preserves_the_configured_binding() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        move_up: Some("t".into()),
        ..Default::default()
      })
      .unwrap();

    assert_eq!(config.keys.move_up, Key::Char('t'));
    assert_eq!(config.keys.pin_playlist, Key::Char('t'));
  }

  #[test]
  fn an_existing_f8_help_binding_keeps_f8_when_reconnect_is_defaulted() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    // A pre-upgrade config: help on F8, no reconnect_native_streaming key,
    // and F9 taken too. The defaulted reconnect key yields to F10 instead
    // of shadowing help.
    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        help: Some("f8".into()),
        audio_analysis: Some("f9".into()),
        ..Default::default()
      })
      .unwrap();

    assert_eq!(config.keys.help, Key::F8);
    assert_eq!(config.keys.reconnect_native_streaming, Key::F10);
  }

  #[test]
  fn an_explicit_f8_reconnect_binding_is_not_moved_for_an_existing_f8_binding() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        help: Some("f8".into()),
        reconnect_native_streaming: Some("f8".into()),
        ..Default::default()
      })
      .unwrap();

    assert_eq!(config.keys.help, Key::F8);
    assert_eq!(config.keys.reconnect_native_streaming, Key::F8);
  }

  #[test]
  fn a_rejected_reconnect_binding_keeps_the_default_conflict_behavior() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        help: Some("f8".into()),
        reconnect_native_streaming: Some("ctrl-".into()),
        ..Default::default()
      })
      .unwrap();

    assert_eq!(config.keys.help, Key::F8);
    assert_eq!(config.keys.reconnect_native_streaming, Key::F9);
  }

  #[test]
  fn a_defaulted_reconnect_key_is_disabled_when_no_function_key_is_free() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        help: Some("f8".into()),
        audio_analysis: Some("f9".into()),
        lyrics_view: Some("f10".into()),
        miniplayer_view: Some("f11".into()),
        cover_art_view: Some("f12".into()),
        add_item_to_queue: Some("f7".into()),
        show_queue: Some("f6".into()),
        remove_from_queue: Some("f5".into()),
        open_settings: Some("f4".into()),
        save_settings: Some("f3".into()),
        listening_party: Some("f2".into()),
        like_track: Some("f1".into()),
        ..Default::default()
      })
      .unwrap();

    assert_eq!(config.keys.help, Key::F8);
    assert_eq!(config.keys.reconnect_native_streaming, Key::Unknown);
  }

  #[test]
  fn a_plugin_command_on_f8_moves_the_defaulted_reconnect_key() {
    use super::UserConfig;
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    config.load_plugin_commands(HashMap::from([("my_cmd".to_string(), "f8".to_string())]));

    assert_eq!(
      config.plugin_command_keys.get(&Key::F8),
      Some(&"my_cmd".to_string())
    );
    assert_eq!(config.keys.reconnect_native_streaming, Key::F9);
  }

  #[test]
  fn a_plugin_command_on_f8_cannot_move_an_explicit_reconnect_key() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        reconnect_native_streaming: Some("f8".into()),
        ..Default::default()
      })
      .unwrap();
    config.load_plugin_commands(HashMap::from([("my_cmd".to_string(), "f8".to_string())]));

    assert!(config.plugin_command_keys.is_empty());
    assert_eq!(config.keys.reconnect_native_streaming, Key::F8);
  }

  #[test]
  fn a_plugin_command_on_f8_is_kept_when_no_function_key_is_free() {
    use super::{KeyBindingsString, UserConfig};
    use crate::core::input::Key;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    config
      .load_keybindings(KeyBindingsString {
        audio_analysis: Some("f9".into()),
        lyrics_view: Some("f10".into()),
        miniplayer_view: Some("f11".into()),
        cover_art_view: Some("f12".into()),
        add_item_to_queue: Some("f7".into()),
        show_queue: Some("f6".into()),
        remove_from_queue: Some("f5".into()),
        open_settings: Some("f4".into()),
        save_settings: Some("f3".into()),
        listening_party: Some("f2".into()),
        like_track: Some("f1".into()),
        ..Default::default()
      })
      .unwrap();
    config.load_plugin_commands(HashMap::from([("my_cmd".to_string(), "f8".to_string())]));

    assert_eq!(
      config.plugin_command_keys.get(&Key::F8),
      Some(&"my_cmd".to_string())
    );
    assert_eq!(config.keys.reconnect_native_streaming, Key::Unknown);
  }

  #[test]
  fn the_artwork_background_loads_from_the_file_with_a_capped_intensity() {
    use super::{ArtworkBackground, UserConfig};

    let mut config = UserConfig::new();
    assert_eq!(
      config.behavior.artwork_background,
      ArtworkBackground::Ambient
    );
    config
      .load_behaviorconfig(
        serde_yaml::from_str(
          "artwork_background: static\nartwork_background_intensity: 250\nartwork_background_audio: true",
        )
        .unwrap(),
      )
      .unwrap();
    assert_eq!(
      config.behavior.artwork_background,
      ArtworkBackground::Static
    );
    assert_eq!(config.behavior.artwork_background_intensity, 100);
    assert!(config.behavior.artwork_background_audio);
  }

  #[test]
  fn plugin_commands_invalid_key_string_is_skipped() {
    use super::UserConfig;
    use std::collections::HashMap;

    let mut config = UserConfig::new();
    let mut entries = HashMap::new();
    entries.insert("my_cmd".to_string(), "not-a-real-key".to_string());
    config.load_plugin_commands(entries);
    assert!(config.plugin_command_keys.is_empty());
  }

  #[test]
  fn sync_token_loads_as_user_config_and_trims_blank_to_none() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("sync_token: ' token '\n").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.sync_token, Some("token".to_string()));

    let behavior: BehaviorConfigString = serde_yaml::from_str("sync_token: '   '\n").unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.sync_token, None);
  }

  #[test]
  fn mobile_look_loads_a_known_look_and_keeps_glass_for_another() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("mobile_look: terminal\n").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.mobile_look, "terminal");

    let behavior: BehaviorConfigString = serde_yaml::from_str("mobile_look: paper\n").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.mobile_look, "glass");
  }

  #[test]
  fn a_phone_starts_with_the_amber_preset_and_a_desktop_with_the_default() {
    use super::{default_preset, ThemePreset};

    assert_eq!(default_preset(true), ThemePreset::Amber);
    assert_eq!(default_preset(false), ThemePreset::Default);
  }

  #[test]
  fn discord_rpc_client_id_trims_and_treats_blank_as_unset() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("discord_rpc_client_id: ' 123 '\n").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(
      config.behavior.discord_rpc_client_id,
      Some("123".to_string())
    );

    let behavior: BehaviorConfigString =
      serde_yaml::from_str("discord_rpc_client_id: ' '\n").unwrap();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.discord_rpc_client_id, None);
  }

  #[test]
  fn volume_percent_loads_as_configured_runtime_default() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("volume_percent: 150\n").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.volume_percent, Some(100));

    let behavior: BehaviorConfigString = serde_yaml::from_str("{}").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.volume_percent, None);
  }

  #[test]
  fn pane_sizes_load_as_configured_runtime_defaults() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str(
      r#"
sidebar_width_percent: 120
playbar_height_rows: 9
library_height_percent: 101
"#,
    )
    .unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.sidebar_width_percent, Some(100));
    assert_eq!(config.behavior.playbar_height_rows, Some(9));
    assert_eq!(config.behavior.library_height_percent, Some(100));

    let behavior: BehaviorConfigString = serde_yaml::from_str("{}").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.sidebar_width_percent, None);
    assert_eq!(config.behavior.playbar_height_rows, None);
    assert_eq!(config.behavior.library_height_percent, None);
  }

  #[test]
  fn radio_stations_load_as_user_config() {
    use super::{BehaviorConfigString, UserConfig};
    use crate::core::state::RadioStationConfig;

    let behavior: BehaviorConfigString = serde_yaml::from_str(
      r#"
radio_stations:
  - name: " Groove Salad "
    url: " https://ice1.somafm.com/groovesalad-128-mp3 "
  - name: Duplicate
    url: https://ice1.somafm.com/groovesalad-128-mp3
  - name: ""
    url: https://blank-name.example/dropped
"#,
    )
    .unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(
      config.behavior.radio_stations,
      vec![RadioStationConfig {
        name: "Groove Salad".to_string(),
        url: "https://ice1.somafm.com/groovesalad-128-mp3".to_string(),
      }]
    );
  }

  #[test]
  fn active_source_unknown_string_falls_back_to_spotify() {
    use crate::core::source::Source;

    // Unknown/garbage strings must not panic and fall back to Spotify
    assert_eq!(Source::from_config_str("Tidal"), Source::Spotify);
    assert_eq!(Source::from_config_str(""), Source::Spotify);
    assert_eq!(Source::from_config_str("local"), Source::Spotify); // case-sensitive
  }

  #[test]
  fn active_source_to_config_str_matches_from_config_str() {
    use crate::core::source::Source;

    // Round-trip: to_config_str → from_config_str must be identity for both variants
    assert_eq!(
      Source::from_config_str(Source::Spotify.to_config_str()),
      Source::Spotify
    );
    assert_eq!(
      Source::from_config_str(Source::Local.to_config_str()),
      Source::Local
    );
  }

  #[test]
  fn example_config_loads_without_falling_back() {
    use super::{UserConfig, UserConfigString};

    // The shipped example must always be valid: it deserializes, and every
    // section applies as written instead of degrading to defaults.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/config.example.yml");
    let raw = std::fs::read_to_string(path).expect("example config must exist");
    let yml: UserConfigString =
      serde_yaml::from_str(&raw).expect("example config must deserialize");

    let mut config = UserConfig::new();
    if let Some(behavior) = yml.behavior {
      config
        .load_behaviorconfig(behavior)
        .expect("example behavior section must load");
    }
    if let Some(format) = yml.format {
      config.load_formatconfig(format);
    }
    if let Some(tables) = yml.tables {
      config.load_tablesconfig(tables);
    }

    // Spot-check that the documented values were applied, not defaulted away.
    assert_eq!(config.behavior.startup_route, "home");
    assert_eq!(config.behavior.playing_icon, "▶");
    // Every documented table resolves to its example columns (an empty Vec
    // would mean that table's spec was rejected and fell back to defaults).
    assert_eq!(config.tables.songs.len(), 5);
    assert_eq!(config.tables.album_tracks.len(), 5);
    assert_eq!(config.tables.albums.len(), 3);
    assert_eq!(config.tables.podcasts.len(), 2);
    assert_eq!(config.tables.episodes.len(), 4);
    assert_eq!(config.tables.recently_played.len(), 4);
    assert_eq!(
      config.tables.songs[2].header.as_deref(),
      Some("Band"),
      "header override from the example must survive resolution"
    );
  }

  #[test]
  fn structural_behavior_errors_degrade_to_defaults_instead_of_failing_load() {
    use super::{BehaviorConfigString, UserConfig};

    // A two-column playing icon, an empty gauge icon, an invalid sort field,
    // and an unknown playbar label key must all warn-and-fallback: the app
    // must stay launchable on a config typo.
    let yaml = r#"
playing_icon: "WW"
gauge_filled_icon: ""
default_sort_saved_albums: "dtae_added"
playbar_control_labels:
  bogus_key: "x"
  play_pause: "PLAY"
"#;
    let behavior: BehaviorConfigString = serde_yaml::from_str(yaml).unwrap();
    let mut config = UserConfig::new();
    let defaults = UserConfig::new();

    config.load_behaviorconfig(behavior).unwrap();

    assert_eq!(config.behavior.playing_icon, defaults.behavior.playing_icon);
    assert_eq!(
      config.behavior.gauge_filled_icon,
      defaults.behavior.gauge_filled_icon
    );
    assert_eq!(
      config.behavior.default_sort_saved_albums,
      defaults.behavior.default_sort_saved_albums
    );
    // The unknown key is skipped, the valid one is kept.
    assert_eq!(
      config.behavior.playbar_control_labels.get("play_pause"),
      Some(&"PLAY".to_string())
    );
    assert!(!config
      .behavior
      .playbar_control_labels
      .contains_key("bogus_key"));
  }

  #[test]
  fn playing_icon_is_width_validated_like_other_fixed_cell_icons() {
    use super::{BehaviorConfigString, UserConfig};

    let behavior: BehaviorConfigString = serde_yaml::from_str("playing_icon: \"»\"").unwrap();
    let mut config = UserConfig::new();
    config.load_behaviorconfig(behavior).unwrap();
    assert_eq!(config.behavior.playing_icon, "»");
  }

  #[test]
  fn invalid_format_template_falls_back_to_default() {
    use super::{FormatConfig, FormatConfigString, UserConfig};

    let mut config = UserConfig::new();
    config.load_formatconfig(FormatConfigString {
      window_title: Some("{bogus}".to_string()),
      playbar_status: Some("{unbalanced".to_string()),
      ..Default::default()
    });

    let defaults = FormatConfig::default();
    assert_eq!(config.format.window_title, defaults.window_title);
    assert_eq!(config.format.playbar_status, defaults.playbar_status);
  }

  #[test]
  fn invalid_table_columns_fall_back_to_default_columns() {
    use super::{ColumnSpec, TablesConfigString, UserConfig};

    let mut config = UserConfig::new();
    config.load_tablesconfig(TablesConfigString {
      songs: Some(vec![ColumnSpec {
        id: "bogus".to_string(),
        ..Default::default()
      }]),
      albums: Some(vec![ColumnSpec {
        id: "title".to_string(),
        ..Default::default()
      }]),
      ..Default::default()
    });

    // The bad table degrades to defaults (empty == built-in columns); the
    // valid table is kept.
    assert!(config.tables.songs.is_empty());
    assert_eq!(config.tables.albums.len(), 1);
  }

  #[test]
  fn column_spec_missing_id_is_recoverable_not_a_parse_error() {
    use super::{TablesConfigString, UserConfig};

    // Missing `id` must not fail YAML deserialization of the whole config;
    // it degrades that table to defaults during resolution.
    let tables: TablesConfigString = serde_yaml::from_str("songs:\n  - { width_percent: 40 }\n")
      .expect("missing id must not fail deserialization");
    let mut config = UserConfig::new();
    config.load_tablesconfig(tables);
    assert!(config.tables.songs.is_empty());
  }

  #[test]
  fn table_specs_reject_zero_and_oversubscribed_widths() {
    use super::{resolve_table_specs, ColumnSpec};

    let col = |id: &str, pct: Option<f32>, width: Option<u16>| ColumnSpec {
      id: id.to_string(),
      header: None,
      width_percent: pct,
      width,
    };

    assert!(resolve_table_specs("songs", Some(vec![col("title", Some(0.0), None)])).is_err());
    assert!(resolve_table_specs("songs", Some(vec![col("title", None, Some(0))])).is_err());
    assert!(resolve_table_specs(
      "songs",
      Some(vec![
        col("title", Some(70.0), None),
        col("artist", Some(70.0), None)
      ])
    )
    .is_err());
    // A valid subset still resolves.
    assert!(resolve_table_specs(
      "songs",
      Some(vec![
        col("title", Some(60.0), None),
        col("artist", Some(40.0), None)
      ])
    )
    .is_ok());
  }
}

#[cfg(test)]
mod language_tests {
  use super::*;
  use crate::core::i18n::Language;

  #[test]
  fn language_defaults_to_auto_and_each_choice_round_trips_through_the_config_file() {
    assert_eq!(UserConfig::new().behavior.language, Language::Auto);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    for language in [
      Language::Auto,
      Language::En,
      Language::ZhHans,
      Language::ZhHant,
    ] {
      let mut config = UserConfig::new();
      config.path_to_config = Some(UserConfigPaths {
        config_file_path: path.clone(),
      });
      config
        .load_behaviorconfig(
          serde_yaml::from_str(&format!("language: {}", language.as_str())).unwrap(),
        )
        .unwrap();
      config.save_config().unwrap();
      let saved: UserConfigString =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
      assert_eq!(saved.behavior.unwrap().language, Some(language));
    }
  }

  #[test]
  fn language_aliases_are_accepted_and_unknown_values_fall_back_to_auto() {
    for (value, expected) in [
      ("zh-CN", Language::ZhHans),
      ("zh_CN", Language::ZhHans),
      ("zh", Language::ZhHans),
      ("ZH-HANS", Language::ZhHans),
      ("zh_TW", Language::ZhHant),
      ("fr", Language::Auto),
      ("42", Language::Auto),
      ("false", Language::Auto),
    ] {
      let config: BehaviorConfigString =
        serde_yaml::from_str(&format!("language: {value}")).unwrap();
      assert_eq!(config.language, Some(expected), "{value}");
    }
  }

  #[cfg(feature = "youtube-video")]
  #[test]
  fn the_video_view_binding_round_trips_and_is_reserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    let mut config = UserConfig::new();
    config.path_to_config = Some(UserConfigPaths {
      config_file_path: path.clone(),
    });
    assert_eq!(config.keys.video_view, Key::Char('Y'));
    assert!(config.named_action_keys().contains(&Key::Char('Y')));

    config
      .load_keybindings(KeyBindingsString {
        video_view: Some("ctrl-y".into()),
        ..Default::default()
      })
      .unwrap();
    assert_eq!(config.keys.video_view, Key::Ctrl('y'));
    assert!(config.named_action_keys().contains(&Key::Ctrl('y')));

    config.save_config().unwrap();
    let saved: UserConfigString =
      serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
      saved.keybindings.unwrap().video_view.as_deref(),
      Some("ctrl-y")
    );
  }
}
