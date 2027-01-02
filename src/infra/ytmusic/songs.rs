//! The songs of a playlist, an album or an artist, for the player.

use std::sync::Arc;

use anyhow::Result;
use ytmusic::model::{Continuation, Page, Track};
use ytmusic::{AlbumId, ChannelId, Error, PlaylistId, YtMusic};

use super::catalog::{top_song_cards, top_songs_list};
use super::pages::{PageTokens, Playlist};
use super::{map, podcasts, radio, Service};
use crate::core::plugin_api::TrackInfo;

/// Reads the songs of a list page by page.
pub struct Songs {
  uri: String,
  client: YtMusic,
  next: Option<Next>,
  seen: PageTokens,
}

#[derive(Clone)]
enum Next {
  Playlist(Arc<Playlist>, Option<Continuation>),
  Show(PlaylistId),
  Episodes(Continuation),
  Album(AlbumId),
  Artist(ChannelId),
}

/// Whether `uri` names a list and not one song.
pub fn is_list(uri: &str) -> bool {
  first_page(uri, None).is_some()
}

fn first_page(uri: &str, service: Option<&Service>) -> Option<Next> {
  map::playlist_id(uri)
    .map(|id| {
      let list = match service {
        Some(service) => service.playlist(&id),
        None => Playlist::new(id),
      };
      Next::Playlist(list, None)
    })
    .or_else(|| map::show_id(uri).map(Next::Show))
    .or_else(|| map::album_id(uri).map(Next::Album))
    .or_else(|| map::artist_id(uri).map(Next::Artist))
}

/// The first tracks of a playlist, and its length when the server tells it. A
/// mix has no end, so it is only this page: the radio of the player follows it.
pub async fn playlist_tracks(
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

/// Visit the rows of a playlist as the server has them now, until `visit` gives true.
pub async fn walk(
  client: &YtMusic,
  id: &PlaylistId,
  mut visit: impl FnMut(usize, &Track) -> bool,
) -> ytmusic::Result<()> {
  let mut page = playlist_tracks(client, id).await?.0;
  let mut tokens = PageTokens::default();
  let mut position = 0;
  loop {
    for row in &page.items {
      if visit(position, row) {
        return Ok(());
      }
      position += 1;
    }
    let Some(next) = page.next else {
      return Ok(());
    };
    tokens.visit(&next)?;
    page = client.playlist_next(&next).await?;
  }
}

/// Visit the playlists of the library, until `visit` gives true.
pub async fn walk_playlists(
  client: &YtMusic,
  mut visit: impl FnMut(&ytmusic::model::Playlist) -> bool,
) -> ytmusic::Result<()> {
  let mut page = client.library_playlists().await?;
  let mut tokens = PageTokens::default();
  while !page.items.iter().any(&mut visit) {
    let Some(next) = page.next else {
      return Ok(());
    };
    tokens.visit(&next)?;
    page = client.library_playlists_next(&next).await?;
  }
  Ok(())
}

impl Songs {
  /// `None` when `uri` names no list.
  pub fn of(client: &YtMusic, uri: &str) -> Option<Self> {
    Some(Self {
      uri: uri.to_string(),
      seen: PageTokens::default(),
      client: client.clone(),
      next: Some(first_page(uri, None)?),
    })
  }

  /// Use the same playlist pages that the table is fetching or has already shown.
  pub fn for_playback(service: &Service, uri: &str) -> Option<Self> {
    Some(Self {
      uri: uri.to_string(),
      seen: PageTokens::default(),
      client: service.client().clone(),
      next: Some(first_page(uri, Some(service))?),
    })
  }

  /// Only space out new requests. A cached page or the end can land immediately.
  pub fn needs_request(&self) -> bool {
    match &self.next {
      None => false,
      Some(Next::Playlist(list, token)) => !list.requested(token),
      Some(_) => true,
    }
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
    self.next = after.filter(|next| match next {
      Next::Playlist(_, Some(token)) | Next::Episodes(token) => self.seen.is_new(token),
      _ => true,
    });
    let row = |track: &Track| map::track(track).filter(|track| track.is_playable);
    Ok(Some(rows.iter().map(row).collect()))
  }

  async fn read(&self, next: Next) -> ytmusic::Result<(Vec<Track>, Option<Next>)> {
    let playlist = |list, page: Page<Track>| {
      (
        page.items,
        page.next.map(|token| Next::Playlist(list, Some(token))),
      )
    };
    let episodes = |page: Page<Track>| (page.items, page.next.map(Next::Episodes));
    Ok(match next {
      Next::Show(id) => episodes(podcasts::first_page(&self.client, &id).await?.1),
      Next::Episodes(token) => episodes(podcasts::next_page(&self.client, &token).await?),
      Next::Playlist(list, token) => {
        let (page, _) = list.read(&self.client, token).await?;
        playlist(list, page)
      }
      Next::Album(id) => (self.client.album(&id).await?.tracks, None),
      Next::Artist(id) => {
        let page = self.client.artist(&id).await?;
        if let Some(id) = top_songs_list(&page) {
          let all = self.client.playlist(&id).await?.tracks;
          if !all.items.is_empty() {
            return Ok(playlist(Playlist::new(id), all));
          }
        }
        (top_song_cards(&page), None)
      }
    })
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::super::test_answers::{artist_of_sections, song_row};
  use super::super::testing::{next_playlist_page, playlist_page, watch_page, Mock};
  use super::*;

  #[test]
  fn a_playlist_an_album_an_artist_and_a_show_are_lists() {
    assert!(is_list("ytmusic:playlist:PLa"));
    assert!(is_list("ytmusic:album:MPREb_a"));
    assert!(is_list("ytmusic:artist:UCa"));
    assert!(is_list("ytmusic:show:PLtalk"));
    assert!(!is_list("ytmusic:episode:a"));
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
  async fn an_artist_with_an_empty_song_list_plays_the_songs_of_the_page() {
    let mock = Mock::guest(|_, body| match body["browseId"].as_str() {
      Some("UCa") => {
        let shelf = json!({ "musicShelfRenderer": {
          "contents": [song_row("a", "INDIFFERENT")],
          "bottomEndpoint": { "browseEndpoint": { "browseId": "VLPLsongs" } }
        } });
        Ok(artist_of_sections("Ann", false, json!([shelf])))
      }
      _ => Ok(playlist_page(&[], None)),
    })
    .await;
    let mut songs = Songs::of(mock.service.client(), "ytmusic:artist:UCa").unwrap();
    assert_eq!(songs.next_page().await.unwrap().unwrap().len(), 1);
    assert!(songs.next_page().await.unwrap().is_none());
    assert_eq!(mock.requests().len(), 2);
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
