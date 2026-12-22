#![cfg_attr(
  not(any(
    feature = "discord-rpc",
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos"),
    all(feature = "windows-media", target_os = "windows")
  )),
  allow(dead_code)
)]

use crate::core::app::{App, NativePlaybackOrigin, NativeTrackInfo, NativeTrackKind};
use rspotify::model::{PlayableItem, RepeatState};
use rspotify::prelude::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackItemKind {
  Track,
  Episode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackSource {
  NativeContext,
  NativeRawList,
  ExternalDevice,
  AppleMusic,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackMetadata {
  pub title: String,
  pub artists: Vec<String>,
  pub album: String,
  pub image_url: Option<String>,
  pub duration_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackSnapshot {
  pub metadata: PlaybackMetadata,
  pub item_kind: PlaybackItemKind,
  pub item_id: Option<String>,
  pub item_uri: Option<String>,
  pub context_uri: Option<String>,
  pub source: PlaybackSource,
  pub progress_ms: u128,
  pub is_playing: bool,
  /// True only for internet-radio live streams (no track duration, ICY metadata).
  pub is_live: bool,
  pub shuffle: bool,
  pub repeat: Option<RepeatState>,
}

impl PlaybackSnapshot {
  pub fn primary_artist(&self) -> String {
    self.metadata.artists.join(", ")
  }

  /// The id of the item in the liked set: the URI for an item with no Spotify id.
  pub fn liked_id(&self) -> Option<&str> {
    self.item_id.as_deref().or(self.item_uri.as_deref())
  }
}

pub fn current_playback_snapshot(app: &App) -> Option<PlaybackSnapshot> {
  playback_snapshot_with(app, Some(app.strings()))
}

/// History and track-change detection use stored metadata, so changing the
/// interface language cannot start another listen or restart a lyrics lookup.
pub fn tracking_playback_snapshot(app: &App) -> Option<PlaybackSnapshot> {
  playback_snapshot_with(app, None)
}

fn playback_snapshot_with(
  app: &App,
  _strings: Option<&crate::core::i18n::Strings>,
) -> Option<PlaybackSnapshot> {
  if app.apple_music_owns_playback() {
    let snapshot = app.apple_music_state().snapshot.as_ref()?;
    let track = snapshot.track.as_ref()?;
    return Some(PlaybackSnapshot {
      metadata: PlaybackMetadata {
        title: track.name.clone(),
        artists: track.artists.clone(),
        album: track.album.clone(),
        image_url: None,
        duration_ms: track.duration_ms as u32,
      },
      item_kind: PlaybackItemKind::Track,
      item_id: None,
      item_uri: track.uri.clone(),
      context_uri: None,
      source: PlaybackSource::AppleMusic,
      progress_ms: app.apple_music_position_ms().into(),
      is_playing: snapshot.playing,
      is_live: false,
      shuffle: false,
      repeat: None,
    });
  }
  // A non-Spotify decoded source (local / subsonic / internet-radio / youtube)
  // owns the audio sink while its `*_playback` field is `Some`. Starting such a
  // source pauses or parks librespot and never clears the Spotify context, so
  // without this branch the snapshot (window title, Discord RPC, and the
  // MPRIS/macOS fallback path) would keep showing the stale paused Spotify
  // track. Progress and play-state are read live from the owning source's
  // player, so they stay correct regardless of librespot's frozen position.
  #[cfg(feature = "audio-decode")]
  if let Some(snapshot) = source_playback_snapshot(app, _strings) {
    return Some(snapshot);
  }
  // A decoded source owns the sink with no session to describe yet.
  if app.active_decoded_source() {
    return None;
  }

  let context = app.current_playback_context.as_ref();
  let use_native_metadata = app.is_streaming_active && app.native_track_info.is_some();

  let (metadata, item_kind, item_id, item_uri) = if use_native_metadata {
    let native_info = app.native_track_info.as_ref()?;
    let item_kind = match native_info.kind {
      NativeTrackKind::Track => PlaybackItemKind::Track,
      NativeTrackKind::Episode => PlaybackItemKind::Episode,
    };
    let item_id = app.last_track_id.clone();
    let item_uri = item_id
      .as_deref()
      .map(|id| playback_uri_for_item_kind(item_kind, id));
    (
      PlaybackMetadata {
        title: native_info.name.clone(),
        artists: native_info.artists.clone(),
        album: native_info.album.clone(),
        // Prefer the art librespot handed us with this very track. The polled
        // context is a per-track race: after a skip it still holds the previous
        // item for seconds, and for a natively queued track it never reports the
        // right one at all, so reading art from it pinned the *previous* album's
        // cover (#402). Fall back to the context item only when librespot gave
        // us no covers AND the context item actually matches the playing track,
        // so a stale item after a skip never lends its cover to the next track.
        image_url: native_info.image_url.clone().or_else(|| {
          matching_context_image_url(
            native_info,
            item_kind,
            item_id.as_deref(),
            context.and_then(|ctx| ctx.item.as_ref()),
          )
        }),
        duration_ms: native_info.duration_ms,
      },
      item_kind,
      item_id,
      item_uri,
    )
  } else {
    metadata_and_identity_from_context_item(context.and_then(|ctx| ctx.item.as_ref()))?
  };

  let is_playing = if use_native_metadata {
    app
      .native_is_playing
      .unwrap_or_else(|| context.map(|context| context.is_playing).unwrap_or(false))
  } else {
    context.map(|context| context.is_playing).unwrap_or(false)
  };
  // The native queue slot has no shuffle/repeat of its own: it plays an explicit
  // list over a *suspended* context, and the playbar hides both indicators. A
  // queued *decoded* track is blanked in `source_playback_snapshot`; a queued
  // *Spotify* track reaches this path instead (a suspended Spotify context sets
  // no `*_playback`), so blank it here too. Otherwise MPRIS would advertise — and
  // let a client change — the suspended context's modes for a track the user has
  // no shuffle/repeat control over, disagreeing with the keyboard, which no-ops.
  let queue_owns_playback = app.queue_owns_playback();
  let shuffle = !queue_owns_playback
    && context
      .map(|context| context.shuffle_state)
      .unwrap_or(app.runtime_state.shuffle_enabled);
  let repeat = if queue_owns_playback {
    None
  } else {
    context.map(|context| context.repeat_state)
  };
  let context_uri = context
    .and_then(|ctx| ctx.context.as_ref())
    .map(|context| context.uri.clone());
  let source = if app.is_streaming_active || app.soloist_is_target() {
    match app.native_playback_origin.unwrap_or_else(|| {
      if context_uri.is_some() {
        NativePlaybackOrigin::Context
      } else {
        NativePlaybackOrigin::RawList
      }
    }) {
      NativePlaybackOrigin::Context => PlaybackSource::NativeContext,
      NativePlaybackOrigin::RawList => PlaybackSource::NativeRawList,
    }
  } else {
    PlaybackSource::ExternalDevice
  };

  Some(PlaybackSnapshot {
    metadata,
    item_kind,
    item_id,
    item_uri,
    context_uri,
    source,
    progress_ms: app.song_progress_ms,
    is_playing,
    is_live: false,
    shuffle,
    repeat,
  })
}

#[cfg(any(feature = "audio-decode", test))]
fn snapshot_track_title(
  stored_name: &str,
  generated_name: Option<crate::core::plugin_api::GeneratedTrackName>,
  strings: Option<&crate::core::i18n::Strings>,
) -> String {
  match strings {
    Some(strings) => crate::core::plugin_api::GeneratedTrackName::display_name(
      stored_name,
      generated_name,
      strings,
    ),
    None => stored_name,
  }
  .to_owned()
}

/// Build a [`PlaybackSnapshot`] for whichever non-Spotify decoded source
/// currently owns playback (at most one `*_playback` is `Some`). Metadata comes
/// from the source's stored track info; progress and play-state are read live
/// from its player. Returns `None` when no such source is active.
#[cfg(feature = "audio-decode")]
fn source_playback_snapshot(
  app: &App,
  strings: Option<&crate::core::i18n::Strings>,
) -> Option<PlaybackSnapshot> {
  // A radio-only build has no generated title to show.
  #[cfg(not(feature = "audio-decode-queue"))]
  let _ = strings;
  // The native queue slot playing a decoded track wins over every per-source
  // context: it is what is actually audible, and it drives the playbar / MPRIS /
  // cover art / lyrics via the shared track-change detector.
  #[cfg(feature = "audio-decode-queue")]
  if let Some(crate::infra::queue::QueueNowPlaying::Decoded(d)) = app.queue_now.as_ref() {
    let mut snapshot = source_snapshot(
      snapshot_track_title(&d.track.name, d.track.generated_name, strings),
      d.track.artists.clone(),
      d.track.album.clone(),
      d.track.duration_ms as u32,
      d.track.uri.clone(),
      d.track.image_url.clone(),
      d.player.position().as_millis(),
      !d.player.is_paused(),
      app,
    );
    // The native queue ignores the decoded shuffle/repeat modes (they belong to
    // the suspended source resumed once the queue drains), so don't advertise
    // them — mirroring the radio override and the playbar's hidden controls.
    snapshot.shuffle = false;
    snapshot.repeat = None;
    return Some(snapshot);
  }

  // A queued *Spotify* track owns the sink (a decoded one returned above): every
  // `*_playback` below is then a suspended context, not what is audible, so
  // reporting one would publish the wrong track *and* its stale shuffle/repeat.
  // Fall through to the Spotify snapshot, which describes the queued track and
  // blanks the modes for a queue slot. Mirrors the same filter the runner applies
  // to its dedicated local-playback path.
  if app.queue_owns_playback() {
    return None;
  }

  #[cfg(feature = "local-files")]
  if let Some(local) = app.local_playback.as_ref() {
    return Some(source_snapshot(
      snapshot_track_title(&local.name, local.generated_name, strings),
      vec![local.artists.clone()],
      local.album.clone(),
      local.duration_ms as u32,
      local.queue.get(local.index).cloned(),
      // Local files carry embedded art (read via `extract_embedded_cover`), not
      // a URL, so the snapshot's `image_url` stays `None`.
      None,
      local.player.position().as_millis(),
      !local.player.is_paused(),
      app,
    ));
  }

  #[cfg(feature = "subsonic")]
  if let Some(subsonic) = app.subsonic_playback.as_ref() {
    let track = subsonic.tracks.get(subsonic.index)?;
    return Some(source_snapshot(
      track.name.clone(),
      track.artists.clone(),
      track.album.clone(),
      track.duration_ms as u32,
      track.uri.clone(),
      track.image_url.clone(),
      subsonic.player.position().as_millis(),
      !subsonic.player.is_paused(),
      app,
    ));
  }

  #[cfg(feature = "progressive-playback")]
  if let Some(session) = app.progressive_playback.as_ref() {
    let track = session.tracks.get(session.index)?;
    let mut snapshot = source_snapshot(
      track.name.clone(),
      track.artists.clone(),
      track.album.clone(),
      track.duration_ms as u32,
      track.uri.clone(),
      track.image_url.clone(),
      session.restore_point().position_ms.into(),
      // Until the new stream commits, the sink still holds the old track.
      !session.is_paused() && !session.advancing,
      app,
    );
    snapshot.context_uri = session.context.clone();
    return Some(snapshot);
  }

  #[cfg(feature = "youtube")]
  if let Some(youtube) = app.youtube_playback.as_ref() {
    let track = youtube.tracks.get(youtube.index)?;
    return Some(source_snapshot(
      track.name.clone(),
      track.artists.clone(),
      track.album.clone(),
      track.duration_ms as u32,
      track.uri.clone(),
      track.image_url.clone(),
      youtube.player.position().as_millis(),
      !youtube.is_paused(),
      app,
    ));
  }

  #[cfg(feature = "internet-radio")]
  if let Some(radio) = app.radio_playback.as_ref() {
    // Prefer the live ICY "Artist - Title" when the stream provides it; fall
    // back to the station's own tags. A live stream has no track duration.
    let artists = radio.now_playing_title().unwrap_or_else(|| {
      if radio.station.artists.is_empty() {
        radio.station.album.clone()
      } else {
        radio.station.artists.join(", ")
      }
    });
    let mut snapshot = source_snapshot(
      radio.station.name.clone(),
      vec![artists],
      radio.station.album.clone(),
      0,
      radio.station.uri.clone(),
      // Live radio streams carry no per-track cover art.
      None,
      radio.player.position().as_millis(),
      !radio.player.is_paused(),
      app,
    );
    snapshot.is_live = true;
    // Radio is an infinite stream with no queue: repeat/shuffle don't apply.
    snapshot.shuffle = false;
    snapshot.repeat = None;
    return Some(snapshot);
  }

  None
}

#[cfg(any(feature = "audio-decode", feature = "art-decode", feature = "gui"))]
fn is_subsonic(uri: &str) -> bool {
  crate::core::queue::queue_item_source(uri) == crate::core::queue::QueueItemSource::Subsonic
}

/// The cover URL to fetch in this process; for Subsonic it carries the login, so it is not in the snapshot.
#[cfg(any(feature = "art-decode", feature = "gui"))]
pub fn cover_fetch_url(app: &App, snapshot: &PlaybackSnapshot) -> Option<String> {
  if snapshot.metadata.image_url.is_some() {
    return snapshot.metadata.image_url.clone();
  }
  let uri = snapshot
    .item_uri
    .as_deref()
    .filter(|uri| is_subsonic(uri))?;
  #[cfg(feature = "audio-decode-queue")]
  if let Some(crate::infra::queue::QueueNowPlaying::Decoded(d)) = app.queue_now.as_ref() {
    if d.track.uri.as_deref() == Some(uri) {
      return d.track.image_url.clone();
    }
  }
  #[cfg(feature = "subsonic")]
  if let Some(subsonic) = app.subsonic_playback.as_ref() {
    let track = subsonic.current()?;
    if track.uri.as_deref() == Some(uri) {
      return track.image_url.clone();
    }
  }
  #[cfg(not(any(feature = "audio-decode-queue", feature = "subsonic")))]
  let _ = (app, uri);
  None
}

/// Assemble a [`PlaybackSnapshot`] from a decoded source's fields. `image_url`
/// is a directly-fetchable cover-art URL when the source provides one (Subsonic
/// getCoverArt, YouTube thumbnail) and `None` otherwise (local files carry
/// embedded art fetched separately; radio has none). Sources are always treated
/// as a single track; shuffle/repeat come from the player-global decoded state
/// (the radio caller overrides them since a live stream has no queue).
#[cfg(feature = "audio-decode")]
#[allow(clippy::too_many_arguments)]
fn source_snapshot(
  title: String,
  artists: Vec<String>,
  album: String,
  duration_ms: u32,
  item_uri: Option<String>,
  image_url: Option<String>,
  progress_ms: u128,
  is_playing: bool,
  app: &App,
) -> PlaybackSnapshot {
  // The decoded repeat is source-neutral; translate to the Spotify-shaped
  // `RepeatState` here at the snapshot boundary.
  use crate::infra::queue::RepeatMode;
  let repeat = match app.decoded_repeat {
    RepeatMode::Off => RepeatState::Off,
    RepeatMode::Context => RepeatState::Context,
    RepeatMode::Track => RepeatState::Track,
  };
  // Discord, MPRIS, Now Playing, the desktop host and the cloud feed publish
  // this field, and a Subsonic URL carries the login (`u`, `t`, `s`).
  let image_url = image_url.filter(|_| !item_uri.as_deref().is_some_and(is_subsonic));
  PlaybackSnapshot {
    metadata: PlaybackMetadata {
      title,
      artists,
      album,
      image_url,
      duration_ms,
    },
    item_kind: if item_uri
      .as_deref()
      .is_some_and(|uri| uri.starts_with("ytmusic:episode:"))
    {
      PlaybackItemKind::Episode
    } else {
      PlaybackItemKind::Track
    },
    // Only a source with an account library has ids that can be liked.
    item_id: item_uri
      .clone()
      .filter(|uri| uri.starts_with("ytmusic:track:")),
    item_uri,
    context_uri: None,
    source: PlaybackSource::ExternalDevice,
    progress_ms,
    is_playing,
    is_live: false,
    shuffle: app.decoded_shuffle,
    repeat: Some(repeat),
  }
}

fn metadata_and_identity_from_context_item(
  item: Option<&PlayableItem>,
) -> Option<(
  PlaybackMetadata,
  PlaybackItemKind,
  Option<String>,
  Option<String>,
)> {
  match item? {
    PlayableItem::Track(track) => {
      let item_id = track.id.as_ref().map(|id| id.id().to_string());
      Some((
        PlaybackMetadata {
          title: track.name.clone(),
          artists: track.artists.iter().map(|a| a.name.clone()).collect(),
          album: track.album.name.clone(),
          image_url: track.album.images.first().map(|image| image.url.clone()),
          duration_ms: track.duration.num_milliseconds() as u32,
        },
        PlaybackItemKind::Track,
        item_id.clone(),
        item_id
          .as_deref()
          .map(|id| playback_uri_for_item_kind(PlaybackItemKind::Track, id)),
      ))
    }
    PlayableItem::Episode(episode) => {
      let item_id = Some(episode.id.id().to_string());
      Some((
        PlaybackMetadata {
          title: episode.name.clone(),
          artists: vec![episode.show.name.clone()],
          album: String::new(),
          image_url: episode.images.first().map(|image| image.url.clone()),
          duration_ms: episode.duration.num_milliseconds() as u32,
        },
        PlaybackItemKind::Episode,
        item_id.clone(),
        item_id
          .as_deref()
          .map(|id| playback_uri_for_item_kind(PlaybackItemKind::Episode, id)),
      ))
    }
    PlayableItem::Unknown(_) => None,
  }
}

fn playback_uri_for_item_kind(item_kind: PlaybackItemKind, id: &str) -> String {
  match item_kind {
    PlaybackItemKind::Track => format!("spotify:track:{id}"),
    PlaybackItemKind::Episode => format!("spotify:episode:{id}"),
  }
}

fn matching_context_image_url(
  native_info: &NativeTrackInfo,
  item_kind: PlaybackItemKind,
  item_id: Option<&str>,
  item: Option<&PlayableItem>,
) -> Option<String> {
  let (ctx_meta, ctx_kind, ctx_id, _) = metadata_and_identity_from_context_item(item)?;
  if ctx_kind != item_kind {
    return None;
  }
  let same_item = match (item_id, ctx_id.as_deref()) {
    (Some(native_id), Some(context_id)) => native_id == context_id,
    _ => {
      ctx_meta.title == native_info.name
        && ctx_meta.artists == native_info.artists
        && (ctx_kind != PlaybackItemKind::Track || ctx_meta.album == native_info.album)
    }
  };
  same_item.then_some(ctx_meta.image_url).flatten()
}

/// Static metadata for an active local-files playback session, decoupled from
/// the live [`crate::infra::local::LocalPlaybackState`] (which embeds an audio
/// device that cannot be constructed in a headless test). Used to drive the OS
/// media integrations (MPRIS / macOS Now Playing) when a local file owns the
/// playback session.
///
/// Compiled only when both the local-files source and an OS media integration
/// that consumes it (MPRIS on Linux, Now Playing on macOS) are enabled, so
/// other combos (e.g. local-files + discord-rpc alone) stay free of dead-code
/// warnings under `-D warnings`.
#[cfg(all(
  feature = "local-files",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
#[derive(Clone, Debug, PartialEq)]
pub struct LocalMediaMetadata {
  pub title: String,
  pub artists: Vec<String>,
  pub album: String,
  pub duration_ms: u32,
}

/// Choose the metadata the OS media integration should display.
///
/// When a local file owns the playback session (`local` is `Some`), its static
/// metadata wins so media keys / Now Playing follow local playback instead of
/// the stale Spotify context. Otherwise the Spotify-derived `spotify` metadata
/// (if any) is used.
///
/// This is a pure function over plain fields so it is unit-testable without a
/// live D-Bus connection or an audio device.
#[cfg(all(
  feature = "local-files",
  any(
    all(feature = "mpris", target_os = "linux"),
    all(feature = "macos-media", target_os = "macos")
  )
))]
pub fn select_media_metadata(
  local: Option<LocalMediaMetadata>,
  spotify: Option<PlaybackMetadata>,
) -> Option<PlaybackMetadata> {
  match local {
    Some(local) => Some(PlaybackMetadata {
      title: local.title,
      artists: local.artists,
      album: local.album,
      image_url: None,
      duration_ms: local.duration_ms,
    }),
    None => spotify,
  }
}

