//! The subcommands on YouTube Music that differ from the Spotify ones: the
//! account, and playback through the running spotatui, because this process
//! has no player.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use clap::{Arg, ArgMatches, Command};
use rspotify::model::enums::RepeatState;
use serde_json::{json, Value};
use ytmusic::model::{LikeStatus, Track};
use ytmusic::{Link, YtMusic};

use super::clap::check_play_uri_flags;
use super::cli_app::{random_offset, seek_target};
use super::util::{Flag, Format, FormatType, JumpDirection, Type};
use super::{CliApp, CommandProvider};
use crate::core::action::Action;
use crate::core::app::{YouTubeMusicChannel, YouTubeMusicRequest, YOUTUBE_MUSIC_LIKED};
use crate::infra::network::IoEvent;
use crate::infra::ytmusic::{self as service, map};

#[cfg(feature = "mcp-server")]
use crate::infra::mcp::player::RunningPlayer;

const SIGN_IN_NOTICE: &str = "A separate browser window opens with the Google sign-in. \
YouTube Music has no official interface for apps, and Google can restrict an account that uses one. \
Close the window or press Ctrl+C to stop.";
const NOT_YOUTUBE_MUSIC: &str = "the playing track is not from YouTube Music";
const NOT_CHANGED: &str =
  "the running spotatui did not change it. Its status line can show the reason";
/// Time for the running spotatui to change its track.
const TRACK_CHANGE_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A build with no control channel has no way to a player.
#[cfg(not(feature = "mcp-server"))]
struct RunningPlayer;

#[cfg(not(feature = "mcp-server"))]
struct ToolReply {
  text: String,
  data: Value,
}

#[cfg(not(feature = "mcp-server"))]
impl RunningPlayer {
  fn find() -> Result<Self> {
    bail!("this build of spotatui cannot reach the running spotatui (no `mcp-server` feature)")
  }

  async fn call(&self, _tool: &str, _arguments: Value) -> Result<ToolReply> {
    Self::find().map(|_| ToolReply {
      text: String::new(),
      data: Value::Null,
    })
  }

  async fn control(&self, _action: &Action) -> Result<ToolReply> {
    self.call("", Value::Null).await
  }
}

pub fn youtube_music_subcommand() -> Command {
  Command::new("youtube-music")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Signs in to YouTube Music and chooses the channel")
    .visible_alias("ytm")
    .subcommand_required(true)
    .subcommand(
      Command::new("sign-in").about("Opens the Google sign-in in a separate browser window"),
    )
    .subcommand(Command::new("sign-out").about("Forgets the YouTube Music sign-in"))
    .subcommand(Command::new("channels").about("Lists the channels of the sign-in"))
    .subcommand(
      Command::new("use-channel")
        .about("Uses the library of another channel of the sign-in")
        .arg(
          Arg::new("channel")
            .required(true)
            .value_name("CHANNEL")
            .help("The name, the handle or the id from `channels`"),
        ),
    )
}

/// The channel that the user named by its id, handle or name.
fn find_channel<'a>(
  channels: &'a [YouTubeMusicChannel],
  wanted: &str,
) -> Result<&'a YouTubeMusicChannel> {
  let wanted = wanted.trim();
  let handle = |text: &str| text.trim_start_matches('@').to_lowercase();
  let by_id = |c: &&YouTubeMusicChannel| c.id.as_deref() == Some(wanted);
  let by_handle = |c: &&YouTubeMusicChannel| {
    c.handle
      .as_deref()
      .is_some_and(|text| handle(text) == handle(wanted))
  };
  let by_name = |c: &&YouTubeMusicChannel| c.name.to_lowercase() == wanted.to_lowercase();
  channels
    .iter()
    .find(by_id)
    .or_else(|| channels.iter().find(by_handle))
    .or_else(|| channels.iter().find(by_name))
    .ok_or_else(|| anyhow!("no channel with the name, handle or id '{wanted}'"))
}

fn channel_line(channel: &YouTubeMusicChannel) -> String {
  let mark = if channel.selected { "*" } else { " " };
  let details: Vec<&str> = [channel.handle.as_deref(), channel.id.as_deref()]
    .into_iter()
    .flatten()
    .collect();
  let text = match details.is_empty() {
    true => format!("{mark} {}", channel.name),
    false => format!("{mark} {} ({})", channel.name, details.join(", ")),
  };
  text.chars().filter(|c| !c.is_control()).collect()
}

/// What the running spotatui plays, as `get_now_playing` tells it.
struct NowPlaying(Value);

impl NowPlaying {
  fn text(&self, key: &str) -> String {
    self.0[key].as_str().unwrap_or_default().to_string()
  }

  fn uri(&self) -> Option<&str> {
    self.0["uri"].as_str()
  }

