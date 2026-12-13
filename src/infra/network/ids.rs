//! Tolerant parsing of dispatch-layer string ids/URIs into rspotify id-types.
//!
//! `IoEvent` variants carry plain `String` ids/URIs — the multi-source dispatch
//! contract (handlers and UI never touch `rspotify::model`). The Spotify network
//! boundary is the one place allowed to reconstruct the strongly-typed rspotify
//! ids, and it does so here.
//!
//! Parsing is deliberately tolerant: a malformed or wrong-type id yields `None`
//! and the caller silently no-ops. This preserves the pre-refactor handler
//! behaviour, where each dispatch site guarded on `if let Ok(id) = ..from_id(..)`
//! and simply skipped the action for an unparseable id.

use rspotify::model::idtypes::{
  AlbumId, ArtistId, EpisodeId, PlayContextId, PlayableId, PlaylistId, ShowId, TrackId, UserId,
};
use rspotify::prelude::*;

/// Generate a tolerant single-id parser for a monomorphic rspotify id-type.
///
/// Accepts either a bare base62 id or a full `spotify:{type}:{id}` URI (via
/// [`from_id_or_uri`]); returns `None` when the string is neither a valid id nor
/// a URI of the matching type.
macro_rules! mono_id {
  ($(#[$doc:meta])* $fn_name:ident => $id_ty:ident) => {
    $(#[$doc])*
    pub(crate) fn $fn_name(id_or_uri: &str) -> Option<$id_ty<'static>> {
      $id_ty::from_id_or_uri(id_or_uri)
        .ok()
        .map(|id| id.into_static())
    }
  };
}

mono_id!(
  /// Parse a single track id/URI.
  track_id => TrackId
);
mono_id!(
  /// Parse a single album id/URI.
  album_id => AlbumId
);
mono_id!(
  /// Parse a single artist id/URI.
  artist_id => ArtistId
);
mono_id!(
  /// Parse a single playlist id/URI.
  playlist_id => PlaylistId
);
mono_id!(
  /// Parse a single show id/URI.
  show_id => ShowId
);
mono_id!(
  /// Parse a single user id/URI.
  user_id => UserId
);

/// Parse a slice of track ids/URIs, dropping any that fail to parse.
pub(crate) fn track_ids(items: &[String]) -> Vec<TrackId<'static>> {
  items.iter().filter_map(|s| track_id(s)).collect()
}

/// Parse a slice of album ids/URIs, dropping any that fail to parse.
pub(crate) fn album_ids(items: &[String]) -> Vec<AlbumId<'static>> {
  items.iter().filter_map(|s| album_id(s)).collect()
}

/// Parse a slice of artist ids/URIs, dropping any that fail to parse.
pub(crate) fn artist_ids(items: &[String]) -> Vec<ArtistId<'static>> {
  items.iter().filter_map(|s| artist_id(s)).collect()
}

/// Parse a slice of show ids/URIs, dropping any that fail to parse.
pub(crate) fn show_ids(items: &[String]) -> Vec<ShowId<'static>> {
  items.iter().filter_map(|s| show_id(s)).collect()
}

/// Parse a playable id/URI into a [`PlayableId`] (track or episode).
///
/// The URI scheme selects the variant (`spotify:track:` vs `spotify:episode:`).
/// A bare base62 id is ambiguous, so it falls back to a track id — matching the
/// historical dispatch sites, which only ever built `PlayableId::Track` from a
/// bare id.
pub(crate) fn playable_id(uri_or_id: &str) -> Option<PlayableId<'static>> {
  if let Ok(id) = TrackId::from_uri(uri_or_id) {
    return Some(PlayableId::Track(id.into_static()));
  }
  if let Ok(id) = EpisodeId::from_uri(uri_or_id) {
    return Some(PlayableId::Episode(id.into_static()));
  }
  TrackId::from_id(uri_or_id)
    .ok()
    .map(|id| PlayableId::Track(id.into_static()))
}

/// Parse a slice of playable ids/URIs, dropping any that fail to parse.
pub(crate) fn playable_ids(items: &[String]) -> Vec<PlayableId<'static>> {
  items.iter().filter_map(|s| playable_id(s)).collect()
}

/// Collect base62 id strings from rspotify tracks for a saved-tracks-contains
/// check. Tracks without a Spotify id (local files) are skipped.
pub(crate) fn track_check_ids<'a, 'b: 'a>(
  ids: impl IntoIterator<Item = Option<&'a TrackId<'b>>>,
) -> Vec<String> {
  ids
    .into_iter()
    .flatten()
    .map(|id| id.id().to_string())
    .collect()
}

/// A parsed Spotify playback context: either a typed [`PlayContextId`]
/// (artist/album/playlist/show) or a user's Liked Songs collection URI
/// (`spotify:user:<id>:collection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlaybackContext {
  Context(PlayContextId<'static>),
  Collection(String),
}

impl PlaybackContext {
  pub(crate) fn uri(&self) -> String {
    match self {
      Self::Context(id) => id.uri(),
      Self::Collection(uri) => uri.clone(),
    }
  }

  #[cfg(feature = "streaming")]
  pub(crate) fn as_context_id(&self) -> Option<&PlayContextId<'static>> {
    match self {
      Self::Context(id) => Some(id),
      Self::Collection(_) => None,
    }
  }
}