#[cfg(test)]
pub(crate) mod tests {
  #[test]
  fn generated_display_titles_change_without_changing_tracking_metadata() {
    use crate::core::i18n::EN;
    use crate::core::plugin_api::GeneratedTrackName;
    let mut alternate = EN;
    alternate.status.infra.local_unknown_track = "Alternate unknown title";
    let generated = Some(GeneratedTrackName::LocalUnknown);
    let stored = EN.status.infra.local_unknown_track;
    assert_eq!(snapshot_track_title(stored, generated, Some(&EN)), stored);
    assert_eq!(
      snapshot_track_title(stored, generated, Some(&alternate)),
      "Alternate unknown title"
    );
    assert_eq!(snapshot_track_title(stored, generated, None), stored);
    assert_eq!(snapshot_track_title(stored, None, Some(&alternate)), stored);
  }

  use super::*;
  use crate::core::app::{NativePlaybackOrigin, NativeTrackInfo, NativeTrackKind};
  use chrono::{Duration, Utc};
  use rspotify::model::{
    context::{Actions, CurrentPlaybackContext},
    idtypes::{EpisodeId, ShowId},
    show::{FullEpisode, SimplifiedShow},
    track::FullTrack,
    CurrentlyPlayingType, Device, DeviceType, Image, PlayableItem, RepeatState, SimplifiedAlbum,
    SimplifiedArtist, Type,
  };
  use std::{collections::HashMap, sync::mpsc::channel, time::SystemTime};

