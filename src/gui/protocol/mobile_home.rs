//! Last launch's mobile Home and song, shown as display data and never as app state.
use super::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize)]
pub(crate) struct Home {
  account: String,
  playlists: Vec<PlaylistInfo>,
  recent: RecentlyPlayedPayload,
  shelves: Vec<DiscoverShelf>,
}

pub(crate) fn enabled() -> bool {
  cfg!(all(
    feature = "spotify-session",
    any(target_os = "android", target_os = "ios")
  ))
}

fn cache_dir() -> Option<std::path::PathBuf> {
  #[cfg(feature = "spotify-session")]
  return crate::core::paths::app_cache_dir();
  #[cfg(not(feature = "spotify-session"))]
  None
}

pub(crate) const HOME_FILE: &str = "mobile-home.json";
const TRACK_FILE: &str = "mobile-track.json";

#[cfg(any(test, feature = "spotify-session"))]
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
  serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_json(path: &Path, value: &impl Serialize) {
  if let Ok(bytes) = serde_json::to_vec(value) {
    let _ = crate::core::auth::write_private_file_atomic(path, &bytes);
  }
}

/// Whether the live library is the one of a connected Spotify account.
fn shows_spotify(app: &App) -> bool {
  app.spotify_connected && app.active_source != Source::YouTubeMusic
}

/// The connected account whose data may be saved.
fn signed_in_account(app: &App) -> Option<&str> {
  app
    .user()
    .as_ref()
    .map(|user| user.id.as_str())
    .filter(|id| shows_spotify(app) && !id.is_empty())
}

/// A connected app whose profile is not loaded yet or belongs to `account`.
fn same_account(app: &App, account: &str) -> bool {
  shows_spotify(app) && app.user().as_ref().is_none_or(|user| user.id == account)
}

/// Display-only metadata, never a playback state, action target or clock.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub(crate) struct TrackPreview {
  title: String,
  artists: Vec<String>,
  image_url: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SavedTrack {
  account: String,
  preview: TrackPreview,
}

impl SavedTrack {
  pub(crate) fn capture(app: &App) -> Option<Self> {
    let account = signed_in_account(app)?;
    let snapshot = app.playback_view().0.as_ref()?;
    let uri = snapshot.item_uri.as_deref()?;
    if !(uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:")) {
      return None;
    }
    let metadata = &snapshot.metadata;
    Some(Self {
      account: account.to_owned(),
      preview: TrackPreview {
        title: metadata.title.clone(),
        artists: metadata.artists.clone(),
        image_url: metadata.image_url.clone(),
      },
    })
  }

  pub(crate) fn save(self, dir: &Path) {
    write_json(&dir.join(TRACK_FILE), &self);
  }
}

/// Saves the latest song apart from Home, so a skip never rewrites the library.
#[derive(Default)]
pub(crate) struct TrackWriter {
  last: Option<(String, String)>,
  writing: Option<tokio::task::JoinHandle<()>>,
}

impl TrackWriter {
  pub(crate) fn update(&mut self, app: &App) {
    if !enabled() || self.writing.as_ref().is_some_and(|job| !job.is_finished()) {
      return;
    }
    let uri = app
      .playback_view()
      .0
      .as_ref()
      .and_then(|item| item.item_uri.as_deref());
    let key = signed_in_account(app).zip(uri);
    if self.last.as_ref().map(|(a, u)| (a.as_str(), u.as_str())) == key {
      return;
    }
    let Some(dir) = cache_dir() else { return };
    self.last = key.map(|(a, u)| (a.to_string(), u.to_string()));
    let track = SavedTrack::capture(app);
    self.writing = Some(tokio::task::spawn_blocking(move || match track {
      Some(track) => track.save(&dir),
      None => {
        let _ = std::fs::remove_file(dir.join(TRACK_FILE));
      }
    }));
  }
}

pub(crate) struct Startup {
  home: Option<Home>,
  track: Option<SavedTrack>,
  started: Instant,
  finished: AtomicBool,
}

impl Startup {
  pub(crate) fn load() -> Option<Self> {
    #[cfg(feature = "spotify-session")]
    if enabled() {
      let account = crate::infra::spotify::credentials::cached_streaming_username()?;
      return Some(Self::read(&cache_dir()?, &account));
    }
    None
  }