  fn number(&self, key: &str) -> u32 {
    self.0[key].as_u64().unwrap_or(0) as u32
  }

  fn format(&self, liked: bool) -> Vec<Format> {
    let repeat = match self.0["repeat"].as_str() {
      Some("track") => RepeatState::Track,
      Some("context") => RepeatState::Context,
      _ => RepeatState::Off,
    };
    vec![
      Format::Album(self.text("album")),
      Format::Artist(self.text("artist")),
      Format::Track(self.text("title")),
      Format::Uri(self.text("uri")),
      Format::Position((self.number("progress_ms"), self.number("duration_ms"))),
      Format::Flags((repeat, self.0["shuffle"] == true, liked)),
      Format::Device("spotatui".to_string()),
      Format::Volume(self.number("volume")),
      Format::Playing(self.0["is_playing"] == true),
    ]
  }
}

async fn now_playing(player: &RunningPlayer) -> Result<NowPlaying> {
  Ok(NowPlaying(
    player.call("get_now_playing", json!({})).await?.data,
  ))
}

/// Waits until the running spotatui shows a playback that `arrived` accepts.
async fn wait_for(player: &RunningPlayer, arrived: impl Fn(&NowPlaying) -> bool) -> Result<bool> {
  let poll = async {
    loop {
      if arrived(&now_playing(player).await?) {
        return Ok(true);
      }
      tokio::time::sleep(POLL_INTERVAL).await;
    }
  };
  let polled = tokio::time::timeout(TRACK_CHANGE_TIMEOUT, poll).await;
  polled.unwrap_or(Ok(false))
}

/// Toggles one state of the playback, and waits until the running spotatui shows it.
async fn toggle(player: &RunningPlayer, action: Action, key: &str) -> Result<()> {
  let before = now_playing(player).await?;
  before.uri().ok_or_else(|| anyhow!("no track playing"))?;
  player.control(&action).await?;
  if !wait_for(player, |now| now.0[key] != before.0[key]).await? {
    bail!(NOT_CHANGED);
  }
  Ok(())
}

async fn skip(player: &RunningPlayer, direction: JumpDirection, amount: u64) -> Result<()> {
  let before = now_playing(player).await?.uri().map(str::to_string);
  for _ in 0..amount {
    match direction {
      JumpDirection::Next => player.call("skip_track", json!({})).await?,
      JumpDirection::Previous => player.control(&Action::ForcePreviousTrack).await?,
    };
  }
  wait_for(player, |now| now.uri() != before.as_deref()).await?;
  Ok(())
}

async fn seek(player: &RunningPlayer, seconds: &str) -> Result<()> {
  let playing = now_playing(player).await?;
  let target = seek_target(seconds, playing.number("progress_ms"));
  if target > playing.number("duration_ms") {
    return skip(player, JumpDirection::Next, 1).await;
  }
  player.control(&Action::SeekTo(target)).await?;
  let near = |now: &NowPlaying| now.number("progress_ms").abs_diff(target) < 2_000;
  if !wait_for(player, near).await? {
    bail!(NOT_CHANGED);
  }
  Ok(())
}

async fn playlist_tracks(client: &YtMusic, uri: &str, max: usize) -> Result<Vec<Track>> {
  let id = map::playlist_id(uri).ok_or_else(|| anyhow!("'{uri}' is not a playlist URI"))?;
  let mut tracks = Vec::new();
  service::walk(client, &id, |_, row| {
    tracks.push(row.clone());
    tracks.len() >= max
  })
  .await?;
  Ok(tracks)
}

impl CliApp {
  /// Runs a subcommand that YouTube Music answers in its own way. `None` for one
  /// that the common code answers.
  pub(super) async fn run_on_youtube_music(
    &mut self,
    cmd: &str,
    matches: &ArgMatches,
  ) -> Option<Result<String>> {
    let ours = {
      let app = self.net.app.lock().await;
      CommandProvider::of(cmd, matches).is_youtube_music(app.active_source, app.spotify_connected)
    };
    match cmd {
      _ if !ours => None,
      "youtube-music" => Some(self.youtube_music_account(matches).await),
      "play" => Some(self.play_on_youtube_music(matches).await),
      "playback" => Some(self.control_running_player(matches).await),
      "list" if matches.contains_id("playlist-tracks") => {
        let uri = matches.get_one::<String>("playlist-tracks").unwrap();
        Some(self.list_youtube_music_playlist(uri, matches).await)
      }
      "list" if matches.get_flag("liked") => Some(match self.require_sign_in().await {
        Ok(()) => {
          self
            .list_youtube_music_playlist(YOUTUBE_MUSIC_LIKED, matches)
            .await
        }
        Err(e) => Err(e),
      }),
      _ => None,
    }
  }

