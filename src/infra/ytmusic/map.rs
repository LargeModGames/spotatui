//! From the types of the `ytmusic` crate to the types of the app. Every id in
//! an app type is a full `ytmusic:` URI, so no caller can take it for a Spotify id.

use ytmusic::model::{self, AlbumKind, Thumbnail, Track, TrackKind};
use ytmusic::{AlbumId, ChannelId, Link, PlaylistId, VideoId};

use super::account::OWNER;
use crate::core::plugin_api::{AlbumInfo, ArtistInfo, ArtistRef, PlaylistInfo, TrackInfo};

const TRACK: &str = "ytmusic:track:";
const ALBUM: &str = "ytmusic:album:";
const ARTIST: &str = "ytmusic:artist:";
const PLAYLIST: &str = "ytmusic:playlist:";
/// Wide enough for the cover panel of every frontend.
const COVER_SIZE: u32 = 544;

pub fn video_id(uri: &str) -> Option<VideoId> {
  VideoId::new(uri.strip_prefix(TRACK)?).ok()
}

pub fn track_uri(id: &VideoId) -> String {
  format!("{TRACK}{}", id.as_str())
}

pub fn album_id(uri: &str) -> Option<AlbumId> {
  AlbumId::new(uri.strip_prefix(ALBUM)?).ok()
}

pub fn album_uri(id: &AlbumId) -> String {
  format!("{ALBUM}{}", id.as_str())
}

pub fn artist_id(uri: &str) -> Option<ChannelId> {
  ChannelId::new(uri.strip_prefix(ARTIST)?).ok()
}

pub fn artist_uri(id: &ChannelId) -> String {
  format!("{ARTIST}{}", id.as_str())
}

pub fn playlist_id(uri: &str) -> Option<PlaylistId> {
  PlaylistId::new(uri.strip_prefix(PLAYLIST)?).ok()
}

pub fn playlist_uri(id: &PlaylistId) -> String {
  format!("{PLAYLIST}{}", id.as_str())
}

/// The URI of a link that people share, or of a URI that names a real item.
pub fn uri_of(text: &str) -> Option<String> {
  let text = text.trim();
  if text.starts_with(super::SCHEME) {
    let track = video_id(text).map(|id| track_uri(&id));
    return track
      .or_else(|| album_id(text).map(|id| album_uri(&id)))
      .or_else(|| artist_id(text).map(|id| artist_uri(&id)))
      .or_else(|| playlist_id(text).map(|id| playlist_uri(&id)));
  }
  match Link::parse(text)? {
    Link::Track { video, .. } => Some(track_uri(&video)),
    Link::Album(id) => Some(album_uri(&id)),
    Link::Artist(id) => Some(artist_uri(&id)),
    Link::Playlist(id) => Some(playlist_uri(&id)),
    Link::Podcast(_) => None,
  }
}

pub fn cover(thumbnails: &[Thumbnail]) -> Option<String> {
  model::thumbnail_at_least(thumbnails, COVER_SIZE).map(|image| image.at_size(COVER_SIZE))
}

pub fn artist_refs(artists: &[model::ArtistRef]) -> Vec<ArtistRef> {
  artists
    .iter()
    .map(|artist| ArtistRef {
      id: artist.id.as_ref().map(artist_uri),
      name: artist.name.clone(),
    })
    .collect()
}

/// `None` for a deleted or private entry, which has no video.
pub fn track(track: &Track) -> Option<TrackInfo> {
  let uri = track_uri(track.video_id.as_ref()?);
  let artist_refs = artist_refs(&track.artists);
  let album = track.album.as_ref();
  Some(TrackInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: track.title.clone(),
    artists: artist_refs
      .iter()
      .map(|artist| artist.name.clone())
      .collect(),
    album: album.map(|album| album.title.clone()).unwrap_or_default(),
    duration_ms: track.duration.map_or(0, |time| time.as_millis() as u64),
    album_id: album.and_then(|album| album.id.as_ref()).map(album_uri),
    artist_refs,
    is_playable: track.available,
    is_local: false,
    track_number: track.track_number.unwrap_or(0),
    explicit: track.explicit,
    image_url: cover(&track.thumbnails),
    release_date: None,
    generated_name: None,
  })
}

/// The songs of a list, without the entries that have no video.
pub fn tracks(tracks: &[Track]) -> Vec<TrackInfo> {
  tracks.iter().filter_map(track).collect()
}

pub fn is_video(track: &Track) -> bool {
  track.kind == TrackKind::Video
}

pub fn album(album: &model::Album) -> AlbumInfo {
  let uri = album_uri(&album.id);
  AlbumInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: album.title.clone(),
    artists: artist_refs(&album.artists),
    album_type: Some(
      match album.kind {
        AlbumKind::Album => "album",
        AlbumKind::Single => "single",
        AlbumKind::Ep => "ep",
        AlbumKind::Audiobook => "audiobook",
      }
      .to_string(),
    ),
    release_date: album.year.clone(),
    total_tracks: None,
    image_url: cover(&album.thumbnails),
    tracks: Vec::new(),
  }
}

pub fn artist(artist: &model::Artist) -> ArtistInfo {
  let uri = artist_uri(&artist.id);
  ArtistInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: artist.name.clone(),
    image_url: cover(&artist.thumbnails),
  }
}

/// `owner_id` is [`OWNER`] for a playlist that the signed-in account can edit.
pub fn playlist(playlist: &model::Playlist) -> PlaylistInfo {
  let uri = playlist_uri(&playlist.id);
  let owned = playlist.owned == Some(true);
  PlaylistInfo {
    id: Some(uri.clone()),
    uri,
    name: playlist.title.clone(),
    owner: playlist
      .author
      .as_ref()
      .map(|author| author.name.clone())
      .unwrap_or_default(),
    owner_id: owned.then(|| OWNER.to_string()),
    track_count: playlist.track_count.unwrap_or(0),
    collaborative: false,
    public: None,
    image_url: cover(&playlist.thumbnails),
    generated_name: None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_track_keeps_its_ids_as_uris() {
    let info = track(&Track {
      video_id: Some(VideoId::new("dQw4w9WgXcQ").unwrap()),
      title: "Song".to_string(),
      artists: vec![model::ArtistRef {
        name: "Band".to_string(),
        id: Some(ytmusic::ChannelId::new("UCabc").unwrap()),
      }],
      album: Some(model::AlbumRef {
        title: "Record".to_string(),
        id: Some(ytmusic::AlbumId::new("MPREb_abc").unwrap()),
      }),
      duration: Some(std::time::Duration::from_secs(61)),
      available: true,
      ..Track::default()
    })
    .unwrap();
    assert_eq!(info.uri.as_deref(), Some("ytmusic:track:dQw4w9WgXcQ"));
    assert_eq!(info.id, info.uri);
    assert_eq!(info.album_id.as_deref(), Some("ytmusic:album:MPREb_abc"));
    assert_eq!(
      info.artist_refs[0].id.as_deref(),
      Some("ytmusic:artist:UCabc")
    );
    assert_eq!(info.artists, ["Band"]);
    assert_eq!(info.duration_ms, 61_000);
    assert_eq!(
      video_id("ytmusic:track:dQw4w9WgXcQ").unwrap().as_str(),
      "dQw4w9WgXcQ"
    );
    assert_eq!(video_id("youtube:dQw4w9WgXcQ"), None);
  }

  #[test]
  fn a_deleted_entry_gives_no_track() {
    assert_eq!(track(&Track::default()), None);
  }
}