  #[cfg(any(test, feature = "spotify-session"))]
  pub(crate) fn read(dir: &Path, account: &str) -> Self {
    let track = read_json::<SavedTrack>(&dir.join(TRACK_FILE))
      .filter(|saved| !account.is_empty() && saved.account == account);
    Self {
      home: Home::read(&dir.join(HOME_FILE), account),
      track,
      started: Instant::now(),
      finished: AtomicBool::new(false),
    }
  }

  fn matches(&self, app: &App) -> bool {
    self
      .track
      .as_ref()
      .is_some_and(|track| same_account(app, &track.account))
  }

  pub(crate) fn fill(&self, app: &App, message: &mut ServerMessage) {
    if let ServerMessage::Playback { payload, .. } = message {
      if payload.item.is_none() && !self.finished.load(Ordering::Relaxed) && self.matches(app) {
        payload.preview = self.track.as_ref().map(|track| track.preview.clone());
      }
    } else if let Some(home) = &self.home {
      home.fill(app, message);
    }
  }

  pub(crate) fn fill_resync(&self, app: &App, messages: &mut [ServerMessage]) {
    for message in messages {
      self.fill(app, message);
      if matches!(message, ServerMessage::Playback { payload, .. } if payload.preview.is_some()) {
        log::info!(
          "mobile playback: preview in socket snapshot after {} ms",
          self.started.elapsed().as_millis()
        );
      }
    }
  }

  /// A timeout or sign-out can remove the preview without a Playback revision.
  pub(crate) fn expire(&self, app: &App, now: Instant) -> Option<ServerMessage> {
    if self.finished.load(Ordering::Relaxed) {
      return None;
    }
    let elapsed = now.saturating_duration_since(self.started);
    let live = app.playback_view().0.is_some();
    if !live && elapsed < Duration::from_secs(10) && (self.track.is_none() || self.matches(app)) {
      return None;
    }
    self.finished.store(true, Ordering::Relaxed);
    if live {
      log::info!(
        "mobile playback: live track ready after {} ms",
        elapsed.as_millis()
      );
    } else if self.track.is_some() {
      let domain = DisplayDomain::Playback;
      return channel_message(app, domain, app.display_revisions().get(domain), None);
    }
    None
  }
}

impl Home {
  #[cfg(any(test, feature = "spotify-session"))]
  fn read(path: &Path, account: &str) -> Option<Self> {
    let saved: Self = read_json(path)?;
    (!account.is_empty() && saved.account == account).then_some(saved)
  }

  pub(crate) fn capture(app: &App) -> Option<Self> {
    let account = signed_in_account(app)?;
    if app.playlists().is_none() || app.recently_played.is_none() {
      return None;
    }
    let shelves = app.discover_view().shelves.as_deref()?;
    Some(Self {
      account: account.to_owned(),
      playlists: playlists(app).spotify,
      recent: recently_played(app),
      shelves: shelves.clone(),
    })
  }

  pub(crate) fn save(self) {
    if let Some(dir) = cache_dir() {
      write_json(&dir.join(HOME_FILE), &self);
    }
  }