  async fn youtube_music_client(&self) -> Result<YtMusic> {
    match service::service(&self.net.app).await {
      Some(service) => Ok(service.client().clone()),
      None => {
        let app = self.net.app.lock().await;
        Err(anyhow!(
          "{}",
          app
            .status_message()
            .unwrap_or("YouTube Music did not start")
        ))
      }
    }
  }

  async fn list_youtube_music_playlist(
    &mut self,
    uri: &str,
    matches: &ArgMatches,
  ) -> Result<String> {
    let format = matches.get_one::<String>("format").unwrap();
    let max = match matches.get_one::<String>("limit") {
      Some(max) => super::cli_app::parse_track_limit(max)? as usize,
      None => usize::MAX,
    };
    let client = self.youtube_music_client().await?;
    let tracks = map::tracks(&playlist_tracks(&client, uri, max).await?);
    if tracks.is_empty() {
      return Ok("No tracks found".to_string());
    }
    let line = |track| {
      let values = Format::from_type(FormatType::TrackInfo(Box::new(track)));
      self.format_output(format.clone(), values)
    };
    Ok(tracks.into_iter().map(line).collect::<Vec<_>>().join("\n"))
  }

  // spotatui youtube-music ...
  async fn youtube_music_account(&mut self, matches: &ArgMatches) -> Result<String> {
    match matches.subcommand() {
      Some(("sign-in", _)) => {
        eprintln!("{SIGN_IN_NOTICE}");
        self.want_sign_in().await;
        // The dropped sign-in closes the browser and removes its profile.
        let message = tokio::select! {
          message = self.change_account(YouTubeMusicRequest::SignIn) => message?,
          _ = tokio::signal::ctrl_c() => bail!("the sign-in was stopped"),
        };
        self
          .require_sign_in()
          .await
          .map_err(|_| anyhow!("{message}"))?;
        Ok(message)
      }
      Some(("sign-out", _)) => {
        self.require_sign_in().await?;
        self.change_account(YouTubeMusicRequest::SignOut).await
      }
      Some(("channels", _)) => {
        let channels = self.channels().await?;
        Ok(
          channels
            .iter()
            .map(channel_line)
            .collect::<Vec<_>>()
            .join("\n"),
        )
      }
      Some(("use-channel", matches)) => {
        let channels = self.channels().await?;
        let channel = find_channel(&channels, matches.get_one::<String>("channel").unwrap())?;
        if channel.selected {
          return Ok(format!("YouTube Music: signed in as {}", channel.name));
        }
        let id = channel.id.clone();
        self
          .change_account(YouTubeMusicRequest::UseChannel { id })
          .await
      }
      // Enforced by clap
      _ => unreachable!(),
    }
  }

  /// The browser opens only while the account shows this wish.
  async fn want_sign_in(&self) {
    let mut app = self.net.app.lock().await;
    app.update_youtube_music_account(|account| account.signing_in = true);
  }

  async fn require_sign_in(&self) -> Result<()> {
    if self.net.app.lock().await.youtube_music_account().signed_in {
      return Ok(());
    }
    bail!("not signed in to YouTube Music. Run `spotatui youtube-music sign-in`")
  }

  /// The status line that the account request leaves behind.
  async fn change_account(&mut self, request: YouTubeMusicRequest) -> Result<String> {
    self.ask(IoEvent::YtMusicAccount(request)).await?;
    let app = self.net.app.lock().await;
    Ok(app.status_message().unwrap_or_default().to_string())
  }

  async fn channels(&mut self) -> Result<Vec<YouTubeMusicChannel>> {
    self.require_sign_in().await?;
    let event = IoEvent::YtMusic(Box::new(IoEvent::GetUser));
    self.ask(event).await?;
    let channels = self
      .net
      .app
      .lock()
      .await
      .youtube_music_account()
      .channels
      .clone();
    if channels.is_empty() {
      bail!("YouTube Music sent no channels for this sign-in");
    }
    Ok(channels)
  }

  // spotatui play ...
  async fn play_on_youtube_music(&mut self, matches: &ArgMatches) -> Result<String> {
    refuse_device(matches)?;
    let (queue, random) = (matches.get_flag("queue"), matches.get_flag("random"));
    let player = RunningPlayer::find()?;
    let uri = match matches.get_one::<String>("uri") {
      Some(uri) => {
        check_play_uri_flags(uri, queue, random).map_err(|e| anyhow!(e))?;
        uri.to_string()
      }
      None => {
        let name = matches.get_one::<String>("name").unwrap();
        self.find(name, &Type::play_from_matches(matches)).await?
      }
    };
    let format = matches.get_one::<String>("format").unwrap();
    self
      .start_in_running_player(&player, &uri, queue, random, format)
      .await
  }