/// Parse a context URI into a [`PlayContextId`] (artist/album/playlist/show).
///
/// Requires a full `spotify:` URI: a bare base62 id is ambiguous across context
/// types, so it returns `None`. Dispatch sites pass the domain `uri` field.
pub(crate) fn play_context_id(uri: &str) -> Option<PlayContextId<'static>> {
  if let Ok(id) = ArtistId::from_uri(uri) {
    return Some(PlayContextId::Artist(id.into_static()));
  }
  if let Ok(id) = AlbumId::from_uri(uri) {
    return Some(PlayContextId::Album(id.into_static()));
  }
  if let Ok(id) = PlaylistId::from_uri(uri) {
    return Some(PlayContextId::Playlist(id.into_static()));
  }
  if let Ok(id) = ShowId::from_uri(uri) {
    return Some(PlayContextId::Show(id.into_static()));
  }
  None
}

/// Parse a context URI into a [`PlaybackContext`], accepting both typed
/// [`PlayContextId`] URIs and `spotify:user:<id>:collection`.
pub(crate) fn playback_context(uri: &str) -> Option<PlaybackContext> {
  if let Some(id) = play_context_id(uri) {
    return Some(PlaybackContext::Context(id));
  }
  let user_id = uri
    .strip_prefix("spotify:user:")?
    .strip_suffix(":collection")?;
  if !user_id.is_empty() && !user_id.contains(':') && !user_id.chars().any(char::is_whitespace) {
    return Some(PlaybackContext::Collection(uri.to_string()));
  }
  None
}

/// Match the streaming client's 22-digit Base62 encoding of a 128-bit ID.
/// The CLI needs this check even in builds without a Spotify session.
pub(crate) fn is_spotify_base62_id(id: &str) -> bool {
  if id.len() != 22 {
    return false;
  }
  id.bytes()
    .try_fold(0u128, |value, byte| {
      let digit = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'z' => byte - b'a' + 10,
        b'A'..=b'Z' => byte - b'A' + 36,
        _ => return None,
      };
      value.checked_mul(62)?.checked_add(u128::from(digit))
    })
    .is_some()
}

#[cfg(test)]
mod tests {
  use super::*;

  // 22-char base62 id (matches the convention used elsewhere in the tests).
  const BARE: &str = "0000000000000000000001";

  #[test]
  fn play_context_id_sniffs_each_context_type_from_its_uri() {
    assert!(matches!(
      play_context_id(&format!("spotify:album:{BARE}")),
      Some(PlayContextId::Album(_))
    ));
    assert!(matches!(
      play_context_id(&format!("spotify:artist:{BARE}")),
      Some(PlayContextId::Artist(_))
    ));
    assert!(matches!(
      play_context_id(&format!("spotify:playlist:{BARE}")),
      Some(PlayContextId::Playlist(_))
    ));
    assert!(matches!(
      play_context_id(&format!("spotify:show:{BARE}")),
      Some(PlayContextId::Show(_))
    ));
  }

  #[test]
  fn play_context_id_rejects_bare_id_and_non_context_uri() {
    // A bare id is ambiguous across context types.
    assert!(play_context_id(BARE).is_none());
    // A track is a playable, not a play context.
    assert!(play_context_id(&format!("spotify:track:{BARE}")).is_none());
  }

  #[test]
  fn playback_context_accepts_typed_contexts_and_user_collections() {
    assert!(matches!(
      playback_context(&format!("spotify:album:{BARE}")),
      Some(PlaybackContext::Context(PlayContextId::Album(_)))
    ));
    assert_eq!(
      playback_context("spotify:user:alice:collection"),
      Some(PlaybackContext::Collection(
        "spotify:user:alice:collection".to_string()
      ))
    );
    assert!(playback_context("spotify:user::collection").is_none());
    assert!(playback_context("spotify:user:a:b:collection").is_none());
    assert!(playback_context("spotify:user:bad id:collection").is_none());
    assert!(playback_context(&format!("spotify:track:{BARE}")).is_none());
  }

  #[test]
  fn playable_id_sniffs_track_vs_episode_from_uri() {
    assert!(matches!(
      playable_id(&format!("spotify:track:{BARE}")),
      Some(PlayableId::Track(_))
    ));
    assert!(matches!(
      playable_id(&format!("spotify:episode:{BARE}")),
      Some(PlayableId::Episode(_))
    ));
  }

  #[test]
  fn playable_id_treats_bare_id_as_track() {
    assert!(matches!(playable_id(BARE), Some(PlayableId::Track(_))));
  }

  #[test]
  fn mono_parser_accepts_id_or_matching_uri_and_rejects_wrong_type() {
    assert!(track_id(BARE).is_some());
    assert!(track_id(&format!("spotify:track:{BARE}")).is_some());
    assert!(album_id(&format!("spotify:album:{BARE}")).is_some());
    // A wrong-type URI must not parse as a track (no fallback to from_id).
    assert!(track_id(&format!("spotify:album:{BARE}")).is_none());
  }

  #[test]
  fn track_check_ids_collects_base62_ids_and_skips_local_files() {
    let one = TrackId::from_id("0000000000000000000001").unwrap();
    let two = TrackId::from_id("0000000000000000000002").unwrap();
    // `None` stands in for a local-file track with no Spotify id.
    let items = vec![Some(&one), None, Some(&two)];
    assert_eq!(
      track_check_ids(items.into_iter()),
      vec![
        "0000000000000000000001".to_string(),
        "0000000000000000000002".to_string(),
      ]
    );
  }

  #[test]
  fn track_check_ids_empty_input_yields_empty_vec() {
    let items: Vec<Option<&TrackId>> = Vec::new();
    assert!(track_check_ids(items.into_iter()).is_empty());
  }

  #[test]
  fn collection_parser_drops_unparseable_entries() {
    let ids = vec![
      format!("spotify:track:{BARE}"),
      BARE.to_string(),
      "not a valid id!".to_string(),
    ];
    // Only the two well-formed entries survive.
    assert_eq!(track_ids(&ids).len(), 2);
  }
}
