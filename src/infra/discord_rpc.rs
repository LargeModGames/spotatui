use anyhow::Result;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const REPO_URL: &str = "https://github.com/LargeModGames/spotatui";
const REPO_TAGLINE: &str = "Open-source on GitHub";

#[derive(Clone, Debug)]
pub struct DiscordPlayback {
  pub item_uri: Option<String>,
  pub title: String,
  pub artist: String,
  pub album: String,
  pub state: String,
  pub image_url: Option<String>,
  pub duration_ms: u32,
  pub progress_ms: u128,
  pub is_playing: bool,
}

enum DiscordRpcCommand {
  SetActivity(DiscordPlayback),
  ClearActivity,
}

pub struct DiscordRpcManager {
  command_tx: Sender<DiscordRpcCommand>,
}

impl DiscordRpcManager {
  pub fn new(app_id: String) -> Result<Self> {
    let (command_tx, command_rx) = mpsc::channel();

    thread::spawn(move || run_discord_rpc_loop(app_id, command_rx));

    Ok(Self { command_tx })
  }

  pub fn set_activity(&self, playback: &DiscordPlayback) {
    let _ = self
      .command_tx
      .send(DiscordRpcCommand::SetActivity(playback.clone()));
  }

  pub fn clear(&self) {
    let _ = self.command_tx.send(DiscordRpcCommand::ClearActivity);
  }
}

fn run_discord_rpc_loop(app_id: String, command_rx: Receiver<DiscordRpcCommand>) {
  let mut client: Option<DiscordIpcClient> = None;
  let mut last_connect_attempt = Instant::now() - Duration::from_secs(30);

  for command in command_rx {
    if !ensure_connected(&app_id, &mut client, &mut last_connect_attempt) {
      continue;
    }

    let mut disconnect = false;

    if let Some(ref mut ipc_client) = client {
      let result = match command {
        DiscordRpcCommand::SetActivity(playback) => {
          let activity = build_activity(&playback);
          ipc_client.set_activity(activity)
        }
        DiscordRpcCommand::ClearActivity => ipc_client.clear_activity(),
      };

      if result.is_err() {
        let _ = ipc_client.close();
        disconnect = true;
      }
    }

    if disconnect {
      client = None;
    }
  }

  if let Some(ref mut client) = client {
    let _ = client.clear_activity();
    let _ = client.close();
  }
}

fn ensure_connected(
  app_id: &str,
  client: &mut Option<DiscordIpcClient>,
  last_connect_attempt: &mut Instant,
) -> bool {
  if client.is_some() {
    return true;
  }

  if last_connect_attempt.elapsed() < Duration::from_secs(5) {
    return false;
  }

  *last_connect_attempt = Instant::now();

  let mut new_client = DiscordIpcClient::new(app_id);
  match new_client.connect() {
    Ok(()) => {
      *client = Some(new_client);
      true
    }
    Err(_) => false,
  }
}

fn public_item_link(uri: &str) -> Option<(&'static str, String)> {
  match uri.split_once(':')? {
    #[cfg(feature = "youtube-music")]
    ("ytmusic", _) => {
      let id = crate::infra::ytmusic::map::public_video_id(uri)?;
      let path = if uri.starts_with("ytmusic:episode:") {
        "podcast/"
      } else {
        "watch?v="
      };
      Some((
        "Open in YouTube Music",
        format!("https://music.youtube.com/{path}{id}"),
      ))
    }
    #[cfg(feature = "youtube")]
    ("youtube", id) if id.len() == 11 && crate::infra::youtube::is_valid_video_id(id) => Some((
      "Open on YouTube",
      format!("https://www.youtube.com/watch?v={id}"),
    )),
    ("spotify", item) => {
      let (kind, id) = item.split_once(':')?;
      (matches!(kind, "track" | "episode")
        && id.len() == 22
        && id.bytes().all(|b| b.is_ascii_alphanumeric()))
      .then(|| {
        (
          "Open in Spotify",
          format!("https://open.spotify.com/{kind}/{id}"),
        )
      })
    }
    _ => None,
  }
}

