//! The songs of a playlist, an album or an artist, for the player.

use anyhow::Result;
use ytmusic::model::{Continuation, Item, Page, Track};
use ytmusic::{AlbumId, ArtistSection, ChannelId, PlaylistId, WatchTarget, YtMusic};

use super::map;
use crate::core::plugin_api::TrackInfo;

/// A mix has no end: the radio at the end of the queue goes on after these pages.
const MIX_PAGES: u8 = 3;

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
  Mix(PlaylistId),
  MixPage(Continuation, u8),
  Album(AlbumId),
  Artist(ChannelId),
}

/// Whether `uri` names a list and not one song.
pub fn is_list(uri: &str) -> bool {
  first_page(uri).is_some()
}

fn first_page(uri: &str) -> Option<Next> {
  let playlist = |id: PlaylistId| {
    if id.is_generated() {
      Next::Mix(id)
    } else {
      Next::Playlist(id)
    }
  };
  map::playlist_id(uri)
    .map(playlist)
    .or_else(|| map::album_id(uri).map(Next::Album))
    .or_else(|| map::artist_id(uri).map(Next::Artist))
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
    let mix = |page: Page<Track>, left: u8| {
      let next = page.next.filter(|_| left > 0);
      (page.items, next.map(|next| Next::MixPage(next, left - 1)))
    };
    Ok(match next {
      Next::Playlist(id) => playlist(self.client.playlist(&id).await?.tracks),
      Next::PlaylistPage(token) => playlist(self.client.playlist_next(&token).await?),
      Next::Mix(id) => {
        let target = WatchTarget {
          playlist_id: Some(id),
          ..WatchTarget::default()
        };
        mix(self.client.watch(&target).await?.tracks, MIX_PAGES - 1)
      }
      Next::MixPage(token, left) => mix(self.client.watch_next(&token).await?, left),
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
  use super::super::testing::{next_watch_page, watch_page, Mock};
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
  async fn a_mix_ends_after_some_pages() {
    let mock = Mock::guest(|_, body| {
      Ok(match body["continuation"].as_str() {
        None => watch_page(&["a", "b"], Some("more")),
        Some(_) => next_watch_page(&["c"], Some("more")),
      })
    })
    .await;
    let mut songs = Songs::of(mock.service.client(), "ytmusic:playlist:RDa").unwrap();
    let mut names = Vec::new();
    while let Some(page) = songs.next_page().await.unwrap() {
      names.extend(page.into_iter().flatten().map(|track| track.name));
    }
    assert_eq!(names, ["a", "b", "c", "c"]);
  }

  #[tokio::test]
  async fn a_row_that_cannot_play_keeps_its_position_and_a_failed_page_is_asked_again() {
    let failed = std::sync::atomic::AtomicBool::new(false);
    let mock = Mock::guest(move |_, body| match body["continuation"].as_str() {
      None => {
        let mut page = watch_page(&["a", "b"], Some("more"));
        let list = page
          .pointer_mut("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs/0/tabRenderer/content/musicQueueRenderer/content/playlistPanelRenderer/contents/0/playlistPanelVideoRenderer")
          .unwrap();
        list["unplayableText"] = serde_json::json!({ "runs": [{ "text": "gone" }] });
        Ok(page)
      }
      Some(_) if !failed.swap(true, std::sync::atomic::Ordering::Relaxed) => Err(400),
      Some(_) => Ok(next_watch_page(&["c"], None)),
    })
    .await;
    let mut songs = Songs::of(mock.service.client(), "ytmusic:playlist:RDa").unwrap();
    let first = songs.next_page().await.unwrap().unwrap();
    assert!(first[0].is_none() && first[1].is_some());
    assert!(songs.next_page().await.is_err());
    assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 1);
    assert!(songs.next_page().await.unwrap().is_none());
  }
}