  pub(crate) fn fill(&self, app: &App, message: &mut ServerMessage) {
    if !same_account(app, &self.account) {
      return;
    }
    match message {
      ServerMessage::Library { payload, .. } if app.playlists().is_none() => {
        payload.spotify.clone_from(&self.playlists);
      }
      ServerMessage::RecentlyPlayed { payload, .. } if app.recently_played.is_none() => {
        payload.clone_from(&self.recent);
      }
      // Only while a fetch runs: a failed one must leave the page free to ask again.
      ServerMessage::Discover { payload, .. } if payload.shelves.is_none() && payload.loading => {
        payload.shelves = Some(self.shelves.clone());
      }
      _ => {}
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::test_helpers::{playlist_info, user_info};

  #[test]
  fn a_preview_expires_without_a_playback_change_and_never_crosses_accounts() {
    let dir = tempfile::tempdir().unwrap();
    SavedTrack {
      account: "listener".into(),
      preview: TrackPreview {
        title: "Song".into(),
        artists: vec!["Singer".into()],
        image_url: None,
      },
    }
    .save(dir.path());
    let mut app = App::default();
    app.spotify_connected = true;
    let shows_preview = |startup: &Startup, app: &App| {
      let mut message = channel_message(app, DisplayDomain::Playback, 1, None).unwrap();
      startup.fill(app, &mut message);
      let ServerMessage::Playback { payload, .. } = message else {
        panic!()
      };
      payload.preview.is_some()
    };
    let startup = Startup::read(dir.path(), "listener");
    assert!(!shows_preview(
      &Startup::read(dir.path(), "someone else"),
      &app
    ));
    assert!(shows_preview(&startup, &app));
    *app.user_mut() = Some(user_info("other"));
    assert!(!shows_preview(&startup, &app));
    *app.user_mut() = None;
    app.spotify_connected = false;
    assert!(!shows_preview(&startup, &app));
    app.spotify_connected = true;
    assert!(startup
      .expire(&app, startup.started + Duration::from_secs(2))
      .is_none());
    let deadline = startup.started + Duration::from_secs(10);
    let Some(ServerMessage::Playback { payload, .. }) = startup.expire(&app, deadline) else {
      panic!()
    };
    assert!(payload.item.is_none() && payload.preview.is_none());
    assert!(!shows_preview(&startup, &app));
    assert!(startup.expire(&app, deadline).is_none());
    std::fs::write(dir.path().join(TRACK_FILE), b"{").unwrap();
    assert!(!shows_preview(&Startup::read(dir.path(), "listener"), &app));
  }

  #[test]
  fn the_library_of_youtube_music_is_never_saved_and_gets_no_spotify_rows() {
    let saved = Home {
      account: "listener".into(),
      playlists: vec![playlist_info("id", "Home", "listener", false)],
      recent: recently_played(&App::default()),
      shelves: Vec::new(),
    };
    let mut app = App::default();
    app.spotify_connected = true;
    app.set_active_source(Source::YouTubeMusic);
    let mut message = channel_message(&app, DisplayDomain::Library, 1, None).unwrap();
    saved.fill(&app, &mut message);
    let ServerMessage::Library { payload, .. } = message else {
      panic!()
    };
    assert!(payload.spotify.is_empty());

    *app.user_mut() = Some(user_info("ytmusic:me"));
    *app.playlists_mut() = Some(Default::default());
    app.recently_played = Some(Default::default());
    app.end_discover_fetch(Some(crate::core::test_helpers::discover_shelves()));
    app.note_display_changes();
    assert!(Home::capture(&app).is_none());
  }

  #[test]
  fn only_the_same_account_sees_cached_rows_and_an_empty_live_page_wins() {
    let mut app = App::default();
    app.spotify_connected = true;
    *app.user_mut() = Some(user_info("listener"));
    *app.playlists_mut() = Some(Default::default());
    app
      .all_playlists_mut()
      .push(playlist_info("id", "Home", "listener", false));
    app.recently_played = Some(Default::default());
    assert!(Home::capture(&app).is_none());
    app.end_discover_fetch(Some(crate::core::test_helpers::discover_shelves()));
    app.note_display_changes();
    let snapshot = Home::capture(&app).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("home.json");
    std::fs::write(&file, serde_json::to_vec(&snapshot).unwrap()).unwrap();
    assert!(Home::read(&file, "another").is_none());
    let saved = Home::read(&file, "listener").unwrap();
    let mut cold = App::default();
    cold.spotify_connected = true;
    let rows = |app: &App| {
      let mut message = channel_message(app, DisplayDomain::Library, 1, None).unwrap();
      saved.fill(app, &mut message);
      let ServerMessage::Library { payload, .. } = message else {
        panic!()
      };
      payload.spotify.len()
    };
    assert_eq!(rows(&cold), 1);
    assert!(cold.all_playlists().is_empty());
    *cold.user_mut() = Some(user_info("another"));
    assert_eq!(rows(&cold), 0);
    *cold.user_mut() = None;
    *cold.playlists_mut() = Some(Default::default());
    assert_eq!(rows(&cold), 0);
    std::fs::write(&file, b"{").unwrap();
    assert!(Home::read(&file, "listener").is_none());
  }
}
