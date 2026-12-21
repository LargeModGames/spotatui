//! From the types of the `ytmusic` crate to the types of the app. Every id in
//! an app type is a full `ytmusic:` URI, so no caller can take it for a Spotify id.

use ytmusic::model::{self, Thumbnail, Track};
use ytmusic::VideoId;

use crate::core::plugin_api::{ArtistRef, TrackInfo};

const TRACK: &str = "ytmusic:track:";
const ALBUM: &str = "ytmusic:album:";
const ARTIST: &str = "ytmusic:artist:";
/// Wide enough for the cover panel of every frontend.
const COVER_SIZE: u32 = 544;

pub fn video_id(uri: &str) -> Option<VideoId> {
  VideoId::new(uri.strip_prefix(TRACK)?).ok()
}

pub fn track_uri(id: &VideoId) -> String {
  format!("{TRACK}{}", id.as_str())
}

pub fn cover(thumbnails: &[Thumbnail]) -> Option<String> {
  model::thumbnail_at_least(thumbnails, COVER_SIZE).map(|image| image.at_size(COVER_SIZE))
}

fn artists(artists: &[model::ArtistRef]) -> Vec<ArtistRef> {
  artists
    .iter()
    .map(|artist| ArtistRef {
      id: artist
        .id
        .as_ref()
        .map(|id| format!("{ARTIST}{}", id.as_str())),
      name: artist.name.clone(),
    })
    .collect()
}

/// `None` for a deleted or private entry, which has no video.
pub fn track(track: &Track) -> Option<TrackInfo> {
  let uri = track_uri(track.video_id.as_ref()?);
  let artist_refs = artists(&track.artists);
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
    album_id: album
      .and_then(|album| album.id.as_ref())
      .map(|id| format!("{ALBUM}{}", id.as_str())),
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
