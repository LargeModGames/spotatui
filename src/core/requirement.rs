//! What a sidebar row, a key, or a setting needs before it can do anything:
//! a Spotify session, a capability of the active source, or one particular
//! source. The three terminal tables (sidebar, help menu, settings) carry a
//! [`Requirement`] per row and filter through [`availability`], so the rows
//! a frontend offers and the keys that work cannot disagree.

use crate::core::source::Source;

/// A capability of the active source, one per `Source::supports_*` predicate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Capability {
  Search,
  PlaylistWrite,
  Like,
  PlaylistSync,
  /// The saved music of the account: liked songs, albums, artists, history.
  Library,
  /// Home shelves, and pages for artists and albums.
  Catalog,
}

impl Capability {
  pub fn supported_by(self, source: Source) -> bool {
    match self {
      Capability::Search => source.supports_search(),
      Capability::PlaylistWrite => source.supports_playlist_write(),
      Capability::Like => source.supports_like(),
      Capability::PlaylistSync => source.supports_playlist_sync(),
      Capability::Library | Capability::Catalog => source.supports_library(),
    }
  }

  /// Whether YouTube Music needs a sign-in for it; Spotify always needs one.
  fn needs_account(self) -> bool {
    !matches!(self, Capability::Search | Capability::Catalog)
  }
}

