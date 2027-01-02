//! From the types of the `ytmusic` crate to the types of the app. Every id in
//! an app type is a full `ytmusic:` URI, so no caller can take it for a Spotify id.

use ytmusic::model::{self, AlbumKind, BrowseTarget, Item, Thumbnail, Track, TrackKind};
use ytmusic::{AlbumId, ChannelId, Link, PlaylistId, VideoId, WatchTarget};

use super::account::OWNER;
use crate::core::app::{BrowseItem, DiscoverPlaylist};
use crate::core::plugin_api::{
  AlbumInfo, ArtistInfo, ArtistRef, EpisodeInfo, GeneratedTrackName, PlaylistInfo, ShowInfo,
  TrackInfo,
};

const TRACK: &str = "ytmusic:track:";
const SHOW: &str = "ytmusic:show:";
const EPISODE: &str = "ytmusic:episode:";
const ALBUM: &str = "ytmusic:album:";
const ARTIST: &str = "ytmusic:artist:";
const PLAYLIST: &str = "ytmusic:playlist:";
const PAGE: &str = "ytmusic:page:";
/// Wide enough for the cover panel of every frontend.
const COVER_SIZE: u32 = 544;

pub fn song_id(uri: &str) -> Option<VideoId> {
  VideoId::new(uri.strip_prefix(TRACK)?).ok()
}

/// Songs and podcast episodes share the player and queue lookup.
pub fn video_id(uri: &str) -> Option<VideoId> {
  VideoId::new(
    uri
      .strip_prefix(TRACK)
      .or_else(|| uri.strip_prefix(EPISODE))?,
  )
  .ok()
}

/// Only share a complete video id outside the app.
pub fn public_video_id(uri: &str) -> Option<VideoId> {
  video_id(uri).filter(|id| id.as_str().len() == 11)
}

pub fn track_uri(id: &VideoId) -> String {
  format!("{TRACK}{}", id.as_str())
}

pub fn show_id(uri: &str) -> Option<PlaylistId> {
  PlaylistId::new(uri.strip_prefix(SHOW)?).ok()
}

pub fn show_uri(id: &PlaylistId) -> String {
  format!("{SHOW}{id}")
}

pub fn show(podcast: &model::Podcast) -> ShowInfo {
  let uri = show_uri(&podcast.id);
  ShowInfo {
    id: Some(uri.clone()),
    uri: Some(uri),
    name: podcast.title.clone(),
    publisher: podcast
      .author
      .as_ref()
      .map(|author| author.name.clone())
      .unwrap_or_default(),
    image_url: cover(&podcast.thumbnails),
    ..ShowInfo::default()
  }
}

