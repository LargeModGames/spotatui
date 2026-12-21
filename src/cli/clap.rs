use clap::{builder::ArgPredicate, Arg, ArgAction, ArgGroup, Command};

use crate::infra::network::ids;
use crate::infra::network::search::SPOTIFY_SEARCH_LIMIT;

fn device_arg() -> Arg {
  Arg::new("device")
    .short('d')
    .long("device")
    .value_name("DEVICE")
    .help("Specifies the Spotify device to use")
}

fn format_arg() -> Arg {
  Arg::new("format")
    .short('f')
    .long("format")
    .value_name("FORMAT")
    .help("Specifies the output format")
    .long_help(
      "There are multiple format specifiers you can use: %a: artist, %b: album, %p: playlist, \
%t: track, %h: show, %f: flags (shuffle, repeat, like), %s: playback status, %v: volume, %d: current device, \
%u: URI, %r: progress. \
Example: spotatui pb -s -f 'playing on %d at %v%'",
    )
}

/// The URI of a YouTube Music URI or link; `None` for any other text.
#[cfg(feature = "youtube-music")]
fn youtube_music_uri(input: &str) -> Option<String> {
  crate::infra::ytmusic::map::uri_of(input)
}

#[cfg(not(feature = "youtube-music"))]
fn youtube_music_uri(_input: &str) -> Option<String> {
  None
}

/// Refuses a URI `play --uri` cannot start, so it fails before boot.
fn parse_play_uri(uri: &str) -> Result<String, String> {
  const OTHER_SOURCES: [&str; 6] = [
    "file",
    "subsonic",
    "youtube",
    "qobuz",
    "radio",
    "applemusic",
  ];
  const PLAYABLE: [&str; 5] = [
    "spotify:track:",
    "spotify:album:",
    "spotify:artist:",
    "spotify:playlist:",
    "spotify:show:",
  ];
  let expected = if cfg!(feature = "youtube-music") {
    "expected a spotify:track:, spotify:album:, spotify:artist:, \
spotify:playlist: or spotify:show: URI, or the link or ytmusic: URI of a YouTube Music \
track, album, artist or playlist"
  } else {
    "expected a spotify:track:, spotify:album:, spotify:artist:, \
spotify:playlist: or spotify:show: URI"
  };
  if let Some(kind) = PLAYABLE.into_iter().find(|kind| uri.starts_with(*kind)) {
    let id = &uri[kind.len()..];
    if id.trim().is_empty() {
      return Err(format!("{expected}; {kind} has no id"));
    }
    let valid = if kind == "spotify:track:" {
      ids::playable_id(uri).is_some()
    } else {
      ids::play_context_id(uri).is_some()
    };
    if !valid || !ids::is_spotify_base62_id(id) {
      return Err(format!("invalid Spotify ID in {kind} URI"));
    }
    return Ok(uri.to_string());
  }
  if let Some(uri) = youtube_music_uri(uri) {
    return Ok(uri);
  }
  match uri.split_once(':') {
    Some((scheme, _)) if OTHER_SOURCES.contains(&scheme) => Err(format!(
      "{scheme}: URIs play only in the running spotatui; {expected}"
    )),
    _ => Err(expected.to_string()),
  }
}

fn parse_volume(value: &str) -> Result<String, String> {
  match value.parse::<u8>() {
    Ok(0..=100) => Ok(value.to_string()),
    _ => Err("volume must be between 0 and 100".to_string()),
  }
}

