//! Which account provider answers a subcommand: the one of its URI, else the
//! one that the browse source shows, as in `App::dispatch`.

use clap::ArgMatches;

use crate::core::source::Source;

/// What the arguments of a subcommand say about its account provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandProvider {
  Spotify,
  YouTubeMusic,
  /// The provider of the browse source.
  Browse,
  /// The provider of the browse source, when the user has a library there.
  Library,
  /// Spotify Connect, or the running spotatui for a user with no Spotify login.
  Player,
}

impl CommandProvider {
  pub fn of(cmd: &str, matches: &ArgMatches) -> Self {
    let of_uri = |name: &str| match matches.get_one::<String>(name) {
      Some(uri) if uri.starts_with("ytmusic:") => Self::YouTubeMusic,
      Some(_) => Self::Spotify,
      None => Self::Browse,
    };
    match cmd {
      "youtube-music" => Self::YouTubeMusic,
      "search" => Self::Browse,
      "play" => of_uri("uri"),
      "list" if !matches.get_flag("devices") => match of_uri("playlist-tracks") {
        Self::Browse => Self::Library,
        provider => provider,
      },
      "playback" => Self::Player,
      _ => Self::Spotify,
    }
  }

  pub fn is_youtube_music(self, browse: Source, spotify_login: bool) -> bool {
    let shown = browse == Source::YouTubeMusic;
    cfg!(feature = "youtube-music")
      && match self {
        Self::Spotify => false,
        Self::YouTubeMusic => true,
        Self::Browse | Self::Library => shown,
        Self::Player => shown && !spotify_login,
      }
  }

  /// The browse source of the command. A YouTube Music sign-in answers when
  /// there is no Spotify login, and a Spotify login has the library that a
  /// guest of YouTube Music has not.
  pub fn browse_source(self, saved: Source, spotify_login: bool, youtube_music: bool) -> Source {
    match (self, spotify_login, youtube_music) {
      (Self::Browse | Self::Library | Self::Player, false, true) => Source::YouTubeMusic,
      (Self::Library, true, false) if saved == Source::YouTubeMusic => Source::Spotify,
      _ => saved,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn provider(args: &[&str]) -> CommandProvider {
    let command = match args[0] {
      "playback" => crate::cli::playback_subcommand(),
      "play" => crate::cli::play_subcommand(),
      "list" => crate::cli::list_subcommand(),
      _ => crate::cli::search_subcommand(),
    };
    CommandProvider::of(args[0], &command.try_get_matches_from(args).unwrap())
  }

  #[test]
  fn a_spotify_uri_and_the_device_list_stay_with_spotify() {
    for args in [
      &["play", "--uri", "spotify:track:0000000000000000000001"][..],
      &["list", "--playlist-tracks", "spotify:playlist:abc"],
      &["list", "--devices"],
    ] {
      let provider = provider(args);
      assert_eq!(provider, CommandProvider::Spotify, "{args:?}");
      assert!(!provider.is_youtube_music(Source::YouTubeMusic, false));
      assert_eq!(
        provider.browse_source(Source::Spotify, false, true),
        Source::Spotify
      );
    }
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_command_without_a_uri_follows_the_browse_source() {
    for args in [
      &["search", "x", "--tracks"][..],
      &["list", "--liked"],
      &["list", "--playlists"],
      &["play", "--name", "x", "--track"],
    ] {
      let provider = provider(args);
      assert!(
        provider.is_youtube_music(Source::YouTubeMusic, true),
        "{args:?}"
      );
      assert!(!provider.is_youtube_music(Source::Spotify, true));
      assert!(!provider.is_youtube_music(Source::Radio, false));
    }
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn a_youtube_music_uri_needs_no_spotify_login_whatever_the_browse_source_is() {
    let provider = provider(&["play", "--uri", "ytmusic:track:video-00001"]);
    assert!(provider.is_youtube_music(Source::Spotify, true));
  }

  #[cfg(feature = "youtube-music")]
  #[test]
  fn playback_controls_spotify_while_a_spotify_login_exists() {
    let provider = provider(&["playback", "--status"]);
    assert!(!provider.is_youtube_music(Source::YouTubeMusic, true));
    assert!(provider.is_youtube_music(Source::YouTubeMusic, false));
  }

  #[test]
  fn a_youtube_music_sign_in_answers_only_when_there_is_no_spotify_login() {
    for provider in [CommandProvider::Browse, CommandProvider::Library] {
      let source =
        |spotify, youtube_music| provider.browse_source(Source::Radio, spotify, youtube_music);
      assert_eq!(source(false, true), Source::YouTubeMusic);
      assert_eq!(source(true, true), Source::Radio);
      assert_eq!(source(false, false), Source::Radio);
    }
  }

  #[test]
  fn spotify_lists_the_library_of_a_user_who_browses_youtube_music_as_a_guest() {
    let shown = Source::YouTubeMusic;
    for args in [["list", "--liked"], ["list", "--playlists"]] {
      let provider = provider(&args);
      assert_eq!(provider.browse_source(shown, true, false), Source::Spotify);
      assert_eq!(provider.browse_source(shown, true, true), shown);
      assert_eq!(provider.browse_source(shown, false, false), shown);
    }
    let search = provider(&["search", "x", "--tracks"]);
    assert_eq!(search.browse_source(shown, true, false), shown);
  }
}