pub fn episode(track: &Track, show: &ShowInfo) -> EpisodeInfo {
  let uri = track.video_id.as_ref().map(|id| format!("{EPISODE}{id}"));
  EpisodeInfo {
    id: uri.clone(),
    is_playable: track.available && uri.is_some(),
    uri,
    name: track.title.clone(),
    show_name: show.name.clone(),
    image_url: cover(&track.thumbnails).or_else(|| show.image_url.clone()),
    duration_ms: track.duration.map_or(0, |time| time.as_millis() as u64),
    description: String::new(),
    release_date: String::new(),
    resume_point: None,
  }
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

/// The title that a playlist gets for `name`: the server accepts no angle bracket.
pub fn playlist_title(name: &str) -> String {
  name.replace('<', "\u{2039}").replace('>', "\u{203a}")
}

pub fn playlist_uri(id: &PlaylistId) -> String {
  format!("{PLAYLIST}{}", id.as_str())
}

/// The URI of a link that people share, or of a URI that names a real item.
pub fn uri_of(text: &str) -> Option<String> {
  let text = text.trim();
  if text.starts_with(super::SCHEME) {
    let track = video_id(text).map(|_| text.to_string());
    return track
      .or_else(|| show_id(text).map(|id| show_uri(&id)))
      .or_else(|| album_id(text).map(|id| album_uri(&id)))
      .or_else(|| artist_id(text).map(|id| artist_uri(&id)))
      .or_else(|| playlist_id(text).map(|id| playlist_uri(&id)));
  }
  // A watch link does not distinguish an episode from a song. A podcast
  // link does. Use the same host and id validation as the crate's parser.
  let path = text.split(['?', '#']).next()?.trim_end_matches('/');
  if let Some((base, id)) = path
    .rsplit_once("/browse/MPED")
    .or_else(|| path.rsplit_once("/podcast/"))
  {
    if id.len() == 11 {
      let link = Link::parse(&format!("{base}/watch?v={id}"))?;
      if matches!(link, Link::Track { video, .. } if video.as_str() == id) {
        return Some(format!("{EPISODE}{id}"));
      }
    }
  }
  match Link::parse(text)? {
    Link::Track { video, .. } => Some(track_uri(&video)),
    Link::Album(id) => Some(album_uri(&id)),
    Link::Artist(id) => Some(artist_uri(&id)),
    Link::Playlist(id) => Some(playlist_uri(&id)),
    Link::Podcast(id) => Some(show_uri(&id)),
    _ => None,
  }
}

/// A browse page. The text needs no escape in the address of a frontend route.
pub fn page_uri(target: &BrowseTarget) -> String {
  let mut uri = format!("{PAGE}{}", escaped(&target.browse_id));
  if let Some(params) = &target.params {
    uri.push('~');
    uri.push_str(&escaped(params));
  }
  uri
}

pub fn page_target(uri: &str) -> Option<BrowseTarget> {
  let page = uri.strip_prefix(PAGE)?;
  let (browse_id, params) = match page.split_once('~') {
    Some((browse_id, params)) => (browse_id, Some(unescaped(params)?)),
    None => (page, None),
  };
  Some(BrowseTarget {
    browse_id: unescaped(browse_id).filter(|id| !id.is_empty())?,
    params,
  })
}

/// Writes each other character as `.` and two hex digits.
fn escaped(text: &str) -> String {
  text
    .bytes()
    .map(|byte| match byte {
      b'_' | b'-' => char::from(byte).to_string(),
      _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
      _ => format!(".{byte:02X}"),
    })
    .collect()
}

fn unescaped(text: &str) -> Option<String> {
  let mut parts = text.split('.');
  let mut bytes = parts.next()?.as_bytes().to_vec();
  for part in parts {
    bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
    bytes.extend_from_slice(part.get(2..)?.as_bytes());
  }
  String::from_utf8(bytes).ok()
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
  track.video_id.as_ref().map(|_| row(track))
}

/// A queue lookup can omit the episode kind. Keep the requested identity,
/// matching by video id because a missing video leaves no row in the answer.
pub fn requested_track(tracks: &[Track], uri: &str) -> Option<TrackInfo> {
  let id = video_id(uri)?;
  let track = tracks.iter().find(|t| t.video_id.as_ref() == Some(&id))?;
  let mut info = row(track);
  info.id = Some(uri.to_string());
  info.uri = info.id.clone();
  Some(info)
}

/// The row of a playlist entry. A deleted or private one has no id and cannot play.
pub fn row(track: &Track) -> TrackInfo {
  let uri = track.video_id.as_ref().map(|id| match track.kind {
    TrackKind::Episode => format!("{EPISODE}{id}"),
    _ => track_uri(id),
  });
  let artist_refs = artist_refs(&track.artists);
  let album = track.album.as_ref();
  TrackInfo {
    id: uri.clone(),
    is_playable: track.available && uri.is_some(),
    uri,
    name: track.title.clone(),
    artists: artist_refs
      .iter()
      .map(|artist| artist.name.clone())
      .collect(),
    album: album.map(|album| album.title.clone()).unwrap_or_default(),
    duration_ms: track.duration.map_or(0, |time| time.as_millis() as u64),
    album_id: album.and_then(|album| album.id.as_ref()).map(album_uri),
    artist_refs,
    is_local: false,
    track_number: track.track_number.unwrap_or(0),
    explicit: track.explicit,
    image_url: cover(&track.thumbnails),
    release_date: None,
    generated_name: track
      .title
      .is_empty()
      .then_some(GeneratedTrackName::LocalUnknown),
  }
}

/// The songs of a list, without the entries that have no video.
pub fn tracks<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> Vec<TrackInfo> {
  tracks.into_iter().filter_map(track).collect()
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
        AlbumKind::Single => "single",
        AlbumKind::Ep => "ep",
        AlbumKind::Audiobook => "audiobook",
        _ => "album",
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

fn names(artists: &[model::ArtistRef]) -> Option<String> {
  let names: Vec<&str> = artists.iter().map(|artist| artist.name.as_str()).collect();
  (!names.is_empty()).then(|| names.join(", "))
}

/// A card that opens as a playlist: an album is its audio playlist, and a song
/// is the radio that starts with it. Artists and podcasts have none.
pub fn playlist_card(item: &Item) -> Option<DiscoverPlaylist> {
  let (id, name, description, thumbnails) = match item {
    Item::Playlist(list) => (
      list.id.clone(),
      &list.title,
      list
        .description
        .clone()
        .or_else(|| list.author.as_ref().map(|author| author.name.clone())),
      &list.thumbnails,
    ),
    Item::Album(album) => (
      album.playlist_id.clone()?,
      &album.title,
      names(&album.artists),
      &album.thumbnails,
    ),
    Item::Track(track) if track.available && track.kind != TrackKind::Episode => (
      WatchTarget::song_radio(track.video_id.as_ref()?).playlist_id?,
      &track.title,
      names(&track.artists),
      &track.thumbnails,
    ),
    _ => return None,
  };
  Some(DiscoverPlaylist {
    uri: playlist_uri(&id),
    name: name.clone(),
    description,
    image_url: cover(thumbnails),
  })
}

/// A card of a browse page. An album opens its own page there.
pub fn browse_item(item: &Item) -> Option<BrowseItem> {
  if let Item::Album(album) = item {
    return Some(BrowseItem {
      uri: album_uri(&album.id),
      name: album.title.clone(),
      subtitle: names(&album.artists),
      image_url: cover(&album.thumbnails),
    });
  }
  let card = playlist_card(item)?;
  Some(BrowseItem {
    uri: card.uri,
    name: card.name,
    subtitle: card.description,
    image_url: card.image_url,
  })
}

/// `#rrggbb` from `0xAARRGGBB`.
pub fn color(argb: u32) -> String {
  format!("#{:06x}", argb & 0x00ff_ffff)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_page_uri_gives_its_target_back_and_needs_no_escape() {
    for target in [
      BrowseTarget {
        browse_id: "FEmusic_charts".to_string(),
        params: None,
      },
      BrowseTarget {
        browse_id: "FEmusic_moods_and_genres_category".to_string(),
        params: Some("ggMPOg1uX/1JO.x~%3D%3D".to_string()),
      },
    ] {
      let uri = page_uri(&target);
      let id = uri.strip_prefix("ytmusic:page:").unwrap();
      assert!(
        id.bytes()
          .all(|b| b.is_ascii_alphanumeric() || b"_-.~".contains(&b)),
        "{id}"
      );
      assert_eq!(page_target(&uri), Some(target));
    }
    for broken in ["ytmusic:page:", "ytmusic:page:a.Z", "spotify:page:a"] {
      assert_eq!(page_target(broken), None, "{broken}");
    }
  }

  #[test]
  fn a_shared_address_gives_the_uri_of_its_item() {
    for (text, uri) in [
      (
        " https://music.youtube.com/watch?v=video-00001&list=RDAMVMvideo-00001 ",
        "ytmusic:track:video-00001",
      ),
      (
        "https://www.youtube.com/watch?v=video-00001",
        "ytmusic:track:video-00001",
      ),
      ("https://youtu.be/video-00001", "ytmusic:track:video-00001"),
      (
        "https://music.youtube.com/playlist?list=PLlist",
        "ytmusic:playlist:PLlist",
      ),
      (
        "https://music.youtube.com/browse/MPREb_a",
        "ytmusic:album:MPREb_a",
      ),
      (
        "https://music.youtube.com/channel/UCa",
        "ytmusic:artist:UCa",
      ),
      ("ytmusic:album:MPREb_a", "ytmusic:album:MPREb_a"),
      (
        "https://music.youtube.com/browse/MPSPPLtalk",
        "ytmusic:show:PLtalk",
      ),
      ("ytmusic:show:PLtalk", "ytmusic:show:PLtalk"),
      ("ytmusic:episode:episode0001", "ytmusic:episode:episode0001"),
      (
        "https://music.youtube.com/podcast/episode0001?si=x",
        "ytmusic:episode:episode0001",
      ),
      (
        "music.youtube.com/browse/MPEDepisode0001",
        "ytmusic:episode:episode0001",
      ),
    ] {
      assert_eq!(uri_of(text).as_deref(), Some(uri), "{text}");
    }
    for text in [
      "daft punk",
      "youtube",
      "ytmusic:album:x",
      "spotify:track:a",
      "https://music.youtube.com.example.org/podcast/episode0001",
      "https://evil@music.youtube.com/browse/MPEDepisode0001",
    ] {
      assert_eq!(uri_of(text), None, "{text}");
    }
  }

  #[test]
  fn a_song_card_opens_the_radio_that_starts_with_it() {
    let mut song = Track::default();
    song.video_id = Some(VideoId::new("video-00001").unwrap());
    song.title = "Song".to_string();
    song.artists = ["One", "Two"]
      .map(|name| model::ArtistRef {
        name: name.to_string(),
        id: None,
      })
      .to_vec();
    song.available = true;
    let card = playlist_card(&Item::Track(song.clone())).unwrap();
    assert_eq!(card.uri, "ytmusic:playlist:RDAMVMvideo-00001");
    assert_eq!(card.description.as_deref(), Some("One, Two"));

    song.kind = TrackKind::Episode;
    assert_eq!(playlist_card(&Item::Track(song)), None);
  }

  #[test]
  fn a_track_keeps_its_ids_as_uris() {
    let mut song = Track::default();
    song.video_id = Some(VideoId::new("dQw4w9WgXcQ").unwrap());
    song.title = "Song".to_string();
    song.artists = vec![model::ArtistRef {
      name: "Band".to_string(),
      id: Some(ytmusic::ChannelId::new("UCabc").unwrap()),
    }];
    song.album = Some(model::AlbumRef {
      title: "Record".to_string(),
      id: Some(ytmusic::AlbumId::new("MPREb_abc").unwrap()),
    });
    song.duration = Some(std::time::Duration::from_secs(61));
    song.available = true;
    let info = track(&song).unwrap();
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

  #[test]
  fn a_row_with_no_title_is_not_blank() {
    let row = row(&Track::default());
    assert_eq!(row.display_name(&crate::core::i18n::EN), "Unknown Track");
  }
}