/// Reads a playlist URI or link as the URI of a playlist, so
/// `list --playlist-tracks` refuses anything else before boot.
fn parse_playlist_uri(input: &str) -> Result<String, String> {
  let expected = if cfg!(feature = "youtube-music") {
    "expected a spotify:playlist: or ytmusic:playlist: URI, or the link of a playlist on \
open.spotify.com or music.youtube.com"
  } else {
    "expected a spotify:playlist: URI or an open.spotify.com/playlist/ link"
  };
  let input = input.trim();
  if let Some(uri) = youtube_music_uri(input).filter(|uri| uri.starts_with("ytmusic:playlist:")) {
    return Ok(uri);
  }
  let id = if let Some(id) = input.strip_prefix("spotify:playlist:") {
    id
  } else {
    let link = input
      .strip_prefix("https://")
      .or_else(|| input.strip_prefix("http://"))
      .unwrap_or(input);
    let path = link
      .strip_prefix("open.spotify.com/")
      .ok_or_else(|| expected.to_string())?;
    // Localized links carry a language segment: open.spotify.com/intl-es/playlist/...
    let path = match path.split_once('/') {
      Some((lang, rest)) if lang.starts_with("intl-") => rest,
      _ => path,
    };
    let id = path
      .strip_prefix("playlist/")
      .ok_or_else(|| expected.to_string())?;
    // Shared links end in `?si=...`.
    id.split(['?', '#', '/']).next().unwrap_or_default()
  };
  if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
    return Err(expected.to_string());
  }
  Ok(format!("spotify:playlist:{id}"))
}

/// Refuses a `--seek` value that is not whole seconds with an optional `+` or
/// `-`, so it fails before boot. The string is returned unchanged because the
/// sign decides between a relative and an absolute seek.
fn parse_seek_seconds(value: &str) -> Result<String, String> {
  match value.parse::<i32>() {
    Ok(_) => Ok(value.to_string()),
    Err(_) => Err("expected whole seconds, for example +10, -10 or 10".to_string()),
  }
}

/// `list --limit` before boot: a whole number of 1 or more. The ceiling of 50
/// for plain `list` stays in `update_query_limits`, because `--playlist-tracks`
/// shares this argument and takes any number of tracks.
fn parse_list_limit(value: &str) -> Result<String, String> {
  match value.parse::<u32>() {
    Ok(1..) => Ok(value.to_string()),
    _ => Err("limit must be a whole number, 1 or more".to_string()),
  }
}

/// `search --limit` before boot: a search returns at most one page.
fn parse_search_limit(value: &str) -> Result<String, String> {
  match value.parse::<u32>() {
    Ok(num) if (1..=SPOTIFY_SEARCH_LIMIT).contains(&num) => Ok(value.to_string()),
    _ => Err(format!(
      "limit must be between 1 and {SPOTIFY_SEARCH_LIMIT}"
    )),
  }
}

/// Refuses a `--queue` or `--random` that the kind of `--uri` cannot honor.
///
/// Clap sees the kind of a `--name` search through its category flags, but the
/// kind of a URI is only in the string.
pub(super) fn check_play_uri_flags(uri: &str, queue: bool, random: bool) -> Result<(), String> {
  let scheme = match uri.starts_with("ytmusic:") {
    true => "ytmusic",
    false => "spotify",
  };
  if queue && !uri.starts_with(&format!("{scheme}:track:")) {
    return Err(format!("--queue works only with a {scheme}:track: URI"));
  }
  if random && !uri.starts_with(&format!("{scheme}:playlist:")) {
    return Err(format!("--random works only with a {scheme}:playlist: URI"));
  }
  Ok(())
}