  fn app() -> App {
    let (tx, _rx) = channel();
    App::new(
      tx,
      crate::core::user_config::UserConfig::new(),
      Some(SystemTime::now()),
    )
  }

  /// A playing Subsonic track whose stored cover URL is the real authenticated one.
  #[cfg(feature = "subsonic")]
  pub(crate) fn subsonic_snapshot() -> PlaybackSnapshot {
    let source = crate::infra::subsonic::SubsonicSource::new(
      "http://music.example.com",
      "alice",
      String::new(),
    );
    source_snapshot(
      "Track".to_string(),
      vec!["Artist".to_string()],
      "Album".to_string(),
      180_000,
      Some("subsonic:track:7".to_string()),
      Some(source.cover_art_url("al-7")),
      0,
      true,
      &app(),
    )
  }

  #[cfg(feature = "subsonic")]
  #[test]
  fn subsonic_snapshot_publishes_no_cover_url_with_the_login() {
    let url = subsonic_snapshot().metadata.image_url.unwrap_or_default();
    for param in ["u=", "t=", "s="] {
      assert!(!url.contains(param), "{url}");
    }
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_track_that_failed_to_open_is_paused_at_its_start() {
    let test = crate::infra::progressive_playback::testing::failed_session().await;
    let app = test.mock.app.lock().await;
    let snapshot = current_playback_snapshot(&app).unwrap();
    assert_eq!((snapshot.progress_ms, snapshot.is_playing), (90_000, false));
  }

  #[cfg(feature = "audio-decode")]
  #[test]
  fn decoded_snapshot_of_another_source_keeps_its_cover_url() {
    let snapshot = source_snapshot(
      "Video".to_string(),
      vec![],
      String::new(),
      0,
      Some("youtube:video:abc".to_string()),
      Some("https://i.ytimg.com/vi/abc/hq.jpg".to_string()),
      0,
      true,
      &app(),
    );
    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://i.ytimg.com/vi/abc/hq.jpg")
    );
  }

