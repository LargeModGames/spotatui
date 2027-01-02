#![cfg(test)]

#[cfg(any(feature = "tui", feature = "gui", feature = "local-files"))]
pub(crate) fn perf_tracks(n: usize) -> Vec<TrackInfo> {
  (0..n)
    .map(|i| {
      let mut track = TrackInfo::from(&full_track(&format!("{i:022}"), &format!("Song {i}")));
      track.image_url = Some(format!("https://i.scdn.co/image/{i:040}"));
      track
    })
    .collect()
}

use crate::core::app::{App, DiscoverPlaylist, DiscoverShelf, UserInfo};
use crate::core::plugin_api::PlaylistInfo;
#[cfg(any(
  feature = "tui",
  feature = "gui",
  feature = "streaming",
  feature = "youtube-music",
  feature = "local-files"
))]
use crate::core::plugin_api::TrackInfo;
use chrono::Duration;
use rspotify::model::{
  idtypes::{PlaylistId, UserId},
  playlist::PlaylistTracksRef,
  track::FullTrack,
  user::{PrivateUser, PublicUser},
  SimplifiedAlbum, SimplifiedArtist, SimplifiedPlaylist, TrackId,
};
use std::collections::HashMap;

/// Run one test in a child with a temporary HOME and XDG directories. Returns
/// true in the child; the parent verifies its result and returns false.
pub fn in_isolated_process(test_name: &str, config_home: &str) -> bool {
  const CHILD: &str = "SPOTATUI_ISOLATED_TEST";
  if std::env::var(CHILD).as_deref() == Ok(test_name) {
    return true;
  }
  let dir = tempfile::tempdir().unwrap();
  let home = dir.path().join("home");
  let temp = dir.path().join("tmp");
  std::fs::create_dir(&home).unwrap();
  std::fs::create_dir(&temp).unwrap();
  // Do not mutate the environment of the shared, multithreaded test process.
  let output = std::process::Command::new(std::env::current_exe().unwrap())
    .args(["--exact", test_name, "--nocapture"])
    .env(CHILD, test_name)
    .env("HOME", home)
    .env("TMPDIR", temp)
    .env("XDG_CONFIG_HOME", dir.path().join(config_home))
    .env("XDG_STATE_HOME", dir.path().join("state"))
    .env("XDG_CACHE_HOME", dir.path().join("cache"))
    .env("XDG_DATA_HOME", dir.path().join("data"))
    .env(
      "SPOTATUI_LAST_SESSION_PATH",
      dir.path().join("last_session.yml"),
    )
    .env("SPOTATUI_SKIP_UPDATE", "1")
    .output()
    .unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success() && stdout.contains("1 passed; 0 failed"),
    "{stdout}\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
  false
}

/// A queue-slot [`TrackInfo`] with only its `uri` and `name` set.
#[cfg(any(
  feature = "gui",
  feature = "streaming",
  feature = "youtube-music",
  all(feature = "local-files", feature = "internet-radio")
))]
pub fn queued_track(uri: &str, name: &str) -> TrackInfo {
  TrackInfo {
    generated_name: None,
    uri: Some(uri.to_string()),
    name: name.to_string(),
    artists: vec!["Artist".to_string()],
    album: "Album".to_string(),
    duration_ms: 180_000,
    id: None,
    album_id: None,
    artist_refs: Vec::new(),
    is_playable: true,
    is_local: false,
    track_number: 1,
    explicit: false,
    image_url: None,
    release_date: None,
  }
}

/// Domain [`UserInfo`] for tests. `display_name` mirrors `private_user`.
/// Two Made For You shelves: "Daily" with Daily Mix 1 and 2, "New" with Release Radar.
pub fn discover_shelves() -> Vec<DiscoverShelf> {
  let playlist = |id: &str, name: &str| DiscoverPlaylist {
    uri: format!("spotify:playlist:{id}"),
    name: name.to_string(),
    description: Some(format!("{name} for you")),
    image_url: None,
  };
  vec![
    DiscoverShelf {
      title: "Daily".to_string(),
      playlists: vec![
        playlist("37i9dQZF1E000000000001", "Daily Mix 1"),
        playlist("37i9dQZF1E000000000002", "Daily Mix 2"),
      ],
    },
    DiscoverShelf {
      title: "New".to_string(),
      playlists: vec![playlist("37i9dQZEVXb00000000003", "Release Radar")],
    },
  ]
}