pub fn playback_subcommand() -> Command {
  Command::new("playback")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Interacts with the playback of a device")
    .long_about(
      "Use `playback` to interact with the playback of the current or any other device. \
You can specify another device with `--device`. If no options were provided, spotatui \
will default to just displaying the current playback. Actually, after every action \
spotatui will display the updated playback. The output format is configurable with the \
`--format` flag. Some options can be used together, other options have to be alone.

Here's a list:

* `--next` and `--previous` cannot be used together, and work only with `--seek`, \
`--device` and `--format`
* `--status`, `--toggle`, `--transfer`, `--volume`, `--like`, `--dislike`, `--repeat` and \
`--shuffle` can be used together
* `--like` and `--dislike` cannot be used together
* `--seek` is accepted with every option, but `--share-track` and `--share-album` ignore it
* `--share-track` and `--share-album` cannot be used with other options",
    )
    .visible_alias("pb")
    .arg(device_arg())
    .arg(
      format_arg()
        .default_value("%f %s %t - %a")
        .default_value_if("seek", ArgPredicate::IsPresent, "%f %s %t - %a %r")
        .default_value_if("volume", ArgPredicate::IsPresent, "%v% %f %s %t - %a")
        .default_value_if("transfer", ArgPredicate::IsPresent, "%f %s %t - %a on %d"),
    )
    .arg(
      Arg::new("toggle")
        .short('t')
        .long("toggle")
        .action(ArgAction::SetTrue)
        .help("Pauses/resumes the playback of a device"),
    )
    .arg(
      Arg::new("status")
        .short('s')
        .long("status")
        .action(ArgAction::SetTrue)
        .help("Prints out the current status of a device (default)"),
    )
    .arg(
      Arg::new("share-track")
        .long("share-track")
        .action(ArgAction::SetTrue)
        .help("Returns the URL to the current track"),
    )
    .arg(
      Arg::new("share-album")
        .long("share-album")
        .action(ArgAction::SetTrue)
        .help("Returns the URL to the album of the current track"),
    )
    .arg(
      Arg::new("transfer")
        .long("transfer")
        .value_name("DEVICE")
        .help("Transfers the playback to new DEVICE"),
    )
    .arg(
      Arg::new("like")
        .long("like")
        .action(ArgAction::SetTrue)
        .help("Likes the current song if possible"),
    )
    .arg(
      Arg::new("dislike")
        .long("dislike")
        .action(ArgAction::SetTrue)
        .help("Dislikes the current song if possible"),
    )
    .arg(
      Arg::new("shuffle")
        .long("shuffle")
        .action(ArgAction::SetTrue)
        .help("Toggles shuffle mode"),
    )
    .arg(
      Arg::new("repeat")
        .long("repeat")
        .action(ArgAction::SetTrue)
        .help("Switches between repeat modes"),
    )
    .arg(
      Arg::new("next")
        .short('n')
        .long("next")
        .action(ArgAction::Count)
        .help("Jumps to the next song")
        .long_help(
          "This jumps to the next song if specified once. If you want to jump, let's say 3 songs \
forward, you can use `--next` 3 times: `spotatui pb -nnn`.",
        ),
    )
    .arg(
      Arg::new("previous")
        .short('p')
        .long("previous")
        .action(ArgAction::Count)
        .help("Jumps to the previous song")
        .long_help(
          "This jumps to the beginning of the current song if specified once. You probably want to \
jump to the previous song though, so you can use the previous flag twice: `spotatui pb -pp`. To jump \
two songs back, you can use `spotatui pb -ppp` and so on.",
        ),
    )
    .arg(
      Arg::new("seek")
        .long("seek")
        .value_name("±SECONDS")
        .value_parser(parse_seek_seconds)
        .allow_hyphen_values(true)
        .help("Jumps SECONDS forwards (+) or backwards (-)")
        .long_help(
          "For example: `spotatui pb --seek +10` jumps ten seconds forwards, `spotatui pb --seek -10` ten \
seconds backwards and `spotatui pb --seek 10` to the tenth second of the track.",
        ),
    )
    .arg(
      Arg::new("volume")
        .short('v')
        .long("volume")
        .value_name("VOLUME")
        .value_parser(parse_volume)
        .help("Sets the volume of a device to VOLUME (0 - 100)"),
    )
    .group(
      ArgGroup::new("jumps")
        .args(["next", "previous"])
        .multiple(false)
        .conflicts_with_all(["single", "flags", "actions"]),
    )
    .group(
      ArgGroup::new("likes")
        .args(["like", "dislike"])
        .multiple(false),
    )
    .group(
      ArgGroup::new("flags")
        .args(["like", "dislike", "shuffle", "repeat"])
        .multiple(true)
        .conflicts_with_all(["single", "jumps"]),
    )
    .group(
      ArgGroup::new("actions")
        .args(["toggle", "status", "transfer", "volume"])
        .multiple(true)
        .conflicts_with_all(["single", "jumps"]),
    )
    .group(
      ArgGroup::new("single")
        .args(["share-track", "share-album"])
        .multiple(false)
        .conflicts_with_all(["actions", "flags", "jumps"]),
    )
}