/// The account providers with a live sign-in.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Sessions {
  pub spotify: bool,
  pub youtube_music: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Requirement {
  None,
  /// A Spotify session, whatever the browse scope.
  SpotifySession,
  /// The active source must have the capability; under Spotify a session too, and
  /// under YouTube Music a sign-in, except for `Search` and `Catalog`.
  Capability(Capability),
  /// The browse scope must be this source; for Spotify, with a session.
  Source(Source),
  /// Only the browse scope, with no login needed for local library state.
  BrowseSource(Source),
  /// Met when any one is met; unmet, it reports the first one.
  AnyOf(&'static [Requirement]),
}

/// A Spotify session, or YouTube Music on screen.
pub const SESSION_OR_YOUTUBE_MUSIC: Requirement = Requirement::AnyOf(&[
  Requirement::SpotifySession,
  Requirement::Source(Source::YouTubeMusic),
]);

/// The library of an account on screen, with or without a login.
pub const BROWSE_ACCOUNT_LIBRARY: Requirement = Requirement::AnyOf(&[
  Requirement::BrowseSource(Source::Spotify),
  Requirement::BrowseSource(Source::YouTubeMusic),
]);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Availability {
  Available,
  NeedsSpotify,
  NeedsYouTubeMusic,
  /// The active source cannot do it.
  NotForSource(Source),
  /// Only this source does it.
  OnlyForSource(Source),
}

impl Availability {
  pub fn is_available(self) -> bool {
    self == Availability::Available
  }

  /// The suffix in the selected language, including the localized source name.
  pub fn localized_hint(self, strings: &crate::core::i18n::Strings) -> Option<String> {
    match self {
      Availability::Available => None,
      Availability::NeedsSpotify => Some(strings.help.needs_spotify.to_string()),
      Availability::NeedsYouTubeMusic => Some(strings.help.needs_youtube_music.to_string()),
      Availability::NotForSource(source) => Some(
        strings
          .help
          .not_for_source(strings.sidebar.source_label(source)),
      ),
      Availability::OnlyForSource(source) => Some(
        strings
          .help
          .only_for_source(strings.sidebar.source_label(source)),
      ),
    }
  }
}

pub fn availability(requirement: Requirement, source: Source, sessions: Sessions) -> Availability {
  let session = |met: bool| {
    if met {
      Availability::Available
    } else {
      Availability::NeedsSpotify
    }
  };
  match requirement {
    Requirement::None => Availability::Available,
    Requirement::SpotifySession => session(sessions.spotify),
    Requirement::Capability(capability) => {
      if !capability.supported_by(source) {
        Availability::NotForSource(source)
      } else if source == Source::Spotify {
        session(sessions.spotify)
      } else if source == Source::YouTubeMusic
        && capability.needs_account()
        && !sessions.youtube_music
      {
        Availability::NeedsYouTubeMusic
      } else {
        Availability::Available
      }
    }
    Requirement::Source(required) => {
      if source != required {
        Availability::OnlyForSource(required)
      } else if required == Source::Spotify {
        session(sessions.spotify)
      } else {
        Availability::Available
      }
    }
    Requirement::BrowseSource(required) => {
      if source == required {
        Availability::Available
      } else {
        Availability::OnlyForSource(required)
      }
    }
    Requirement::AnyOf(options) => options
      .iter()
      .map(|option| availability(*option, source, sessions))
      .find(|met| met.is_available())
      .or_else(|| {
        options
          .first()
          .map(|first| availability(*first, source, sessions))
      })
      .unwrap_or(Availability::Available),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn availability(requirement: Requirement, source: Source, spotify: bool) -> Availability {
    super::availability(
      requirement,
      source,
      Sessions {
        spotify,
        youtube_music: true,
      },
    )
  }

  #[test]
  fn youtube_music_shows_its_catalog_and_asks_for_a_sign_in_for_the_library() {
    let of = |capability, youtube_music| {
      super::availability(
        Requirement::Capability(capability),
        Source::YouTubeMusic,
        Sessions {
          spotify: false,
          youtube_music,
        },
      )
    };
    for capability in [Capability::Search, Capability::Catalog] {
      assert_eq!(of(capability, false), Availability::Available);
    }
    for capability in [
      Capability::Library,
      Capability::Like,
      Capability::PlaylistWrite,
    ] {
      assert_eq!(of(capability, false), Availability::NeedsYouTubeMusic);
      assert_eq!(of(capability, true), Availability::Available);
    }
  }

  #[test]
  fn local_library_state_needs_the_browse_source_without_a_session() {
    for source in Source::ALL {
      for connected in [false, true] {
        assert_eq!(
          availability(
            Requirement::BrowseSource(Source::Spotify),
            source,
            connected
          )
          .is_available(),
          source == Source::Spotify,
        );
      }
    }
  }

  #[test]
  fn no_requirement_is_always_available() {
    for source in Source::ALL {
      assert!(availability(Requirement::None, source, false).is_available());
    }
  }

  #[test]
  fn a_session_requirement_ignores_the_browse_scope() {
    for source in Source::ALL {
      assert_eq!(
        availability(Requirement::SpotifySession, source, true),
        Availability::Available
      );
      assert_eq!(
        availability(Requirement::SpotifySession, source, false),
        Availability::NeedsSpotify
      );
    }
  }

  #[test]
  fn a_capability_needs_the_source_and_under_spotify_a_session() {
    let like = Requirement::Capability(Capability::Like);
    assert_eq!(
      availability(like, Source::Spotify, true),
      Availability::Available
    );
    assert_eq!(
      availability(like, Source::Spotify, false),
      Availability::NeedsSpotify
    );
    assert_eq!(
      availability(like, Source::Qobuz, true),
      Availability::NotForSource(Source::Qobuz)
    );
    let search = Requirement::Capability(Capability::Search);
    assert_eq!(
      availability(search, Source::Qobuz, false),
      Availability::Available
    );
    assert_eq!(
      availability(search, Source::Local, true),
      Availability::NotForSource(Source::Local)
    );
  }

  #[test]
  fn playlist_sync_needs_a_session_on_spotify_and_a_capable_source_elsewhere() {
    let sync = Requirement::Capability(Capability::PlaylistSync);
    assert_eq!(
      availability(sync, Source::Spotify, false),
      Availability::NeedsSpotify
    );
    assert_eq!(
      availability(sync, Source::Spotify, true),
      Availability::Available
    );
    for source in [Source::Qobuz, Source::YouTubeMusic] {
      assert_eq!(availability(sync, source, false), Availability::Available);
    }
    assert_eq!(
      availability(sync, Source::Local, true),
      Availability::NotForSource(Source::Local)
    );
  }

  #[test]
  fn a_source_requirement_is_the_scope_and_for_spotify_the_session_too() {
    let radio = Requirement::Source(Source::Radio);
    assert_eq!(
      availability(radio, Source::Radio, false),
      Availability::Available
    );
    assert_eq!(
      availability(radio, Source::Spotify, true),
      Availability::OnlyForSource(Source::Radio)
    );
    let spotify = Requirement::Source(Source::Spotify);
    assert_eq!(
      availability(spotify, Source::Spotify, true),
      Availability::Available
    );
    assert_eq!(
      availability(spotify, Source::Spotify, false),
      Availability::NeedsSpotify
    );
    assert_eq!(
      availability(spotify, Source::Local, true),
      Availability::OnlyForSource(Source::Spotify)
    );
  }

  #[test]
  fn any_of_is_met_by_one_option_and_reports_the_first_otherwise() {
    let like_or_radio = Requirement::AnyOf(&[
      Requirement::Capability(Capability::Like),
      Requirement::Source(Source::Radio),
    ]);
    assert_eq!(
      availability(like_or_radio, Source::Radio, false),
      Availability::Available
    );
    assert_eq!(
      availability(like_or_radio, Source::Spotify, true),
      Availability::Available
    );
    assert_eq!(
      availability(like_or_radio, Source::Local, true),
      Availability::NotForSource(Source::Local)
    );
  }

  #[test]
  fn hints_name_the_source_or_spotify() {
    assert_eq!(
      Availability::Available.localized_hint(&crate::core::i18n::EN),
      None
    );
    assert_eq!(
      Availability::NeedsSpotify
        .localized_hint(&crate::core::i18n::EN)
        .as_deref(),
      Some("needs Spotify")
    );
    assert_eq!(
      Availability::NotForSource(Source::Local)
        .localized_hint(&crate::core::i18n::EN)
        .as_deref(),
      Some("not for Local Files")
    );
    assert_eq!(
      Availability::OnlyForSource(Source::Radio)
        .localized_hint(&crate::core::i18n::EN)
        .as_deref(),
      Some("Internet Radio only")
    );
  }
}