pub fn user_info(id: &str) -> UserInfo {
  UserInfo {
    id: id.to_string(),
    display_name: Some("Test User".to_string()),
    country: None,
  }
}

pub fn set_test_user(app: &mut App, id: &str) {
  *app.user_mut() = Some(user_info(id));
}

#[cfg(feature = "tui")]
pub fn recv_start_playback(
  rx: &std::sync::mpsc::Receiver<crate::infra::network::IoEvent>,
) -> (Option<String>, Option<Vec<String>>, Option<usize>) {
  match rx.try_recv() {
    Ok(crate::infra::network::IoEvent::StartPlayback(context, uris, offset)) => {
      (context, uris, offset)
    }
    _ => panic!("expected StartPlayback"),
  }
}

/// Domain [`PlaylistInfo`] mirroring [`simplified_playlist`] (owner display name
/// equals the owner id, matching `PlaylistInfo::from_simplified` on that fixture).
pub fn playlist_info(id: &str, name: &str, owner_id: &str, collaborative: bool) -> PlaylistInfo {
  PlaylistInfo {
    generated_name: None,
    uri: format!("spotify:playlist:{id}"),
    name: name.to_string(),
    owner: owner_id.to_string(),
    track_count: 5,
    id: Some(id.to_string()),
    owner_id: Some(owner_id.to_string()),
    collaborative,
    public: Some(false),
    image_url: None,
  }
}

// Superseded by `user_info` after the playlist slice migrated `App.user` to the
// domain `UserInfo`; kept until the remaining slices that may still reference it land.
#[allow(deprecated, dead_code)]
pub fn private_user(id: &str) -> PrivateUser {
  PrivateUser {
    country: None,
    display_name: Some("Test User".to_string()),
    email: None,
    explicit_content: None,
    external_urls: HashMap::new(),
    followers: None,
    href: "https://api.spotify.com/v1/me".to_string(),
    id: UserId::from_id(id).unwrap().into_static(),
    images: None,
    product: None,
  }
}

#[allow(deprecated)]
pub fn public_user(id: &str, display_name: &str) -> PublicUser {
  PublicUser {
    display_name: Some(display_name.to_string()),
    external_urls: HashMap::new(),
    followers: None,
    href: format!("https://api.spotify.com/v1/users/{id}"),
    id: UserId::from_id(id).unwrap().into_static(),
    images: Vec::new(),
  }
}

#[allow(deprecated)]
pub fn simplified_playlist(
  id: &str,
  name: &str,
  owner_id: &str,
  collaborative: bool,
) -> SimplifiedPlaylist {
  let tracks = PlaylistTracksRef {
    href: format!("https://api.spotify.com/v1/playlists/{id}/tracks"),
    total: 5,
  };
  SimplifiedPlaylist {
    collaborative,
    external_urls: HashMap::new(),
    href: format!("https://api.spotify.com/v1/playlists/{id}"),
    id: PlaylistId::from_id(id).unwrap().into_static(),
    images: Vec::new(),
    name: name.to_string(),
    owner: public_user(owner_id, owner_id),
    public: Some(false),
    snapshot_id: "snapshot".to_string(),
    tracks: tracks.clone(),
    items: tracks,
  }
}

#[allow(deprecated)]
pub fn full_track(id: &str, name: &str) -> FullTrack {
  FullTrack {
    album: SimplifiedAlbum {
      name: "Test Album".to_string(),
      ..Default::default()
    },
    artists: vec![SimplifiedArtist {
      name: "Test Artist".to_string(),
      ..Default::default()
    }],
    available_markets: Vec::new(),
    disc_number: 1,
    duration: Duration::milliseconds(180_000),
    explicit: false,
    external_ids: HashMap::new(),
    external_urls: HashMap::new(),
    href: None,
    id: Some(TrackId::from_id(id).unwrap().into_static()),
    is_local: false,
    is_playable: Some(true),
    linked_from: None,
    restrictions: None,
    name: name.to_string(),
    popularity: 50,
    preview_url: None,
    track_number: 1,
    r#type: rspotify::model::Type::Track,
  }
}

#[cfg(feature = "tui")]
pub fn app_with_sidebar(position: &str) -> App {
  let mut app = App::default();
  app.user_config.behavior.sidebar_position = position.to_string();
  app
}