pub fn play_subcommand() -> Command {
  Command::new("play")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Plays a URI or another Spotify item by name")
    .long_about(
      "If you specify a Spotify URI, the type can be inferred. URIs of other sources \
play only in the running spotatui. If you want to play something by \
name, you have to specify the type: `--track`, `--album`, `--artist`, `--playlist` \
or `--show`. The first item which was found will be played without confirmation. \
To add a track to the queue, use `--queue`. To play a random song from a playlist, \
use `--random`. Again, with `--format` you can specify how the output will look. \
The same function as found in `playback` will be called.",
    )
    .visible_alias("p")
    .arg(device_arg())
    .arg(format_arg().default_value("%f %s %t - %a"))
    .arg(
      Arg::new("uri")
        .short('u')
        .long("uri")
        .value_name("URI")
        .value_parser(parse_play_uri)
        .help(if cfg!(feature = "youtube-music") {
          "Plays a Spotify track, album, artist, playlist or show URI, or a YouTube Music URI or link"
        } else {
          "Plays a Spotify track, album, artist, playlist or show URI"
        }),
    )
    .arg(
      Arg::new("name")
        .short('n')
        .long("name")
        .value_name("NAME")
        .requires("contexts")
        .help("Plays the first match with NAME from the specified category"),
    )
    .arg(
      Arg::new("queue")
        .short('q')
        .long("queue")
        .action(ArgAction::SetTrue)
        // Only works with tracks
        .conflicts_with_all(["album", "artist", "playlist", "show"])
        .help("Adds track to queue instead of playing it directly"),
    )
    .arg(
      Arg::new("random")
        .short('r')
        .long("random")
        .action(ArgAction::SetTrue)
        // Only works with playlists
        .conflicts_with_all(["track", "album", "artist", "show"])
        .help("Plays a random track (only works with playlists)"),
    )
    .arg(
      Arg::new("album")
        .short('b')
        .long("album")
        .action(ArgAction::SetTrue)
        .help("Looks for an album"),
    )
    .arg(
      Arg::new("artist")
        .short('a')
        .long("artist")
        .action(ArgAction::SetTrue)
        .help("Looks for an artist"),
    )
    .arg(
      Arg::new("track")
        .short('t')
        .long("track")
        .action(ArgAction::SetTrue)
        .help("Looks for a track"),
    )
    .arg(
      Arg::new("show")
        .short('w')
        .long("show")
        .action(ArgAction::SetTrue)
        .help("Looks for a show"),
    )
    .arg(
      Arg::new("playlist")
        .short('p')
        .long("playlist")
        .action(ArgAction::SetTrue)
        .help("Looks for a playlist"),
    )
    .group(
      ArgGroup::new("contexts")
        .args(["track", "artist", "playlist", "album", "show"])
        .multiple(false),
    )
    .group(
      ArgGroup::new("actions")
        .args(["uri", "name"])
        .multiple(false)
        .required(true),
    )
}

