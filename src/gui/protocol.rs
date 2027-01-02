//! The JSON the server and the page exchange over the socket. A page ignores
//! older revisions. Only Liked Songs and its marks send live additions alone.
//! Connecting or falling behind always sends full snapshots.

pub(crate) mod mobile_home;

use crate::core::action::Action;
use crate::core::app::{
  AnnouncementLevel, App, BrowseCategory, BrowsePage, DiscoverShelf, DisplayDomain,
  DisplayRevisions, PlaybackOwner, SessionPlay, YouTubeMusicAccount,
};
use crate::core::first_run::compiled_in_sources;
use crate::core::gui_layout::GuiLayout;
use crate::core::i18n::{Language, Strings};
use crate::core::input::{Arrow, Key};
use crate::core::playlist_sync::Unmatched;
use crate::core::plugin_api::{
  device_list, recently_played_snapshot, route_name, AlbumInfo, ArtistInfo, DeviceInfo,
  EpisodeInfo, PlaybackState, PlaylistInfo, QueueItemSnapshot, QueueSnapshot, ShowInfo, TrackInfo,
};
use crate::core::sort::{pinned_first, present_pins};
use crate::core::source::Source;
use crate::core::theme::{resolve, Color, Palette, Theme, ThemeField, ThemePreset};
use crate::core::update::{UpdateAsk, UpdateStatus};
use crate::core::user_config::{KeyBindings, IS_PHONE};
use crate::core::visualizer_look::VisualizerLook;
use crate::gui::covers::CoverLinks;
use crate::gui::onboarding::{OnboardingReply, OnboardingView};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ServerMessage {
  Hello {
    payload: HelloPayload,
  },
  /// The first-launch questions; sent on connect and on every change until boot is done.
  Onboarding {
    payload: OnboardingView,
  },
  /// The playback position in ms, or `null` while the tick loop is stale.
  Tick {
    payload: Option<u64>,
  },
  /// A frame of the player bar's visualizer, sent only to a page that asked for them.
  Visualizer {
    payload: VisualizerFrame,
  },
  /// A frame of the visualizer screen, sent only to a page that shows it.
  VisualizerScreen {
    payload: ScreenFrame,
  },
  /// The Home page's lines under the banner, sent on connect and on every change.
  Welcome {
    payload: WelcomePayload,
  },
  /// The changelog of the running binary, sent only to a page that asked.
  Changelog {
    payload: &'static str,
  },
  Playback {
    rev: u64,
    payload: PlaybackPayload,
  },
  Queue {
    rev: u64,
    payload: Box<QueuePayload>,
  },
  /// The listening party this app hosts or follows.
  Party {
    rev: u64,
    payload: PartyPayload,
  },
  Status {
    rev: u64,
    payload: StatusPayload,
  },
  /// The browse scope; never the playing source.
  Source {
    rev: u64,
    payload: SourcePayload,
  },
  /// The sidebar lists of every source.
  Library {
    rev: u64,
    payload: Box<SourcePlaylists>,
  },
  /// Liked Songs, on its own channel: the page cache grows page by page.
  Liked {
    rev: u64,
    payload: Box<LikedSongs>,
  },
  /// Field name to RGB; `null` is `Reset`, the page's own default.
  Theme {
    rev: u64,
    payload: BTreeMap<String, Option<[u8; 3]>>,
  },
  Devices {
    rev: u64,
    payload: Vec<DeviceInfo>,
  },
  /// The last search's hits, from whichever source ran it.
  Search {
    rev: u64,
    payload: Box<SearchPayload>,
  },
  Route {
    rev: u64,
    payload: String,
  },
  /// The listening stats of the selected period, from local history.
  Stats {
    rev: u64,
    payload: Box<StatsPayload>,
  },
  /// The lyrics of the playing track, fetched on every track change.
  Lyrics {
    rev: u64,
    payload: Box<LyricsPayload>,
  },
  /// The album the app last fetched for its album page.
  Album {
    rev: u64,
    payload: Box<AlbumPayload>,
  },
  /// The plays finished since this process started, oldest first.
  Session {
    rev: u64,
    payload: Vec<SessionPlay>,
  },
  /// The shelves of Spotify's Made For You page.
  Discover {
    rev: u64,
    payload: Box<DiscoverPayload>,
  },
  /// Spotify's "Browse all" tiles and the browse page opened from one.
  Browse {
    rev: u64,
    payload: Box<BrowsePayload>,
  },
  /// The playlist-sync links and the run state.
  PlaylistSync {
    rev: u64,
    payload: Box<PlaylistSyncPayload>,
  },
  /// The rows of the shared track table: an opened playlist, folder or listing.
  TrackTable {
    rev: u64,
    payload: Box<TrackTablePayload>,
  },
  /// The artist the app last fetched for its artist page.
  Artist {
    rev: u64,
    payload: Box<ArtistPayload>,
  },
  /// Spotify's recently played tracks, most recent first.
  RecentlyPlayed {
    rev: u64,
    payload: RecentlyPlayedPayload,
  },
  /// The liked track ids among the rows the page can show: the track
  /// table, the album, the artist's top tracks, recently played and Liked Songs.
  /// When since is present, the payload holds only additions to that revision.
  LikedMarks {
    rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(all(test, feature = "gui"), ts(optional))]
    since: Option<u64>,
    payload: Vec<String>,
  },
  /// The settings rows the page offers, in display order.
  Settings {
    rev: u64,
    payload: SettingsPayload,
  },
  /// The desktop shell's updater; `null` without one.
  Update {
    rev: u64,
    payload: Option<UpdateStatus>,
  },
  /// The podcast show the app last fetched for its show page.
  Show {
    rev: u64,
    payload: Box<ShowPayload>,
  },
  /// The spotatui announcement to show in a modal, and the ones already seen.
  Announcement {
    rev: u64,
    payload: AnnouncementsPayload,
  },
  /// The window layout: panes, floating panes and bar edges, with the pane keys.
  PaneLayout {
    rev: u64,
    payload: PaneLayoutPayload,
  },
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PaneLayoutPayload {
  layout: GuiLayout,
  keys: PaneKeys,
}

/// The pane keys from `config.yml`; `null` for a key the page cannot match.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PaneKeys {
  detach: Option<PaneChord>,
  close: Option<PaneChord>,
  focus_left: Option<PaneChord>,
  focus_down: Option<PaneChord>,
  focus_up: Option<PaneChord>,
  focus_right: Option<PaneChord>,
  reset: Option<PaneChord>,
}

/// A key as the browser's `KeyboardEvent.code` names it, with its modifiers.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PaneChord {
  code: String,
  alt: bool,
  ctrl: bool,
  shift: bool,
}

fn chord(key: Key) -> Option<PaneChord> {
  let arrow = |arrow: Arrow, alt: bool, shift: bool| PaneChord {
    code: format!("Arrow{arrow:?}"),
    alt,
    ctrl: false,
    shift,
  };
  let (c, alt, ctrl) = match key {
    Key::Left => return Some(arrow(Arrow::Left, false, false)),
    Key::Right => return Some(arrow(Arrow::Right, false, false)),
    Key::Up => return Some(arrow(Arrow::Up, false, false)),
    Key::Down => return Some(arrow(Arrow::Down, false, false)),
    Key::AltArrow(direction) => return Some(arrow(direction, true, false)),
    Key::AltShiftArrow(direction) => return Some(arrow(direction, true, true)),
    Key::Char(c) => (c, false, false),
    Key::Alt(c) => (c, true, false),
    Key::Ctrl(c) => (c, false, true),
    _ => return None,
  };
  let code = match c {
    'a'..='z' | 'A'..='Z' => format!("Key{}", c.to_ascii_uppercase()),
    '0'..='9' => format!("Digit{c}"),
    _ => match c {
      '=' => "Equal",
      '-' => "Minus",
      '.' => "Period",
      ',' => "Comma",
      '/' => "Slash",
      ';' => "Semicolon",
      '\'' => "Quote",
      '[' => "BracketLeft",
      ']' => "BracketRight",
      '\\' => "Backslash",
      '`' => "Backquote",
      _ => return None,
    }
    .to_string(),
  };
  Some(PaneChord {
    code,
    alt,
    ctrl,
    shift: c.is_ascii_uppercase(),
  })
}

fn pane_keys(keys: &KeyBindings) -> PaneKeys {
  PaneKeys {
    detach: chord(keys.detach_pane),
    close: chord(keys.close_pane),
    focus_left: chord(keys.focus_pane_left),
    focus_down: chord(keys.focus_pane_down),
    focus_up: chord(keys.focus_pane_up),
    focus_right: chord(keys.focus_pane_right),
    reset: chord(keys.reset_panes),
  }
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SettingsPayload {
  rows: Vec<SettingRow>,
  language: Language,
  strings: Option<&'static Strings>,
  /// The player-bar visualizer's look from `visualizer.yml`.
  visualizer: VisualizerLook,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SettingRow {
  id: String,
  /// `interface`, `playback`, `streaming`, `integrations`, `library`, `sources` or `updates`.
  group: &'static str,
  name: String,
  description: String,
  value: SettingRowValue,
  /// The row's one button; pressing it sends `PressSettingButton`.
  button: Option<SettingRowButton>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SettingRowButton {
  label: String,
  /// Its work runs, so the button is off.
  busy: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SettingRowValue {
  Bool {
    value: bool,
  },
  Number {
    value: i64,
  },
  Text {
    value: String,
  },
  /// Set with a `Text` input that names one of `options`.
  Choice {
    value: String,
    options: Vec<String>,
    // Display labels in the same order; the page sends the raw option back.
    labels: Vec<String>,
  },
  /// A password, set with a `Text` input; the page never gets it back.
  Secret {
    set: bool,
  },
}

/// The Behavior rows the page offers: (id, group). Description overrides below
/// retain the wording specific to the desktop app.
/// The other rows only mean something in a terminal.
const GUI_SETTINGS: &[(&str, &str)] = &[
  ("behavior.seek_milliseconds", "playback"),
  ("behavior.volume_increment", "playback"),
  ("behavior.stop_after_current_track", "playback"),
  ("behavior.keepawake_enabled", "playback"),
  ("behavior.enable_media_keys", "playback"),
  ("behavior.mobile_look", "interface"),
  ("theme.preset", "interface"),
  ("behavior.language", "interface"),
  // Same gate as `gui::visualizer::AVAILABLE`.
  #[cfg(any(
    all(target_os = "linux", feature = "audio-viz"),
    all(target_os = "windows", feature = "audio-viz-cpal")
  ))]
  ("behavior.player_bar_visualizer", "interface"),
  ("behavior.artwork_background", "interface"),
  ("behavior.artwork_background_intensity", "interface"),
  // The same gate again: the movement follows the visualizer's frames.
  #[cfg(any(
    all(target_os = "linux", feature = "audio-viz"),
    all(target_os = "windows", feature = "audio-viz-cpal")
  ))]
  ("behavior.artwork_background_audio", "interface"),
  ("behavior.enable_streaming", "streaming"),
  ("behavior.streaming_device_name", "streaming"),
  ("behavior.streaming_bitrate", "streaming"),
  ("behavior.streaming_audio_cache", "streaming"),
  ("behavior.streaming_audio_cache_limit", "streaming"),
  ("behavior.streaming_autoplay", "streaming"),
  #[cfg(feature = "soloist")]
  ("behavior.playback_engine", "streaming"),
  #[cfg(feature = "soloist")]
  ("behavior.soloist_path", "streaming"),
  #[cfg(feature = "soloist")]
  ("behavior.soloist_api_key", "streaming"),
  #[cfg(feature = "soloist")]
  ("behavior.soloist_audio_quality", "streaming"),
  #[cfg(feature = "discord-rpc")]
  ("behavior.enable_discord_rpc", "integrations"),
  ("behavior.enable_global_song_count", "integrations"),
  ("behavior.enable_lyrics", "integrations"),
  ("behavior.enable_announcements", "integrations"),
  ("behavior.sync_token", "integrations"),
  ("behavior.default_sort_playlist_tracks", "library"),
  ("behavior.default_sort_saved_albums", "library"),
  ("behavior.default_sort_saved_artists", "library"),
  ("behavior.subsonic_url", "sources"),
  ("behavior.subsonic_username", "sources"),
  ("behavior.subsonic_password", "sources"),
  ("behavior.local_music_path", "sources"),
  ("behavior.ytdlp_path", "sources"),
  ("behavior.qobuz_quality", "sources"),
  ("behavior.ytmusic_history", "sources"),
  ("behavior.disable_auto_update", "updates"),
  ("behavior.auto_update_delay", "updates"),
];

/// Page rows that name a program to run; only `config.yml` or the terminal change them.
const PAGE_LOCKED_SETTINGS: &[&str] = &["behavior.ytdlp_path", "behavior.soloist_path"];

/// Applies an action from the page; a setting only when it is a page row and not a locked one.
pub(crate) fn apply_page_action(app: &mut App, action: Action) {
  if let Action::SetSetting { id, .. } = &action {
    if PAGE_LOCKED_SETTINGS.contains(&id.as_str()) {
      let message = app.strings().status.app.setting_locked_from_page;
      app.set_error_status_message(message, 8);
      return;
    }
    if !settings(app).iter().any(|row| row.id == *id) {
      log::warn!("GUI: refusing a write to {id}, which is not a page row");
      return;
    }
  }
  app.apply(action);
}

/// The page's rows a phone leaves out: keyboard steps, a desktop sleep lock, the player it always runs,
/// and the page's artwork background.
const PHONE_HIDDEN_SETTINGS: &[&str] = &[
  "behavior.artwork_background",
  "behavior.artwork_background_intensity",
  "behavior.artwork_background_audio",
  "behavior.seek_milliseconds",
  "behavior.volume_increment",
  "behavior.keepawake_enabled",
  "behavior.enable_streaming",
];

/// The page's rows only a phone offers: it has no terminal and no `config.yml` to edit.
const PHONE_ONLY_SETTINGS: &[&str] = &["behavior.sync_token"];

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct HelloPayload {
  version: &'static str,
  /// Present only on the connect that traded a launch code.
  token: Option<String>,
  revisions: DisplayRevisions,
  /// A desktop shell can shrink its window to the mini player.
  window: bool,
  language: Language,
  strings: &'static Strings,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PlaybackPayload {
  item: Option<NowPlaying>,
  // Last song shown only in the mobile mini-player while reconnecting.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  preview: Option<mobile_home::TrackPreview>,
  volume: u32,
  /// This phone makes the sound, so its own volume buttons are the control.
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional, as = "Option<bool>"))]
  phone_volume: bool,
  device: Option<String>,
  liked: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct NowPlaying {
  title: String,
  artists: Vec<String>,
  album: String,
  image_url: Option<String>,
  duration_ms: u32,
  uri: Option<String>,
  is_playing: bool,
  is_live: bool,
  shuffle: bool,
  repeat: String,
  /// The Spotify or YouTube Music play context (album, playlist or artist); `null` for a raw list, a queue slot or another source.
  context_uri: Option<String>,
  /// The play context's name for "Playing from": Spotify's own, else the library playlist, the album, Liked Songs or the context's artist; `null` when unknown or when `context_uri` is `null`.
  context_name: Option<String>,
  /// The delivered stream quality of Qobuz, YouTube Music or Soloist, such as `FLAC 24/96`; `null` for every other source.
  quality: Option<String>,
  /// The entry of a YouTube Music song, with the ids of its album and its artists.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  song: Option<TrackInfo>,
}

#[derive(Clone, Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct QueuePayload {
  spotify: QueueSnapshot,
  #[serde(serialize_with = "serialize_tracks")]
  native: Arc<Vec<TrackInfo>>,
  now: Option<TrackInfo>,
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  youtube_music: Option<Vec<TrackInfo>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct RecentlyPlayedPayload {
  tracks: Vec<TrackInfo>,
  /// The playlist, album or artist of the newest listen; `null` for a song that played on its own.
  last_context: Option<String>,
  /// The album of the newest listen, whatever its context and the user's sort of `tracks`.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  newest_album: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct StatusPayload {
  message: Option<String>,
  is_error: bool,
  api_error: Option<String>,
  /// The Soloist pairing guide to show in a modal.
  soloist_pairing: Option<SoloistPairingGuide>,
  /// The offer to set up Soloist to show in a modal.
  soloist_offer: Option<SoloistOffer>,
  /// The monthly or year recap that waits for an answer, to show in a modal.
  recap_prompt: Option<RecapPrompt>,
}

/// The page answers with `OpenRecap`, `DismissRecapPrompt` or `DisableRecapPrompt`.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct RecapPrompt {
  title: String,
  ready: String,
  listens: String,
  browser: &'static str,
  open: &'static str,
  later: &'static str,
  disable: &'static str,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SoloistOffer {
  title: &'static str,
  body: &'static str,
  steps: [&'static str; 3],
  set_up: &'static str,
  not_now: &'static str,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SoloistPairingGuide {
  title: &'static str,
  steps: Vec<String>,
  waiting: &'static str,
  close: &'static str,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SourcePayload {
  active: Source,
  /// The number of the shown YouTube Music library: another one after each sign-in,
  /// sign-out and channel change. Absent while the Spotify library shows.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  library_epoch: Option<u64>,
  /// The sources compiled into this build, in display order.
  compiled: Vec<Source>,
  spotify_connected: bool,
  youtube_music: YouTubeMusicAccount,
}

// These snapshots share rows with App. Serialize the rows themselves.
fn serialize_tracks<S: serde::Serializer>(
  tracks: &[TrackInfo],
  serializer: S,
) -> Result<S::Ok, S::Error> {
  tracks.serialize(serializer)
}

/// For an all-Spotify track list, PlayUris can send just the window the player keeps.
#[derive(Clone, Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PlaybackWindow {
  size: usize,
  history: usize,
}

fn playback_window(len: usize, all_spotify: bool) -> Option<PlaybackWindow> {
  use crate::infra::network::playback::{API_PLAYBACK_HISTORY, MAX_API_PLAYBACK_URIS};
  (all_spotify && len > MAX_API_PLAYBACK_URIS).then_some(PlaybackWindow {
    size: MAX_API_PLAYBACK_URIS,
    history: API_PLAYBACK_HISTORY,
  })
}

// Require one canonical URI per row. Filtering missing or malformed IDs, or
// routing to a different source, could change which rows the player receives.
fn spotify_tracks(tracks: &[TrackInfo]) -> bool {
  tracks.iter().all(|track| {
    track
      .uri
      .as_deref()
      .and_then(|uri| uri.strip_prefix("spotify:track:"))
      .is_some_and(|id| id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
  })
}

/// Liked Songs cached from the top with no gap; `LoadMore(SavedTracks)` fetches the next page.
/// A live append keeps `prefix_len` rows from the beginning of the previous list.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct LikedSongs {
  #[serde(serialize_with = "serialize_tracks")]
  tracks: Arc<Vec<TrackInfo>>,
  /// The library's total as the account reports it; 0 before the first page.
  total: u32,
  has_more: bool,
  /// False without a session for the shown library: the list cannot load.
  available: bool,
  /// False until the first page landed; an empty list before that is still loading.
  loaded: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  prefix_len: Option<usize>,
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  playback_window: Option<PlaybackWindow>,
}

/// The track table rows; `uri` names the playlist they belong to, and is `null` while it loads.
#[derive(Clone, Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct TrackTablePayload {
  uri: Option<String>,
  #[serde(serialize_with = "serialize_tracks")]
  tracks: Arc<Vec<TrackInfo>>,
  /// `LoadMore(PlaylistTracks)` fetches the next page.
  has_more: bool,
  /// Each row's position in its Spotify playlist, for `RemoveTrackFromPlaylist`; `null` for any other table.
  positions: Option<Vec<usize>>,
  /// The seed track id when the rows are that track's radio.
  radio: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  playback_window: Option<PlaybackWindow>,
}

/// A playlist folder of the Spotify rootlist, or a playlist inside one.
#[derive(Clone, Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum LibraryNode {
  Folder {
    name: String,
    uri: String,
    children: Vec<LibraryNode>,
  },
  Playlist {
    uri: String,
  },
}

/// Every source's sidebar list; the page shows the one for the active source.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SourcePlaylists {
  /// The playlists of the shown account: YouTube Music's while it is the source, else Spotify's.
  /// The pins, albums, artists, folders and `editable` below belong to the same account.
  spotify: Vec<PlaylistInfo>,
  /// Loaded playlist URIs, in local pin order.
  pinned: Vec<String>,
  local: Vec<PlaylistInfo>,
  subsonic: Vec<PlaylistInfo>,
  qobuz: Vec<PlaylistInfo>,
  youtube: Vec<PlaylistInfo>,
  /// The Music app's playlists, led by an "All songs" row; empty off macOS.
  apple_music: Vec<PlaylistInfo>,
  /// The `apple_music` rows whose count Music has not given: their
  /// `track_count` of 0 is a placeholder, so the page shows no count.
  apple_music_uncounted: Vec<String>,
  /// Stations are playable rows (`radio:<url>`), not playlists.
  radio: Vec<TrackInfo>,
  /// The saved albums cached so far; `OpenLibrary(Albums)` fetches them.
  saved_albums: Vec<AlbumInfo>,
  /// `LoadMore(SavedAlbums)` fetches the next page.
  saved_albums_has_more: bool,
  /// The followed artists cached so far; `OpenLibrary(Artists)` fetches them.
  followed_artists: Vec<ArtistInfo>,
  /// `LoadMore(SavedArtists)` fetches the next page.
  followed_artists_has_more: bool,
  /// The active library's saved podcast shows cached so far; `OpenLibrary(Podcasts)` fetches them.
  saved_shows: Vec<ShowInfo>,
  /// `LoadMore(SavedShows)` fetches the next page.
  saved_shows_has_more: bool,
  /// The ids of the saved shows among every show the app has seen.
  saved_show_ids: Vec<String>,
  /// The URIs of the playlists the user can add tracks to.
  editable: Vec<String>,
  /// The Spotify playlists in their folders; `null` without the rootlist, so the flat list stands.
  folders: Option<Vec<LibraryNode>>,
  // The persisted order of Spotify playlists at every folder level.
  playlist_sidebar_order: crate::core::sort::SidebarPlaylistOrder,
}

