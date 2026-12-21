//! The songs of a playlist, an album or an artist, for the player.

use anyhow::Result;
use ytmusic::model::{Continuation, Item, Page, Track};
use ytmusic::{AlbumId, ArtistSection, ChannelId, Error, PlaylistId, YtMusic};

use super::{map, radio};
use crate::core::plugin_api::TrackInfo;

/// Reads the songs of a list page by page.
pub struct Songs {
  uri: String,
  client: YtMusic,
  next: Option<Next>,
}

#[derive(Clone)]
enum Next {
  Playlist(PlaylistId),
  PlaylistPage(Continuation),
  Album(AlbumId),
  Artist(ChannelId),
}

/// Whether `uri` names a list and not one song.
pub fn is_list(uri: &str) -> bool {
  first_page(uri).is_some()
}

fn first_page(uri: &str) -> Option<Next> {
  map::playlist_id(uri)
    .map(Next::Playlist)
    .or_else(|| map::album_id(uri).map(Next::Album))
    .or_else(|| map::artist_id(uri).map(Next::Artist))
}

/// The first tracks of a playlist, and its length when the server tells it. A
/// mix has no end, so it is only this page: the radio of the player follows it.
pub(super) async fn playlist_tracks(
  client: &YtMusic,
  id: &PlaylistId,
) -> ytmusic::Result<(Page<Track>, Option<u32>)> {
  let page = client.playlist(id).await;
  if !id.is_generated() {
    return page.map(|page| (page.tracks, page.playlist.track_count));
  }
  let mut tracks = match page {
    Err(Error::NotFound) => client.watch(&radio::mix(id.clone())).await?.tracks,
    page => page?.tracks,
  };
  tracks.next = None;
  Ok((tracks, None))
}

impl Songs {
  /// `None` when `uri` names no list.
  pub fn of(client: &YtMusic, uri: &str) -> Option<Self> {
    Some(Self {
      uri: uri.to_string(),
      client: client.clone(),
      next: Some(first_page(uri)?),
    })
  }

  pub fn uri(&self) -> &str {
    &self.uri
  }

  /// The next rows, and `None` after the last ones. A row that cannot play is
  /// `None`, so each row keeps its position. A failed page can be asked again.
  pub async fn next_page(&mut self) -> Result<Option<Vec<Option<TrackInfo>>>> {
    let Some(next) = self.next.clone() else {
      return Ok(None);
    };
    let (rows, after) = self.read(next).await?;
    self.next = after;
    let row = |track: &Track| map::track(track).filter(|track| track.is_playable);
    Ok(Some(rows.iter().map(row).collect()))
  }

  async fn read(&self, next: Next) -> ytmusic::Result<(Vec<Track>, Option<Next>)> {
    let playlist = |page: Page<Track>| (page.items, page.next.map(Next::PlaylistPage));
    Ok(match next {
      Next::Playlist(id) => playlist(playlist_tracks(&self.client, &id).await?.0),
      Next::PlaylistPage(token) => playlist(self.client.playlist_next(&token).await?),
      Next::Album(id) => (self.client.album(&id).await?.tracks, None),
      Next::Artist(id) => {
        let page = self.client.artist(&id).await?;
        let Some(shelf) = page.shelf(ArtistSection::TopSongs) else {
          return Ok((Vec::new(), None));
        };
        let all = shelf
          .more
          .as_ref()
          .and_then(|more| PlaylistId::new(more.browse_id.as_str()).ok());
        match all {
          Some(id) => playlist(self.client.playlist(&id).await?.tracks),
          None => (shelf.items.iter().filter_map(song).cloned().collect(), None),
        }
      }
    })
  }
}

fn song(item: &Item) -> Option<&Track> {
  match item {
    Item::Track(track) => Some(track),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::{next_playlist_page, playlist_page, watch_page, Mock};
  use super::*;

  #[test]
  fn only_a_playlist_an_album_and_an_artist_are_lists() {
    assert!(is_list("ytmusic:playlist:PLa"));
    assert!(is_list("ytmusic:album:MPREb_a"));
    assert!(is_list("ytmusic:artist:UCa"));
    assert!(!is_list("ytmusic:track:a"));
    assert!(!is_list("spotify:playlist:a"));
  }

  #[tokio::test]
  async fn a_mix_is_its_first_page() {
    for has_page in [true, false] {
      let mock = Mock::guest(move |endpoint, _| match endpoint {
        "browse" if has_page => Ok(playlist_page(&["a", "b"], Some("more"))),
        "browse" => Err(404),
        _ => Ok(watch_page(&["a", "b"], Some("more"))),
      })
      .await;
      let mut songs = Songs::of(mock.service.client(), "ytmusic:playlist:RDa").unwrap();
      assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 2);
      assert!(songs.next_page().await.unwrap().is_none());
    }
  }

  #[tokio::test]
  async fn a_row_that_cannot_play_keeps_its_position_and_a_failed_page_is_asked_again() {
    let failed = std::sync::atomic::AtomicBool::new(false);
    let mock = Mock::guest(move |_, body| match body["continuation"].as_str() {
      None => {
        let mut page = playlist_page(&["a", "b"], Some("more"));
        let row = page
          .pointer_mut("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents/0/musicPlaylistShelfRenderer/contents/0/musicResponsiveListItemRenderer")
          .unwrap();
        row["musicItemRendererDisplayPolicy"] =
          "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT".into();
        Ok(page)
      }
      Some(_) if !failed.swap(true, std::sync::atomic::Ordering::Relaxed) => Err(400),
      Some(_) => Ok(next_playlist_page(&["c"], None)),
    })
    .await;
    let mut songs = Songs::of(mock.service.client(), "ytmusic:playlist:PLa").unwrap();
    let first = songs.next_page().await.unwrap().unwrap();
    assert!(first[0].is_none() && first[1].is_some());
    assert!(songs.next_page().await.is_err());
    assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 1);
    assert!(songs.next_page().await.unwrap().is_none());
  }
}