/// Browse YouTube Music with no Spotify session.
#[cfg(feature = "tui")]
pub fn app_on_youtube_music(
  signed_in: bool,
) -> (
  App,
  std::sync::mpsc::Receiver<crate::infra::network::IoEvent>,
) {
  use crate::core::source::Source;
  let (tx, rx) = std::sync::mpsc::channel();
  let mut app = App::new(tx, crate::core::user_config::UserConfig::new(), None)
    .under_source(Source::YouTubeMusic);
  app.set_youtube_music_account(crate::core::app::YouTubeMusicAccount {
    signed_in,
    ..Default::default()
  });
  if signed_in {
    set_test_user(&mut app, "ytmusic:me");
  }
  (app, rx)
}

#[cfg(feature = "tui")]
pub fn youtube_music_channel(
  id: Option<&str>,
  name: &str,
  selected: bool,
) -> crate::core::app::YouTubeMusicChannel {
  crate::core::app::YouTubeMusicChannel {
    id: id.map(str::to_string),
    name: name.to_string(),
    handle: Some(format!("@{name}")),
    image_url: None,
    selected,
  }
}

#[cfg(any(feature = "tui", feature = "youtube-music"))]
pub fn youtube_music_track(id: &str, name: &str) -> crate::core::plugin_api::TrackInfo {
  use crate::core::plugin_api::{ArtistRef, TrackInfo};
  let uri = format!("ytmusic:track:{id}");
  TrackInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: name.to_string(),
    artists: vec!["Band".to_string()],
    artist_refs: vec![ArtistRef {
      id: Some("ytmusic:artist:UCband".to_string()),
      name: "Band".to_string(),
    }],
    album: "Record".to_string(),
    album_id: Some("ytmusic:album:MPREb_record".to_string()),
    duration_ms: 200_000,
    is_playable: true,
    generated_name: None,
    is_local: false,
    track_number: 0,
    explicit: false,
    image_url: None,
    release_date: None,
  }
}

/// Play `track` from the queue, with no audio device.
#[cfg(feature = "queue-download")]
pub fn play_on_youtube_music(app: &mut App, track: crate::core::plugin_api::TrackInfo) {
  use crate::infra::queue::{DecodedQueuePlayback, QueueNowPlaying};
  app.queue_now = Some(QueueNowPlaying::Decoded(DecodedQueuePlayback {
    player: std::sync::Arc::new(crate::infra::audio::LocalPlayer::without_audio_device()),
    track,
    advancing: false,
    fetch_id: 0,
    tempfile: None,
    abort_handle: None,
    quality: None,
  }));
}

/// The events that the app sent to YouTube Music since the last call.
#[cfg(feature = "tui")]
pub fn youtube_music_events(
  rx: &std::sync::mpsc::Receiver<crate::infra::network::IoEvent>,
) -> Vec<crate::infra::network::IoEvent> {
  rx.try_iter()
    .filter_map(|event| match event {
      crate::infra::network::IoEvent::YtMusic(event) => Some(*event),
      _ => None,
    })
    .collect()
}

/// The sign-in requests among [`youtube_music_events`].
#[cfg(feature = "tui")]
pub fn youtube_music_requests(
  rx: &std::sync::mpsc::Receiver<crate::infra::network::IoEvent>,
) -> Vec<crate::core::app::YouTubeMusicRequest> {
  youtube_music_events(rx)
    .into_iter()
    .filter_map(|event| match event {
      crate::infra::network::IoEvent::YtMusicAccount(request) => Some(request),
      _ => None,
    })
    .collect()
}

#[cfg(feature = "tui")]
pub fn app_with_playbar(position: &str) -> App {
  let mut app = App::default();
  app.user_config.behavior.playbar_position = position.to_string();
  app
}

/// Play on another device, with `queue` as the Spotify queue mirror.
#[cfg(feature = "tui")]
pub fn play_elsewhere_with_queue(app: &mut App, queue: Vec<crate::core::plugin_api::PlayableInfo>) {
  app.current_playback_context = Some(playing_with_art("a", "u"));
  app.set_spotify_queue(Some(crate::core::app::QueueState {
    currently_playing: None,
    queue,
  }));
}