impl SourcePlaylists {
  // Every field is named, so a new one with covers cannot skip this check.
  fn public_images(&self) -> bool {
    let Self {
      spotify,
      pinned: _,
      local,
      subsonic,
      qobuz,
      youtube,
      apple_music,
      apple_music_uncounted: _,
      // Stations are checked separately when publishing the channel.
      radio: _,
      saved_albums,
      saved_albums_has_more: _,
      followed_artists,
      followed_artists_has_more: _,
      saved_shows,
      saved_shows_has_more: _,
      saved_show_ids: _,
      editable: _,
      folders: _,
      playlist_sidebar_order: _,
    } = self;
    let public = CoverLinks::public_image;
    [spotify, local, subsonic, qobuz, youtube, apple_music]
      .into_iter()
      .flatten()
      .all(|p| public(Some(&p.uri), p.image_url.as_deref()))
      && saved_albums.iter().all(|album| {
        public(album.uri.as_deref(), album.image_url.as_deref())
          && CoverLinks::all_public(&album.tracks)
      })
      && followed_artists
        .iter()
        .all(|artist| public(artist.uri.as_deref(), artist.image_url.as_deref()))
      && saved_shows
        .iter()
        .all(|show| public(show.uri.as_deref(), show.image_url.as_deref()))
  }
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SearchPayload {
  /// False until a search landed; empty lists before that mean "not searched".
  ran: bool,
  /// The query the results answer; the page ignores results for an older query.
  query: Option<String>,
  tracks: Vec<TrackInfo>,
  artists: Vec<ArtistInfo>,
  albums: Vec<AlbumInfo>,
  playlists: Vec<PlaylistInfo>,
  /// Podcast shows; only a Spotify or YouTube Music search finds them.
  shows: Vec<ShowInfo>,
  /// The track ids among `tracks` that are in Liked Songs.
  liked: Vec<String>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PlaylistSyncPayload {
  links: Vec<SyncLinkView>,
  /// A run owns the sync slot.
  running: bool,
  /// The last finished run's summary; it covers only the links that run touched.
  last_summary: Option<String>,
  last_failed: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SyncLinkView {
  id: String,
  source: Source,
  name: String,
  mirrors: Vec<SyncMirrorView>,
  /// This link's line in the last run, which names a skipped or failed mirror.
  last_line: Option<String>,
  last_failed: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct SyncMirrorView {
  source: Source,
  /// Tracks placed on the mirror; the match cache itself stays on the server.
  matched: u32,
  unmatched: Vec<Unmatched>,
  /// RFC 3339; `null` for a mirror that never finished a run.
  last_run: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct DiscoverPayload {
  /// False without a Spotify session.
  available: bool,
  /// A fetch runs; the shelves already shown stay until it lands.
  loading: bool,
  /// `null` until the first fetch lands.
  shelves: Option<Vec<DiscoverShelf>>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct BrowsePayload {
  /// False without a Spotify session.
  available: bool,
  categories_loading: bool,
  /// `null` until the first fetch lands.
  categories: Option<Vec<BrowseCategory>>,
  /// The uri of the page a fetch runs for.
  page_loading: Option<String>,
  /// The uri of the page whose last fetch failed; a new open of any page clears it.
  page_failed: Option<String>,
  /// The page of the last fetch that landed.
  page: Option<BrowsePage>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct LyricsPayload {
  /// `not_started`, `loading`, `found` or `not_found`.
  status: &'static str,
  /// False when the line times are estimated from plain lyrics.
  synced: bool,
  lines: Vec<LyricLine>,
  /// The title and the joined artists of the track that asked for these lyrics, so a client can drop the lines of the last track.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[cfg_attr(all(test, feature = "gui"), ts(optional))]
  track: Option<(String, String)>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct LyricLine {
  at_ms: u64,
  text: String,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct AlbumPayload {
  /// With its tracks; `null` before the first album fetch.
  album: Option<AlbumInfo>,
  /// The album is in the user's library, as the last check found.
  saved: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct AnnouncementsPayload {
  active: Option<ActiveAnnouncement>,
  /// The seen announcements still in the feed, in feed order.
  history: Vec<AnnouncementEntry>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct ActiveAnnouncement {
  entry: AnnouncementEntry,
  /// From 1; with `total`, the modal's "1 of 2".
  position: usize,
  total: usize,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct AnnouncementEntry {
  id: String,
  title: String,
  body: String,
  level: AnnouncementLevel,
  /// An `https://` link; the page opens it with `OpenAnnouncementUrl`.
  url: Option<String>,
}

impl From<&crate::core::app::Announcement> for AnnouncementEntry {
  fn from(announcement: &crate::core::app::Announcement) -> Self {
    AnnouncementEntry {
      id: announcement.id.clone(),
      title: announcement.title.clone(),
      body: announcement.body.clone(),
      level: announcement.level,
      url: announcement.url.clone(),
    }
  }
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct ShowPayload {
  /// `null` before the first show fetch.
  page: Option<PodcastPage>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PodcastPage {
  show: ShowInfo,
  /// The show is in the user's library, as the last check found.
  saved: bool,
  /// False until the first episode page landed; no episodes before that is still loading.
  loaded: bool,
  /// The episodes cached so far, newest first.
  episodes: Vec<EpisodeInfo>,
  /// The reported episode count, or the number loaded so far.
  total: u32,
  /// `LoadMore(ShowEpisodes)` fetches the next page.
  has_more: bool,
}

/// The size of the desktop shell's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
  Full,
  /// A small window that stays on top.
  Mini,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct ArtistPayload {
  /// `null` before the first artist fetch.
  page: Option<ArtistPage>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct ArtistPage {
  id: String,
  name: String,
  image_url: Option<String>,
  /// The user follows this artist, as the last follow check found.
  following: bool,
  top_tracks: Vec<TrackInfo>,
  albums: Vec<AlbumInfo>,
  related_artists: Vec<ArtistInfo>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PartyPayload {
  phase: PartyPhase,
  /// Present while hosting or joined.
  room: Option<PartyRoom>,
  /// The provider chosen when the room opened, or the one a new room will use.
  source: Source,
  /// Whether this provider can start or join a party.
  available: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub(crate) enum PartyPhase {
  Disconnected,
  Connecting,
  Hosting,
  Joined,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PartyRoom {
  host: bool,
  /// Empty until the relay answers.
  code: String,
  /// Empty until a guest's join lands.
  host_name: String,
  guests: Vec<String>,
  /// Guests may control playback; the host sets it.
  shared_control: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct StatsPayload {
  /// `7d`, `30d`, `month`, `year` or `all`.
  period: &'static str,
  loading: bool,
  /// False until a load for this period landed.
  loaded: bool,
  /// Every period's qualified plays, in the ring order of the period keys.
  plays: Vec<PeriodPlays>,
  top_artists: Vec<StatsRow>,
  top_albums: Vec<StatsRow>,
  top_tracks: Vec<StatsRow>,
  /// The top five of the last 7 days, whatever the selected period.
  week_tracks: Vec<StatsRow>,
  movements: Vec<StatsMovement>,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct PeriodPlays {
  period: &'static str,
  plays: u32,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct StatsRow {
  title: String,
  /// Tracks only.
  artist: Option<String>,
  /// Tracks only.
  uri: Option<String>,
  listened_ms: u64,
  /// Artists only: 1-based, by listened time over all history.
  all_time_rank: Option<u32>,
  /// Artists only: the first listen falls inside the period.
  new: bool,
}

#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct StatsMovement {
  name: String,
  /// `climb`, `fall` or `new`.
  kind: &'static str,
  from: Option<u32>,
  /// `None` for an artist the period never played.
  to: Option<u32>,
}

#[derive(Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ClientMessage {
  Action {
    action: Box<Action>,
  },
  Onboarding {
    reply: OnboardingReply,
  },
  /// Only a desktop shell has an updater to ask.
  Update {
    ask: UpdateAsk,
  },
  /// Only a desktop shell has a window to resize.
  Window {
    mode: WindowMode,
  },
  /// Whether this page shows the player bar's visualizer and wants its frames.
  Visualizer {
    on: bool,
  },
  /// The bands the visualizer screen's style draws while this page shows it; `null` once it hides.
  VisualizerScreen {
    bars: Option<u16>,
  },
  /// The Home page asks for the changelog once it shows.
  Changelog,
  /// Recover a missing Liked Songs prefix without reloading the library.
  RefreshLiked,
  /// Recover a missing revision of the liked IDs.
  RefreshLikedMarks,
  /// The layout after a drop or a key; `null` resets it.
  PaneLayout {
    layout: Option<GuiLayout>,
  },
  Quit,
}

/// The Home page's lines under the banner, worded in the app's language.
#[derive(Serialize, Clone, PartialEq)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct WelcomePayload {
  /// `null` without a listening streak.
  streak: Option<WelcomeStreak>,
  /// The global song counter in its current state.
  counter: String,
  /// The community invite, with its link as plain text.
  discord: &'static str,
  /// The terminal's block-letter spotatui banner.
  banner: &'static str,
  /// `behavior.banner_gradient`: the banner animates its gradient.
  banner_gradient: bool,
}

#[derive(Serialize, Clone, PartialEq)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct WelcomeStreak {
  /// "12-day listening streak".
  days: String,
  /// Today's listening time, or the hint to listen today.
  note: String,
}

pub(crate) fn welcome_payload(app: &App) -> WelcomePayload {
  WelcomePayload {
    streak: app
      .welcome_streak()
      .map(|(days, note)| WelcomeStreak { days, note }),
    counter: app.global_counter_line(),
    discord: app.strings().screens.discord_community,
    banner: crate::core::banner::BANNER,
    banner_gradient: app.user_config.behavior.banner_gradient,
  }
}

pub(crate) fn welcome(payload: WelcomePayload) -> ServerMessage {
  ServerMessage::Welcome { payload }
}

pub(crate) fn changelog() -> ServerMessage {
  ServerMessage::Changelog {
    payload: crate::core::changelog::changelog(),
  }
}

/// Both lists are empty when the sound stops, so the page lets the bars fall.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct VisualizerFrame {
  /// The spectrum's 75 bands from bass to treble, 0 to 255; empty for the waveform.
  levels: Vec<u8>,
  /// The waveform from oldest to newest, -127 to 127; empty for the spectrum.
  wave: Vec<i8>,
}

pub(crate) fn visualizer(levels: &[f32], wave: &[f32]) -> ServerMessage {
  ServerMessage::Visualizer {
    payload: VisualizerFrame {
      levels: unit_bytes(levels),
      wave: signed_bytes(wave),
    },
  }
}

/// 0 to 1 as 0 to 255.
fn unit_bytes(values: &[f32]) -> Vec<u8> {
  values
    .iter()
    .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
    .collect()
}

/// -1 to 1 as -127 to 127.
fn signed_bytes(values: &[f32]) -> Vec<i8> {
  values
    .iter()
    .map(|value| (value.clamp(-1.0, 1.0) * 127.0).round() as i8)
    .collect()
}

/// cava's frame as the terminal's styles read it; both lists are empty when the sound stops.
#[derive(Serialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct ScreenFrame {
  /// Both channels, 0 to 255: the left from treble to bass, then the right from bass to treble.
  bands: Vec<u8>,
  /// The newest 50 ms as a mono mix from oldest to newest, -127 to 127.
  wave: Vec<i8>,
}

pub(crate) fn visualizer_screen(bands: &[f32], wave: &[f32]) -> ServerMessage {
  ServerMessage::VisualizerScreen {
    payload: ScreenFrame {
      bands: unit_bytes(bands),
      wave: signed_bytes(wave),
    },
  }
}

pub(crate) fn hello(
  revisions: DisplayRevisions,
  token: Option<String>,
  window: bool,
  language: Language,
) -> ServerMessage {
  ServerMessage::Hello {
    payload: HelloPayload {
      version: env!("CARGO_PKG_VERSION"),
      token,
      revisions,
      window,
      language,
      strings: language.strings(),
    },
  }
}

pub(crate) fn onboarding(view: OnboardingView) -> ServerMessage {
  ServerMessage::Onboarding { payload: view }
}

pub(crate) fn tick(app: &App) -> ServerMessage {
  ServerMessage::Tick {
    payload: app.playback_position_ms().map(|ms| ms as u64),
  }
}

#[cfg(test)]
pub(crate) fn diff(sent: &DisplayRevisions, app: &App, language: Language) -> Vec<ServerMessage> {
  updates(sent, app, language, &mut LikedCursor::default())
}

/// Every channel whose revision moved since `sent`.
pub(super) fn updates(
  sent: &DisplayRevisions,
  app: &App,
  language: Language,
  liked: &mut LikedCursor,
) -> Vec<ServerMessage> {
  let now = app.display_revisions();
  DisplayDomain::ALL
    .into_iter()
    .filter(|domain| now.get(*domain) != sent.get(*domain))
    .filter_map(|domain| channel_update(app, domain, now.get(domain), Some(language), liked))
    .collect()
}

/// Every channel once, then the Home page's lines.
pub(crate) fn resync(app: &App, language: Option<Language>) -> Vec<ServerMessage> {
  let now = app.display_revisions();
  DisplayDomain::ALL
    .into_iter()
    .filter_map(|domain| channel_message(app, domain, now.get(domain), language))
    .chain([welcome(welcome_payload(app))])
    .collect()
}

pub(super) fn encode(message: &ServerMessage, covers: &CoverLinks) -> String {
  // Public rows serialize directly. A rewritten copy lives only for this send.
  let rewritten;
  let outgoing = match message {
    ServerMessage::Tick { .. }
    | ServerMessage::LikedMarks { .. }
    | ServerMessage::Visualizer { .. }
    | ServerMessage::VisualizerScreen { .. } => message,
    ServerMessage::TrackTable { rev, payload } => {
      if covers.public_tracks("track_table", *rev, &payload.tracks) {
        message
      } else {
        let mut payload = payload.clone();
        covers.rewrite_tracks(
          "track_table",
          *rev,
          Arc::make_mut(&mut payload.tracks).as_mut_slice(),
        );
        rewritten = ServerMessage::TrackTable { rev: *rev, payload };
        &rewritten
      }
    }
    ServerMessage::Liked { rev, payload }
      if covers.public_tracks("liked", *rev, &payload.tracks) =>
    {
      message
    }
    // Check every slot before retiring any prior cover references. Keep
    // episodes and mixed private mirrors on the recursive path.
    ServerMessage::Queue { rev, payload }
      if CoverLinks::all_public(payload.now.as_slice())
        && CoverLinks::all_public(payload.youtube_music.as_deref().unwrap_or_default())
        && payload
          .spotify
          .currently_playing
          .iter()
          .chain(&payload.spotify.items)
          .all(|item| item.episode.is_none() && CoverLinks::all_public(item.track.as_slice())) =>
    {
      if covers.public_tracks("queue", *rev, &payload.native) {
        message
      } else {
        let mut payload = payload.clone();
        covers.rewrite_tracks(
          "queue",
          *rev,
          Arc::make_mut(&mut payload.native).as_mut_slice(),
        );
        rewritten = ServerMessage::Queue { rev: *rev, payload };
        &rewritten
      }
    }
    ServerMessage::Library { rev, payload }
      if payload.public_images() && covers.public_tracks("library", *rev, &payload.radio) =>
    {
      message
    }
    _ => {
      let mut value = serde_json::to_value(message).expect("a protocol message serializes");
      covers.rewrite(&mut value);
      return serde_json::to_string(&value).expect("a protocol value serializes");
    }
  };
  serde_json::to_string(outgoing).expect("a protocol message serializes")
}

pub(super) fn decode(text: &str, covers: &CoverLinks) -> Result<ClientMessage, serde_json::Error> {
  let mut value = serde_json::from_str(text)?;
  covers.restore(&mut value);
  serde_json::from_value(value)
}

fn displayed_tracks(tracks: &Arc<Vec<TrackInfo>>, app: &App) -> Arc<Vec<TrackInfo>> {
  if tracks.iter().any(|row| row.generated_name.is_some()) {
    Arc::new(
      tracks
        .iter()
        .map(|track| track.displayed(app.strings()))
        .collect(),
    )
  } else {
    Arc::clone(tracks)
  }
}

fn channel_message(
  app: &App,
  domain: DisplayDomain,
  rev: u64,
  language: Option<Language>,
) -> Option<ServerMessage> {
  channel_update(app, domain, rev, language, &mut LikedCursor::default())
}

fn channel_update(
  app: &App,
  domain: DisplayDomain,
  rev: u64,
  language: Option<Language>,
  cursor: &mut LikedCursor,
) -> Option<ServerMessage> {
  Some(match domain {
    DisplayDomain::Route => ServerMessage::Route {
      rev,
      payload: route_name(app.get_current_route()),
    },
    DisplayDomain::Status => ServerMessage::Status {
      rev,
      payload: StatusPayload {
        message: app.status_message().map(str::to_string),
        is_error: app.status_message_is_error(),
        api_error: Some(app.api_error())
          .filter(|error| !error.is_empty())
          .map(str::to_string),
        soloist_pairing: app.soloist_pairing_device().map(|device| {
          let strings = &app.strings().popups;
          SoloistPairingGuide {
            title: strings.soloist_pair_title,
            steps: vec![
              strings.soloist_pair_open.to_string(),
              strings.soloist_pair_pick(device),
            ],
            waiting: strings.soloist_pair_waiting,
            close: strings.soloist_pair_close,
          }
        }),
        soloist_offer: app.soloist_offer_shows().then(|| {
          let strings = &app.strings().popups;
          SoloistOffer {
            title: strings.soloist_offer_title,
            body: strings.soloist_offer_body,
            steps: [
              strings.soloist_offer_step_download,
              strings.soloist_offer_step_key,
              strings.soloist_offer_step_engine,
            ],
            set_up: strings.soloist_offer_set_up,
            not_now: strings.soloist_offer_not_now,
          }
        }),
        recap_prompt: app.recap_prompt().map(|prompt| {
          let strings = &app.strings().popups;
          let (title, ready, listens) = strings.recap_lines(prompt.year, prompt.listens);
          RecapPrompt {
            title: title.trim().to_string(),
            ready,
            listens,
            browser: strings.recap_browser,
            open: strings.recap_open,
            later: strings.recap_later,
            disable: strings.recap_disable,
          }
        }),
      },
    },
    DisplayDomain::Theme => ServerMessage::Theme {
      rev,
      payload: theme_colors(
        &app.user_config.theme,
        IS_PHONE.then_some(app.user_config.current_preset),
      ),
    },
    DisplayDomain::Playback => ServerMessage::Playback {
      rev,
      payload: playback(app),
    },
    DisplayDomain::Devices => ServerMessage::Devices {
      rev,
      payload: device_list(app),
    },
    DisplayDomain::Queue => {
      let view = app.queue_view();
      let spotify = view
        .spotify
        .map(|queue| QueueSnapshot {
          currently_playing: queue
            .currently_playing
            .as_ref()
            .map(QueueItemSnapshot::from_playable),
          items: queue
            .queue
            .iter()
            .map(QueueItemSnapshot::from_playable)
            .collect(),
        })
        .unwrap_or_default();
      ServerMessage::Queue {
        rev,
        payload: Box::new(QueuePayload {
          spotify,
          native: displayed_tracks(view.native, app),
          now: view.now.map(|track| track.displayed(app.strings())),
          youtube_music: view.youtube_music.map(|tracks| {
            tracks
              .iter()
              .map(|track| track.displayed(app.strings()))
              .collect()
          }),
        }),
      }
    }
    DisplayDomain::Source => ServerMessage::Source {
      rev,
      payload: SourcePayload {
        active: app.active_source,
        library_epoch: app.shown_youtube_music_library(),
        compiled: compiled_in_sources(),
        spotify_connected: app.spotify_connected,
        youtube_music: app.youtube_music_account().clone(),
      },
    },
    DisplayDomain::Library => ServerMessage::Library {
      rev,
      payload: Box::new(playlists(app)),
    },
    DisplayDomain::LikedSongs => ServerMessage::Liked {
      rev,
      payload: Box::new(liked(app, cursor)),
    },
    DisplayDomain::Search => ServerMessage::Search {
      rev,
      payload: Box::new(search(app)),
    },
    DisplayDomain::Stats => ServerMessage::Stats {
      rev,
      payload: Box::new(stats(app)),
    },
    DisplayDomain::Party => ServerMessage::Party {
      rev,
      payload: party(app),
    },
    DisplayDomain::Lyrics => ServerMessage::Lyrics {
      rev,
      payload: Box::new(lyrics(app)),
    },
    DisplayDomain::Album => ServerMessage::Album {
      rev,
      payload: Box::new(album(app)),
    },
    DisplayDomain::Session => ServerMessage::Session {
      rev,
      payload: app.session_plays().to_vec(),
    },
    DisplayDomain::Discover => {
      let view = app.discover_view();
      ServerMessage::Discover {
        rev,
        payload: Box::new(DiscoverPayload {
          available: view.available,
          loading: view.loading,
          shelves: view.shelves.as_deref().cloned(),
        }),
      }
    }
    DisplayDomain::Browse => {
      let view = app.browse_view();
      ServerMessage::Browse {
        rev,
        payload: Box::new(BrowsePayload {
          available: view.available,
          categories_loading: view.categories_loading,
          categories: view.categories.as_deref().cloned(),
          page_loading: view.page_loading.clone(),
          page_failed: view.page_failed.clone(),
          page: view.page.as_deref().cloned(),
        }),
      }
    }
    DisplayDomain::PlaylistSync => ServerMessage::PlaylistSync {
      rev,
      payload: Box::new(playlist_sync(app)),
    },
    DisplayDomain::TrackTable => {
      let view = app.track_table_view();
      ServerMessage::TrackTable {
        rev,
        payload: Box::new(TrackTablePayload {
          uri: view.uri.clone(),
          playback_window: playback_window(
            view.tracks.len(),
            !view.saved_tracks && spotify_tracks(&view.tracks),
          ),
          // Both clients use LikedSongs for this list. Clear the last
          // playlist without sending a second copy of the entire library.
          tracks: if view.saved_tracks {
            Arc::default()
          } else {
            displayed_tracks(&view.tracks, app)
          },
          has_more: view.has_more,
          positions: view.positions.clone(),
          radio: view.radio.clone(),
        }),
      }
    }
    DisplayDomain::Artist => ServerMessage::Artist {
      rev,
      payload: Box::new(artist(app)),
    },
    DisplayDomain::RecentlyPlayed => ServerMessage::RecentlyPlayed {
      rev,
      payload: recently_played(app),
    },
    DisplayDomain::LikedMarks => liked_marks(app, cursor),
    DisplayDomain::Settings => ServerMessage::Settings {
      rev,
      payload: SettingsPayload {
        rows: settings(app),
        language: app.language(),
        strings: (language != Some(app.language())).then(|| app.strings()),
        visualizer: app.visualizer_look().clone(),
      },
    },
    DisplayDomain::Update => ServerMessage::Update {
      rev,
      payload: app.update_status().cloned(),
    },
    DisplayDomain::Show => ServerMessage::Show {
      rev,
      payload: Box::new(show(app)),
    },
    DisplayDomain::Announcement => ServerMessage::Announcement {
      rev,
      payload: AnnouncementsPayload {
        active: app
          .active_announcement
          .as_ref()
          .zip(app.announcement_position())
          .map(|(announcement, (position, total))| ActiveAnnouncement {
            entry: announcement.into(),
            position,
            total,
          }),
        history: app.announcement_history().map(Into::into).collect(),
      },
    },
    DisplayDomain::PaneLayout => ServerMessage::PaneLayout {
      rev,
      payload: PaneLayoutPayload {
        layout: app.gui_pane_layout().clone(),
        keys: pane_keys(&app.user_config.keys),
      },
    },
  })
}

fn show(app: &App) -> ShowPayload {
  use crate::core::app::EpisodeTableContext;
  let selected = match app.episode_table_context {
    EpisodeTableContext::Full => app.selected_show_full.as_ref().map(|full| &full.show),
    EpisodeTableContext::Simplified => app
      .selected_show_simplified
      .as_ref()
      .map(|simplified| &simplified.show),
  };
  let mut pages: Vec<_> = app.library().show_episodes.pages.iter().collect();
  pages.sort_by_key(|page| page.offset);
  ShowPayload {
    page: selected.map(|show| PodcastPage {
      show: show.clone(),
      saved: show
        .id
        .as_ref()
        .is_some_and(|id| app.saved_show_ids_set().contains(id)),
      loaded: !pages.is_empty(),
      episodes: pages
        .iter()
        .flat_map(|page| page.items.iter().cloned())
        .collect(),
      total: pages.last().map_or(0, |page| page.total),
      has_more: pages.last().is_some_and(|page| page.has_next()),
    }),
  }
}

fn settings(app: &App) -> Vec<SettingRow> {
  settings_for(app, IS_PHONE)
}

fn settings_for(app: &App, phone: bool) -> Vec<SettingRow> {
  use crate::core::app::SettingValue;
  let items = app.direct_setting_items(phone);
  GUI_SETTINGS
    .iter()
    .filter(|(_, group)| *group != "updates" || app.update_status().is_some())
    .filter(|(id, _)| !(phone && PHONE_HIDDEN_SETTINGS.contains(id)))
    .filter(|(id, _)| phone || !PHONE_ONLY_SETTINGS.contains(id))
    .filter_map(|(id, group)| {
      let item = items
        .iter()
        .find(|item| item.id == *id && app.setting_offered(item))?;
      let choice = |value: &str, options: Vec<String>| SettingRowValue::Choice {
        value: value.to_string(),
        labels: options
          .iter()
          .map(|option| {
            app
              .strings()
              .gui
              .sort_option_label(id, option)
              .unwrap_or_else(|| app.strings().settings.option_label(id, option))
              .to_string()
          })
          .collect(),
        options,
      };
      let value = match &item.value {
        // An account token: the page learns only that one is saved.
        SettingValue::String(value) if *id == "behavior.sync_token" => SettingRowValue::Secret {
          set: !value.is_empty(),
        },
        SettingValue::Bool(value) => SettingRowValue::Bool { value: *value },
        SettingValue::Number(value) => SettingRowValue::Number { value: *value },
        SettingValue::String(value) => SettingRowValue::Text {
          value: value.clone(),
        },
        SettingValue::Cycle(value, options) => choice(
          value,
          options.iter().map(|option| option.to_string()).collect(),
        ),
        SettingValue::Secret(value) => SettingRowValue::Secret {
          set: !value.is_empty(),
        },
        SettingValue::Preset(value) => choice(
          value,
          ThemePreset::standalone()
            .map(|preset| preset.name().to_string())
            .collect(),
        ),
        SettingValue::Color(_) | SettingValue::Key(_) => return None,
      };
      Some(SettingRow {
        id: item.id.clone(),
        group,
        name: item.name.clone(),
        description: match *id {
          "behavior.disable_auto_update" => app.strings().gui.update_checks_description.to_string(),
          "behavior.auto_update_delay" => app.strings().gui.update_delay_description.to_string(),
          _ => item.description.clone(),
        },
        value,
        button: app
          .setting_button_label(id)
          .map(|(label, busy)| SettingRowButton {
            label: label.to_string(),
            busy,
          }),
      })
    })
    .collect()
}

fn artist(app: &App) -> ArtistPayload {
  ArtistPayload {
    page: app.artist.as_ref().map(|artist| ArtistPage {
      id: artist.artist_id.clone(),
      name: artist.artist_name.clone(),
      image_url: artist.image_url.clone(),
      following: app.followed_artist_ids_set().contains(&artist.artist_id),
      top_tracks: artist.top_tracks.clone(),
      albums: artist.albums.items.clone(),
      related_artists: artist.related_artists.clone(),
    }),
  }
}

fn playlist_sync(app: &App) -> PlaylistSyncPayload {
  use crate::core::playlist_sync::LinkOutcome;
  let report = app.playlist_sync_last_report();
  let status = &app.strings().status.infra;
  PlaylistSyncPayload {
    links: app
      .playlist_sync_links()
      .iter()
      .map(|link| {
        let last = report.and_then(|report| report.links.iter().find(|run| run.id == link.id));
        SyncLinkView {
          id: link.id.clone(),
          source: link.master.source,
          name: link.master.name.clone(),
          mirrors: link
            .mirrors
            .iter()
            .map(|mirror| SyncMirrorView {
              source: mirror.endpoint.source,
              matched: mirror.matches.len() as u32,
              unmatched: mirror.unmatched.clone(),
              last_run: mirror.last_run.clone(),
            })
            .collect(),
          last_line: last.map(|run| run.line_with(app.strings())),
          last_failed: last.is_some_and(|run| matches!(run.outcome, LinkOutcome::Failed(_))),
        }
      })
      .collect(),
    running: app.playlist_sync_in_flight(),
    last_summary: report.map(|report| {
      if let Some(error) = &report.error {
        status.sync_failed(error)
      } else if report.links.is_empty() {
        status.sync_no_links.to_string()
      } else {
        status.sync_summary(
          if report.dry_run {
            status.sync_dry_run
          } else {
            ""
          },
          report.added(),
          report.removed(),
          report.unmatched(),
        )
      }
    }),
    last_failed: report.is_some_and(|report| report.failed()),
  }
}

fn lyrics(app: &App) -> LyricsPayload {
  use crate::core::app::LyricsStatus;
  LyricsPayload {
    status: match app.lyrics_status() {
      LyricsStatus::NotStarted => "not_started",
      LyricsStatus::Loading => "loading",
      LyricsStatus::Found => "found",
      LyricsStatus::NotFound => "not_found",
    },
    synced: app.lyrics_synced(),
    lines: app
      .lyrics()
      .unwrap_or_default()
      .iter()
      .map(|(at, text)| LyricLine {
        at_ms: *at as u64,
        text: text.clone(),
      })
      .collect(),
    track: app.desired_lyrics_identity.clone(),
  }
}

fn album(app: &App) -> AlbumPayload {
  use crate::core::app::AlbumTableContext;
  let album = match app.album_table_context {
    AlbumTableContext::Full => app
      .selected_album_full
      .as_ref()
      .map(|selected| selected.album.clone()),
    AlbumTableContext::Simplified => {
      app
        .selected_album_simplified
        .as_ref()
        .map(|selected| AlbumInfo {
          tracks: selected.tracks.items.clone(),
          total_tracks: Some(selected.tracks.total),
          ..selected.album.clone()
        })
    }
  };
  AlbumPayload {
    saved: album
      .as_ref()
      .and_then(|album| album.id.as_ref())
      .is_some_and(|id| app.saved_album_ids_set().contains(id)),
    album,
  }
}

fn party(app: &App) -> PartyPayload {
  use crate::infra::network::sync::{ControlMode, PartyRole, PartyStatus};
  PartyPayload {
    phase: match app.party_status() {
      PartyStatus::Disconnected => PartyPhase::Disconnected,
      PartyStatus::Connecting => PartyPhase::Connecting,
      PartyStatus::Hosting => PartyPhase::Hosting,
      PartyStatus::Joined => PartyPhase::Joined,
    },
    room: app.party_session().map(|session| PartyRoom {
      host: session.role == PartyRole::Host,
      code: session.code.clone(),
      host_name: session.host_name.clone(),
      guests: session.guests.clone(),
      shared_control: session.control_mode == ControlMode::SharedControl,
    }),
    source: app.party_source(),
    available: app.party_available(),
  }
}

fn stats(app: &App) -> StatsPayload {
  use crate::infra::history::{MovementKind, RankedEntry};
  fn row(entry: &RankedEntry) -> StatsRow {
    let (title, artist) = match &entry.parts {
      Some((title, artist)) => (title.clone(), Some(artist.clone())),
      None => (entry.display.clone(), None),
    };
    StatsRow {
      title,
      artist,
      uri: entry.uri.clone(),
      listened_ms: entry.value,
      all_time_rank: None,
      new: false,
    }
  }
  let data = app.stats_data.as_ref();
  let rows = |pick: fn(&crate::infra::history::StatsData) -> &Vec<RankedEntry>| {
    data.map_or_else(Vec::new, |data| pick(data).iter().map(row).collect())
  };
  StatsPayload {
    period: app.stats_period.key(),
    loading: app.stats_loading(),
    loaded: data.is_some(),
    plays: data.map_or_else(Vec::new, |data| {
      data
        .period_plays
        .iter()
        .map(|(period, plays)| PeriodPlays {
          period: period.key(),
          plays: *plays as u32,
        })
        .collect()
    }),
    top_artists: data.map_or_else(Vec::new, |data| {
      data
        .top_artists
        .iter()
        .zip(&data.artist_ranks)
        .map(|(entry, rank)| StatsRow {
          all_time_rank: rank.all_time,
          new: rank.new,
          ..row(entry)
        })
        .collect()
    }),
    top_albums: rows(|data| &data.top_albums),
    top_tracks: rows(|data| &data.top_tracks),
    week_tracks: rows(|data| &data.week_tracks),
    movements: data.map_or_else(Vec::new, |data| {
      data
        .movements
        .iter()
        .map(|movement| StatsMovement {
          name: movement.name.clone(),
          kind: match movement.kind {
            MovementKind::Climb => "climb",
            MovementKind::Fall => "fall",
            MovementKind::New => "new",
          },
          from: movement.from,
          to: movement.to,
        })
        .collect()
    }),
  }
}

fn search(app: &App) -> SearchPayload {
  fn items<T: Clone>(page: &Option<crate::core::pagination::Paged<T>>) -> Vec<T> {
    page
      .as_ref()
      .map(|page| page.items.clone())
      .unwrap_or_default()
  }
  let results = app.search_results();
  SearchPayload {
    ran: results.tracks.is_some(),
    query: results.query.clone(),
    tracks: items(&results.tracks)
      .iter()
      .map(|track| track.displayed(app.strings()))
      .collect(),
    artists: items(&results.artists),
    albums: items(&results.albums),
    playlists: items(&results.playlists),
    shows: items(&results.shows),
    liked: app.search_liked_ids(),
  }
}

#[derive(Default)]
pub(super) struct LikedCursor {
  series: Option<u64>,
  pages: usize,
  all_spotify: bool,
  marks_rev: Option<u64>,
}

pub(super) fn liked_marks(app: &App, cursor: &mut LikedCursor) -> ServerMessage {
  let rev = app.display_revisions().get(DisplayDomain::LikedMarks);
  let added = app.liked_marks_added();
  let since = cursor
    .marks_rev
    .replace(rev)
    .filter(|base| !added.is_empty() && base.wrapping_add(1) == rev);
  let payload = if since.is_some() {
    added.to_vec()
  } else {
    app.liked_marks_view().iter().cloned().collect()
  };
  ServerMessage::LikedMarks {
    rev,
    since,
    payload,
  }
}

pub(super) fn liked_snapshot(app: &App) -> ServerMessage {
  ServerMessage::Liked {
    rev: app.display_revisions().get(DisplayDomain::LikedSongs),
    payload: Box::new(liked(app, &mut LikedCursor::default())),
  }
}

fn liked(app: &App, cursor: &mut LikedCursor) -> LikedSongs {
  let (series, prefix) = app.saved_pages_for_display();
  let skip = if cursor.series == Some(series) && cursor.pages <= prefix.len() {
    cursor.pages
  } else {
    0
  };
  let keep = prefix[..skip]
    .iter()
    .map(|page| page.items.len())
    .sum::<usize>();
  let shared = if skip == 0 {
    app.saved_rows_for_display()
  } else {
    None
  };
  let tracks = shared.unwrap_or_else(|| {
    Arc::new(
      prefix[skip..]
        .iter()
        .flat_map(|page| &page.items)
        .cloned()
        .collect(),
    )
  });
  // Every private image must stay registered for the whole revision.
  // Only public prefixes can safely be omitted from the next update.
  cursor.series = Some(series);
  cursor.all_spotify = (skip == 0 || cursor.all_spotify) && spotify_tracks(&tracks);
  cursor.pages = if CoverLinks::all_public(&tracks) {
    prefix.len()
  } else {
    0
  };
  let pages = &app.library().saved_tracks.pages;
  let sessions = app.sessions();
  LikedSongs {
    prefix_len: (keep > 0).then_some(keep),
    playback_window: playback_window(keep + tracks.len(), cursor.all_spotify),
    tracks,
    total: pages.first().map_or(0, |page| page.total),
    has_more: prefix.last().is_some_and(|page| page.next.is_some()),
    available: if app.active_source == Source::YouTubeMusic {
      sessions.youtube_music
    } else {
      sessions.spotify
    },
    loaded: !pages.is_empty(),
  }
}

fn recently_played(app: &App) -> RecentlyPlayedPayload {
  RecentlyPlayedPayload {
    tracks: recently_played_snapshot(app),
    last_context: app.last_played_context().map(str::to_string),
    newest_album: app.last_played_album().map(str::to_string),
  }
}

fn playlists(app: &App) -> SourcePlaylists {
  let mut spotify: Vec<_> = app.all_playlists().iter().collect();
  app.sort_sidebar_playlist_slots(&mut spotify, |playlist| Some(*playlist));
  let loaded = present_pins(
    app.pinned_playlist_uris(),
    app.all_playlists().iter().map(|p| (p.uri.as_str(), p)),
  );
  let pins: Vec<_> = loaded.iter().map(|(uri, _)| *uri).collect();
  let pinned: std::collections::HashSet<_> = pins.iter().copied().collect();
  let is_pinned = |uri: &str| match pins.as_slice() {
    [] => false,
    [only] => *only == uri,
    _ => pinned.contains(uri),
  };
  if !loaded.is_empty() {
    spotify = pinned_first(
      loaded.into_iter().map(|(_, p)| p).collect(),
      spotify,
      |playlist| is_pinned(&playlist.uri),
    );
  }

  SourcePlaylists {
    spotify: spotify.into_iter().cloned().collect(),
    pinned: pins.iter().map(|uri| (*uri).to_string()).collect(),
    playlist_sidebar_order: app.runtime_state.playlist_sidebar_order,
    local: app
      .local_playlists()
      .iter()
      .map(|playlist| PlaylistInfo {
        name: playlist.display_name(app.strings()).to_string(),
        ..playlist.clone()
      })
      .collect(),
    subsonic: app.subsonic_playlists().clone(),
    qobuz: app
      .qobuz_playlists()
      .iter()
      .map(|playlist| PlaylistInfo {
        name: app
          .strings()
          .sidebar
          .playlist_label(Source::Qobuz, &playlist.uri, &playlist.name)
          .to_string(),
        ..playlist.clone()
      })
      .collect(),
    youtube: app.youtube_playlists().clone(),
    apple_music: app
      .apple_music_playlists()
      .iter()
      .map(|playlist| PlaylistInfo {
        name: app
          .strings()
          .sidebar
          .playlist_label(Source::AppleMusic, &playlist.uri, &playlist.name)
          .to_string(),
        ..playlist.clone()
      })
      .collect(),
    apple_music_uncounted: app
      .apple_music_playlists()
      .iter()
      .filter(|playlist| app.apple_music_count_unknown(&playlist.uri))
      .map(|playlist| playlist.uri.clone())
      .collect(),
    radio: app.radio_stations().clone(),
    saved_albums: saved_albums(app),
    saved_albums_has_more: last_page_has_next(&app.library().saved_albums.pages),
    followed_artists: app
      .library()
      .saved_artists
      .pages
      .iter()
      .flat_map(|page| page.items.iter().cloned())
      .collect(),
    followed_artists_has_more: app.current_saved_artists_has_more(),
    saved_shows: saved_shows(app),
    saved_shows_has_more: last_page_has_next(&app.library().saved_shows.pages),
    saved_show_ids: app.saved_show_ids_set().iter().cloned().collect(),
    editable: app
      .editable_playlists()
      .into_iter()
      .map(|playlist| playlist.uri.clone())
      .collect(),
    folders: app.playlist_folder_nodes().as_ref().map(|nodes| {
      use crate::core::app::PlaylistFolderNodeType;
      use std::collections::{HashMap, HashSet};

      fn sort_level(
        converted: &mut [LibraryNode],
        app: &App,
        by_uri: &HashMap<&str, &PlaylistInfo>,
      ) {
        app.sort_sidebar_playlist_slots(converted, |node| match node {
          LibraryNode::Playlist { uri } => by_uri.get(uri.as_str()).copied(),
          LibraryNode::Folder { .. } => None,
        });
      }
      fn convert(
        nodes: &[crate::core::app::PlaylistFolderNode],
        app: &App,
        by_uri: &HashMap<&str, &PlaylistInfo>,
      ) -> Vec<LibraryNode> {
        nodes
          .iter()
          .map(|node| match node.node_type {
            PlaylistFolderNodeType::Folder => LibraryNode::Folder {
              name: node.name.clone().unwrap_or_else(|| {
                if app.language() == Language::En {
                  String::new()
                } else {
                  app.strings().status.infra.unnamed_folder.to_string()
                }
              }),
              uri: node.uri.clone(),
              children: {
                let mut children = convert(&node.children, app, by_uri);
                sort_level(&mut children, app, by_uri);
                children
              },
            },
            PlaylistFolderNodeType::Playlist => LibraryNode::Playlist {
              uri: node.uri.clone(),
            },
          })
          .collect()
      }
      // Rootlist omissions already appear as trailing root rows in the page.
      // Include them before sorting, so they share the top-level playlist slots.
      fn placed_uris<'a>(
        nodes: &'a [crate::core::app::PlaylistFolderNode],
        placed: &mut HashSet<&'a str>,
      ) {
        for node in nodes {
          placed.insert(node.uri.as_str());
          placed_uris(&node.children, placed);
        }
      }
      let by_uri = if app.runtime_state.playlist_sidebar_order
        == crate::core::sort::SidebarPlaylistOrder::Spotify
      {
        HashMap::new()
      } else {
        app
          .all_playlists()
          .iter()
          .map(|p| (p.uri.as_str(), p))
          .collect()
      };
      let mut placed = HashSet::with_capacity(app.all_playlists().len());
      placed_uris(nodes, &mut placed);
      let mut rest = convert(nodes, app, &by_uri);
      rest.extend(
        app
          .all_playlists()
          .iter()
          .filter(|p| !placed.contains(p.uri.as_str()))
          .map(|p| LibraryNode::Playlist { uri: p.uri.clone() }),
      );
      rest.retain(|node| !matches!(node, LibraryNode::Playlist { uri } if is_pinned(uri)));
      sort_level(&mut rest, app, &by_uri);
      if pins.is_empty() {
        return rest;
      }
      let mut pinned: Vec<_> = pins
        .iter()
        .map(|uri| LibraryNode::Playlist {
          uri: (*uri).to_string(),
        })
        .collect();
      pinned.extend(rest);
      pinned
    }),
  }
}

fn last_page_has_next<T>(pages: &[crate::core::pagination::Paged<T>]) -> bool {
  pages
    .iter()
    .max_by_key(|page| page.offset)
    .is_some_and(|page| page.has_next())
}

/// The saved shows still saved, in offset order: an unsave keeps the cached row.
fn saved_shows(app: &App) -> Vec<ShowInfo> {
  let mut pages: Vec<_> = app.library().saved_shows.pages.iter().collect();
  pages.sort_by_key(|page| page.offset);
  let saved = app.saved_show_ids_set();
  pages
    .into_iter()
    .flat_map(|page| page.items.iter())
    .filter(|show| show.id.as_ref().is_some_and(|id| saved.contains(id)))
    .cloned()
    .collect()
}

fn saved_albums(app: &App) -> Vec<AlbumInfo> {
  let mut pages: Vec<_> = app.library().saved_albums.pages.iter().collect();
  pages.sort_by_key(|page| page.offset);
  pages
    .into_iter()
    .flat_map(|page| page.items.iter().map(|saved| saved.album.clone()))
    .collect()
}

fn playback(app: &App) -> PlaybackPayload {
  let (snapshot, volume, device, liked, quality, context_name) = app.playback_view();
  PlaybackPayload {
    preview: None,
    item: snapshot.as_ref().map(|snapshot| NowPlaying {
      title: snapshot.metadata.title.clone(),
      artists: snapshot.metadata.artists.clone(),
      album: snapshot.metadata.album.clone(),
      image_url: snapshot.metadata.image_url.clone(),
      duration_ms: snapshot.metadata.duration_ms,
      uri: snapshot.item_uri.clone(),
      is_playing: snapshot.is_playing,
      is_live: snapshot.is_live,
      shuffle: snapshot.shuffle,
      repeat: snapshot
        .repeat
        .map(PlaybackState::repeat_from)
        .unwrap_or_else(|| "off".to_string()),
      // A queue slot plays over a suspended context it does not belong to.
      context_uri: if app.queue_owns_playback() {
        None
      } else {
        snapshot.context_uri.clone()
      },
      context_name: context_name.clone(),
      quality: quality.clone(),
      song: app.playing_youtube_music_track().cloned(),
    }),
    volume: *volume,
    phone_volume: phone_volume(app, IS_PHONE),
    device: device.clone(),
    liked: *liked,
  }
}

/// Whether the sound comes from this `phone`, or will when its parked player resumes.
fn phone_volume(app: &App, phone: bool) -> bool {
  phone && (app.playback_owner() != PlaybackOwner::Spotify || app.native_parked_here())
}

/// A phone needs concrete RGB values even for roles left to the terminal.
fn theme_colors(
  theme: &Theme,
  phone_preset: Option<ThemePreset>,
) -> BTreeMap<String, Option<[u8; 3]>> {
  let palette = Palette::default();
  ThemeField::ALL
    .into_iter()
    .map(|field| {
      let rgb = match theme.get(field) {
        Color::Reset => phone_preset.map(|preset| preset.reset_color(field)),
        color => Some(resolve(color, &palette)),
      };
      (field.name().to_string(), rgb)
    })
    .collect()
}

/// The first message of that kind, as JSON; panics when none was produced.
#[cfg(test)]
pub(crate) fn pushed(messages: &[ServerMessage], kind: &str) -> serde_json::Value {
  messages
    .iter()
    .map(|message| serde_json::to_value(message).unwrap())
    .find(|value| value["kind"] == kind)
    .unwrap_or_else(|| panic!("no {kind} message"))
}

#[cfg(test)]
mod tests {

  #[test]
  fn pinned_playlists_lead_the_flat_list_and_tree_in_pin_order() {
    use crate::core::app::{PlaylistFolderNode, PlaylistFolderNodeType};
    use crate::core::sort::SidebarPlaylistOrder;
    let (mut app, _rx) = app();
    *app.all_playlists_mut() = ["Zulu", "Alpha", "Inner"]
      .iter()
      .enumerate()
      .map(|(i, name)| {
        crate::core::test_helpers::playlist_info(&format!("p{i}"), name, "me", false)
      })
      .collect();
    let node = |i| PlaylistFolderNode {
      name: None,
      node_type: PlaylistFolderNodeType::Playlist,
      uri: format!("spotify:playlist:p{i}"),
      children: vec![],
    };
    *app.playlist_folder_nodes_mut() = Some(vec![
      node(0),
      PlaylistFolderNode {
        name: Some("Folder".into()),
        node_type: PlaylistFolderNodeType::Folder,
        uri: "folder:1".into(),
        children: vec![node(2)],
      },
      node(1),
    ]);
    app.runtime_state.pinned_playlists = vec![
      "spotify:playlist:p2".into(),
      "spotify:playlist:p0".into(),
      "spotify:playlist:gone".into(),
      "spotify:playlist:p0".into(),
    ];
    for order in [
      SidebarPlaylistOrder::Spotify,
      SidebarPlaylistOrder::RecentlyPlayed,
      SidebarPlaylistOrder::Name,
    ] {
      app.runtime_state.playlist_sidebar_order = order;
      let payload = serde_json::to_value(playlists(&app)).unwrap();
      assert_eq!(
        payload["pinned"],
        serde_json::json!(["spotify:playlist:p2", "spotify:playlist:p0"])
      );
      assert_eq!(payload["spotify"][0]["uri"], "spotify:playlist:p2");
      assert_eq!(payload["spotify"][1]["uri"], "spotify:playlist:p0");
      let tree = &payload["folders"];
      assert_eq!(tree.as_array().unwrap().len(), 4);
      assert_eq!(tree[0]["uri"], "spotify:playlist:p2");
      assert_eq!(tree[1]["uri"], "spotify:playlist:p0");
      assert_eq!(tree[2]["uri"], "folder:1");
      assert_eq!(tree[2]["children"][0]["uri"], "spotify:playlist:p2");
      assert_eq!(tree[3]["uri"], "spotify:playlist:p1");
    }
    *app.playlist_folder_nodes_mut() = None;
    let payload = serde_json::to_value(playlists(&app)).unwrap();
    assert!(payload["folders"].is_null());
    assert_eq!(payload["spotify"][0]["uri"], "spotify:playlist:p2");
  }

  #[test]
  fn playlist_pin_intent_arrives_on_the_wire_and_pushes_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _rx) = app();
    app.state_path = Some(dir.path().join("state.yml"));
    *app.all_playlists_mut() = vec![crate::core::test_helpers::playlist_info(
      "p1", "One", "me", false,
    )];
    let before = app.display_revisions();
    let ClientMessage::Action { action } = serde_json::from_value(serde_json::json!({
      "type": "action", "action": {"SetPlaylistPinned": {"uri": "spotify:playlist:p1", "pinned": true}}
    })).unwrap() else { panic!("expected a pin action") };
    app.apply(*action);
    let payload = &pushed(&diff(&before, &app, Language::En), "library")["payload"];
    assert_eq!(
      payload["pinned"],
      serde_json::json!(["spotify:playlist:p1"])
    );
    app.apply(Action::SetPlaylistPinned {
      uri: "spotify:playlist:p1".into(),
      pinned: false,
    });
    assert!(serde_json::to_value(playlists(&app)).unwrap()["pinned"]
      .as_array()
      .unwrap()
      .is_empty());
  }

  #[test]
  fn sidebar_playlist_order_updates_the_gui_library_tree_without_moving_folders() {
    use crate::core::app::{PlaylistFolderNode, PlaylistFolderNodeType};
    use crate::core::sort::{SortContext, SortField};
    let (mut app, _rx) = app();
    *app.all_playlists_mut() = ["Zulu", "Alpha", "Inner Zulu", "Inner Alpha", "beta"]
      .iter()
      .enumerate()
      .map(|(i, name)| {
        crate::core::test_helpers::playlist_info(&format!("p{i}"), name, "me", false)
      })
      .collect();
    let node = |index: usize| PlaylistFolderNode {
      node_type: PlaylistFolderNodeType::Playlist,
      name: None,
      uri: format!("spotify:playlist:p{index}"),
      children: vec![],
    };
    *app.playlist_folder_nodes_mut() = Some(vec![
      node(0),
      PlaylistFolderNode {
        node_type: PlaylistFolderNodeType::Folder,
        name: Some("Folder".to_string()),
        uri: "folder:1".to_string(),
        children: vec![
          node(2),
          PlaylistFolderNode {
            node_type: PlaylistFolderNodeType::Folder,
            name: Some("Nested".to_string()),
            uri: "folder:2".to_string(),
            children: vec![],
          },
          node(3),
        ],
      },
      node(1),
    ]);
    // p4 is omitted by the rootlist; it still participates in top-level sorting.
    let before = app.display_revisions();
    app.apply(Action::Sort {
      context: SortContext::SidebarPlaylists,
      field: SortField::Name,
    });
    let message = pushed(&diff(&before, &app, Language::En), "library");
    let payload = &message["payload"];
    assert_eq!(payload["playlist_sidebar_order"], "name");
    let tree = &payload["folders"];
    assert_eq!(tree[0]["uri"], "spotify:playlist:p1");
    assert_eq!(tree[1]["uri"], "folder:1");
    assert_eq!(tree[2]["uri"], "spotify:playlist:p4");
    assert_eq!(tree[3]["uri"], "spotify:playlist:p0");
    assert_eq!(tree[1]["children"][0]["uri"], "spotify:playlist:p3");
    assert_eq!(tree[1]["children"][1]["uri"], "folder:2");
    assert_eq!(tree[1]["children"][2]["uri"], "spotify:playlist:p2");

    app.apply(Action::Sort {
      context: SortContext::SidebarPlaylists,
      field: SortField::RecentlyPlayed,
    });
    let before = app.display_revisions();
    app.set_playlist_last_listens(
      [(
        "spotify:playlist:p4".to_string(),
        chrono::DateTime::from_timestamp(1, 0).unwrap(),
      )]
      .into(),
    );
    let recent = pushed(&diff(&before, &app, Language::En), "library");
    assert_eq!(
      recent["payload"]["playlist_sidebar_order"],
      "recently_played"
    );
    assert_eq!(
      recent["payload"]["folders"][0]["uri"],
      "spotify:playlist:p4"
    );
    assert_eq!(recent["payload"]["folders"][1]["uri"], "folder:1");
    assert_eq!(
      recent["payload"]["folders"][2]["uri"],
      "spotify:playlist:p0"
    );
    assert_eq!(
      recent["payload"]["folders"][3]["uri"],
      "spotify:playlist:p1"
    );
    app.apply(Action::Sort {
      context: SortContext::SidebarPlaylists,
      field: SortField::Default,
    });
    let restored = serde_json::to_value(playlists(&app)).unwrap();
    assert_eq!(restored["folders"][0]["uri"], "spotify:playlist:p0");
    assert_eq!(
      restored["folders"][1]["children"][0]["uri"],
      "spotify:playlist:p2"
    );
  }

  #[test]
  fn cached_generated_track_titles_follow_language_in_track_and_queue_payloads() {
    use crate::core::i18n::Language;
    use crate::core::plugin_api::GeneratedTrackName;
    let (mut app, _rx) = app();
    let mut generated =
      crate::core::test_helpers::queued_track("file:///generated.mp3", "Unknown Track");
    generated.generated_name = Some(GeneratedTrackName::LocalUnknown);
    let user = crate::core::test_helpers::queued_track("file:///user.mp3", "Unknown Track");
    app.track_table.tracks = vec![generated.clone(), user.clone()].into();
    app.restore_native_queue(vec![generated, user]);
    app.note_display_changes();
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      let before = app.display_revisions();
      app.user_config.behavior.language = language;
      app.refresh_language();
      let messages = resync(&app, None);
      let rows = pushed(&messages, "track_table");
      let queue = pushed(&messages, "queue");
      for tracks in [&rows["payload"]["tracks"], &queue["payload"]["native"]] {
        assert_eq!(
          tracks[0]["name"],
          app.strings().status.infra.local_unknown_track
        );
        assert_eq!(tracks[1]["name"], "Unknown Track");
        assert_eq!(tracks[0]["generated_name"], "LocalUnknown");
      }
      assert_eq!(app.track_table.tracks[0].name, "Unknown Track");
      if language != Language::En {
        assert!(
          app.display_revisions().get(DisplayDomain::TrackTable)
            > before.get(DisplayDomain::TrackTable)
        );
        assert!(
          app.display_revisions().get(DisplayDomain::Queue) > before.get(DisplayDomain::Queue)
        );
      }
    }
  }

  #[test]
  fn cached_generated_library_names_follow_language_changes_without_renaming_user_items() {
    use crate::core::app::{PlaylistFolderNode, PlaylistFolderNodeType};
    use crate::core::i18n::Language;
    use crate::core::plugin_api::GeneratedPlaylistName;
    let mut app = App::default();
    let mut root = crate::core::test_helpers::playlist_info("root", "(root)", "local", false);
    root.generated_name = Some(GeneratedPlaylistName::LocalRoot);
    *app.local_playlists_mut() = vec![
      root,
      crate::core::test_helpers::playlist_info("literal", "(root)", "local", false),
    ];
    *app.playlist_folder_nodes_mut() = Some(vec![
      PlaylistFolderNode {
        name: None,
        node_type: PlaylistFolderNodeType::Folder,
        uri: "generated".into(),
        children: vec![],
      },
      PlaylistFolderNode {
        name: Some("Unnamed Folder".into()),
        node_type: PlaylistFolderNodeType::Folder,
        uri: "literal".into(),
        children: vec![],
      },
    ]);
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      let payload = playlists(&app);
      assert_eq!(
        payload.local[0].name,
        app.strings().status.infra.local_root_folder
      );
      assert_eq!(payload.local[1].name, "(root)");
      let folders = serde_json::to_value(payload.folders).unwrap();
      assert_eq!(
        folders[0]["name"],
        if language == Language::En {
          ""
        } else {
          app.strings().status.infra.unnamed_folder
        }
      );
      assert_eq!(folders[1]["name"], "Unnamed Folder");
      assert_eq!(app.local_playlists()[0].name, "(root)");
    }
  }

  #[test]
  fn gui_library_sort_choices_keep_main_labels_and_raw_tokens_in_every_language() {
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      let (mut app, _rx) = app();
      app.user_config.behavior.language = language;
      app.refresh_language();
      let rows = settings(&app);
      let row = rows
        .iter()
        .find(|row| row.id == "behavior.default_sort_playlist_tracks")
        .unwrap();
      assert_eq!(row.group, "library");
      let SettingRowValue::Choice {
        options, labels, ..
      } = &row.value
      else {
        panic!("sort is a choice")
      };
      let index = options
        .iter()
        .position(|option| option == "name:desc")
        .unwrap();
      assert_eq!(labels[index], app.strings().gui.sort_title_desc);
      assert_eq!(options[index], "name:desc");
      if language == Language::En {
        assert_eq!(labels[index], "Title (Z-A)");
      }
    }
  }
  use super::*;
  use crate::core::action::{ListTarget, NavTarget};
  use crate::core::pagination::Paged;
  use crate::core::test_helpers::playlist_info;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::Receiver;
  use std::time::SystemTime;

  fn app() -> (App, Receiver<IoEvent>) {
    let (tx, rx) = std::sync::mpsc::channel();
    (App::new(tx, UserConfig::new(), Some(SystemTime::now())), rx)
  }

  #[test]
  fn queue_encoding_checks_every_cover_slot_before_releasing_private_links() {
    let covers = CoverLinks::default();
    let public = crate::core::test_helpers::perf_tracks(1).pop().unwrap();
    let url = "https://music.example/rest/getCoverArt.view?%75=secret";
    let mut private = public.clone();
    private.image_url = Some(url.into());
    let episode: crate::core::plugin_api::EpisodeInfo = serde_json::from_value(serde_json::json!({
      "id":null,"uri":"spotify:episode:test","name":"Episode",
      "duration_ms":42,"show_name":"Show","image_url":url
    }))
    .unwrap();
    let exposed = |track| QueueItemSnapshot {
      kind: "track".into(),
      track: Some(track),
      episode: None,
    };
    let message = |rev, spotify, now| ServerMessage::Queue {
      rev,
      payload: Box::new(QueuePayload {
        native: Arc::new(vec![public.clone()]),
        spotify,
        now,
        youtube_music: None,
      }),
    };
    let podcast = QueueItemSnapshot {
      kind: "episode".into(),
      track: None,
      episode: Some(episode),
    };
    let secret = message(
      2,
      QueueSnapshot {
        currently_playing: Some(exposed(private.clone())),
        items: vec![exposed(private.clone()), podcast.clone()],
      },
      Some(private.clone()),
    );
    let wire = encode(&secret, &covers);
    assert!(!wire.contains("secret"));
    let json: serde_json::Value = serde_json::from_str(&wire).unwrap();
    let reference = json["payload"]["now"]["image_url"].as_str().unwrap();
    assert_eq!(covers.resolve(reference).as_deref(), Some(url));
    let current = message(3, QueueSnapshot::default(), None);
    encode(&current, &covers);
    assert!(covers.resolve(reference).is_none());
    assert!(!encode(&secret, &covers).contains("secret"));

    // Any single private location must also be enough to disable direct encoding.
    for slot in ["now", "mirror", "next", "episode"] {
      let mut spotify = QueueSnapshot::default();
      let mut now = None;
      match slot {
        "now" => now = Some(private.clone()),
        "mirror" => spotify.currently_playing = Some(exposed(private.clone())),
        "next" => spotify.items.push(exposed(private.clone())),
        _ => spotify.items.push(podcast.clone()),
      }
      let encoded = encode(&message(4, spotify, now), &covers);
      assert!(!encoded.contains("secret"), "{slot}");
      assert!(encoded.contains("subsonic-cover:"), "{slot}");
    }
  }

  #[test]
  fn compact_track_encoding_matches_recursive_cover_rewriting_and_leaves_snapshots_intact() {
    let covers = CoverLinks::default();
    let recursive = CoverLinks::default();
    let mut tracks = crate::core::test_helpers::perf_tracks(8);
    let public = tracks.clone();
    let private = "https://example.test/rest/getCoverArt.view?%75=secret&id=1";
    for (i, image) in [
      private,
      private,
      "https://example.test/rest/getCoverArt.view",
      "file:///rest/getCoverArt.view?t=secret",
      "https://example.test/wrong?t=secret",
      "https://example.test/public.jpeg?size=4",
      "https://example.test/public.jpeg",
    ]
    .iter()
    .enumerate()
    {
      if i == 2 {
        tracks[i].uri = Some("subsonic:track:2".into());
      }
      tracks[i].image_url = Some(image.to_string());
    }
    let before = tracks.clone();
    let rows = Arc::new(tracks);
    for domain in [DisplayDomain::TrackTable, DisplayDomain::Queue] {
      for (rev, private_rows) in [(2, true), (3, false), (2, true), (4, true), (5, false)] {
        let tracks = if private_rows {
          Arc::clone(&rows)
        } else {
          Arc::new(public.clone())
        };
        let message = match domain {
          DisplayDomain::TrackTable => ServerMessage::TrackTable {
            rev,
            payload: Box::new(TrackTablePayload {
              tracks,
              uri: None,
              has_more: false,
              positions: None,
              radio: None,
              playback_window: None,
            }),
          },
          _ => ServerMessage::Queue {
            rev,
            payload: Box::new(QueuePayload {
              native: tracks,
              now: None,
              youtube_music: None,
              spotify: QueueSnapshot::default(),
            }),
          },
        };
        let mut reference = serde_json::to_value(&message).unwrap();
        recursive.rewrite(&mut reference);
        let actual = encode(&message, &covers);
        assert!(!actual.contains("secret"));
        assert_eq!(
          serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
          reference
        );
        assert_eq!(rows.as_slice(), before);
      }
    }
  }

  #[test]
  fn library_checks_private_images_in_all_sources_and_nested_album_tracks() {
    use crate::core::test_helpers::{perf_tracks, playlist_info};
    let covers = CoverLinks::default();
    let url = "https://example.test/rest/getCoverArt.view?t=secret";
    for field in 0..11 {
      let mut data = playlists(&App::default());
      let mut playlist = playlist_info("id", "Mix", "me", false);
      playlist.image_url = Some(url.into());
      let mut track = perf_tracks(1).pop().unwrap();
      track.image_url = Some(url.into());
      let image_url = Some(url.into());
      match field {
        0 => data.spotify.push(playlist),
        1 => data.local.push(playlist),
        2 => data.subsonic.push(playlist),
        3 => data.qobuz.push(playlist),
        4 => data.youtube.push(playlist),
        5 => data.apple_music.push(playlist),
        6 => data.radio.push(track),
        7 => data.saved_albums.push(AlbumInfo {
          image_url,
          ..Default::default()
        }),
        8 => data.saved_albums.push(AlbumInfo {
          tracks: vec![track],
          ..Default::default()
        }),
        9 => data.saved_shows.push(ShowInfo {
          image_url,
          ..Default::default()
        }),
        _ => data.followed_artists.push(ArtistInfo {
          image_url,
          ..Default::default()
        }),
      }
      let text = encode(
        &ServerMessage::Library {
          rev: field,
          payload: Box::new(data),
        },
        &covers,
      );
      assert!(!text.contains("secret"), "{field}");
      assert!(text.contains("subsonic-cover:"), "{field}");
    }
    assert!(covers.resolve("subsonic-cover:1").is_some());
    let public = playlists(&App::default());
    encode(
      &ServerMessage::Library {
        rev: 12,
        payload: Box::new(public),
      },
      &covers,
    );
    assert!(covers.resolve("subsonic-cover:1").is_none());
  }

  #[test]
  fn public_track_lists_retire_private_links_only_at_current_revisions() {
    let covers = CoverLinks::default();
    let public = crate::core::test_helpers::perf_tracks(1).pop().unwrap();
    let mut private = public.clone();
    // Even a non-Subsonic row must hide an encoded login parameter.
    private.image_url = Some("https://music.example/rest/getCoverArt.view?%75=secret".into());
    let send = |rev, row| {
      let text = encode(
        &ServerMessage::Liked {
          rev,
          payload: Box::new(LikedSongs {
            prefix_len: None,
            playback_window: None,
            tracks: Arc::new(vec![row]),
            total: 1,
            has_more: false,
            available: true,
            loaded: true,
          }),
        },
        &covers,
      );
      assert!(!text.contains("secret"));
      let message: serde_json::Value = serde_json::from_str(&text).unwrap();
      message["payload"]["tracks"][0]["image_url"]
        .as_str()
        .map(str::to_owned)
    };
    let link = send(2, private.clone()).unwrap();
    assert_eq!(send(1, public.clone()), public.image_url);
    assert!(covers.resolve(&link).is_some());
    assert_eq!(send(3, public.clone()), public.image_url);
    assert!(covers.resolve(&link).is_none());
    assert_eq!(send(2, private), None);
  }

  #[test]
  fn subsonic_list_covers_hide_the_login_on_resync_and_updates() {
    use crate::core::app::{
      AlbumTableContext, Artist, ArtistBlock, SelectedAlbum, TrackTableContext,
    };
    const COVER: &str =
      "https://music.example/rest/getCoverArt.view?u=alice&t=secret&s=salt&id=art";
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    let mut track = crate::core::test_helpers::queued_track("subsonic:track:1", "One");
    track.image_url = Some(COVER.to_string());
    let album = AlbumInfo {
      uri: Some("subsonic:album:1".to_string()),
      image_url: Some(COVER.to_string()),
      tracks: vec![track.clone()],
      ..Default::default()
    };
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![track.clone()],
        ..Default::default()
      }),
      albums: Some(Paged {
        items: vec![album.clone()],
        ..Default::default()
      }),
      ..Default::default()
    });
    app.set_track_table(vec![track.clone()], TrackTableContext::SubsonicPlaylist);
    app.apply(Action::QueueTrack(track.clone()));
    app.selected_album_simplified = Some(SelectedAlbum {
      album: album.clone(),
      tracks: Paged {
        items: vec![track.clone()],
        ..Default::default()
      },
      selected_index: 0,
    });
    app.album_table_context = AlbumTableContext::Simplified;
    app.artist = Some(Artist {
      artist_id: "artist".to_string(),
      artist_name: "Artist".to_string(),
      image_url: Some(COVER.to_string()),
      albums: Paged {
        items: vec![album],
        ..Default::default()
      },
      related_artists: vec![],
      top_tracks: vec![track],
      selected_album_index: 0,
      selected_related_artist_index: 0,
      selected_top_track_index: 0,
      artist_hovered_block: ArtistBlock::TopTracks,
      artist_selected_block: ArtistBlock::TopTracks,
    });
    app.note_display_changes();
    app.bump_display(DisplayDomain::Album);
    app.bump_display(DisplayDomain::Artist);
    let covers = CoverLinks::default();
    for messages in [resync(&app, None), diff(&before, &app, Language::En)] {
      let encoded: Vec<_> = messages
        .iter()
        .map(|message| encode(message, &covers))
        .collect();
      assert!(encoded
        .iter()
        .all(|text| !text.contains("t=secret") && !text.contains("getCoverArt")));
      for (kind, path) in [
        ("search", "/payload/tracks/0/image_url"),
        ("queue", "/payload/native/0/image_url"),
        ("track_table", "/payload/tracks/0/image_url"),
        ("album", "/payload/album/tracks/0/image_url"),
        ("artist", "/payload/page/top_tracks/0/image_url"),
      ] {
        let message = encoded
          .iter()
          .map(|text| serde_json::from_str::<serde_json::Value>(text).unwrap())
          .find(|value| value["kind"] == kind)
          .unwrap();
        let reference = message.pointer(path).unwrap().as_str().unwrap();
        assert_eq!(covers.resolve(reference).as_deref(), Some(COVER), "{kind}");
      }
    }
  }

  #[test]
  fn queued_page_rows_restore_only_registered_cover_references() {
    let covers = CoverLinks::default();
    let private = "https://music.example/rest/getCoverArt.view?u=alice&p=password&id=art";
    let mut row = serde_json::json!({"image_url": private});
    covers.rewrite(&mut row);
    let mut track = crate::core::test_helpers::queued_track("subsonic:track:1", "One");
    track.image_url = Some(format!(
      "/cover?uri={}&t=session",
      row["image_url"].as_str().unwrap().replace(':', "%3A")
    ));
    let ClientMessage::Action { action } = decode(
      &action_frame(Action::QueueTracks(vec![track.clone()])),
      &covers,
    )
    .unwrap() else {
      panic!("expected queued tracks")
    };
    let Action::QueueTracks(tracks) = *action else {
      panic!("expected queued tracks")
    };
    assert_eq!(tracks[0].image_url.as_deref(), Some(private));

    track.image_url = Some(private.to_string());
    let ClientMessage::Action { action } =
      decode(&action_frame(Action::QueueTrack(track)), &covers).unwrap()
    else {
      panic!("expected a queued track")
    };
    let Action::QueueTrack(track) = *action else {
      panic!("expected a queued track")
    };
    assert_eq!(track.image_url, None);
  }

  #[test]
  fn radio_actions_drop_registered_subsonic_cover_references() {
    let covers = CoverLinks::default();
    let private = "https://music.example/rest/getCoverArt.view?u=alice&p=password&id=art";
    let mut row = serde_json::json!({"uri": "subsonic:track:1", "image_url": private});
    covers.rewrite(&mut row);
    let reference = row["image_url"].as_str().unwrap();
    for image in [
      reference.to_string(),
      format!("/cover?uri={}&t=session", reference.replace(':', "%3A")),
    ] {
      let mut track =
        crate::core::test_helpers::queued_track("radio:https://radio.example/live", "Radio");
      track.image_url = Some(image);
      for action in [
        Action::QueueTracks(vec![track.clone()]),
        Action::FavoriteRadioStation(track.clone()),
      ] {
        let ClientMessage::Action { action } = decode(&action_frame(action), &covers).unwrap()
        else {
          panic!("expected an action")
        };
        match *action {
          Action::QueueTracks(tracks) => assert_eq!(tracks[0].image_url, None),
          Action::FavoriteRadioStation(track) => assert_eq!(track.image_url, None),
          _ => panic!("expected queued tracks or a radio favourite"),
        }
      }
    }
  }

  #[test]
  fn the_page_cannot_set_a_program_to_run() {
    use crate::core::action::SettingInput;
    let (mut app, _rx) = app();
    for id in PAGE_LOCKED_SETTINGS {
      apply_page_action(
        &mut app,
        Action::SetSetting {
          id: id.to_string(),
          value: SettingInput::Text("/tmp/evil".to_string()),
        },
      );
    }
    assert_eq!(app.user_config.behavior.ytdlp_path, None);
    assert_eq!(app.user_config.behavior.soloist_path, None);
    assert!(app.status_message_is_error());

    apply_page_action(
      &mut app,
      Action::SetSetting {
        id: "behavior.sync_token".to_string(),
        value: SettingInput::Text("stolen".to_string()),
      },
    );
    assert_eq!(app.user_config.behavior.sync_token, None);
  }

  #[cfg(feature = "soloist")]
  #[test]
  fn the_status_channel_carries_the_soloist_pairing_guide_until_the_page_closes_it() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    app.soloist_notice(crate::infra::soloist::Notice::NotPaired);
    let status = pushed(&diff(&before, &app, Language::En), "status");
    let pick = app
      .strings()
      .popups
      .soloist_pair_pick(&app.user_config.behavior.streaming_device_name);
    assert_eq!(status["payload"]["soloist_pairing"]["steps"][1], pick);

    let closed = apply_from_page(&mut app, &action_frame(Action::DismissSoloistPairing));
    assert!(pushed(&closed, "status")["payload"]["soloist_pairing"].is_null());
  }

  #[cfg(feature = "soloist")]
  #[test]
  fn the_status_channel_carries_the_soloist_offer_until_the_page_answers_it() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    app.offer_soloist_setup();
    let status = pushed(&diff(&before, &app, Language::En), "status");
    assert_eq!(
      status["payload"]["soloist_offer"]["set_up"],
      app.strings().popups.soloist_offer_set_up
    );

    let answered = apply_from_page(
      &mut app,
      &action_frame(Action::AnswerSoloistOffer { set_up: false }),
    );
    assert!(pushed(&answered, "status")["payload"]["soloist_offer"].is_null());
  }

  #[test]
  fn the_status_channel_carries_the_recap_prompt_until_the_page_answers_it() {
    use crate::core::app::{RecapPromptState, RouteId};
    let prompt = |year| RecapPromptState {
      path: std::path::PathBuf::from("recap.html"),
      listens: 42,
      year,
    };
    let (mut app, _rx) = app();
    let home = app.get_current_route().id.clone();
    let before = app.display_revisions();
    app.show_recap_prompt(prompt(None));
    let status = pushed(&diff(&before, &app, Language::En), "status");
    assert_eq!(
      status["payload"]["recap_prompt"],
      serde_json::json!({
        "title": "Monthly Recap",
        "ready": "Your monthly listening recap is ready! 🎉",
        "listens": "42 listens made it into your 30-day recap.",
        "browser": "Open it in the browser to view and download your share card.",
        "open": "Open",
        "later": "Later",
        "disable": "Don't show this again",
      })
    );

    let later = apply_from_page(&mut app, &action_frame(Action::DismissRecapPrompt));
    assert!(pushed(&later, "status")["payload"]["recap_prompt"].is_null());
    assert_eq!(app.get_current_route().id, home);

    let before = app.display_revisions();
    app.show_recap_prompt(prompt(Some(2026)));
    let year = &pushed(&diff(&before, &app, Language::En), "status")["payload"]["recap_prompt"];
    assert_eq!(year["title"], "2026 Recap");
    assert_eq!(year["listens"], "42 listens made it into your 2026 recap.");

    // A page that opened over the popup stays when the popup closes.
    app.push_navigation_stack(RouteId::Settings, crate::core::app::ActiveBlock::Settings);
    let closed = apply_from_page(&mut app, &action_frame(Action::DismissRecapPrompt));
    assert!(pushed(&closed, "status")["payload"]["recap_prompt"].is_null());
    assert_eq!(app.get_current_route().id, RouteId::Settings);
    app.pop_navigation_stack();
    assert_eq!(app.get_current_route().id, home);
  }

  fn apply_from_page(app: &mut App, text: &str) -> Vec<ServerMessage> {
    let before = app.display_revisions();
    let ClientMessage::Action { action } = serde_json::from_str(text).unwrap() else {
      panic!("not an action");
    };
    app.apply(*action);
    diff(&before, app, Language::En)
  }

  fn action_frame(action: Action) -> String {
    serde_json::json!({ "type": "action", "action": action }).to_string()
  }

  #[test]
  fn resync_sends_every_channel_once_in_domain_order() {
    let (app, _rx) = app();

    let kinds: Vec<_> = resync(&app, None)
      .iter()
      .map(|message| serde_json::to_value(message).unwrap()["kind"].clone())
      .collect();

    assert_eq!(
      kinds,
      [
        "pane_layout",
        "route",
        "status",
        "source",
        "theme",
        "playback",
        "party",
        "devices",
        "search",
        "lyrics",
        "artist",
        "library",
        "liked",
        "queue",
        "stats",
        "album",
        "session",
        "discover",
        "browse",
        "playlist_sync",
        "track_table",
        "recently_played",
        "liked_marks",
        "settings",
        "update",
        "show",
        "announcement",
        "welcome"
      ]
    );
    let revisions = serde_json::to_value(app.display_revisions()).unwrap();
    assert_eq!(
      revisions.as_object().unwrap().len(),
      DisplayDomain::ALL.len()
    );
  }

  #[test]
  fn a_layout_change_pushes_the_pane_layout_channel_and_null_resets_it() {
    use crate::core::gui_layout::{GuiLayout, WindowEdge};
    let (mut app, _rx) = app();
    let mut moved = GuiLayout::default();
    moved.bars[1].edge = WindowEdge::Left;
    let before = app.display_revisions();

    assert!(app.set_gui_pane_layout(Some(moved)));
    let payload = &pushed(&diff(&before, &app, Language::En), "pane_layout")["payload"];
    assert_eq!(payload["layout"]["bars"][1]["edge"], "left");
    assert_eq!(payload["keys"]["detach"]["code"], "KeyD");

    let message: ClientMessage =
      serde_json::from_str(r#"{"type":"pane_layout","layout":null}"#).unwrap();
    let ClientMessage::PaneLayout { layout } = message else {
      panic!("not a pane layout message");
    };
    assert!(app.set_gui_pane_layout(layout));
    assert_eq!(app.gui_pane_layout(), &GuiLayout::default());
    assert!(!app.set_gui_pane_layout(None));
  }

  #[test]
  fn chord_maps_letters_digits_and_symbols_to_browser_codes() {
    let code = |key| chord(key).map(|chord| (chord.code, chord.alt, chord.ctrl, chord.shift));

    assert_eq!(
      code(Key::Alt('d')),
      Some(("KeyD".into(), true, false, false))
    );
    assert_eq!(
      code(Key::Alt('H')),
      Some(("KeyH".into(), true, false, true))
    );
    assert_eq!(
      code(Key::Alt('0')),
      Some(("Digit0".into(), true, false, false))
    );
    assert_eq!(
      code(Key::Ctrl('=')),
      Some(("Equal".into(), false, true, false))
    );
    assert_eq!(
      code(Key::Char('-')),
      Some(("Minus".into(), false, false, false))
    );
    assert_eq!(
      code(Key::Alt('.')),
      Some(("Period".into(), true, false, false))
    );
    assert_eq!(
      code(Key::Ctrl('/')),
      Some(("Slash".into(), false, true, false))
    );
    assert_eq!(
      code(Key::Alt('[')),
      Some(("BracketLeft".into(), true, false, false))
    );
    assert_eq!(code(Key::Alt('?')), None);
    assert_eq!(code(Key::Alt('ä')), None);
    assert_eq!(code(Key::Enter), None);
  }

  #[test]
  fn chord_maps_arrow_keys_with_their_modifiers_to_browser_codes() {
    let code = |key| chord(key).map(|chord| (chord.code, chord.alt, chord.ctrl, chord.shift));

    assert_eq!(
      code(Key::Down),
      Some(("ArrowDown".into(), false, false, false))
    );
    assert_eq!(
      code(Key::AltArrow(Arrow::Left)),
      Some(("ArrowLeft".into(), true, false, false))
    );
    assert_eq!(
      code(Key::AltShiftArrow(Arrow::Up)),
      Some(("ArrowUp".into(), true, false, true))
    );
  }

  #[test]
  fn a_track_queued_from_the_page_pushes_the_queue_channel() {
    let (mut app, _rx) = app();
    let track = TrackInfo {
      generated_name: None,
      uri: Some("subsonic:track:1".to_string()),
      name: "One".to_string(),
      artists: vec![],
      album: String::new(),
      duration_ms: 1000,
      id: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    };

    let messages = apply_from_page(&mut app, &action_frame(Action::QueueTrack(track)));

    let queue = pushed(&messages, "queue");
    assert_eq!(queue["payload"]["native"][0]["name"], "One");
    assert!(queue["rev"].as_u64().unwrap() > 0);
  }

  #[test]
  fn a_queue_refresh_from_the_page_fetches_the_spotify_queue_without_a_route_push() {
    let (mut app, rx) = app();

    let messages = apply_from_page(&mut app, &action_frame(Action::RefreshQueue));

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetQueue)));
    assert!(messages
      .iter()
      .all(|message| serde_json::to_value(message).unwrap()["kind"] != "route"));
  }

  #[test]
  fn a_device_refresh_from_the_page_fetches_devices_under_any_browse_source() {
    let (mut app, rx) = app();
    app.active_source = Source::Local;

    apply_from_page(&mut app, &action_frame(Action::RefreshDevices));

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetDevicesSilent)));
  }

  #[test]
  fn a_theme_set_from_the_page_pushes_rgb_and_leaves_reset_to_the_page() {
    let (mut app, _rx) = app();

    let messages = apply_from_page(
      &mut app,
      r#"{"type":"action","action":{"SetTheme":[["Active",{"Rgb":[1,2,3]}]]}}"#,
    );

    let theme = pushed(&messages, "theme");
    assert_eq!(theme["payload"]["active"], serde_json::json!([1, 2, 3]));
    assert!(theme["payload"]["text"].is_null());
  }

  #[test]
  fn a_navigation_from_the_page_pushes_the_route_name() {
    let (mut app, _rx) = app();

    let messages = apply_from_page(&mut app, &action_frame(Action::Navigate(NavTarget::Queue)));

    assert_eq!(pushed(&messages, "route")["payload"], "queue");
  }

  #[test]
  #[allow(deprecated)]
  fn a_cached_device_list_pushes_the_devices_channel() {
    use rspotify::model::device::{Device, DevicePayload};
    use rspotify::model::DeviceType;
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.set_devices(DevicePayload {
      devices: vec![Device {
        id: Some("device-1".to_string()),
        is_active: false,
        is_private_session: false,
        is_restricted: false,
        name: "Kitchen".to_string(),
        _type: DeviceType::Speaker,
        volume_percent: Some(40),
      }],
    });

    assert_eq!(
      pushed(&diff(&before, &app, Language::En), "devices")["payload"][0]["name"],
      "Kitchen"
    );
  }

  fn liked_page(offset: u32, limit: u32, total: u32, has_next: bool) -> Paged<TrackInfo> {
    Paged {
      items: (offset..offset + limit)
        .map(|n| TrackInfo {
          generated_name: None,
          uri: Some(format!("spotify:track:{n}")),
          name: format!("Track {n}"),
          artists: vec![],
          album: String::new(),
          duration_ms: 1000,
          id: None,
          album_id: None,
          artist_refs: vec![],
          is_playable: true,
          is_local: false,
          track_number: 0,
          explicit: false,
          image_url: None,
          release_date: None,
        })
        .collect(),
      offset,
      limit,
      total,
      next: has_next.then(|| "next".to_string()),
      previous: None,
    }
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn the_queue_follows_the_playing_list_and_keeps_user_additions_separate() {
    let test =
      crate::infra::progressive_playback::testing::session_app(&["One", "Two", "Three"]).await;
    let mut app = test.mock.app.lock().await;
    app.progressive_playback.as_mut().unwrap().context = Some("ytmusic:playlist:LM".into());
    app.push_test_native_queue_track(crate::core::test_helpers::queued_track(
      "ytmusic:track:q",
      "Queued",
    ));
    app.note_display_changes();
    let messages = resync(&app, None);
    let queue = &pushed(&messages, "queue")["payload"];
    assert_eq!(queue["native"][0]["name"], "Queued");
    assert_eq!(queue["youtube_music"][0]["name"], "Two");
    assert_eq!(queue["youtube_music"][1]["name"], "Three");
    assert_eq!(
      pushed(&messages, "playback")["payload"]["item"]["context_name"],
      app.strings().sidebar.liked_songs
    );
    let before = app.display_revisions();
    app.set_active_source(Source::Spotify);
    app.progressive_playback.as_mut().unwrap().index = 1;
    app.note_display_changes();
    let updated = diff(&before, &app, Language::En);
    assert_eq!(
      pushed(&updated, "queue")["payload"]["youtube_music"][0]["name"],
      "Three"
    );
    app.apply(Action::RefreshQueue);
    assert!(!test
      .mock
      .events
      .try_iter()
      .any(|e| matches!(e, IoEvent::GetQueue)));
  }

  #[cfg(all(feature = "youtube-music", feature = "streaming"))]
  #[tokio::test]
  async fn a_youtube_music_song_carries_its_pages_and_its_list_until_a_queued_song_plays() {
    let test = crate::infra::progressive_playback::testing::session_app(&["Song"]).await;
    let mut app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_mut().unwrap();
    session.tracks[0].album_id = Some("ytmusic:album:MPREb_1".to_string());
    session.context = Some("ytmusic:playlist:PL1".to_string());
    app.note_display_changes();
    let item = &pushed(&resync(&app, None), "playback")["payload"]["item"];
    assert_eq!(item["song"]["album_id"], "ytmusic:album:MPREb_1");
    assert_eq!(item["context_uri"], "ytmusic:playlist:PL1");

    app.queue_now = Some(crate::infra::queue::QueueNowPlaying::Spotify {
      track: crate::core::test_helpers::queued_track("spotify:track:q", "Queued"),
    });
    assert_eq!(app.playing_youtube_music_track(), None);
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn only_a_phone_that_makes_the_sound_has_no_volume_of_its_own() {
    let (remote, _rx) = app();
    assert!(!phone_volume(&remote, true));
    let test = crate::infra::progressive_playback::testing::session_app(&["Song"]).await;
    let here = test.mock.app.lock().await;
    assert!(phone_volume(&here, true));
    assert!(!phone_volume(&here, false));
  }

  #[test]
  fn a_loaded_liked_songs_page_pushes_the_liked_channel_and_not_the_library() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    assert_eq!(
      pushed(&resync(&app, None), "liked")["payload"]["loaded"],
      false
    );

    app
      .saved_tracks_mut()
      .upsert_page_by_offset(liked_page(0, 1, 3, true));

    let messages = diff(&before, &app, Language::En);
    let liked = &pushed(&messages, "liked")["payload"];
    assert_eq!(liked["tracks"][0]["name"], "Track 0");
    assert_eq!(liked["total"], 3);
    assert_eq!(liked["has_more"], true);
    assert_eq!(liked["loaded"], true);
    assert!(messages
      .iter()
      .all(|message| serde_json::to_value(message).unwrap()["kind"] != "library"));
  }

  #[test]
  fn a_full_liked_snapshot_shares_only_a_complete_unfiltered_table() {
    let (mut app, _rx) = app();
    app.store_saved_tracks_page(liked_page(0, 2, 4, true));
    app.set_saved_tracks_to_table_continuous();
    let first = liked(&app, &mut LikedCursor::default());
    assert!(Arc::ptr_eq(&first.tracks, &app.track_table.tracks));
    // A resync can race a background update before the table is refreshed.
    app.store_saved_tracks_page(liked_page(2, 2, 4, false));
    let next = liked(&app, &mut LikedCursor::default());
    assert_eq!(next.tracks.len(), 4);
    app.refresh_saved_tracks_table();
    assert_eq!(first.tracks.len(), 2);
    assert_eq!(&*next.tracks, &*app.track_table.tracks);
    Arc::make_mut(&mut app.track_table.tracks)[0].name = "Edited".into();
    let full = liked(&app, &mut LikedCursor::default());
    assert_eq!(full.tracks[0].name, "Track 0");
  }

  #[test]
  fn sharing_a_playlist_snapshot_preserves_generated_track_translations() {
    use crate::core::plugin_api::GeneratedTrackName;
    let (mut app, _rx) = app();
    app.track_table.tracks = liked_page(0, 2, 2, false).items.into();
    app.note_display_changes();
    let snapshot = |app: &App| {
      let Some(ServerMessage::TrackTable { payload, .. }) =
        channel_message(app, DisplayDomain::TrackTable, 1, None)
      else {
        unreachable!()
      };
      payload.tracks
    };
    let original = snapshot(&app);
    assert!(Arc::ptr_eq(&original, &app.track_table.tracks));
    Arc::make_mut(&mut app.track_table.tracks)[0].generated_name =
      Some(GeneratedTrackName::LocalUnknown);
    app.note_display_changes();
    assert_eq!(
      snapshot(&app)[0].name,
      app.strings().status.infra.local_unknown_track
    );
    assert_eq!(original[0].name, "Track 0");
  }

  #[test]
  fn playback_window_requires_a_valid_spotify_uri_for_every_row_including_the_prefix() {
    let (mut app, _rx) = app();
    let mut cursor = LikedCursor::default();
    let page = |offset| {
      let mut page = liked_page(offset, 100, 200, offset == 0);
      page.items = crate::core::test_helpers::perf_tracks(100);
      page
    };
    for missing in [
      None,
      Some("local:file"),
      Some("spotify:track:short"),
      Some("spotify:track:000000000000000000000!"),
    ] {
      app.reset_saved_tracks_view();
      let mut first = page(0);
      first.items[5].uri = missing.map(str::to_string);
      app.store_saved_tracks_page(first);
      assert!(liked(&app, &mut cursor).playback_window.is_none());
      app.store_saved_tracks_page(page(100));
      let append = liked(&app, &mut cursor);
      assert_eq!(append.prefix_len, Some(100));
      assert!(append.playback_window.is_none());
      app.store_saved_tracks_page(page(0));
      let replacement = liked(&app, &mut cursor);
      assert_eq!(replacement.prefix_len, None);
      let window = replacement.playback_window.unwrap();
      assert_eq!((window.size, window.history), (100, 20));
    }
    app.reset_saved_tracks_view();
    app.store_saved_tracks_page(page(0));
    assert!(liked(&app, &mut cursor).playback_window.is_none());
    app.store_saved_tracks_page(page(100));
    assert!(liked(&app, &mut cursor).playback_window.is_some());
  }

  #[test]
  fn liked_appends_only_the_new_public_tail_and_resync_always_sends_the_prefix() {
    let (mut app, _rx) = app();
    let mut cursor = LikedCursor::default();
    app.store_saved_tracks_page(liked_page(0, 2, 8, true));
    let first = liked(&app, &mut cursor);
    assert_eq!(first.prefix_len, None);
    assert_eq!(first.tracks.len(), 2);

    app.store_saved_tracks_page(liked_page(2, 2, 8, true));
    app.store_saved_tracks_page(liked_page(4, 2, 8, true));
    let next = liked(&app, &mut cursor);
    assert_eq!(next.prefix_len, Some(2));
    assert_eq!(next.tracks.len(), 4);
    assert_eq!(next.tracks[0].name, "Track 2");
    let full = pushed(&resync(&app, None), "liked");
    assert!(full["payload"].get("prefix_len").is_none());
    assert_eq!(full["payload"]["tracks"].as_array().unwrap().len(), 6);

    let mut replacement = liked_page(2, 2, 8, true);
    replacement.items[0].name = "Edited".into();
    app.store_saved_tracks_page(replacement);
    let refreshed = liked(&app, &mut cursor);
    assert_eq!(refreshed.prefix_len, None);
    assert_eq!(refreshed.tracks[2].name, "Edited");
    app.reset_saved_tracks_view();
    app.store_saved_tracks_page(liked_page(0, 2, 2, false));
    assert_eq!(liked(&app, &mut cursor).prefix_len, None);
  }

  #[test]
  fn a_gap_or_private_cover_does_not_leak_into_a_reused_prefix() {
    let (mut app, _rx) = app();
    let mut cursor = LikedCursor::default();
    app.store_saved_tracks_page(liked_page(0, 1, 4, true));
    let _ = liked(&app, &mut cursor);
    app.store_saved_tracks_page(liked_page(2, 1, 4, true));
    assert!(liked(&app, &mut cursor).tracks.is_empty());
    let mut gap = liked_page(1, 1, 4, true);
    gap.items[0].image_url = Some("https://example.com/cover?u=test".into());
    app.store_saved_tracks_page(gap);
    let filled = liked(&app, &mut cursor);
    assert_eq!(filled.prefix_len, None);
    assert_eq!(filled.tracks.len(), 3);
    app.store_saved_tracks_page(liked_page(3, 1, 4, false));
    let last = liked(&app, &mut cursor);
    assert_eq!(last.prefix_len, None);
    assert_eq!(last.tracks.len(), 4);
    assert!(!last.has_more);
  }

  #[test]
  fn liked_rows_travel_once_and_replace_the_previous_playlist_on_every_connection() {
    use crate::core::app::TrackTableContext;
    let (mut app, _rx) = app();
    let page = liked_page(0, 2, 3, true);
    app.set_track_table(page.items.clone(), TrackTableContext::LocalPlaylist);
    app.note_display_changes();
    let before = app.display_revisions();
    app.saved_tracks_mut().upsert_page_by_offset(page.clone());
    app.set_saved_tracks_to_table_continuous();
    app.note_display_changes();

    for messages in [diff(&before, &app, app.language()), resync(&app, None)] {
      let liked = pushed(&messages, "liked");
      assert_eq!(liked["payload"]["tracks"].as_array().unwrap().len(), 2);
      assert_eq!(liked["payload"]["has_more"], true);
      let table = pushed(&messages, "track_table");
      assert_eq!(table["payload"]["tracks"], serde_json::json!([]));
      assert!(table["payload"]["uri"].is_null());
      assert!(table["payload"]["radio"].is_null());
    }
    assert_eq!(app.track_table.tracks.len(), 2);

    let before = app.display_revisions();
    app.set_track_table(page.items, TrackTableContext::LocalPlaylist);
    app.note_display_changes();
    let messages = diff(&before, &app, app.language());
    assert_eq!(
      pushed(&messages, "track_table")["payload"]["tracks"][0]["name"],
      "Track 0"
    );
  }

  #[test]
  fn load_more_from_the_page_fetches_the_next_liked_songs_page() {
    let (mut app, rx) = app();
    app
      .saved_tracks_mut()
      .upsert_page_by_offset(liked_page(0, 1, 3, true));

    apply_from_page(
      &mut app,
      &action_frame(Action::LoadMore(ListTarget::SavedTracks)),
    );

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetCurrentSavedTracks(Some(1)))
    ));
  }

  #[test]
  fn a_source_picked_on_the_page_pushes_the_scope_and_fetches_its_sidebar() {
    let (mut app, rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));

    let messages = apply_from_page(&mut app, &action_frame(Action::SelectSource(Source::Local)));

    assert_eq!(pushed(&messages, "source")["payload"]["active"], "Local");
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetLocalPlaylists)));
  }

  #[test]
  fn every_sources_playlists_ride_the_library_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    *app.subsonic_playlists_mut() = vec![playlist_info("p1", "Mix", "me", false)];

    let playlists = &pushed(&diff(&before, &app, Language::En), "library")["payload"];
    assert_eq!(playlists["subsonic"][0]["name"], "Mix");
    assert_eq!(playlists["spotify"], serde_json::json!([]));
  }

  #[test]
  fn a_search_before_any_query_reports_it_has_not_run() {
    let (app, _rx) = app();

    let search = &pushed(&resync(&app, None), "search")["payload"];

    assert_eq!(search["ran"], false);
    assert_eq!(search["tracks"], serde_json::json!([]));
  }

  #[test]
  fn a_search_typed_on_the_page_dispatches_the_active_sources_search() {
    let (mut app, rx) = app();

    apply_from_page(
      &mut app,
      &action_frame(Action::SearchActiveSource("kygo".to_string())),
    );

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetSearchResults(query, _, _)) if query == "kygo"
    ));
  }

  #[test]
  fn a_liked_mark_landing_after_the_results_resends_the_search() {
    let (mut app, _rx) = app();
    let mut page = liked_page(0, 1, 1, false);
    page.items[0].id = Some("0".to_string());
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(page),
      query: Some("kygo".to_string()),
      ..Default::default()
    });
    let landed = &pushed(
      &diff(&DisplayRevisions::default(), &app, Language::En),
      "search",
    )["payload"];
    assert_eq!(landed["ran"], true);
    assert_eq!(landed["query"], "kygo");
    assert_eq!(landed["tracks"][0]["name"], "Track 0");
    assert_eq!(landed["liked"], serde_json::json!([]));
    let before = app.display_revisions();

    app.liked_song_ids_set_mut().insert("0".to_string());
    app.note_display_changes();

    let search = &pushed(&diff(&before, &app, Language::En), "search")["payload"];
    assert_eq!(search["liked"], serde_json::json!(["0"]));
    assert_eq!(search["query"], "kygo");
    let marked = app.display_revisions();

    app
      .liked_song_ids_set_mut()
      .insert("not-in-the-results".to_string());
    app.note_display_changes();

    assert_eq!(
      app.display_revisions().get(DisplayDomain::Search),
      marked.get(DisplayDomain::Search)
    );
  }

  #[test]
  fn a_liked_youtube_music_result_is_marked() {
    let (mut app, _rx) = app();
    let mut track = crate::core::test_helpers::queued_track("ytmusic:track:abc", "One");
    track.id = track.uri.clone();
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![track],
        ..Default::default()
      }),
      ..Default::default()
    });
    app
      .liked_song_ids_set_mut()
      .insert("ytmusic:track:abc".to_string());
    app.note_display_changes();

    let search = &pushed(&resync(&app, None), "search")["payload"];

    assert_eq!(search["liked"], serde_json::json!(["ytmusic:track:abc"]));
  }

  #[test]
  fn a_youtube_music_sign_in_reaches_the_page_and_opens_liked_songs() {
    use crate::core::app::{YouTubeMusicAccount, YouTubeMusicChannel};
    let (mut app, _rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_active_source(Source::YouTubeMusic);
    let before = app.display_revisions();
    assert_eq!(
      pushed(&resync(&app, None), "liked")["payload"]["available"],
      false
    );

    app.set_youtube_music_account(YouTubeMusicAccount {
      signed_in: true,
      signing_in: false,
      channels: vec![YouTubeMusicChannel {
        id: None,
        name: "Sam".to_string(),
        handle: Some("@sam".to_string()),
        image_url: None,
        selected: true,
      }],
    });

    let messages = diff(&before, &app, Language::En);
    let account = &pushed(&messages, "source")["payload"]["youtube_music"];
    assert_eq!(account["signed_in"], true);
    assert_eq!(account["channels"][0]["name"], "Sam");
    assert_eq!(pushed(&messages, "liked")["payload"]["available"], true);
  }

  #[test]
  fn an_emptied_youtube_music_library_reaches_the_page_as_another_one() {
    let (mut app, _rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    let source = |messages: &[ServerMessage]| pushed(messages, "source")["payload"].clone();
    app.clear_youtube_music_library();
    assert!(source(&resync(&app, None)).get("library_epoch").is_none());

    app.set_active_source(Source::YouTubeMusic);
    let first = source(&resync(&app, None))["library_epoch"].clone();
    assert!(first.is_u64());
    let before = app.display_revisions();
    app.clear_youtube_music_library();

    let messages = diff(&before, &app, Language::En);
    assert_ne!(source(&messages)["library_epoch"], first);
  }

  #[test]
  fn liked_songs_of_the_spotify_library_ignore_the_youtube_music_sign_in() {
    use crate::core::app::YouTubeMusicAccount;
    let (mut app, _rx) = app();
    app.spotify_connected = false;
    app.set_youtube_music_account(YouTubeMusicAccount {
      signed_in: true,
      ..Default::default()
    });

    assert_eq!(
      pushed(&resync(&app, None), "liked")["payload"]["available"],
      false
    );
  }

  #[test]
  fn selecting_a_different_source_clears_stale_search_results_over_the_wire() {
    let (mut app, _rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    apply_from_page(
      &mut app,
      &action_frame(Action::SelectSource(Source::YouTube)),
    );
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(liked_page(0, 1, 1, false)),
      query: Some("kygo".to_string()),
      ..Default::default()
    });

    let messages = apply_from_page(
      &mut app,
      &action_frame(Action::SelectSource(Source::Spotify)),
    );

    assert_eq!(pushed(&messages, "source")["payload"]["active"], "Spotify");
    let search = &pushed(&messages, "search")["payload"];
    assert_eq!(search["ran"], false);
    assert_eq!(search["query"], serde_json::Value::Null);
    assert_eq!(search["tracks"], serde_json::json!([]));
  }

  fn stats_data() -> crate::infra::history::StatsData {
    use crate::infra::history::{ArtistRank, RankedEntry, RecapPeriod};
    let entry = |display: &str, parts: Option<(&str, &str)>| RankedEntry {
      display: display.to_string(),
      detail: String::new(),
      value: 60_000,
      uri: parts.map(|_| "spotify:track:1".to_string()),
      parts: parts.map(|(title, artist)| (title.to_string(), artist.to_string())),
    };
    crate::infra::history::StatsData {
      total_plays: 1,
      total_time_ms: 60_000,
      top_tracks: vec![entry("Freeze - Kygo", Some(("Freeze", "Kygo")))],
      top_artists: vec![entry("Kygo", None)],
      top_albums: vec![],
      days: vec![],
      period_plays: vec![(RecapPeriod::SevenDays, 1), (RecapPeriod::All, 9)],
      week_tracks: vec![],
      artist_ranks: vec![ArtistRank {
        all_time: Some(4),
        new: false,
      }],
      movements: vec![],
    }
  }

  #[test]
  fn opening_stats_from_the_page_pushes_the_stats_channel_loading() {
    let (mut app, rx) = app();

    let messages = apply_from_page(
      &mut app,
      &action_frame(Action::OpenLibrary(
        crate::core::action::LibraryTarget::Stats,
      )),
    );

    let stats = &pushed(&messages, "stats")["payload"];
    assert_eq!(stats["period"], "30d");
    assert_eq!(stats["loading"], true);
    assert_eq!(stats["loaded"], false);
    assert!(matches!(rx.try_recv(), Ok(IoEvent::LoadListeningStats(_))));
  }

  #[test]
  fn landed_stats_push_rows_with_their_all_time_rank_and_the_track_apart() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.land_listening_stats(app.stats_period, stats_data());

    let stats = &pushed(&diff(&before, &app, Language::En), "stats")["payload"];
    assert_eq!(stats["loaded"], true);
    assert_eq!(stats["top_artists"][0]["all_time_rank"], 4);
    assert_eq!(stats["top_tracks"][0]["title"], "Freeze");
    assert_eq!(stats["top_tracks"][0]["artist"], "Kygo");
    assert_eq!(stats["plays"][1]["period"], "all");
  }

  #[test]
  fn a_stats_result_for_a_period_no_longer_selected_is_dropped_without_a_push() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.land_listening_stats(crate::infra::history::RecapPeriod::Year, stats_data());

    assert!(app.stats_data.is_none());
    assert_eq!(
      app.display_revisions().get(DisplayDomain::Stats),
      before.get(DisplayDomain::Stats)
    );
  }

  #[test]
  fn a_stats_export_from_the_page_uses_the_selected_period_on_any_route() {
    let (mut app, rx) = app();
    app.stats_period = crate::infra::history::RecapPeriod::Year;

    apply_from_page(&mut app, &action_frame(Action::GenerateStatsRecap));

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GenerateRecap(
        crate::infra::history::RecapPeriod::Year
      ))
    ));
  }

  #[test]
  fn no_party_pushes_a_disconnected_party_that_says_spotify_is_missing() {
    let (mut app, _rx) = app();
    app.spotify_connected = false;

    let messages = resync(&app, None);
    let party = &pushed(&messages, "party")["payload"];

    assert_eq!(party["phase"], "disconnected");
    assert_eq!(party["source"], "Spotify");
    assert!(party["room"].is_null());
    assert_eq!(party["available"], false);
    assert_eq!(
      pushed(&messages, "source")["payload"]["spotify_connected"],
      false
    );
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_youtube_music_party_is_available_without_implying_a_spotify_login() {
    let (mut app, _rx) = app();
    app.spotify_connected = false;
    let before = app.display_revisions();
    app.set_active_source(Source::YouTubeMusic);
    let messages = diff(&before, &app, Language::En);
    let party = &pushed(&messages, "party")["payload"];
    assert_eq!(party["source"], "YouTubeMusic");
    assert_eq!(party["available"], true);
    assert_eq!(
      pushed(&messages, "source")["payload"]["spotify_connected"],
      false
    );
  }

  #[test]
  fn a_hosted_party_pushes_its_code_guests_and_control_mode() {
    use crate::infra::network::sync::{ControlMode, PartyRole, PartySession, PartyStatus};
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.set_party_status(PartyStatus::Hosting);
    app.set_party_session(Some(PartySession {
      source: Source::Spotify,
      role: PartyRole::Host,
      code: "ABC123".to_string(),
      guests: vec!["Sam".to_string()],
      control_mode: ControlMode::HostOnly,
      host_name: "Host".to_string(),
      host_state_at: None,
    }));

    let party = &pushed(&diff(&before, &app, Language::En), "party")["payload"];
    assert_eq!(party["phase"], "hosting");
    assert_eq!(party["room"]["code"], "ABC123");
    assert_eq!(party["room"]["guests"][0], "Sam");
    assert_eq!(party["room"]["shared_control"], false);

    let messages = apply_from_page(&mut app, &action_frame(Action::TogglePartyControlMode));
    assert_eq!(
      pushed(&messages, "party")["payload"]["room"]["shared_control"],
      true
    );
  }

  #[test]
  fn found_lyrics_push_the_lyrics_channel_with_millisecond_lines() {
    use crate::core::app::LyricsStatus;
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.set_lyrics(
      LyricsStatus::Found,
      Some(vec![(0, "a".to_string()), (5_000, "b".to_string())]),
      false,
    );

    let lyrics = &pushed(&diff(&before, &app, Language::En), "lyrics")["payload"];
    assert_eq!(lyrics["status"], "found");
    assert_eq!(lyrics["synced"], false);
    assert_eq!(lyrics["lines"][1]["at_ms"], 5000);
  }

  #[test]
  fn lyrics_name_the_track_that_asked_for_them() {
    use crate::core::app::LyricsStatus;
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.desired_lyrics_identity = Some(("Song".to_string(), "A, B".to_string()));
    app.set_lyrics(LyricsStatus::Found, Some(vec![(0, "a".to_string())]), true);

    let lyrics = &pushed(&diff(&before, &app, Language::En), "lyrics")["payload"];
    assert_eq!(lyrics["track"], serde_json::json!(["Song", "A, B"]));
  }

  #[test]
  fn the_album_channel_carries_the_saved_state_and_a_save_rerides_it() {
    use crate::core::app::{AlbumTableContext, SelectedAlbum};
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.selected_album_simplified = Some(SelectedAlbum {
      album: AlbumInfo {
        id: Some("21".to_string()),
        uri: Some("spotify:album:21".to_string()),
        name: "21".to_string(),
        ..AlbumInfo::default()
      },
      tracks: liked_page(0, 2, 11, true),
      selected_index: 0,
    });
    app.album_table_context = AlbumTableContext::Simplified;
    app.bump_display(DisplayDomain::Album);

    let payload = &pushed(&diff(&before, &app, Language::En), "album")["payload"];
    assert_eq!(payload["saved"], false);

    let before = app.display_revisions();
    app.saved_album_ids_set_mut().insert("21".to_string());
    let payload = &pushed(&diff(&before, &app, Language::En), "album")["payload"];
    assert_eq!(payload["saved"], true);
    assert_eq!(payload["album"]["name"], "21");
  }

  #[test]
  fn a_fetched_album_rides_the_album_channel_with_its_page_of_tracks() {
    use crate::core::app::{AlbumTableContext, SelectedAlbum};
    let (mut app, _rx) = app();
    assert!(pushed(&resync(&app, None), "album")["payload"]["album"].is_null());
    let before = app.display_revisions();

    app.selected_album_simplified = Some(SelectedAlbum {
      album: AlbumInfo {
        uri: Some("spotify:album:21".to_string()),
        name: "21".to_string(),
        ..AlbumInfo::default()
      },
      tracks: liked_page(0, 2, 11, true),
      selected_index: 0,
    });
    app.album_table_context = AlbumTableContext::Simplified;
    app.bump_display(DisplayDomain::Album);

    let album = &pushed(&diff(&before, &app, Language::En), "album")["payload"]["album"];
    assert_eq!(album["name"], "21");
    assert_eq!(album["tracks"][1]["name"], "Track 1");
    assert_eq!(album["total_tracks"], 11);
  }

  #[test]
  fn fetched_followed_artists_ride_the_library_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app
      .library_mut()
      .saved_artists
      .add_pages(crate::core::pagination::CursorPaged {
        items: vec![ArtistInfo {
          name: "Avicii".to_string(),
          ..ArtistInfo::default()
        }],
        ..Default::default()
      });

    let library = &pushed(&diff(&before, &app, Language::En), "library")["payload"];
    assert_eq!(library["followed_artists"][0]["name"], "Avicii");
    assert_eq!(library["followed_artists_has_more"], false);
  }

  #[test]
  fn the_library_payload_says_when_more_followed_artists_remain() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app
      .library_mut()
      .saved_artists
      .add_pages(crate::core::pagination::CursorPaged {
        items: vec![ArtistInfo::default()],
        next: Some("next".to_string()),
        cursor_after: Some("a2".to_string()),
        ..Default::default()
      });

    let library = &pushed(&diff(&before, &app, Language::En), "library")["payload"];
    assert_eq!(library["followed_artists_has_more"], true);
  }

  #[test]
  fn a_fetched_artist_rides_the_artist_channel_with_its_follow_state() {
    use crate::core::app::{Artist, ArtistBlock};
    let (mut app, _rx) = app();
    assert!(pushed(&resync(&app, None), "artist")["payload"]["page"].is_null());
    let before = app.display_revisions();

    app.artist = Some(Artist {
      artist_id: "kygo".to_string(),
      artist_name: "Kygo".to_string(),
      image_url: Some("https://i.scdn.co/image/kygo".to_string()),
      albums: Paged {
        items: vec![AlbumInfo {
          name: "Cloud Nine".to_string(),
          ..AlbumInfo::default()
        }],
        ..Paged::default()
      },
      related_artists: vec![],
      top_tracks: liked_page(0, 2, 2, false).items,
      selected_album_index: 0,
      selected_related_artist_index: 0,
      selected_top_track_index: 0,
      artist_hovered_block: ArtistBlock::TopTracks,
      artist_selected_block: ArtistBlock::TopTracks,
    });
    app.bump_display(DisplayDomain::Artist);

    let payload = &pushed(&diff(&before, &app, Language::En), "artist")["payload"];
    assert_eq!(payload["page"]["name"], "Kygo");
    assert_eq!(payload["page"]["image_url"], "https://i.scdn.co/image/kygo");
    assert_eq!(payload["page"]["top_tracks"][1]["name"], "Track 1");
    assert_eq!(payload["page"]["albums"][0]["name"], "Cloud Nine");
    assert_eq!(payload["page"]["following"], false);

    let before = app.display_revisions();
    app.followed_artist_ids_set_mut().insert("kygo".to_string());
    let page = &pushed(&diff(&before, &app, Language::En), "artist")["payload"]["page"];
    assert_eq!(page["following"], true);
  }

  #[test]
  fn saved_albums_ride_the_library_channel_in_offset_order() {
    use crate::core::plugin_api::SavedAlbumInfo;
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    let page = |offset: u32, name: &str| Paged {
      items: vec![SavedAlbumInfo {
        album: AlbumInfo {
          name: name.to_string(),
          ..AlbumInfo::default()
        },
        added_at: String::new(),
      }],
      offset,
      ..Paged::default()
    };

    app.store_saved_albums_page(page(1, "Second"), false);
    app.store_saved_albums_page(page(0, "First"), false);

    let albums = &pushed(&diff(&before, &app, Language::En), "library")["payload"]["saved_albums"];
    assert_eq!(albums[0]["name"], "First");
    assert_eq!(albums[1]["name"], "Second");
  }

  #[test]
  fn opening_a_cached_saved_album_pushes_its_saved_state() {
    use crate::core::plugin_api::SavedAlbumInfo;
    let (mut app, rx) = app();
    let before = app.display_revisions();

    // A complete saved-albums page for a one-track album.
    app.store_saved_albums_page(
      Paged {
        items: vec![SavedAlbumInfo {
          album: AlbumInfo {
            id: Some("21".to_string()),
            name: "21".to_string(),
            tracks: liked_page(0, 1, 1, false).items,
            total_tracks: Some(1),
            ..AlbumInfo::default()
          },
          added_at: String::new(),
        }],
        offset: 0,
        limit: 1,
        total: 1,
        ..Paged::default()
      },
      true,
    );

    // Opening the cached album dispatches no save check.
    app.open_saved_album("21".to_string());
    assert!(rx.try_recv().is_err());

    let payload = &pushed(&diff(&before, &app, Language::En), "album")["payload"];
    assert_eq!(payload["album"]["id"], "21");
    assert_eq!(payload["saved"], true);
  }

  #[test]
  fn the_album_page_says_if_its_album_is_saved_and_follows_an_unsave() {
    use crate::core::app::{AlbumTableContext, SelectedAlbum};
    let (mut app, _rx) = app();
    app.selected_album_simplified = Some(SelectedAlbum {
      album: AlbumInfo {
        id: Some("21".to_string()),
        name: "21".to_string(),
        ..AlbumInfo::default()
      },
      tracks: liked_page(0, 1, 1, false),
      selected_index: 0,
    });
    app.album_table_context = AlbumTableContext::Simplified;
    app.saved_album_ids_set_mut().insert("21".to_string());
    let before = app.display_revisions();
    assert_eq!(
      pushed(&resync(&app, None), "album")["payload"]["saved"],
      true
    );

    app.saved_album_ids_set_mut().remove("21");

    assert_eq!(
      pushed(&diff(&before, &app, Language::En), "album")["payload"]["saved"],
      false
    );
  }

  fn episode(n: u32) -> EpisodeInfo {
    EpisodeInfo {
      id: Some(format!("e{n}")),
      uri: Some(format!("spotify:episode:e{n}")),
      name: format!("Episode {n}"),
      duration_ms: 60_000,
      show_name: String::new(),
      description: String::new(),
      release_date: String::new(),
      is_playable: true,
      resume_point: None,
      image_url: None,
    }
  }

  #[test]
  fn a_fetched_show_rides_the_show_channel_with_its_episodes_and_saved_state() {
    use crate::core::app::{EpisodeTableContext, SelectedFullShow};
    let (mut app, _rx) = app();
    assert!(pushed(&resync(&app, None), "show")["payload"]["page"].is_null());
    let before = app.display_revisions();

    app.selected_show_full = Some(SelectedFullShow {
      show: ShowInfo {
        id: Some("pod".to_string()),
        name: "Pod".to_string(),
        ..ShowInfo::default()
      },
    });
    app.episode_table_context = EpisodeTableContext::Full;
    app.store_show_episodes_page(
      Paged {
        items: vec![episode(0), episode(1)],
        offset: 0,
        limit: 2,
        total: 5,
        next: Some("next".to_string()),
        ..Paged::default()
      },
      true,
    );

    let page = &pushed(&diff(&before, &app, Language::En), "show")["payload"]["page"];
    assert_eq!(page["show"]["name"], "Pod");
    assert_eq!(page["episodes"][1]["name"], "Episode 1");
    assert_eq!(page["total"], 5);
    assert_eq!(page["has_more"], true);
    assert_eq!(page["saved"], false);

    let before = app.display_revisions();
    app.saved_show_ids_set_mut().insert("pod".to_string());
    let page = &pushed(&diff(&before, &app, Language::En), "show")["payload"]["page"];
    assert_eq!(page["saved"], true);
  }

  #[test]
  fn a_first_episode_page_replaces_the_episodes_of_the_show_before() {
    let (mut app, _rx) = app();
    let page = |items| Paged {
      items,
      ..Paged::default()
    };
    app.store_show_episodes_page(page(vec![episode(0)]), true);

    app.store_show_episodes_page(page(vec![episode(7)]), true);

    let pages = &app.library().show_episodes.pages;
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].items[0].name, "Episode 7");
  }

  #[test]
  fn saved_shows_ride_the_library_channel_and_an_unsaved_show_leaves_it() {
    let (mut app, _rx) = app();
    let show = |id: &str| ShowInfo {
      id: Some(id.to_string()),
      name: id.to_string(),
      ..ShowInfo::default()
    };
    app.store_saved_shows_page(
      Paged {
        items: vec![show("a"), show("b")],
        ..Paged::default()
      },
      true,
    );
    let library = &pushed(&resync(&app, None), "library")["payload"];
    assert_eq!(library["saved_shows"].as_array().unwrap().len(), 2);
    assert!(app.saved_show_ids_set().contains("a"));
    let before = app.display_revisions();

    app.saved_show_ids_set_mut().remove("a");

    let library = &pushed(&diff(&before, &app, Language::En), "library")["payload"];
    assert_eq!(library["saved_shows"][0]["name"], "b");
    assert_eq!(library["saved_shows"].as_array().unwrap().len(), 1);
  }

  #[test]
  fn the_rootlist_folders_ride_the_library_channel_as_a_tree() {
    use crate::core::app::{PlaylistFolderNode, PlaylistFolderNodeType};
    let (mut app, _rx) = app();
    assert!(pushed(&resync(&app, None), "library")["payload"]["folders"].is_null());
    let before = app.display_revisions();

    *app.playlist_folder_nodes_mut() = Some(vec![PlaylistFolderNode {
      name: Some("Gym".to_string()),
      node_type: PlaylistFolderNodeType::Folder,
      uri: "spotify:user:me:folder:1".to_string(),
      children: vec![PlaylistFolderNode {
        name: None,
        node_type: PlaylistFolderNodeType::Playlist,
        uri: "spotify:playlist:p1".to_string(),
        children: vec![],
      }],
    }]);

    let folders = &pushed(&diff(&before, &app, Language::En), "library")["payload"]["folders"];
    assert_eq!(folders[0]["kind"], "folder");
    assert_eq!(folders[0]["name"], "Gym");
    assert_eq!(folders[0]["children"][0]["kind"], "playlist");
    assert_eq!(folders[0]["children"][0]["uri"], "spotify:playlist:p1");
  }

  #[test]
  fn a_playlist_table_sends_its_row_positions_and_a_radio_table_its_seed() {
    use crate::core::app::TrackTableContext;
    let (mut app, _rx) = app();
    app.playlist_track_table_id = Some("p1".to_string());
    app.track_table.context = Some(TrackTableContext::MyPlaylists);
    app.track_table.tracks = liked_page(0, 2, 2, false).items.into();
    app.playlist_track_positions = Some(vec![4, 9]);
    app.note_display_changes();
    let table = &pushed(&resync(&app, None), "track_table")["payload"];
    assert_eq!(table["positions"], serde_json::json!([4, 9]));
    assert!(table["radio"].is_null());
    let before = app.display_revisions();

    app.track_table.context = Some(TrackTableContext::RecommendedTracks);
    app.set_radio_seed_id(Some("seed".to_string()));
    app.note_display_changes();

    let table = &pushed(&diff(&before, &app, Language::En), "track_table")["payload"];
    assert!(table["positions"].is_null());
    assert_eq!(table["radio"], "seed");
  }

  #[test]
  fn hello_says_whether_a_shell_can_resize_its_window() {
    let (app, _rx) = app();
    let message = encode(
      &hello(app.display_revisions(), None, true, Language::En),
      &CoverLinks::default(),
    );
    let hello: serde_json::Value = serde_json::from_str(&message).unwrap();
    assert_eq!(hello["payload"]["window"], true);
    let ClientMessage::Window { mode } =
      serde_json::from_str(r#"{"type":"window","mode":"mini"}"#).unwrap()
    else {
      panic!("not a window message");
    };
    assert_eq!(mode, WindowMode::Mini);
  }

  #[test]
  fn a_visible_row_turning_liked_pushes_the_liked_marks_channel() {
    let (mut app, _rx) = app();
    let mut rows = liked_page(0, 2, 2, false).items;
    rows[0].id = Some("seen".to_string());
    rows[1].id = Some("other".to_string());
    app.recently_played = Some(crate::core::pagination::CursorPaged {
      items: rows,
      ..Default::default()
    });
    app.liked_song_ids_set_mut().insert("unseen".to_string());
    app.note_display_changes();
    let before = app.display_revisions();

    app.liked_song_ids_set_mut().insert("seen".to_string());
    app.note_display_changes();

    let marks = &pushed(&diff(&before, &app, Language::En), "liked_marks")["payload"];
    assert_eq!(marks, &serde_json::json!(["seen"]));
  }

  #[test]
  fn the_library_channel_names_the_playlists_the_user_can_edit() {
    use crate::core::app::UserInfo;
    let (mut app, _rx) = app();
    *app.user_mut() = Some(UserInfo {
      id: "me".to_string(),
      ..UserInfo::default()
    });
    let before = app.display_revisions();

    *app.all_playlists_mut() = vec![
      playlist_info("mine", "Mine", "me", false),
      playlist_info("shared", "Shared", "friend", true),
      playlist_info("theirs", "Theirs", "friend", false),
    ];

    let editable = &pushed(&diff(&before, &app, Language::En), "library")["payload"]["editable"];
    assert_eq!(
      editable,
      &serde_json::json!(["spotify:playlist:mine", "spotify:playlist:shared"])
    );
  }

  #[test]
  fn the_settings_channel_offers_the_gui_rows_and_the_update_rows_only_with_an_updater() {
    let (mut app, _rx) = app();
    let ids = |app: &App| -> Vec<String> {
      settings(app)
        .iter()
        .map(|row| row.id.clone())
        .collect::<Vec<_>>()
    };

    let without = ids(&app);
    let before = app.display_revisions();
    app.set_update_status(UpdateStatus::Idle);

    assert_eq!(without[0], "behavior.seek_milliseconds");
    assert!(!without
      .iter()
      .any(|id| id.starts_with("behavior.tick_rate")));
    assert!(!without.contains(&"behavior.disable_auto_update".to_string()));
    assert!(without.contains(&"behavior.enable_announcements".to_string()));
    let rows = &pushed(&diff(&before, &app, Language::En), "settings")["payload"]["rows"];
    let update = rows
      .as_array()
      .unwrap()
      .iter()
      .find(|row| row["id"] == "behavior.disable_auto_update");
    if cfg!(feature = "self-update") {
      let update = update.expect("compiled updater settings");
      assert_eq!(update["group"], "updates");
      assert_eq!(update["value"]["kind"], "bool");
    } else {
      assert!(update.is_none());
    }
    assert!(rows
      .as_array()
      .unwrap()
      .iter()
      .any(|row| row["id"] == "behavior.enable_announcements"
        && row["group"] == "integrations"
        && row["value"]["kind"] == "bool"));
  }

  #[test]
  fn the_settings_channel_offers_the_remote_announcements_switch_and_saves_changes() {
    use crate::core::action::SettingInput;
    use crate::core::user_config::UserConfigPaths;

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yml");
    let (mut app, _rx) = app();
    app.user_config.path_to_config = Some(UserConfigPaths {
      config_file_path: config_path.clone(),
    });

    let initial = settings(&app);
    let row = initial
      .iter()
      .find(|row| row.id == "behavior.enable_announcements")
      .expect("Remote Announcements row must be offered to the GUI");
    assert_eq!(row.group, "integrations");
    assert!(matches!(row.value, SettingRowValue::Bool { value: true }));

    let before = app.display_revisions();
    apply_page_action(
      &mut app,
      Action::SetSetting {
        id: "behavior.enable_announcements".to_string(),
        value: SettingInput::Bool(false),
      },
    );

    assert!(!app.user_config.behavior.enable_announcements);
    let written = std::fs::read_to_string(&config_path).unwrap();
    assert!(written.contains("enable_announcements: false"));
    let rows = &pushed(&diff(&before, &app, Language::En), "settings")["payload"]["rows"];
    assert!(rows
      .as_array()
      .unwrap()
      .iter()
      .any(|row| row["id"] == "behavior.enable_announcements"
        && row["group"] == "integrations"
        && row["value"] == serde_json::json!({ "kind": "bool", "value": false })));
  }

  #[cfg(all(feature = "subsonic", feature = "local-files", feature = "youtube"))]
  #[test]
  fn source_settings_follow_the_language_on_desktop_and_phone_without_exposing_secrets() {
    let (mut app, _rx) = app();
    app.user_config.behavior.subsonic_password = Some("literal secret {name}".into());
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      for phone in [false, true] {
        let rows = settings_for(&app, phone);
        for key in [
          "subsonic_url",
          "subsonic_username",
          "subsonic_password",
          "local_music_path",
          "ytdlp_path",
        ] {
          let id = format!("behavior.{key}");
          let row = rows.iter().find(|row| row.id == id).unwrap();
          assert_eq!(row.group, "sources");
          let (name, description) = app.strings().settings.row_text(&id).unwrap();
          assert_eq!(row.name, name);
          assert_eq!(row.description, description);
        }
        let encoded = serde_json::to_value(&rows).unwrap();
        assert!(!encoded.to_string().contains("literal secret"));
        let password = rows
          .iter()
          .find(|row| row.id == "behavior.subsonic_password")
          .unwrap();
        assert!(matches!(
          password.value,
          SettingRowValue::Secret { set: true }
        ));
        assert_eq!(
          rows
            .iter()
            .find(|row| row.id == "behavior.language")
            .unwrap()
            .group,
          "interface"
        );
      }
    }
  }

  #[test]
  fn apple_library_labels_refresh_by_uri_and_leave_user_playlists_literal() {
    let (mut app, _rx) = app();
    app.append_apple_music_playlists(
      vec![
        PlaylistInfo {
          uri: "applemusic:library".into(),
          name: "All songs".into(),
          ..crate::core::test_helpers::playlist_info("p", "All songs", "", false)
        },
        PlaylistInfo {
          uri: "applemusic:playlist:mine".into(),
          name: "All songs".into(),
          ..crate::core::test_helpers::playlist_info("p", "All songs", "", false)
        },
      ],
      Vec::new(),
    );
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      app.user_config.behavior.language = language;
      app.refresh_language();
      let rows = playlists(&app).apple_music;
      assert_eq!(rows[0].name, app.strings().sidebar.all_songs);
      assert_eq!(rows[0].uri, "applemusic:library");
      assert_eq!(rows[1].name, "All songs");
      assert_eq!(app.apple_music_playlists()[0].name, "All songs");
    }
  }

  #[test]
  fn apple_music_rows_without_a_count_are_listed_as_uncounted() {
    let (mut app, _rx) = app();
    let row = |uri: &str| PlaylistInfo {
      uri: uri.into(),
      ..crate::core::test_helpers::playlist_info("p", "x", "", false)
    };
    app.append_apple_music_playlists(
      vec![
        row("applemusic:playlist:counted"),
        row("applemusic:playlist:unreadable"),
      ],
      vec!["applemusic:playlist:unreadable".into()],
    );
    assert_eq!(
      playlists(&app).apple_music_uncounted,
      ["applemusic:playlist:unreadable"]
    );
  }

  #[test]
  fn a_phone_settings_page_leaves_out_the_rows_a_phone_cannot_use() {
    let (app, _rx) = app();
    let ids = |phone| -> Vec<String> {
      settings_for(&app, phone)
        .iter()
        .map(|row| row.id.clone())
        .collect()
    };

    assert!(ids(false).contains(&"behavior.seek_milliseconds".to_string()));
    let phone = ids(true);
    assert!(!phone
      .iter()
      .any(|id| PHONE_HIDDEN_SETTINGS.contains(&id.as_str())));
    assert!(phone.contains(&"behavior.stop_after_current_track".to_string()));
  }

  #[test]
  fn only_a_phone_offers_the_sync_token_and_never_its_value() {
    let (mut app, _rx) = app();
    app.user_config.behavior.sync_token = Some("account-token".to_string());
    let row = |phone| {
      settings_for(&app, phone)
        .into_iter()
        .find(|row| row.id == "behavior.sync_token")
    };

    assert!(row(false).is_none());
    let json = serde_json::to_string(&row(true).unwrap()).unwrap();
    assert!(json.contains(r#""kind":"secret""#), "{json}");
    assert!(json.contains(r#""set":true"#), "{json}");
    assert!(!json.contains("account-token"), "{json}");
  }

  #[test]
  fn only_a_phone_offers_its_look_and_the_theme_preset() {
    let (app, _rx) = app();
    let row = |phone, id: &str| {
      settings_for(&app, phone)
        .into_iter()
        .find(|row| row.id == id)
    };

    assert!(row(false, "behavior.mobile_look").is_none());
    assert!(row(false, "theme.preset").is_none());
    let look = serde_json::to_value(row(true, "behavior.mobile_look").unwrap()).unwrap();
    assert_eq!(look["group"], "interface");
    assert_eq!(look["value"]["value"], "glass");
    assert_eq!(
      look["value"]["labels"],
      serde_json::json!(["Glass Deck", "Terminal"])
    );
    let preset = serde_json::to_value(row(true, "theme.preset").unwrap()).unwrap();
    assert_eq!(preset["description"], "The colors of the Terminal look");
    let options = preset["value"]["options"].as_array().unwrap();
    assert!(options.contains(&serde_json::json!("Amber")));
    assert!(!options.contains(&serde_json::json!("Terminal (ANSI)")));
    assert!(!options.contains(&serde_json::json!("Custom")));
  }

  #[test]
  fn every_phone_preset_fills_reset_colors_without_changing_explicit_colors() {
    for preset in ThemePreset::standalone() {
      let theme = preset.to_theme();
      let colors = theme_colors(&theme, Some(preset));
      for (role, desktop) in theme_colors(&theme, None) {
        assert!(colors[&role].is_some(), "{preset:?} {role}");
        if desktop.is_some() {
          assert_eq!(colors[&role], desktop, "{preset:?} {role}");
        }
      }
    }
    let theme = ThemePreset::Dracula.to_theme();
    let colors = theme_colors(&theme, Some(ThemePreset::Dracula));
    assert_eq!(colors["background"], Some([40, 42, 54]));
    assert_eq!(colors["playbar_background"], Some([40, 42, 54]));
    assert_eq!(colors["selected"], Some([139, 233, 253]));
    assert_eq!(theme_colors(&theme, None)["background"], None);
  }

  #[test]
  fn the_settings_channel_resyncs_the_resolved_language_and_shared_table() {
    let (mut app, _rx) = app();
    app.user_config.behavior.language = Language::En;
    app.refresh_language();
    let initial = pushed(&resync(&app, None), "settings");
    assert_eq!(initial["payload"]["language"], "en");
    assert_eq!(initial["payload"]["strings"]["gui"]["settings"], "Settings");
    let before = app.display_revisions();
    app.user_config.behavior.language = Language::ZhHant;
    app.refresh_language();
    let changed = pushed(&diff(&before, &app, Language::En), "settings");
    assert_eq!(changed["payload"]["language"], "zh-Hant");
    assert_eq!(changed["payload"]["strings"]["gui"]["settings"], "設定");
    let language = changed["payload"]["rows"]
      .as_array()
      .unwrap()
      .iter()
      .find(|row| row["id"] == "behavior.language")
      .unwrap();
    assert_eq!(language["value"]["value"], "zh-Hant");
    assert_eq!(
      language["value"]["options"],
      serde_json::json!(["auto", "en", "zh-Hans", "zh-Hant"])
    );
    assert_eq!(language["value"]["labels"][0], "自動（跟隨系統）");
  }

  #[test]
  fn settings_updates_send_the_table_only_when_the_language_changes_or_resync_needs_it() {
    let (mut app, _rx) = app();
    assert!(pushed(&resync(&app, Some(Language::En)), "settings")["payload"]["strings"].is_null());
    let before = app.display_revisions();
    app.user_config.behavior.language = Language::ZhHans;
    app.refresh_language();
    assert!(
      pushed(&diff(&before, &app, Language::En), "settings")["payload"]["strings"].is_object()
    );
    let before = app.display_revisions();
    app.bump_display(DisplayDomain::Settings);
    assert!(
      pushed(&diff(&before, &app, Language::ZhHans), "settings")["payload"]["strings"].is_null()
    );
    assert!(pushed(&resync(&app, None), "settings")["payload"]["strings"].is_object());
    let row = settings(&app)
      .into_iter()
      .find(|row| row.id == "behavior.language")
      .unwrap();
    assert_eq!(row.group, "interface");
  }

  #[test]
  fn hello_supplies_the_language_table_before_onboarding_can_ask() {
    let message = serde_json::to_value(hello(
      DisplayRevisions::default(),
      None,
      false,
      Language::ZhHans,
    ))
    .unwrap();
    assert_eq!(message["payload"]["language"], "zh-Hans");
    assert_eq!(
      message["payload"]["strings"]["gui"]["continue_button"],
      "继续"
    );
  }

  #[cfg(feature = "self-update")]
  #[test]
  fn gui_update_descriptions_keep_their_original_english_and_translate_on_change() {
    let (mut app, _rx) = app();
    app.user_config.behavior.language = Language::En;
    app.refresh_language();
    app.set_update_status(UpdateStatus::Idle);
    let english = settings(&app);
    assert_eq!(english.iter().find(|row| row.id == "behavior.disable_auto_update").unwrap().description,
      "Skip the checks at launch and every 6 hours; check, download and install updates from this page yourself");
    assert_eq!(english.iter().find(|row| row.id == "behavior.auto_update_delay").unwrap().description,
      "How long a release must be out before it downloads: '0' for at once, or for example '10m', '2h', '7d'");
    app.user_config.behavior.language = Language::ZhHans;
    app.refresh_language();
    assert_eq!(
      settings(&app)
        .iter()
        .find(|row| row.id == "behavior.disable_auto_update")
        .unwrap()
        .description,
      "跳过启动时及每 6 小时的自动检查；改为在此页手动检查、下载和安装更新"
    );
  }

  #[test]
  fn an_update_status_rides_the_update_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.set_update_status(UpdateStatus::Ready {
      version: "0.45.0".to_string(),
    });

    let update = &pushed(&diff(&before, &app, Language::En), "update")["payload"];
    assert_eq!(update["state"], "ready");
    assert_eq!(update["version"], "0.45.0");
  }

  #[test]
  fn recently_played_rides_its_own_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.recently_played = Some(crate::core::pagination::CursorPaged {
      items: liked_page(0, 1, 1, false).items,
      ..Default::default()
    });
    app.set_last_played_context(Some("spotify:playlist:p".to_string()));
    app.set_last_played_album(Some("spotify:album:a".to_string()));
    app.bump_display(DisplayDomain::RecentlyPlayed);

    let recent = &pushed(&diff(&before, &app, Language::En), "recently_played")["payload"];
    assert_eq!(recent["tracks"][0]["name"], "Track 0");
    assert_eq!(recent["last_context"], "spotify:playlist:p");
    assert_eq!(recent["newest_album"], "spotify:album:a");
  }

  #[test]
  fn opening_the_playing_tracks_album_from_the_page_fetches_it_by_track_id() {
    let (mut app, rx) = app();

    apply_from_page(
      &mut app,
      &action_frame(Action::Open(crate::core::action::OpenTarget::TrackAlbum(
        "4uLU6hMCjMI75M1A2tKUQC".to_string(),
      ))),
    );

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetAlbumForTrack(_))));
  }

  #[test]
  fn a_finished_play_pushes_the_session_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.record_session_play(SessionPlay {
      started_at_ms: 1_000,
      ended_at_ms: 241_000,
      listened_ms: 240_000,
      duration_ms: 243_000,
      title: "Turning Tables".to_string(),
      artists: vec!["Adele".to_string()],
      album: "21".to_string(),
      uri: Some("file:///21/03.flac".to_string()),
      image_url: None,
    });

    let plays = &pushed(&diff(&before, &app, Language::En), "session")["payload"];
    assert_eq!(plays[0]["title"], "Turning Tables");
    assert_eq!(plays[0]["started_at_ms"], 1000);
  }

  #[test]
  fn landed_made_for_you_shelves_push_the_discover_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    app.end_discover_fetch(Some(crate::core::test_helpers::discover_shelves()));
    app.note_display_changes();

    let discover = &pushed(&diff(&before, &app, Language::En), "discover")["payload"];
    assert_eq!(discover["shelves"][1]["title"], "New");
    assert_eq!(
      discover["shelves"][1]["playlists"][0]["name"],
      "Release Radar"
    );
    assert_eq!(discover["loading"], false);
    assert_eq!(discover["available"], true);
  }

  #[test]
  fn fetched_browse_categories_push_the_browse_channel() {
    let (mut app, rx) = app();

    let loading = apply_from_page(&mut app, &action_frame(Action::FetchBrowseCategories));
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetBrowseCategories)));
    assert_eq!(
      pushed(&loading, "browse")["payload"]["categories_loading"],
      true
    );

    let before = app.display_revisions();
    app.end_browse_categories_fetch(Some(vec![BrowseCategory {
      uri: "spotify:page:0JQ5DAqbMKFSi39LMRT0Cy".to_string(),
      title: "Music".to_string(),
      color: Some("#dc148c".to_string()),
      image_url: Some("https://i.scdn.co/image/tile".to_string()),
    }]));
    app.note_display_changes();

    let browse = &pushed(&diff(&before, &app, Language::En), "browse")["payload"];
    assert_eq!(
      browse["categories"],
      serde_json::json!([{
        "uri": "spotify:page:0JQ5DAqbMKFSi39LMRT0Cy",
        "title": "Music",
        "color": "#dc148c",
        "image_url": "https://i.scdn.co/image/tile",
      }])
    );
    assert_eq!(browse["categories_loading"], false);
    assert_eq!(browse["available"], true);
    assert!(browse["page_loading"].is_null());
    assert!(browse["page"].is_null());
  }

  #[test]
  fn a_failed_browse_page_fetch_pushes_the_failed_uri() {
    let (mut app, rx) = app();
    let uri = "spotify:page:0JQ5DAqbMKFz6FAsUtgAab";
    apply_from_page(
      &mut app,
      &action_frame(Action::OpenBrowsePage {
        uri: uri.to_string(),
      }),
    );
    let Ok(IoEvent::GetBrowsePage(_, generation)) = rx.try_recv() else {
      panic!("expected a browse page fetch");
    };
    let before = app.display_revisions();

    app.end_browse_page_fetch(generation, None);
    app.note_display_changes();

    let browse = &pushed(&diff(&before, &app, Language::En), "browse")["payload"];
    assert!(browse["page_loading"].is_null());
    assert_eq!(browse["page_failed"], uri);
  }

  #[test]
  fn a_browse_page_opened_from_the_page_pushes_its_loading_uri_and_then_its_shelves() {
    use crate::core::app::{BrowseItem, BrowseShelf};
    let (mut app, rx) = app();
    let uri = "spotify:page:0JQ5DAqbMKFz6FAsUtgAab";

    let loading = apply_from_page(
      &mut app,
      &action_frame(Action::OpenBrowsePage {
        uri: uri.to_string(),
      }),
    );
    let Ok(IoEvent::GetBrowsePage(page, generation)) = rx.try_recv() else {
      panic!("expected a browse page fetch");
    };
    assert_eq!(page, uri);
    let browse = &pushed(&loading, "browse")["payload"];
    assert_eq!(browse["page_loading"], uri);
    assert!(browse["page"].is_null());

    let before = app.display_revisions();
    app.end_browse_page_fetch(
      generation,
      Some(BrowsePage {
        uri: uri.to_string(),
        title: "New Releases".to_string(),
        color: Some("#006450".to_string()),
        shelves: vec![BrowseShelf {
          title: "Hand-picked new releases".to_string(),
          items: vec![BrowseItem {
            uri: "spotify:album:7x7rZk8fM299wJZSD7yy3n".to_string(),
            name: "NITROUS".to_string(),
            subtitle: Some("Don Toliver".to_string()),
            image_url: None,
          }],
        }],
      }),
    );
    app.note_display_changes();

    let browse = &pushed(&diff(&before, &app, Language::En), "browse")["payload"];
    assert!(browse["page_loading"].is_null());
    assert_eq!(
      browse["page"],
      serde_json::json!({
        "uri": uri,
        "title": "New Releases",
        "color": "#006450",
        "shelves": [{
          "title": "Hand-picked new releases",
          "items": [{
            "uri": "spotify:album:7x7rZk8fM299wJZSD7yy3n",
            "name": "NITROUS",
            "subtitle": "Don Toliver",
            "image_url": null,
          }],
        }],
      })
    );
  }

  #[test]
  fn an_opened_source_playlist_names_its_rows_only_after_they_land() {
    use crate::core::action::OpenTarget;
    use crate::core::app::TrackTableContext;
    let (mut app, rx) = app();
    let uri = "subsonic:playlist:7";
    app.set_source_track_table(
      "subsonic:playlist:1",
      liked_page(0, 2, 2, false).items,
      TrackTableContext::SubsonicPlaylist,
    );
    app.note_display_changes();

    let before = app.display_revisions();
    app.apply(Action::Open(OpenTarget::SourcePlaylist(uri.to_string())));
    let loading = &pushed(&diff(&before, &app, Language::En), "track_table")["payload"];
    assert!(loading["uri"].is_null());
    assert_eq!(loading["tracks"], serde_json::json!([]));
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetSubsonicTracks(u, _)) if u == uri));

    let before = app.display_revisions();
    app.set_source_track_table(
      uri,
      liked_page(0, 1, 1, false).items,
      TrackTableContext::SubsonicPlaylist,
    );
    app.note_display_changes();
    let landed = &pushed(&diff(&before, &app, Language::En), "track_table")["payload"];
    assert_eq!(landed["uri"], uri);
    assert_eq!(landed["tracks"][0]["name"], "Track 0");
    assert_eq!(landed["has_more"], false);
  }

  #[test]
  fn a_spotify_playlist_names_its_rows_once_the_open_is_no_longer_pending() {
    use crate::core::action::OpenTarget;
    let (mut app, _rx) = app();
    let id = "37i9dQZF1DXcBWIGoYBM5M";

    app.apply(Action::Open(OpenTarget::Playlist {
      id: format!("spotify:playlist:{id}"),
      from_search: false,
    }));
    assert!(app.track_table_view().uri.is_none());

    app.pending_playlist_open = None;
    let before = app.display_revisions();
    app.note_display_changes();
    assert_eq!(
      pushed(&diff(&before, &app, Language::En), "track_table")["payload"]["uri"],
      format!("spotify:playlist:{id}")
    );
  }

  #[test]
  fn opening_discover_from_the_page_fetches_made_for_you_again() {
    use crate::core::action::LibraryTarget;
    let (mut app, rx) = app();
    app.end_discover_fetch(Some(crate::core::test_helpers::discover_shelves()));

    apply_from_page(
      &mut app,
      &action_frame(Action::OpenLibrary(LibraryTarget::Discover)),
    );

    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetMadeForYou)));
  }

  #[test]
  fn loaded_sync_links_push_the_playlist_sync_channel_with_counts_not_the_match_cache() {
    use crate::core::playlist_sync::{Endpoint, Link, Mirror, UnmatchReason};
    let (mut app, _rx) = app();
    let before = app.display_revisions();
    let endpoint = |source, name: &str| Endpoint {
      source,
      playlist_uri: format!("{name}:1"),
      name: name.to_string(),
    };

    app.set_playlist_sync_links(vec![Link {
      id: "abc123".to_string(),
      master: endpoint(Source::Spotify, "Road Trip"),
      mirrors: vec![Mirror {
        endpoint: endpoint(Source::Qobuz, "Road Trip"),
        matches: [("a".to_string(), "b".to_string())].into_iter().collect(),
        pending_matches: [("p".to_string(), "q".to_string())].into_iter().collect(),
        removing: Default::default(),
        unmatched: vec![Unmatched {
          master_key: "c".to_string(),
          title: "Levels".to_string(),
          artist: "Avicii".to_string(),
          reason: UnmatchReason::NoCandidate,
        }],
        last_run: None,
      }],
    }]);

    let sync = &pushed(&diff(&before, &app, Language::En), "playlist_sync")["payload"];
    let mirror = &sync["links"][0]["mirrors"][0];
    assert_eq!(sync["links"][0]["name"], "Road Trip");
    assert_eq!(mirror["source"], "Qobuz");
    assert_eq!(mirror["matched"], 1);
    assert_eq!(mirror["unmatched"][0]["reason"], "NoCandidate");
    assert!(mirror.get("matches").is_none());
    assert!(mirror.get("pending_matches").is_none());
  }

  #[test]
  fn sync_report_text_changes_language_without_reformatting_names_or_reasons() {
    use crate::core::playlist_sync::{Endpoint, Link, LinkOutcome, LinkReport, SyncReport};
    let (mut app, _rx) = app();
    app.user_config.behavior.language = Language::En;
    app.refresh_language();
    app.set_playlist_sync_links(vec![Link {
      id: "link".to_string(),
      master: Endpoint {
        source: Source::Qobuz,
        playlist_uri: "qobuz:playlist:1".to_string(),
        name: "{added} 五月天".to_string(),
      },
      mirrors: vec![],
    }]);
    let report = SyncReport {
      dry_run: true,
      links: vec![LinkReport {
        id: "link".to_string(),
        name: "{added} 五月天".to_string(),
        added: 2,
        removed: 1,
        unmatched: 3,
        ..Default::default()
      }],
      ..Default::default()
    };
    app.finish_playlist_sync(report.clone());
    let english = playlist_sync(&app);
    assert_eq!(
      english.last_summary.as_deref(),
      Some(report.summary().as_str())
    );
    assert_eq!(
      english.links[0].last_line.as_deref(),
      Some(report.links[0].line().as_str())
    );

    let before = app.display_revisions();
    app.user_config.behavior.language = Language::ZhHant;
    app.refresh_language();
    let changed = pushed(&diff(&before, &app, Language::En), "playlist_sync");
    assert_eq!(
      changed["payload"]["links"][0]["last_line"],
      "{added} 五月天：已新增 2 首，已移除 1 首，3 首未對應"
    );
    assert_eq!(
      changed["payload"]["last_summary"],
      "播放清單同步（模擬執行）：新增 2 首，移除 1 首，未對應 3 首"
    );

    let mut failed = report;
    failed.error = Some("{added} HTTP 503".to_string());
    failed.links[0].outcome = LinkOutcome::Failed("{name} HTTP 503".into());
    app.finish_playlist_sync(failed);
    let localized = playlist_sync(&app);
    assert_eq!(
      localized.last_summary.as_deref(),
      Some("播放清單同步失敗：{added} HTTP 503")
    );
    assert_eq!(
      localized.links[0].last_line.as_deref(),
      Some("{added} 五月天：失敗（{name} HTTP 503）")
    );
  }

  #[test]
  fn stored_sync_reasons_follow_language_changes_in_the_gui_payload() {
    use crate::core::playlist_sync::{
      Endpoint, Link, LinkOutcome, LinkReport, SyncReason, SyncReport,
    };
    let (mut app, _rx) = app();
    app.set_playlist_sync_links(vec![Link {
      id: "link".into(),
      master: Endpoint {
        source: Source::Local,
        playlist_uri: "local:playlist:1".into(),
        name: "{reason}".into(),
      },
      mirrors: vec![],
    }]);
    let reason = SyncReason::Unreachable {
      source: Source::Local,
      error: "{source}: HTTP 503".into(),
    };
    app.finish_playlist_sync(SyncReport {
      links: vec![LinkReport {
        id: "link".into(),
        name: "{reason}".into(),
        outcome: LinkOutcome::Skipped(reason.clone()),
        ..Default::default()
      }],
      ..Default::default()
    });
    for language in [Language::En, Language::ZhHans, Language::ZhHant] {
      let previous = app.language();
      let before = app.display_revisions();
      app.user_config.behavior.language = language;
      app.refresh_language();
      let expected = app
        .strings()
        .screens
        .sync_run_skipped("{reason}", &reason.render(app.strings()));
      assert_eq!(
        playlist_sync(&app).links[0].last_line.as_deref(),
        Some(expected.as_str())
      );
      assert!(expected.contains("{source}: HTTP 503"));
      if language != previous {
        let updated = pushed(&diff(&before, &app, previous), "playlist_sync");
        assert_eq!(updated["payload"]["links"][0]["last_line"], expected);
      }
    }
  }

  #[test]
  fn a_sync_run_in_flight_rides_the_playlist_sync_channel() {
    let (mut app, _rx) = app();
    let before = app.display_revisions();

    assert!(app.begin_playlist_sync());
    assert_eq!(
      pushed(&diff(&before, &app, Language::En), "playlist_sync")["payload"]["running"],
      true
    );
    let begun = app.display_revisions();
    assert!(!app.begin_playlist_sync());

    assert_eq!(
      app.display_revisions().get(DisplayDomain::PlaylistSync),
      begun.get(DisplayDomain::PlaylistSync)
    );
  }

  #[test]
  fn a_tick_carries_the_position_and_no_revision() {
    let (mut app, _rx) = app();
    app.song_progress_ms = 1_234;

    assert_eq!(
      serde_json::to_value(tick(&app)).unwrap(),
      serde_json::json!({ "kind": "tick", "payload": 1234 })
    );
  }

  #[test]
  fn a_visualizer_frame_carries_levels_as_bytes_and_the_wave_as_signed_bytes() {
    assert_eq!(
      serde_json::to_value(visualizer(&[0.0, 0.5, 1.0, 1.5], &[-1.0, 0.25, -2.0])).unwrap(),
      serde_json::json!({
        "kind": "visualizer",
        "payload": { "levels": [0, 128, 255, 255], "wave": [-127, 32, -127] }
      })
    );
  }

  #[test]
  fn a_page_asking_for_the_visualizer_parses() {
    let message: ClientMessage =
      serde_json::from_str(r#"{ "type": "visualizer", "on": true }"#).unwrap();

    assert!(matches!(message, ClientMessage::Visualizer { on: true }));
  }

  #[test]
  fn a_screen_frame_carries_bands_as_bytes_and_the_wave_as_signed_bytes() {
    assert_eq!(
      serde_json::to_value(visualizer_screen(&[0.0, 0.5, 1.5], &[-2.0, 0.25])).unwrap(),
      serde_json::json!({
        "kind": "visualizer_screen",
        "payload": { "bands": [0, 128, 255], "wave": [-127, 32] }
      })
    );
  }

  #[test]
  fn a_page_asking_for_the_visualizer_screen_parses_with_its_band_count() {
    let message: ClientMessage =
      serde_json::from_str(r#"{ "type": "visualizer_screen", "bars": 24 }"#).unwrap();
    let off: ClientMessage =
      serde_json::from_str(r#"{ "type": "visualizer_screen", "bars": null }"#).unwrap();

    assert!(matches!(
      message,
      ClientMessage::VisualizerScreen { bars: Some(24) }
    ));
    assert!(matches!(
      off,
      ClientMessage::VisualizerScreen { bars: None }
    ));
  }

  #[test]
  fn the_changelog_message_carries_the_embedded_changelog_on_request() {
    let ask: ClientMessage = serde_json::from_str(r#"{ "type": "changelog" }"#).unwrap();
    assert!(matches!(ask, ClientMessage::Changelog));

    let message = serde_json::to_value(changelog()).unwrap();
    assert_eq!(message["kind"], "changelog");
    assert_eq!(message["payload"], crate::core::changelog::changelog());
  }

  #[test]
  fn the_welcome_message_follows_the_streak_the_counter_and_the_banner_setting() {
    let (mut app, _rx) = app();
    app.user_config.behavior.banner_gradient = false;
    let quiet = welcome_payload(&app);
    let message = serde_json::to_value(welcome(quiet.clone())).unwrap();
    assert_eq!(message["kind"], "welcome");
    assert_eq!(message["payload"]["streak"], serde_json::Value::Null);
    assert_eq!(message["payload"]["banner_gradient"], false);
    assert_eq!(
      message["payload"]["counter"],
      app.global_counter_line().as_str()
    );
    assert_eq!(
      message["payload"]["discord"],
      app.strings().screens.discord_community
    );

    app.listening_streaks = Some(crate::infra::history::StreakSummary {
      current_days: 2,
      longest_days: 2,
      today_ms: 0,
    });
    let streak = welcome_payload(&app);
    assert!(streak != quiet);
    assert_eq!(
      serde_json::to_value(&streak).unwrap()["streak"]["days"],
      "2-day listening streak"
    );
  }

  #[test]
  fn a_fetched_feed_pushes_the_unseen_one_with_its_place_and_the_seen_ones_as_history() {
    use crate::core::app::{Announcement, AnnouncementLevel, RouteId};
    let (mut app, _rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    app.runtime_state.seen_announcement_ids = vec!["old".to_string(), "gone".to_string()];
    let announcement = |id: &str, level, url: Option<&str>| Announcement {
      id: id.to_string(),
      title: format!("{id} title"),
      body: format!("{id} body"),
      level,
      url: url.map(str::to_string),
      received_at: std::time::Instant::now(),
    };
    let before = app.display_revisions();
    app.receive_announcement_feed(vec![
      announcement(
        "first",
        AnnouncementLevel::Warning,
        Some("https://example.com"),
      ),
      announcement("second", AnnouncementLevel::Critical, None),
      announcement("old", AnnouncementLevel::Info, None),
    ]);

    assert_eq!(app.get_current_route().id, RouteId::AnnouncementPrompt);
    let first = pushed(&diff(&before, &app, Language::En), "announcement");
    assert_eq!(
      first["payload"],
      serde_json::json!({
        "active": {
          "entry": {
            "id": "first",
            "title": "first title",
            "body": "first body",
            "level": "warning",
            "url": "https://example.com",
          },
          "position": 1,
          "total": 2,
        },
        "history": [{
          "id": "old",
          "title": "old title",
          "body": "old body",
          "level": "info",
          "url": null,
        }],
      })
    );

    let next = apply_from_page(
      &mut app,
      &action_frame(Action::DismissAnnouncement {
        id: "first".to_string(),
      }),
    );
    let second = &pushed(&next, "announcement")["payload"];
    assert_eq!(second["active"]["entry"]["id"], "second");
    assert_eq!(second["active"]["entry"]["level"], "critical");
    assert_eq!(second["active"]["position"], 2);
    assert_eq!(second["active"]["total"], 2);
    let ids = |payload: &serde_json::Value| {
      payload["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>()
    };
    assert_eq!(ids(second), ["first", "old"]);

    let last = apply_from_page(
      &mut app,
      &action_frame(Action::DismissAnnouncement {
        id: "second".to_string(),
      }),
    );
    let none = &pushed(&last, "announcement")["payload"];
    assert!(none["active"].is_null());
    assert_eq!(ids(none), ["first", "second", "old"]);
  }

  #[test]
  fn the_same_feed_fetched_again_pushes_nothing_and_a_new_batch_counts_from_one() {
    use crate::core::app::{Announcement, AnnouncementLevel};
    let (mut app, _rx) = app();
    let dir = tempfile::tempdir().unwrap();
    app.state_path = Some(dir.path().join("state.yml"));
    let announcement = |id: &str| Announcement {
      id: id.to_string(),
      title: id.to_string(),
      body: id.to_string(),
      level: AnnouncementLevel::Info,
      url: None,
      received_at: std::time::Instant::now(),
    };
    app.receive_announcement_feed(vec![announcement("a")]);
    app.apply(Action::DismissAnnouncement {
      id: "a".to_string(),
    });

    let before = app.display_revisions();
    app.receive_announcement_feed(vec![announcement("a")]);
    assert!(diff(&before, &app, Language::En).is_empty());

    app.receive_announcement_feed(vec![announcement("b"), announcement("a")]);
    let payload = &pushed(&diff(&before, &app, Language::En), "announcement")["payload"];
    assert_eq!(payload["active"]["entry"]["id"], "b");
    assert_eq!(payload["active"]["position"], 1);
    assert_eq!(payload["active"]["total"], 1);
  }

  #[test]
  fn typescript_bindings_are_written_to_the_frontend_source_tree() {
    use crate::core::plugin_api::{EpisodeInfo, ResumePointInfo};
    use ts_rs::TS;
    fn written<T: TS + 'static>(dir: &std::path::Path, cfg: &ts_rs::Config) {
      T::export_all(cfg).unwrap();
      let file = std::fs::read_to_string(dir.join(format!("{}.ts", T::ident(cfg)))).unwrap();
      assert!(
        file.contains(&T::decl(cfg)),
        "{} shares its name with another type",
        T::ident(cfg)
      );
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("gui/src/bindings");
    if dir.exists() {
      std::fs::remove_dir_all(&dir).unwrap();
    }
    let cfg = ts_rs::Config::new()
      .with_large_int("number")
      .with_out_dir(dir.clone());
    written::<Action>(&dir, &cfg);
    written::<ServerMessage>(&dir, &cfg);
    written::<ClientMessage>(&dir, &cfg);
    written::<HelloPayload>(&dir, &cfg);
    written::<PlaybackPayload>(&dir, &cfg);
    written::<mobile_home::TrackPreview>(&dir, &cfg);
    written::<NowPlaying>(&dir, &cfg);
    written::<QueuePayload>(&dir, &cfg);
    written::<StatusPayload>(&dir, &cfg);
    written::<SourcePayload>(&dir, &cfg);
    written::<LikedSongs>(&dir, &cfg);
    written::<SourcePlaylists>(&dir, &cfg);
    written::<SearchPayload>(&dir, &cfg);
    written::<StatsPayload>(&dir, &cfg);
    written::<PartyPayload>(&dir, &cfg);
    written::<LyricsPayload>(&dir, &cfg);
    written::<AlbumPayload>(&dir, &cfg);
    written::<SessionPlay>(&dir, &cfg);
    written::<DiscoverPayload>(&dir, &cfg);
    written::<BrowsePayload>(&dir, &cfg);
    written::<PlaylistSyncPayload>(&dir, &cfg);
    written::<TrackTablePayload>(&dir, &cfg);
    written::<ArtistPayload>(&dir, &cfg);
    written::<ArtistPage>(&dir, &cfg);
    written::<ArtistInfo>(&dir, &cfg);
    written::<AlbumInfo>(&dir, &cfg);
    written::<PlaylistInfo>(&dir, &cfg);
    written::<DisplayRevisions>(&dir, &cfg);
    written::<DeviceInfo>(&dir, &cfg);
    written::<QueueSnapshot>(&dir, &cfg);
    written::<QueueItemSnapshot>(&dir, &cfg);
    written::<EpisodeInfo>(&dir, &cfg);
    written::<ResumePointInfo>(&dir, &cfg);
    written::<OnboardingView>(&dir, &cfg);
    written::<crate::gui::onboarding::OnboardingQuestion>(&dir, &cfg);
    written::<crate::gui::onboarding::OnboardingAsk>(&dir, &cfg);
    written::<crate::gui::onboarding::SourceChoice>(&dir, &cfg);
    written::<OnboardingReply>(&dir, &cfg);
    written::<crate::gui::onboarding::OnboardingReplyAnswer>(&dir, &cfg);
    written::<LibraryNode>(&dir, &cfg);
    written::<ShowPayload>(&dir, &cfg);
    written::<PodcastPage>(&dir, &cfg);
    written::<ShowInfo>(&dir, &cfg);
    written::<WindowMode>(&dir, &cfg);
    written::<VisualizerFrame>(&dir, &cfg);
    written::<ScreenFrame>(&dir, &cfg);
    written::<crate::core::user_config::VisualizerStyle>(&dir, &cfg);
    written::<WelcomePayload>(&dir, &cfg);
    written::<WelcomeStreak>(&dir, &cfg);
    written::<AnnouncementsPayload>(&dir, &cfg);
    written::<PaneLayoutPayload>(&dir, &cfg);
    written::<crate::core::gui_layout::GuiLayout>(&dir, &cfg);
    written::<crate::core::pane::PaneNode>(&dir, &cfg);
    written::<crate::core::pane::Split>(&dir, &cfg);
    written::<crate::core::pane::Pane>(&dir, &cfg);
    std::fs::write(
      dir.join("default_layout.json"),
      serde_json::to_string_pretty(&crate::core::gui_layout::GuiLayout::default()).unwrap(),
    )
    .unwrap();
    std::fs::write(
      dir.join("strings.json"),
      serde_json::to_string_pretty(&serde_json::json!({
        "EN": crate::core::i18n::EN,
        "ZH_HANS": crate::core::i18n::ZH_HANS,
        "ZH_HANT": crate::core::i18n::ZH_HANT,
      }))
      .unwrap(),
    )
    .unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
      let path = entry.unwrap().path();
      assert!(
        !std::fs::read_to_string(&path).unwrap().contains("bigint"),
        "{}",
        path.display()
      );
    }
  }
}