  async fn start_in_running_player(
    &mut self,
    player: &RunningPlayer,
    uri: &str,
    to_queue: bool,
    random: bool,
    format: &str,
  ) -> Result<String> {
    let client = self.youtube_music_client().await?;
    let mut list = service::Songs::of(&client, uri);
    // The running spotatui checks a single track itself.
    let first = match &mut list {
      Some(songs) => {
        let mut uris: Vec<String> = Vec::new();
        while random || uris.is_empty() {
          let Some(rows) = songs.next_page().await? else {
            break;
          };
          uris.extend(rows.into_iter().flatten().filter_map(|t| t.uri));
        }
        let offset = random_offset(uris.len() as u32).filter(|_| random);
        uris
          .into_iter()
          .nth(offset.unwrap_or(0))
          .ok_or_else(|| anyhow!("YouTube Music has no track to play for {uri}"))?
      }
      None => uri.to_string(),
    };
    if to_queue {
      let tracks = json!({ "tracks": [{ "uri": first }] });
      let reply = player.call("queue_tracks", tracks).await?.text;
      let status = self.player_status(player, format, None).await;
      return Ok(status.unwrap_or(reply));
    }
    if list.is_some() {
      let start = Action::PlayTrackInContext {
        context: uri.to_string(),
        track: first.clone(),
      };
      player.control(&start).await?;
    } else {
      player.call("play_now", json!({ "uri": first })).await?;
    }
    // A paused player can show this track from before the start.
    let started = |now: &NowPlaying| now.uri() == Some(&first) && now.0["is_playing"] == true;
    if !wait_for(player, started).await? {
      bail!("spotatui did not start the track. Its status line shows the reason");
    }
    // The title is the URI until the player knows the track.
    wait_for(player, |now| now.text("title") != first).await?;
    self.player_status(player, format, None).await
  }

  // spotatui playback ... for a user with no Spotify login
  async fn control_running_player(&mut self, matches: &ArgMatches) -> Result<String> {
    refuse_device(matches)?;
    if matches.contains_id("transfer") {
      bail!("--transfer works only with Spotify");
    }
    self.control(&RunningPlayer::find()?, matches).await
  }

  async fn control(&mut self, player: &RunningPlayer, matches: &ArgMatches) -> Result<String> {
    if matches.get_flag("share-track") || matches.get_flag("share-album") {
      let playing = now_playing(player).await?;
      return self
        .share_url(playing.uri(), matches.get_flag("share-album"))
        .await;
    }
    if matches.get_flag("toggle") {
      toggle(player, Action::TogglePlayback, "is_playing").await?;
    }
    let mut rated = None;
    for flag in Flag::from_matches(matches) {
      match flag {
        Flag::Like(liked) => {
          let playing = now_playing(player).await?;
          let uri = playing.uri().ok_or_else(|| anyhow!("no track playing"))?;
          if uri.starts_with("ytmusic:episode:") {
            bail!("spotatui only supports likes for YouTube Music songs");
          }
          map::song_id(uri).ok_or_else(|| anyhow!(NOT_YOUTUBE_MUSIC))?;
          let arguments = json!({ "uris": [uri], "liked": liked });
          player.call("like_tracks", arguments).await?;
          rated = Some((uri.to_string(), liked));
        }
        Flag::Shuffle => toggle(player, Action::ToggleShuffle, "shuffle").await?,
        Flag::Repeat => toggle(player, Action::CycleRepeat, "repeat").await?,
      }
    }
    match (matches.get_count("next"), matches.get_count("previous")) {
      (0, 0) => {}
      // The first step back goes to the start of the track.
      (0, 1) => seek(player, "0").await?,
      (0, back) => skip(player, JumpDirection::Previous, u64::from(back) - 1).await?,
      (next, _) => skip(player, JumpDirection::Next, next.into()).await?,
    }
    if let Some(volume) = matches.get_one::<String>("volume") {
      let percent: u8 = volume.parse()?;
      player.control(&Action::SetVolume(percent)).await?;
    }
    if let Some(seconds) = matches.get_one::<String>("seek") {
      seek(player, seconds).await?;
    }
    let format = matches.get_one::<String>("format").unwrap();
    self.player_status(player, format, rated).await
  }

  async fn share_url(&self, uri: Option<&str>, album: bool) -> Result<String> {
    let uri = uri.ok_or_else(|| anyhow!("nothing is playing, so there is nothing to share"))?;
    let video = map::video_id(uri).ok_or_else(|| anyhow!(NOT_YOUTUBE_MUSIC))?;
    if !album {
      let link = Link::Track {
        video,
        playlist: None,
      };
      return Ok(link.url());
    }
    let track = service::track_info(&self.youtube_music_client().await?, uri).await?;
    let id = track.album_id.as_deref().and_then(map::album_id);
    id.map(|id| Link::Album(id).url())
      .ok_or_else(|| anyhow!("the playing track has no album on YouTube Music"))
  }