pub fn list_subcommand() -> Command {
  Command::new("list")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Lists devices, liked songs, playlists and the tracks of a playlist")
    .long_about(
      "This will list devices, liked songs, playlists or the tracks of one playlist. With \
the `--limit` flag you are able to specify the amount of results (between 1 and 50). \
With `--playlist-tracks` every track is listed, and `--limit` stops after that many \
tracks instead. Here, the `--format` is even more awesome, get your output exactly the \
way you want. The format option will be applied to every item found.",
    )
    .visible_alias("l")
    .arg(
      format_arg()
        .default_value_if("devices", ArgPredicate::IsPresent, "%v% %d")
        .default_value_if("liked", ArgPredicate::IsPresent, "%t - %a (%u)")
        .default_value_if("playlists", ArgPredicate::IsPresent, "%p (%u)")
        .default_value_if("playlist-tracks", ArgPredicate::IsPresent, "%t - %a (%u)"),
    )
    .arg(
      Arg::new("devices")
        .short('d')
        .long("devices")
        .action(ArgAction::SetTrue)
        .help("Lists devices"),
    )
    .arg(
      Arg::new("playlists")
        .short('p')
        .long("playlists")
        .action(ArgAction::SetTrue)
        .help("Lists playlists"),
    )
    .arg(
      Arg::new("liked")
        .long("liked")
        .action(ArgAction::SetTrue)
        .help("Lists liked songs"),
    )
    .arg(
      Arg::new("playlist-tracks")
        .long("playlist-tracks")
        .value_name("URI")
        .value_parser(parse_playlist_uri)
        .help(if cfg!(feature = "youtube-music") {
          "Lists the tracks of a playlist, given its Spotify or YouTube Music URI or link"
        } else {
          "Lists the tracks of a playlist, given its spotify:playlist: URI or link"
        }),
    )
    .arg(
      Arg::new("limit")
        .long("limit")
        .value_parser(parse_list_limit)
        .help("Specifies the maximum number of results (1 - 50, any number of playlist tracks)"),
    )
    .group(
      ArgGroup::new("listable")
        .args(["devices", "playlists", "liked", "playlist-tracks"])
        .required(true)
        .multiple(false),
    )
}