  #[allow(deprecated)]
  fn playback_context(item: PlayableItem, is_playing: bool) -> CurrentPlaybackContext {
    CurrentPlaybackContext {
      device: Device {
        id: Some("device-1".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Desk Speaker".to_string(),
        _type: DeviceType::Computer,
        volume_percent: Some(42),
      },
      repeat_state: RepeatState::Off,
      shuffle_state: true,
      context: None,
      timestamp: Utc::now(),
      progress: None,
      is_playing,
      item: Some(item),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    }
  }

  #[allow(deprecated)]
  fn track() -> FullTrack {
    FullTrack {
      album: SimplifiedAlbum {
        name: "Album".to_string(),
        images: vec![Image {
          height: Some(640),
          url: "https://example.com/cover.jpg".to_string(),
          width: Some(640),
        }],
        ..Default::default()
      },
      artists: vec![SimplifiedArtist {
        name: "Artist".to_string(),
        ..Default::default()
      }],
      available_markets: Vec::new(),
      disc_number: 1,
      duration: Duration::milliseconds(181_000),
      explicit: false,
      external_ids: HashMap::new(),
      external_urls: HashMap::new(),
      href: None,
      id: None,
      is_local: false,
      is_playable: Some(true),
      linked_from: None,
      restrictions: None,
      name: "Track".to_string(),
      popularity: 50,
      preview_url: None,
      track_number: 1,
      r#type: Type::Track,
    }
  }

  #[allow(deprecated)]
  pub(crate) fn episode() -> FullEpisode {
    FullEpisode {
      audio_preview_url: None,
      description: "Description".to_string(),
      duration: Duration::milliseconds(2_400_000),
      explicit: false,
      external_urls: HashMap::new(),
      href: "https://example.com/episode".to_string(),
      id: EpisodeId::from_id("0zTOsY4qQhZQ6JcZx7aG4P")
        .unwrap()
        .into_static(),
      images: vec![Image {
        height: Some(640),
        url: "https://example.com/episode.jpg".to_string(),
        width: Some(640),
      }],
      is_externally_hosted: false,
      is_playable: true,
      language: "en".to_string(),
      languages: vec!["en".to_string()],
      name: "Episode".to_string(),
      release_date: "2024-01-01".to_string(),
      release_date_precision: rspotify::model::DatePrecision::Day,
      resume_point: None,
      show: SimplifiedShow {
        available_markets: Vec::new(),
        copyrights: Vec::new(),
        description: "Show description".to_string(),
        explicit: false,
        external_urls: HashMap::new(),
        href: "https://example.com/show".to_string(),
        id: ShowId::from_id("6mD5pBAZpHeQOdT0bFvB1V")
          .unwrap()
          .into_static(),
        images: Vec::new(),
        is_externally_hosted: None,
        languages: vec!["en".to_string()],
        media_type: "audio".to_string(),
        name: "Show".to_string(),
        publisher: "Publisher".to_string(),
      },
      r#type: Type::Episode,
    }
  }

  #[test]
  fn extracts_native_track_info() {
    let mut app = app();
    app.song_progress_ms = 12_000;
    app.is_streaming_active = true;
    app.native_is_playing = Some(true);
    app.native_track_info = Some(NativeTrackInfo {
      name: "Native Track".to_string(),
      artists: vec!["Native Artist".to_string()],
      album: "Native Album".to_string(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    app.native_playback_origin = Some(NativePlaybackOrigin::RawList);

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.title, "Native Track");
    assert_eq!(snapshot.metadata.artists, vec!["Native Artist"]);
    assert_eq!(snapshot.metadata.album, "Native Album");
    assert_eq!(snapshot.metadata.duration_ms, 123_000);
    assert_eq!(snapshot.item_kind, PlaybackItemKind::Track);
    assert_eq!(snapshot.source, PlaybackSource::NativeRawList);
    assert_eq!(snapshot.progress_ms, 12_000);
    assert!(snapshot.is_playing);
  }

  /// #410: a native collaboration must reach the snapshot as a *structured*
  /// artist list, not a single joined string, so the LRCLIB lookup can fall back
  /// to the primary artist. `primary_artist()` still joins it for display, so the
  /// playbar/window title are unchanged.
  #[test]
  fn native_collaboration_keeps_structured_artist_list() {
    let mut app = app();
    app.is_streaming_active = true;
    app.native_is_playing = Some(true);
    app.native_track_info = Some(NativeTrackInfo {
      name: "Take Me Back".to_string(),
      artists: vec!["Kygo".to_string(), "Max McNown".to_string()],
      album: "Take Me Back".to_string(),
      duration_ms: 201_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    app.native_playback_origin = Some(NativePlaybackOrigin::RawList);

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.artists, vec!["Kygo", "Max McNown"]);
    assert_eq!(snapshot.primary_artist(), "Kygo, Max McNown");
  }

  /// #402: after a skip (and for the whole of a natively queued track) the
  /// polled context still holds the *previous* item, so its cover art belongs to
  /// the previous album. librespot's own `TrackChanged` art must win.
  #[test]
  fn native_track_art_wins_over_a_stale_context_item() {
    let mut app = app();
    app.is_streaming_active = true;
    app.native_track_info = Some(NativeTrackInfo {
      name: "Native Track".to_string(),
      artists: vec!["Native Artist".to_string()],
      album: "Native Album".to_string(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: Some("https://i.scdn.co/image/current".to_string()),
    });
    // The context lags on the previous track, whose art is a different album's.
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://i.scdn.co/image/current"),
      "the stale context item's art must not override librespot's"
    );
  }

  /// Some payloads carry no covers at all (notably local files, whose art is
  /// embedded in the file rather than on the CDN). The context item then stays
  /// the only art source, so the pre-#402 fallback must survive. The context
  /// here describes the *same* track that is playing, which is the only case
  /// where trusting it is right.
  #[test]
  fn native_track_falls_back_to_context_art_without_librespot_covers() {
    let mut app = app();
    app.is_streaming_active = true;
    app.native_track_info = Some(NativeTrackInfo {
      name: "Track".to_string(),
      artists: vec!["Artist".to_string()],
      album: "Album".to_string(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://example.com/cover.jpg")
    );
  }

  #[test]
  fn a_native_track_without_art_does_not_borrow_another_tracks_cover() {
    let mut app = app();
    app.is_streaming_active = true;
    app.last_track_id = Some("new2".into());
    app.native_track_info = Some(NativeTrackInfo {
      name: "New Track".into(),
      artists: vec!["New Artist".into()],
      album: "New Album".into(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    let mut previous = track();
    previous.id = Some(rspotify::model::TrackId::from_id("old1").unwrap());
    app.current_playback_context = Some(playback_context(PlayableItem::Track(previous), true));

    let snapshot = current_playback_snapshot(&app).unwrap();
    assert_eq!(snapshot.item_id.as_deref(), Some("new2"));
    assert_eq!(snapshot.metadata.image_url, None);
  }

  #[test]
  fn a_native_track_without_art_uses_cover_when_context_item_id_matches() {
    let mut app = app();
    app.is_streaming_active = true;
    app.last_track_id = Some("same1".into());
    app.native_track_info = Some(NativeTrackInfo {
      name: "Current Track".into(),
      artists: vec!["Current Artist".into()],
      album: "Current Album".into(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    let mut current = track();
    current.id = Some(rspotify::model::TrackId::from_id("same1").unwrap());
    app.current_playback_context = Some(playback_context(PlayableItem::Track(current), true));

    let snapshot = current_playback_snapshot(&app).unwrap();
    assert_eq!(snapshot.item_id.as_deref(), Some("same1"));
    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://example.com/cover.jpg")
    );
  }

  /// Boundary of the #402 fix: the librespot art is only consulted while native
  /// metadata is authoritative. Once `get_current_playback` decides the API has
  /// caught up it clears `native_track_info`, and the snapshot goes back to the
  /// context item wholesale. That handoff is correct when the API really did
  /// catch up, but note that `api_confirms_native_info_is_current` accepts a
  /// bare *title* match (see `playback.rs`), so two consecutive same-titled
  /// tracks still hand over early and show the previous album's art.
  #[test]
  fn context_art_is_used_once_native_info_is_cleared() {
    let mut app = app();
    app.is_streaming_active = true;
    app.native_track_info = None;
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://example.com/cover.jpg")
    );
  }

  #[test]
  fn ignores_stale_native_play_state_for_api_metadata() {
    let mut app = app();
    app.native_is_playing = Some(false);
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.title, "Track");
    assert!(snapshot.is_playing);
  }

  #[test]
  fn ignores_stale_native_metadata_when_streaming_is_inactive() {
    let mut app = app();
    app.native_is_playing = Some(false);
    app.native_track_info = Some(NativeTrackInfo {
      name: "Native Track".to_string(),
      artists: vec!["Native Artist".to_string()],
      album: "Native Album".to_string(),
      duration_ms: 123_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.title, "Track");
    assert!(snapshot.is_playing);
  }

  #[test]
  fn extracts_spotify_track() {
    let mut app = app();
    app.song_progress_ms = 32_000;
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.title, "Track");
    assert_eq!(snapshot.metadata.artists, vec!["Artist"]);
    assert_eq!(snapshot.metadata.album, "Album");
    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://example.com/cover.jpg")
    );
    assert_eq!(snapshot.metadata.duration_ms, 181_000);
    assert!(snapshot.shuffle);
    assert!(!snapshot.is_live);
  }

  #[test]
  fn extracts_spotify_episode() {
    let mut app = app();
    app.current_playback_context = Some(playback_context(PlayableItem::Episode(episode()), false));

    let snapshot = current_playback_snapshot(&app).unwrap();

    assert_eq!(snapshot.metadata.title, "Episode");
    assert_eq!(snapshot.metadata.artists, vec!["Show"]);
    assert_eq!(snapshot.metadata.album, "");
    assert_eq!(
      snapshot.metadata.image_url.as_deref(),
      Some("https://example.com/episode.jpg")
    );
    assert_eq!(snapshot.metadata.duration_ms, 2_400_000);
    assert!(!snapshot.is_playing);
  }

  #[test]
  fn empty_playback_has_no_snapshot() {
    let app = app();

    assert_eq!(current_playback_snapshot(&app), None);
  }

  #[test]
  fn a_decoded_claim_with_no_session_hides_the_suspended_spotify_track() {
    let mut app = app();
    app.current_playback_context = Some(playback_context(PlayableItem::Track(track()), true));
    app.claim_decoded_sink(crate::core::source::Source::YouTube);

    assert_eq!(current_playback_snapshot(&app), None);
  }

  #[cfg(all(
    feature = "local-files",
    any(
      all(feature = "mpris", target_os = "linux"),
      all(feature = "macos-media", target_os = "macos")
    )
  ))]
  #[test]
  fn local_metadata_is_selected_when_local_active() {
    use super::{select_media_metadata, LocalMediaMetadata};

    let local = LocalMediaMetadata {
      title: "Local Song".to_string(),
      artists: vec!["Local Artist".to_string()],
      album: "Local Album".to_string(),
      duration_ms: 200_000,
    };
    let spotify = PlaybackMetadata {
      title: "Spotify Song".to_string(),
      artists: vec!["Spotify Artist".to_string()],
      album: "Spotify Album".to_string(),
      image_url: Some("https://example.com/cover.jpg".to_string()),
      duration_ms: 181_000,
    };

    let selected = select_media_metadata(Some(local), Some(spotify)).unwrap();

    assert_eq!(selected.title, "Local Song");
    assert_eq!(selected.artists, vec!["Local Artist"]);
    assert_eq!(selected.album, "Local Album");
    assert_eq!(selected.duration_ms, 200_000);
    // Local sessions carry no album art URL.
    assert_eq!(selected.image_url, None);
  }

  #[cfg(all(
    feature = "local-files",
    any(
      all(feature = "mpris", target_os = "linux"),
      all(feature = "macos-media", target_os = "macos")
    )
  ))]
  #[test]
  fn spotify_metadata_is_selected_when_local_inactive() {
    use super::select_media_metadata;

    let spotify = PlaybackMetadata {
      title: "Spotify Song".to_string(),
      artists: vec!["Spotify Artist".to_string()],
      album: "Spotify Album".to_string(),
      image_url: Some("https://example.com/cover.jpg".to_string()),
      duration_ms: 181_000,
    };

    let selected = select_media_metadata(None, Some(spotify.clone())).unwrap();

    assert_eq!(selected, spotify);
  }

  #[cfg(all(
    feature = "local-files",
    any(
      all(feature = "mpris", target_os = "linux"),
      all(feature = "macos-media", target_os = "macos")
    )
  ))]
  #[test]
  fn no_metadata_when_neither_source_active() {
    use super::select_media_metadata;

    assert_eq!(select_media_metadata(None, None), None);
  }
}