  /// `rated` is a song with the like that this command gave it.
  async fn player_status(
    &self,
    player: &RunningPlayer,
    format: &str,
    rated: Option<(String, bool)>,
  ) -> Result<String> {
    let playing = now_playing(player).await?;
    let uri = playing.uri().ok_or_else(|| anyhow!("no track playing"))?;
    let known = rated.filter(|(rated, _)| rated == uri);
    let mut liked = known.as_ref().is_some_and(|(_, liked)| *liked);
    let asks = known.is_none() && format.contains("%f");
    if let Some(id) = map::song_id(uri).filter(|_| asks) {
      let tracks = self.youtube_music_client().await?.tracks(&[id]).await?;
      liked = tracks
        .first()
        .is_some_and(|track| track.like == Some(LikeStatus::Liked));
    }
    Ok(self.format_output(format.to_string(), playing.format(liked)))
  }
}

fn refuse_device(matches: &ArgMatches) -> Result<()> {
  match matches.contains_id("device") {
    true => bail!("--device works only with Spotify"),
    false => Ok(()),
  }
}

#[cfg(all(test, feature = "mcp-server"))]
mod tests {
  use super::*;
  use crate::cli::handle_matches;
  use crate::core::source::Source;
  use crate::core::user_config::UserConfig;
  use crate::infra::dj::tools::{DjToolCall, QueueItem, ToolOutcome};
  use crate::infra::network::Network;
  use crate::infra::ytmusic::test_answers::{self, Song};
  use crate::infra::ytmusic::testing::{
    account_menu, next_playlist_page, playlist_page, watch_page, Mock,
  };
  use std::sync::{Arc, Mutex};

  const ONE: Song = ("video-00001", "One", "Ann", true);
  const TWO: Song = ("video-00002", "Two", "Ann", false);
  const THREE: Song = ("video-00003", "Three", "Ann", false);

  async fn run(mock: &Mock, command: Command, args: &[&str]) -> Result<String> {
    let name = command.get_name().to_string();
    let matches = command
      .try_get_matches_from(std::iter::once(name.as_str()).chain(args.iter().copied()))
      .unwrap();
    let net = Network::new(None, &mock.app);
    handle_matches(&matches, name, net, UserConfig::new()).await
  }