fn build_activity(playback: &DiscordPlayback) -> activity::Activity<'_> {
  let mut buttons = Vec::new();
  let url = match playback.item_uri.as_deref().and_then(public_item_link) {
    Some((label, url)) => {
      buttons.push(activity::Button::new(label, url.clone()));
      url
    }
    None => REPO_URL.to_string(),
  };
  buttons.push(activity::Button::new("spotatui on GitHub", REPO_URL));

  let mut activity = activity::Activity::new()
    .buttons(buttons)
    .details(&playback.title)
    .details_url(url.clone())
    .state(&playback.state)
    .state_url(url)
    .activity_type(activity::ActivityType::Listening);

  if let Some(image_url) = playback.image_url.as_deref() {
    let assets = activity::Assets::new()
      .large_image(image_url)
      .large_text(REPO_URL)
      .small_text(REPO_TAGLINE);
    activity = activity.assets(assets);
  }

  if playback.is_playing && playback.duration_ms > 0 {
    let now_secs = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default()
      .as_secs() as i64;
    let progress_secs = (playback.progress_ms / 1000) as i64;
    let duration_secs = (playback.duration_ms as i64) / 1000;
    let start = now_secs.saturating_sub(progress_secs);
    let end = start.saturating_add(duration_secs);

    let timestamps = activity::Timestamps::new().start(start).end(end);
    activity = activity.timestamps(timestamps);
  }

  activity
}

#[cfg(test)]
mod tests {
  use super::*;

  fn buttons_with_links(uri: &str, expected_url: &str) -> serde_json::Value {
    let playback = DiscordPlayback {
      item_uri: Some(uri.into()),
      title: "Track".into(),
      artist: "Artist".into(),
      album: String::new(),
      state: "Artist".into(),
      image_url: None,
      duration_ms: 0,
      progress_ms: 0,
      is_playing: true,
    };
    let json = serde_json::to_value(build_activity(&playback)).unwrap();
    assert_eq!(json["details_url"], expected_url);
    assert_eq!(json["state_url"], expected_url);
    json["buttons"].clone()
  }

  #[test]
  fn spotify_buttons_link_to_the_playing_item_and_repo() {
    for kind in ["track", "episode"] {
      let id = "4uLU6hMCjMI75M1A2tKUQC";
      let url = format!("https://open.spotify.com/{kind}/{id}");
      assert_eq!(
        buttons_with_links(&format!("spotify:{kind}:{id}"), &url),
        serde_json::json!([
          {"label": "Open in Spotify", "url": url},
          {"label": "spotatui on GitHub", "url": REPO_URL}
        ])
      );
    }
  }

  #[cfg(feature = "youtube")]
  #[test]
  fn youtube_activity_links_to_the_video_and_repo() {
    let url = "https://www.youtube.com/watch?v=5NV6Rdv1a3I";
    assert_eq!(
      buttons_with_links("youtube:5NV6Rdv1a3I", url),
      serde_json::json!([
        {"label": "Open on YouTube", "url": url},
        {"label": "spotatui on GitHub", "url": REPO_URL}
      ])
    );
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn youtube_music_buttons_link_to_the_song_or_episode_only() {
    for (kind, path) in [("track", "watch?v="), ("episode", "podcast/")] {
      let uri = format!("ytmusic:{kind}:video-00001");
      let url = format!("https://music.youtube.com/{path}video-00001");
      let buttons = buttons_with_links(&uri, &url);
      assert_eq!(buttons[0]["label"], "Open in YouTube Music");
      assert_eq!(buttons[0]["url"], url);
    }
  }

  #[test]
  fn private_or_invalid_items_only_link_to_the_repo() {
    for uri in [
      "subsonic:private",
      "spotify:local:artist:album:title:90",
      "spotify:track:bad?token=secret",
      "youtube:5NV6Rdv1a3I&token=secret",
      "youtube:short",
      "ytmusic:playlist:video-00001",
      "ytmusic:track:short",
      "ytmusic:episode:video-00001?token=secret",
      "ytmusic:track:video-0000?",
      "youtube:5NV6Rdv1a3?",
    ] {
      assert_eq!(
        buttons_with_links(uri, REPO_URL),
        serde_json::json!([{"label": "spotatui on GitHub", "url": REPO_URL}])
      );
    }
  }

  #[cfg(feature = "subsonic")]
  #[test]
  fn subsonic_activity_carries_no_login_in_its_image() {
    let snapshot = crate::infra::media_metadata::tests::subsonic_snapshot();
    let playback = DiscordPlayback {
      item_uri: snapshot.item_uri.clone(),
      title: snapshot.metadata.title.clone(),
      artist: snapshot.primary_artist(),
      album: snapshot.metadata.album.clone(),
      state: "Artist - Album".to_string(),
      image_url: snapshot.metadata.image_url.clone(),
      duration_ms: snapshot.metadata.duration_ms,
      progress_ms: 0,
      is_playing: true,
    };
    let json = serde_json::to_string(&build_activity(&playback)).unwrap();
    assert!(json.contains("Track"), "{json}");
    for param in ["u=alice", "t=", "s="] {
      assert!(!json.contains(param), "{json}");
    }
  }
}