/// A Spotify track playing on another device, its album art at `image_url`.
pub fn playing_with_art(id: &str, image_url: &str) -> rspotify::model::CurrentPlaybackContext {
  use rspotify::model::{
    context::Actions, CurrentlyPlayingType, Device, DeviceType, Image, PlayableItem, RepeatState,
  };
  let mut track = full_track(id, "Cover Song");
  track.album.images = vec![Image {
    url: image_url.to_string(),
    height: None,
    width: None,
  }];
  rspotify::model::CurrentPlaybackContext {
    device: Device {
      id: Some("external".to_string()),
      is_active: true,
      is_private_session: false,
      is_restricted: false,
      name: "Phone".to_string(),
      _type: DeviceType::Smartphone,
      volume_percent: Some(50),
    },
    repeat_state: RepeatState::Off,
    shuffle_state: false,
    context: None,
    timestamp: chrono::Utc::now(),
    progress: None,
    is_playing: true,
    item: Some(PlayableItem::Track(track)),
    currently_playing_type: CurrentlyPlayingType::Track,
    actions: Actions::default(),
  }
}

/// Scripted [`Onboarding`] double: hands out canned prompt answers in order
/// (each with the trailing newline `read_line` would produce) and records
/// everything shown.
pub struct ScriptedOnboarding {
  answers: std::sync::Mutex<std::collections::VecDeque<String>>,
  pub shown: std::sync::Mutex<Vec<String>>,
  pub asked: std::sync::Mutex<Vec<crate::core::onboarding::OnboardingPrompt>>,
  /// Prompts read through `prompt_masked`, in order.
  #[cfg_attr(not(feature = "subsonic"), allow(dead_code))]
  pub masked_prompts: std::sync::Mutex<Vec<String>>,
  interactive: bool,
}

impl ScriptedOnboarding {
  pub fn with_answers(answers: &[&str]) -> Self {
    Self {
      answers: std::sync::Mutex::new(answers.iter().map(|answer| format!("{answer}\n")).collect()),
      shown: std::sync::Mutex::new(Vec::new()),
      asked: std::sync::Mutex::new(Vec::new()),
      masked_prompts: std::sync::Mutex::new(Vec::new()),
      interactive: true,
    }
  }

  /// A double for the non-interactive path (`is_interactive` reports false),
  /// matching what a windowed or piped frontend would see.
  pub fn non_interactive(answers: &[&str]) -> Self {
    let mut onboarding = Self::with_answers(answers);
    onboarding.interactive = false;
    onboarding
  }

  pub fn saw(&self, text: &str) -> bool {
    self.shown.lock().unwrap().iter().any(|shown| shown == text)
  }
}

impl crate::core::onboarding::Onboarding for ScriptedOnboarding {
  fn info(&self, text: &str) {
    self.shown.lock().unwrap().push(text.to_string());
  }

  fn progress(&self, text: &str) {
    self.shown.lock().unwrap().push(text.to_string());
  }

  fn prompt_masked(&self, prompt: &str) -> anyhow::Result<String> {
    self.masked_prompts.lock().unwrap().push(prompt.to_string());
    self.prompt_line(prompt)
  }

  fn prompt_line(&self, prompt: &str) -> anyhow::Result<String> {
    self.shown.lock().unwrap().push(prompt.to_string());
    self
      .answers
      .lock()
      .unwrap()
      .pop_front()
      .ok_or_else(|| anyhow::anyhow!("script ran out of answers for prompt {prompt:?}"))
  }

  fn pick_sources(
    &self,
    _options: &[crate::core::source::Source],
  ) -> anyhow::Result<Option<Vec<crate::core::source::Source>>> {
    Ok(None)
  }

  fn is_interactive(&self) -> bool {
    self.interactive
  }

  fn ask(
    &self,
    prompt: &crate::core::onboarding::OnboardingPrompt,
  ) -> anyhow::Result<crate::core::onboarding::OnboardingAnswer> {
    use crate::core::onboarding::{confirm_answer, OnboardingPrompt};
    self.asked.lock().unwrap().push(prompt.clone());
    // Record what the terminal impl would render, so `saw` can pin the text.
    let OnboardingPrompt::Confirm {
      title,
      body,
      question,
    } = prompt;
    {
      let mut shown = self.shown.lock().unwrap();
      shown.push(title.clone());
      shown.push(body.clone());
      shown.push(question.clone());
    }
    let answer = self
      .answers
      .lock()
      .unwrap()
      .pop_front()
      .ok_or_else(|| anyhow::anyhow!("script ran out of answers for prompt {prompt:?}"))?;
    Ok(confirm_answer(&answer))
  }
}