pub fn search_subcommand() -> Command {
  Command::new("search")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Searches for tracks, albums and more")
    .long_about(
      "This will search for something on Spotify and displays you the items. The output \
format can be changed with the `--format` flag and the limit can be changed with \
the `--limit` flag (between 1 and 10). The type can't be inferred, so you have to \
specify it.",
    )
    .visible_alias("s")
    .arg(
      format_arg()
        .default_value_if("tracks", ArgPredicate::IsPresent, "%t - %a (%u)")
        .default_value_if("playlists", ArgPredicate::IsPresent, "%p (%u)")
        .default_value_if("artists", ArgPredicate::IsPresent, "%a (%u)")
        .default_value_if("albums", ArgPredicate::IsPresent, "%b - %a (%u)")
        .default_value_if("shows", ArgPredicate::IsPresent, "%h - %a (%u)"),
    )
    .arg(
      Arg::new("search")
        .required(true)
        .value_name("SEARCH")
        .help("Specifies the search query"),
    )
    .arg(
      Arg::new("albums")
        .short('b')
        .long("albums")
        .action(ArgAction::SetTrue)
        .help("Looks for albums"),
    )
    .arg(
      Arg::new("artists")
        .short('a')
        .long("artists")
        .action(ArgAction::SetTrue)
        .help("Looks for artists"),
    )
    .arg(
      Arg::new("playlists")
        .short('p')
        .long("playlists")
        .action(ArgAction::SetTrue)
        .help("Looks for playlists"),
    )
    .arg(
      Arg::new("tracks")
        .short('t')
        .long("tracks")
        .action(ArgAction::SetTrue)
        .help("Looks for tracks"),
    )
    .arg(
      Arg::new("shows")
        .short('w')
        .long("shows")
        .action(ArgAction::SetTrue)
        .help("Looks for shows"),
    )
    .arg(
      Arg::new("limit")
        .long("limit")
        .value_parser(parse_search_limit)
        .help("Specifies the maximum number of results (1 - 10)"),
    )
    .group(
      ArgGroup::new("searchable")
        .args(["playlists", "tracks", "albums", "artists", "shows"])
        .required(true)
        .multiple(false),
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn playback_volume_over_100_is_refused_before_any_action_runs() {
    for volume in ["101", "150", "256", "99999999999"] {
      let error = playback_subcommand()
        .try_get_matches_from(["playback", "-t", "-v", volume])
        .unwrap_err();
      assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
      assert!(
        error
          .to_string()
          .contains("volume must be between 0 and 100"),
        "{error}"
      );
    }
  }

  #[test]
  fn playback_volume_refuses_text() {
    for volume in ["abc", "1.5", ""] {
      let error = playback_subcommand()
        .try_get_matches_from(["playback", "--volume", volume])
        .unwrap_err();
      assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
      assert!(
        error
          .to_string()
          .contains("volume must be between 0 and 100"),
        "{error}"
      );
    }
  }

  #[test]
  fn list_limit_refuses_what_is_not_a_positive_whole_number_before_boot() {
    for limit in ["abc", "0", "1.5", ""] {
      let error = list_subcommand()
        .try_get_matches_from(["list", "--playlists", "--limit", limit])
        .unwrap_err();
      assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
      assert!(
        error
          .to_string()
          .contains("limit must be a whole number, 1 or more"),
        "{error}"
      );
    }
  }

  #[test]
  fn list_limit_leaves_the_ceiling_to_the_listing() {
    for limit in ["1", "50", "51", "500"] {
      let matches = list_subcommand()
        .try_get_matches_from(["list", "--playlists", "--limit", limit])
        .unwrap();
      assert_eq!(matches.get_one::<String>("limit").unwrap(), limit);
    }
  }

  #[test]
  fn search_limit_refuses_a_value_outside_1_to_10_before_boot() {
    for limit in ["abc", "0", "11", ""] {
      let error = search_subcommand()
        .try_get_matches_from(["search", "--tracks", "--limit", limit, "foo"])
        .unwrap_err();
      assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
      assert!(
        error.to_string().contains("limit must be between 1 and 10"),
        "{error}"
      );
    }
    for limit in ["1", "10"] {
      let matches = search_subcommand()
        .try_get_matches_from(["search", "--tracks", "--limit", limit, "foo"])
        .unwrap();
      assert_eq!(matches.get_one::<String>("limit").unwrap(), limit);
    }
  }

  #[test]
  fn playback_volume_accepts_0_and_100() {
    for volume in ["0", "40", "100"] {
      let matches = playback_subcommand()
        .try_get_matches_from(["playback", "-t", "-v", volume])
        .unwrap();
      assert_eq!(matches.get_one::<String>("volume").unwrap(), volume);
      assert!(matches.get_flag("toggle"));
    }
  }

  #[test]
  fn playback_seek_accepts_signed_and_absolute_seconds() {
    for seek in ["+10", "-10", "10"] {
      let matches = playback_subcommand()
        .try_get_matches_from(["playback", "--seek", seek])
        .unwrap();
      assert_eq!(matches.get_one::<String>("seek").unwrap(), seek);
    }
  }

  #[test]
  fn playback_seek_refuses_a_value_that_is_not_whole_seconds() {
    for seek in ["ten", "1.5", "+", "", "99999999999"] {
      let error = playback_subcommand()
        .try_get_matches_from(["playback", "--seek", seek])
        .unwrap_err();
      assert!(
        error.to_string().contains("expected whole seconds"),
        "{seek}: {error}"
      );
    }
  }

  #[test]
  fn playback_long_help_names_dislike_and_seek() {
    let help = playback_subcommand()
      .get_long_about()
      .expect("playback must have a long help")
      .to_string();
    for line in [
      "work only with `--seek`, `--device` and `--format`",
      "`--like`, `--dislike`, `--repeat` and `--shuffle` can be used together",
      "`--like` and `--dislike` cannot be used together",
      "`--seek` is accepted with every option, but `--share-track` and `--share-album` ignore it",
    ] {
      assert!(help.contains(line), "missing {line:?} in:\n{help}");
    }
  }

  #[test]
  fn play_uri_accepts_the_spotify_kinds_it_can_start() {
    for kind in ["track", "album", "artist", "playlist", "show"] {
      let uri = format!("spotify:{kind}:0000000000000000000001");
      let matches = play_subcommand()
        .try_get_matches_from(["play", "--uri", uri.as_str()])
        .unwrap();
      assert_eq!(matches.get_one::<String>("uri").unwrap(), &uri);
    }
  }

  #[test]
  fn play_uri_refuses_another_source_and_names_its_scheme() {
    let error = play_subcommand()
      .try_get_matches_from(["play", "--uri", "qobuz:track:123"])
      .unwrap_err();
    assert!(
      error
        .to_string()
        .contains("qobuz: URIs play only in the running spotatui"),
      "{error}"
    );
  }

  #[test]
  fn play_uri_refuses_a_spotify_kind_it_cannot_start() {
    for uri in [
      "spotify:episode:1",
      "Spotify:track:1",
      "https://open.spotify.com/track/1",
      "not-a-uri",
    ] {
      let error = parse_play_uri(uri).unwrap_err();
      assert!(error.starts_with("expected a spotify:track:"), "{error}");
    }
  }

  #[test]
  fn play_uri_refuses_a_spotify_uri_without_an_id() {
    for kind in ["track", "album", "artist", "playlist", "show"] {
      for uri in [format!("spotify:{kind}:"), format!("spotify:{kind}: ")] {
        let error = parse_play_uri(&uri).unwrap_err();
        assert!(
          error.starts_with("expected a spotify:track:"),
          "{uri}: {error}"
        );
        assert!(
          error.ends_with(&format!("spotify:{kind}: has no id")),
          "{uri}: {error}"
        );
      }
    }
  }

  #[test]
  fn play_refuses_malformed_track_and_context_ids_before_boot() {
    for args in [
      &[
        "play",
        "--uri",
        "spotify:track:000000000000000000000-",
        "--queue",
      ][..],
      &["play", "--uri", "spotify:album:bad-id"],
    ] {
      let error = play_subcommand().try_get_matches_from(args).unwrap_err();
      assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
      assert!(error.to_string().contains("invalid Spotify ID"), "{error}");
    }
  }

  #[test]
  fn play_refuses_a_short_spotify_id_before_boot() {
    let error = play_subcommand()
      .try_get_matches_from(["play", "--uri", "spotify:track:a", "--queue"])
      .unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
  }

  #[test]
  fn play_refuses_a_spotify_id_larger_than_128_bits_before_boot() {
    let error = play_subcommand()
      .try_get_matches_from(["play", "--uri", "spotify:playlist:7N42dgm5tFLK9N8MT7fHC8"])
      .unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    assert!(parse_play_uri("spotify:playlist:7N42dgm5tFLK9N8MT7fHC7").is_ok());
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn play_uri_reads_a_youtube_music_link_as_its_uri() {
    for (input, uri) in [
      (
        "https://music.youtube.com/watch?v=video-00001&list=PLlist-1",
        "ytmusic:track:video-00001",
      ),
      ("youtu.be/video-00001?si=abc", "ytmusic:track:video-00001"),
      (
        "https://music.youtube.com/playlist?list=PLlist-1",
        "ytmusic:playlist:PLlist-1",
      ),
      ("ytmusic:track:video-00001", "ytmusic:track:video-00001"),
      ("ytmusic:playlist:PLlist-1", "ytmusic:playlist:PLlist-1"),
    ] {
      assert_eq!(parse_play_uri(input).as_deref(), Ok(uri), "{input}");
    }
    for input in ["ytmusic:track:", "ytmusic:page:abc", "ytmusic:video-00001"] {
      assert!(parse_play_uri(input).is_err(), "{input}");
    }
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn playlist_tracks_takes_a_youtube_music_playlist_and_no_other_item() {
    let link = "https://music.youtube.com/playlist?list=PLlist-1";
    let uri = parse_playlist_uri(link);
    assert_eq!(uri.as_deref(), Ok("ytmusic:playlist:PLlist-1"));
    assert!(parse_playlist_uri("ytmusic:track:video-00001").is_err());
  }

  #[test]
  fn play_uri_flags_follow_the_kind_of_a_youtube_music_uri_too() {
    assert!(check_play_uri_flags("ytmusic:track:1", true, false).is_ok());
    assert!(check_play_uri_flags("ytmusic:playlist:1", false, true).is_ok());
    let error = check_play_uri_flags("ytmusic:album:1", true, false).unwrap_err();
    assert_eq!(error, "--queue works only with a ytmusic:track: URI");
  }

  #[test]
  fn play_uri_flags_refuse_queue_with_a_context_uri() {
    for uri in [
      "spotify:album:1",
      "spotify:artist:1",
      "spotify:playlist:1",
      "spotify:show:1",
    ] {
      let error = check_play_uri_flags(uri, true, false).unwrap_err();
      assert!(error.contains("--queue"), "{uri}: {error}");
    }
  }

  #[test]
  fn play_uri_flags_refuse_random_with_a_non_playlist_uri() {
    for uri in [
      "spotify:track:1",
      "spotify:album:1",
      "spotify:artist:1",
      "spotify:show:1",
    ] {
      let error = check_play_uri_flags(uri, false, true).unwrap_err();
      assert!(error.contains("--random"), "{uri}: {error}");
    }
  }

  #[test]
  fn play_uri_flags_allow_queue_with_a_track_uri() {
    assert_eq!(check_play_uri_flags("spotify:track:1", true, false), Ok(()));
  }

  #[test]
  fn play_uri_flags_allow_random_with_a_playlist_uri() {
    assert_eq!(
      check_play_uri_flags("spotify:playlist:1", false, true),
      Ok(())
    );
  }

  const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";

  #[test]
  fn playlist_tracks_takes_a_playlist_uri_as_given() {
    let matches = list_subcommand()
      .try_get_matches_from(["list", "--playlist-tracks", PLAYLIST])
      .unwrap();
    assert_eq!(
      matches.get_one::<String>("playlist-tracks").unwrap(),
      PLAYLIST
    );
  }

  #[test]
  fn playlist_tracks_reads_a_shared_link_as_its_uri() {
    for link in [
      "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
      "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123",
      "https://open.spotify.com/intl-es/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123",
      "http://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
      "open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
    ] {
      assert_eq!(parse_playlist_uri(link).as_deref(), Ok(PLAYLIST), "{link}");
    }
  }

  #[test]
  fn playlist_tracks_refuses_anything_but_a_playlist() {
    for input in [
      "spotify:album:37i9dQZF1DXcBWIGoYBM5M",
      "https://open.spotify.com/album/37i9dQZF1DXcBWIGoYBM5M",
      "https://example.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
      "spotify:playlist:",
      "spotify:playlist:not a valid id",
      "not-a-uri",
    ] {
      let error = parse_playlist_uri(input).unwrap_err();
      assert!(
        error.starts_with("expected a spotify:playlist:"),
        "{input}: {error}"
      );
    }
  }

  #[test]
  fn playlist_tracks_formats_tracks_by_default() {
    let matches = list_subcommand()
      .try_get_matches_from(["list", "--playlist-tracks", PLAYLIST])
      .unwrap();
    assert_eq!(matches.get_one::<String>("format").unwrap(), "%t - %a (%u)");
  }

  #[test]
  fn playlist_tracks_is_one_listable_kind_among_the_others() {
    let error = list_subcommand()
      .try_get_matches_from(["list", "--playlist-tracks", PLAYLIST, "--liked"])
      .unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
  }

  #[test]
  fn play_uri_flags_allow_any_kind_without_flags() {
    for uri in [
      "spotify:track:1",
      "spotify:album:1",
      "spotify:artist:1",
      "spotify:playlist:1",
      "spotify:show:1",
    ] {
      assert_eq!(check_play_uri_flags(uri, false, false), Ok(()), "{uri}");
    }
  }
}