  /// A running spotatui that starts what it is told, and the calls it got. The first
  /// two looks at a new track have its URI in place of the title.
  async fn running_player() -> (RunningPlayer, Arc<Mutex<Vec<DjToolCall>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&calls);
    let playing = Mutex::new((None::<String>, 0));
    let player = RunningPlayer::fake(move |call| {
      let (playing, looks) = &mut *playing.lock().unwrap();
      let outcome = match &call {
        DjToolCall::GetNowPlaying => {
          *looks += 1;
          let title = playing.as_deref().filter(|_| *looks <= 2).unwrap_or("Now");
          ToolOutcome::with_data(
            "now",
            json!({ "title": title, "artist": "Ann", "uri": playing, "is_playing": true }),
          )
        }
        DjToolCall::PlayNow { uri } => {
          *playing = Some(uri.clone());
          *looks = 0;
          ToolOutcome::ok("asked")
        }
        DjToolCall::Control(Action::PlayTrackInContext { track, .. }) => {
          *playing = Some(track.clone());
          *looks = 0;
          ToolOutcome::ok("asked")
        }
        _ => ToolOutcome::ok("queued"),
      };
      if call != DjToolCall::GetNowPlaying {
        log.lock().unwrap().push(call);
      }
      outcome
    })
    .await;
    (player, calls)
  }

  fn queued(call: &DjToolCall) -> Vec<&str> {
    match call {
      DjToolCall::QueueTracks { items, .. } => items
        .iter()
        .map(|item| match item {
          QueueItem::Uri(uri) => uri.as_str(),
          QueueItem::Named(_) => "a name",
        })
        .collect(),
      _ => Vec::new(),
    }
  }

  #[tokio::test]
  async fn a_failed_youtube_music_request_fails_the_command_with_one_line() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let error = run(
      &mock,
      crate::cli::search_subcommand(),
      &["queen", "--tracks"],
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.starts_with("YouTube Music: "), "{error}");
    assert_eq!(error.lines().count(), 1);
  }

  #[tokio::test]
  async fn a_dead_session_names_the_command_that_signs_in() {
    let mock = Mock::signed_in(|_, _| Err(401)).await;
    let error = run(&mock, youtube_music_subcommand(), &["channels"])
      .await
      .unwrap_err()
      .to_string();
    assert!(
      error.contains("Run `spotatui youtube-music sign-in`"),
      "{error}"
    );
  }

  #[tokio::test]
  async fn an_account_command_without_a_sign_in_makes_no_call() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    for args in [&["channels"][..], &["sign-out"], &["use-channel", "Ann"]] {
      let error = run(&mock, youtube_music_subcommand(), args).await;
      assert!(error.unwrap_err().to_string().starts_with("not signed in"));
    }
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_sign_in_takes_the_session_of_the_browser_window() {
    let mock = Mock::guest(|endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      _ => Err(400),
    })
    .await;
    let output = run(&mock, youtube_music_subcommand(), &["sign-in"]).await;
    assert_eq!(output.unwrap(), "YouTube Music: signed in as Ann");
    assert!(mock.stored_session().await.is_some());
    assert!(!mock.app.lock().await.youtube_music_account().signing_in);
  }

  #[tokio::test]
  async fn a_sign_out_that_leaves_the_session_file_fails_with_its_name() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    std::fs::remove_file(&mock.session_file).unwrap();
    std::fs::create_dir(&mock.session_file).unwrap();
    let result = run(&mock, youtube_music_subcommand(), &["sign-out"]).await;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("ytmusic_credentials.yml"), "{error}");
    assert!(!error.contains("invented"), "{error}");
  }

  #[tokio::test]
  async fn the_tracks_of_a_playlist_are_listed_over_all_pages_up_to_the_limit() {
    let mock = Mock::guest(|_, body| {
      Ok(match body.get("continuation") {
        Some(_) => test_answers::playlist_next(&[THREE], None),
        None => test_answers::playlist("Mix", &[ONE, TWO], Some("next")),
      })
    })
    .await;
    mock.app.lock().await.set_active_source(Source::Spotify);
    let uri = "ytmusic:playlist:PLlist-1";
    let list = crate::cli::list_subcommand;

    let all = run(&mock, list(), &["--playlist-tracks", uri, "-f", "%t"]).await;
    assert_eq!(all.unwrap(), "One\nTwo\nThree");

    let calls = mock.requests().len();
    let args = ["--playlist-tracks", uri, "-f", "%u", "--limit", "1"];
    let one = run(&mock, list(), &args).await;
    assert_eq!(one.unwrap(), "ytmusic:track:video-00001");
    assert_eq!(mock.requests().len(), calls + 1);
  }

  #[tokio::test]
  async fn a_short_list_of_liked_songs_reads_only_the_first_page() {
    let mock = Mock::signed_in(|_, body| {
      assert_eq!(body["browseId"], "VLLM");
      Ok(test_answers::playlist("Liked", &[ONE, TWO], Some("next")))
    })
    .await;
    mock
      .app
      .lock()
      .await
      .set_active_source(Source::YouTubeMusic);
    let args = ["--liked", "-f", "%t", "--limit", "1"];
    let songs = run(&mock, crate::cli::list_subcommand(), &args).await;
    assert_eq!(songs.unwrap(), "One");
    assert_eq!(mock.requests().len(), 1);
  }

  #[tokio::test]
  async fn an_album_starts_as_one_list_with_its_first_song() {
    let mock =
      Mock::guest(|_, _| Ok(test_answers::album("Album", "Ann", &[ONE, TWO, THREE]))).await;
    let (player, calls) = running_player().await;
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let output = cli
      .start_in_running_player(
        &player,
        "ytmusic:album:MPREb_album00001",
        false,
        false,
        "%t %u",
      )
      .await
      .unwrap();
    assert_eq!(output, "Now ytmusic:track:video-00001");
    let calls = calls.lock().unwrap();
    let start = Action::PlayTrackInContext {
      context: "ytmusic:album:MPREb_album00001".to_string(),
      track: "ytmusic:track:video-00001".to_string(),
    };
    assert_eq!(*calls, [DjToolCall::Control(start)]);
  }

  #[tokio::test]
  async fn a_list_starts_at_the_first_song_that_can_play_on_any_page() {
    let mock = Mock::guest(|_, body| {
      Ok(match body["continuation"].as_str() {
        Some(_) => test_answers::playlist_next(&[TWO, THREE], None),
        None => {
          let rows = vec![test_answers::deleted_row("gone")];
          test_answers::playlist_of_rows("List", false, rows, Some("2"))
        }
      })
    })
    .await;
    for random in [false, true] {
      let (player, _) = running_player().await;
      let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
      let uri = "ytmusic:playlist:PLlist";
      let started = cli.start_in_running_player(&player, uri, false, random, "%u");
      let started = started.await.unwrap();
      let songs: &[&str] = match random {
        true => &["ytmusic:track:video-00002", "ytmusic:track:video-00003"],
        false => &["ytmusic:track:video-00002"],
      };
      assert!(songs.contains(&started.as_str()), "{started}");
    }
  }

  #[tokio::test]
  async fn a_change_that_the_player_does_not_make_is_an_error() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[TWO]))).await;
    let paused = || {
      RunningPlayer::fake(|_| {
        let now = json!({ "uri": "ytmusic:track:video-00002", "title": "Two", "is_playing": false,
                          "progress_ms": 60_000, "duration_ms": 200_000 });
        ToolOutcome::with_data("now", now)
      })
    };
    assert!(control(&mock, &paused().await, &["--seek", "+30"])
      .await
      .is_err());
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let song = "ytmusic:track:video-00002";
    let player = paused().await;
    let start = cli.start_in_running_player(&player, song, false, false, "%u");
    assert!(start.await.is_err());
  }

  #[tokio::test]
  async fn playing_an_episode_preserves_its_kind_when_the_lookup_reports_a_song() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[TWO]))).await;
    let (player, calls) = running_player().await;
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let uri = "ytmusic:episode:video-00002".to_string();
    let result = cli
      .start_in_running_player(&player, &uri, false, false, "%u")
      .await
      .unwrap();
    assert_eq!(result, uri);
    assert_eq!(*calls.lock().unwrap(), [DjToolCall::PlayNow { uri }]);
  }

  #[tokio::test]
  async fn a_single_song_plays_now() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[TWO]))).await;
    let (player, calls) = running_player().await;
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let uri = "ytmusic:track:video-00002".to_string();
    cli
      .start_in_running_player(&player, &uri, false, false, "%t")
      .await
      .unwrap();
    assert_eq!(*calls.lock().unwrap(), [DjToolCall::PlayNow { uri }]);
    assert!(mock.requests().is_empty(), "the running spotatui asks");
  }

  #[tokio::test]
  async fn a_mix_is_its_first_page_with_and_without_a_page_of_its_own() {
    let uri = "ytmusic:playlist:RDa";
    for has_page in [true, false] {
      let mock = Mock::guest(move |endpoint, body| match endpoint {
        "browse" if !has_page => Err(404),
        "browse" if body.get("continuation").is_some() => Ok(next_playlist_page(&["c"], None)),
        "browse" => Ok(playlist_page(&["a", "b"], Some("more"))),
        _ => Ok(watch_page(&["a", "b"], Some("more"))),
      })
      .await;
      let args = ["--playlist-tracks", uri, "-f", "%u"];
      let listed = run(&mock, crate::cli::list_subcommand(), &args).await;
      assert_eq!(listed.unwrap(), "ytmusic:track:a\nytmusic:track:b");

      let (player, calls) = running_player().await;
      let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
      let played = cli
        .start_in_running_player(&player, uri, false, false, "%u")
        .await;
      assert_eq!(played.unwrap(), "ytmusic:track:a");
      assert_eq!(calls.lock().unwrap().len(), 1);
    }
  }

  #[tokio::test]
  async fn a_queued_song_does_not_interrupt_what_plays() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[TWO]))).await;
    let (player, calls) = running_player().await;
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let uri = "ytmusic:track:video-00002";
    let output = cli
      .start_in_running_player(&player, uri, true, false, "%t")
      .await;
    assert_eq!(output.unwrap(), "queued");
    let calls = calls.lock().unwrap();
    assert_eq!(queued(&calls[0]), [uri]);
    assert_eq!(calls.len(), 1);
  }

  #[tokio::test]
  async fn a_playback_option_of_spotify_connect_is_refused_by_name() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    mock.app.lock().await.spotify_connected = false;
    for (args, name) in [
      (&["--transfer", "Kitchen"][..], "--transfer"),
      (&["--status", "-d", "Kitchen"], "--device"),
    ] {
      let result = run(&mock, crate::cli::playback_subcommand(), args).await;
      let error = result.unwrap_err().to_string();
      assert!(error.starts_with(name), "{error}");
    }
  }

  async fn control(mock: &Mock, player: &RunningPlayer, args: &[&str]) -> Result<String> {
    let args = std::iter::once("playback").chain(args.iter().copied());
    let matches = crate::cli::playback_subcommand()
      .try_get_matches_from(args)
      .unwrap();
    let mut cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    cli.control(player, &matches).await
  }

  /// A running spotatui with three songs that does what it is told.
  async fn controlled_player() -> RunningPlayer {
    let state = Mutex::new((
      json!({ "title": "Now", "is_playing": true, "shuffle": false, "repeat": "off",
              "progress_ms": 60_000, "duration_ms": 200_000, "volume": 80 }),
      1,
    ));
    RunningPlayer::fake(move |call| {
      let (now, song) = &mut *state.lock().unwrap();
      match call {
        DjToolCall::SkipTrack => *song += 1,
        DjToolCall::Control(action) => match action {
          Action::TogglePlayback => now["is_playing"] = json!(false),
          Action::ToggleShuffle => now["shuffle"] = json!(true),
          Action::CycleRepeat => now["repeat"] = json!("context"),
          Action::ForcePreviousTrack => *song -= 1,
          Action::SeekTo(ms) => now["progress_ms"] = json!(ms),
          Action::SetVolume(percent) => now["volume"] = json!(percent),
          other => panic!("{other:?}"),
        },
        _ => {}
      }
      now["uri"] = json!(["ytmusic:track:0", "ytmusic:track:1", "ytmusic:track:2"][*song]);
      ToolOutcome::with_data("now", now.clone())
    })
    .await
  }

  #[tokio::test]
  async fn the_playback_flags_control_the_running_spotatui() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[TWO]))).await;
    let config = UserConfig::new().behavior;
    let shuffled = format!("{} {}", config.shuffle_icon, config.repeat_context_icon);
    for (args, expected) in [
      (&["--toggle", "-f", "%s"][..], config.paused_icon.as_str()),
      (&["--shuffle", "--repeat", "-f", "%f"], shuffled.as_str()),
      (&["--volume", "40", "-f", "%v"], "40"),
      (&["--seek", "+10", "-f", "%r"], "1:10/3:20"),
      (&["--seek", "500", "-f", "%u"], "ytmusic:track:2"),
      (&["-p", "-f", "%u %r"], "ytmusic:track:1 0:00/3:20"),
      (&["-pp", "-f", "%u"], "ytmusic:track:0"),
      (&["-n", "-f", "%u"], "ytmusic:track:2"),
    ] {
      let output = control(&mock, &controlled_player().await, args).await;
      assert!(
        output.as_ref().unwrap().starts_with(expected),
        "{args:?}: {output:?}"
      );
    }
  }

  /// A running spotatui that plays `uri` and answers a like with `reply`.
  async fn player_of(uri: &'static str, reply: fn() -> ToolOutcome) -> RunningPlayer {
    RunningPlayer::fake(move |call| match call {
      DjToolCall::LikeTracks { .. } => reply(),
      _ => ToolOutcome::with_data("now", json!({ "title": "One", "uri": uri })),
    })
    .await
  }

  #[tokio::test]
  async fn a_like_that_fails_in_the_running_spotatui_fails_the_command() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let refused = || ToolOutcome::error("the service answered 429");
    let player = player_of("ytmusic:track:video-00001", refused).await;
    let error = control(&mock, &player, &["--like"]).await.unwrap_err();
    assert_eq!(error.to_string(), "the service answered 429");

    let player = player_of("file:///a.mp3", refused).await;
    let error = control(&mock, &player, &["--like"]).await.unwrap_err();
    assert_eq!(error.to_string(), NOT_YOUTUBE_MUSIC);
  }

  #[tokio::test]
  async fn the_printed_like_is_the_one_that_the_command_gave() {
    // The server still answers with the old ratings.
    let mock = Mock::signed_in(|_, _| Ok(test_answers::queue(&[ONE, TWO]))).await;
    let icon = &UserConfig::new().behavior.liked_icon;
    for (flag, liked) in [("--like", true), ("--dislike", false)] {
      let player = player_of("ytmusic:track:video-00001", || ToolOutcome::ok("done")).await;
      let output = control(&mock, &player, &[flag, "-f", "%f"]).await.unwrap();
      assert_eq!(output.contains(icon.as_str()), liked, "{flag}: {output}");
    }
  }

  fn channel(name: &str, handle: Option<&str>, id: Option<&str>) -> YouTubeMusicChannel {
    YouTubeMusicChannel {
      id: id.map(str::to_string),
      name: name.to_string(),
      handle: handle.map(str::to_string),
      image_url: None,
      selected: id.is_none(),
    }
  }

  #[test]
  fn a_channel_is_found_by_its_id_handle_or_name() {
    let channels = [
      channel("Ann", Some("@ann"), None),
      channel("Ann Band", Some("@annband"), Some("1001")),
    ];
    for wanted in ["1001", "@annband", "AnnBand", "ann band"] {
      let found = find_channel(&channels, wanted).unwrap();
      assert_eq!(found.name, "Ann Band", "{wanted}");
    }
    assert!(find_channel(&channels, "other").is_err());
    assert_eq!(channel_line(&channels[0]), "* Ann (@ann)");
    assert_eq!(channel_line(&channels[1]), "  Ann Band (@annband, 1001)");
  }

  #[tokio::test]
  async fn the_playing_song_gives_its_link() {
    let mock = Mock::guest(|_, _| Ok(test_answers::queue(&[ONE]))).await;
    let cli = CliApp::new(Network::new(None, &mock.app), UserConfig::new());
    let uri = Some("ytmusic:track:video-00001");
    assert_eq!(
      cli.share_url(uri, false).await.unwrap(),
      "https://music.youtube.com/watch?v=video-00001"
    );
    assert_eq!(
      cli.share_url(uri, true).await.unwrap(),
      "https://music.youtube.com/browse/MPREb_album00001"
    );
    assert!(cli.share_url(Some("file:///a.mp3"), false).await.is_err());
  }
}
