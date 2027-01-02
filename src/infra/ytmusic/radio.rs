//! The radio of a song, an artist, a playlist or an album.

use anyhow::{Context, Result};
use ytmusic::{PlaylistId, WatchTarget, YtMusic};

use super::catalog::Open;
use super::map;
use super::service::{note_likes, Request};
use crate::core::app::{ActiveBlock, RouteId, TrackTableContext};
use crate::core::plugin_api::TrackInfo;

/// Show the radio of `seed` in the track table, and play it from `first` when the user asked for that.
pub async fn open(request: &Request, seed: Option<&str>, first: Option<TrackInfo>) -> Result<()> {
  let seed = seed.context("no song for the radio")?;
  let open = Open::start(request, seed).await;
  let epoch = request.liked_epoch().await;
  let result = async {
    let target = target(request.client(), seed).await?;
    anyhow::Ok(request.client().watch(&target).await?.tracks.items)
  };
  let result = result.await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if !app.radio_is_wanted(seed) || !open.is_on_source(&app) {
    return Ok(());
  }
  let songs = result?;
  note_likes(&mut app, &songs, epoch);
  let mut tracks = map::tracks(&songs);
  if let Some(first) = first {
    tracks.retain(|track| track.uri != first.uri);
    tracks.insert(0, first);
  }
  let uris = tracks
    .iter()
    .filter_map(|track| track.uri.clone())
    .collect();
  app.set_track_table(tracks, TrackTableContext::RecommendedTracks);
  let is_track = map::song_id(seed).is_some();
  app.set_radio_seed_id(is_track.then(|| seed.to_string()));
  open.show(&mut app, RouteId::Recommendations, ActiveBlock::TrackTable);
  if app.radio_plays() {
    app.start_playback_uris(uris, Some(0));
  }
  Ok(())
}

async fn target(client: &YtMusic, seed: &str) -> Result<WatchTarget> {
  if let Some(id) = map::song_id(seed) {
    return Ok(WatchTarget::song_radio(&id));
  }
  if let Some(id) = map::artist_id(seed) {
    let page = client.artist(&id).await?;
    return page
      .radio
      .or(page.shuffle)
      .context("this artist has no radio");
  }
  let list = match map::playlist_id(seed) {
    // A mix is a radio already.
    Some(list) if list.is_generated() => return Ok(mix(list)),
    Some(list) => list,
    None => {
      let id = map::album_id(seed).context("no radio for this item")?;
      let album = client.album(&id).await?.album;
      album.playlist_id.context("this album has no radio")?
    }
  };
  Ok(WatchTarget::playlist_radio(&list))
}

/// What plays the mix `list`.
pub(super) fn mix(list: PlaylistId) -> WatchTarget {
  WatchTarget {
    playlist_id: Some(list),
    ..WatchTarget::default()
  }
}

/// The songs that the radio of the song `after` plays next.
pub async fn more(client: &YtMusic, after: &str) -> Result<Vec<TrackInfo>> {
  let id = map::song_id(after).context("not a YouTube Music track")?;
  let queue = client.watch(&WatchTarget::song_radio(&id)).await?;
  // The radio starts with the song itself.
  let mut next = map::tracks(queue.tracks.items.get(1..).unwrap_or_default());
  next.retain(|track| track.is_playable && track.uri.as_deref() != Some(after));
  Ok(next)
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::super::test_answers::artist_of_sections;
  use super::super::testing::{watch_page, Mock};
  use super::*;
  use crate::core::action::Action;
  use crate::infra::network::IoEvent;

  /// The uris and the offset of each start of playback.
  fn starts(mock: &Mock) -> Vec<(Vec<String>, Option<usize>)> {
    mock
      .events
      .try_iter()
      .filter_map(|event| match event {
        IoEvent::StartPlayback(None, Some(uris), offset) => Some((uris, offset)),
        _ => None,
      })
      .collect()
  }

  #[tokio::test]
  async fn a_song_radio_shows_its_rows_and_plays_from_the_seed() {
    let mock = Mock::guest(|_, _| Ok(watch_page(&["song-1", "song-2"], None))).await;
    let seed = crate::core::test_helpers::queued_track("ytmusic:track:song-1", "Seed");
    let first = Some(seed.clone());
    mock.app.lock().await.load_recommendations_for_track(seed);
    open(&mock.request(), Some("ytmusic:track:song-1"), first)
      .await
      .unwrap();

    let app = mock.app.lock().await;
    let names: Vec<_> = app
      .track_table
      .tracks
      .iter()
      .map(|track| track.name.as_str())
      .collect();
    assert_eq!(names, ["Seed", "song-2"]);
    assert!(app.track_table.context == Some(TrackTableContext::RecommendedTracks));
    assert_eq!(app.get_current_route().id, RouteId::Recommendations);
    let uris = ["ytmusic:track:song-1", "ytmusic:track:song-2"].map(str::to_string);
    assert_eq!(starts(&mock), [(uris.to_vec(), Some(0))]);
    assert_eq!(mock.requests()[0].1["playlistId"], "RDAMVMsong-1");
  }

  #[tokio::test]
  async fn a_radio_does_not_replace_a_list_that_opened_after_it() {
    let mock = Mock::guest(|_, _| Ok(watch_page(&["song-1"], None))).await;
    let mut app = mock.app.lock().await;
    app.load_recommendations_for_track_id("ytmusic:track:song-1".to_string(), String::new(), true);
    app.set_track_table(Vec::new(), TrackTableContext::SavedTracks);
    drop(app);
    open(&mock.request(), Some("ytmusic:track:song-1"), None)
      .await
      .unwrap();
    assert!(mock.app.lock().await.track_table.tracks.is_empty());
    assert!(starts(&mock).is_empty());
  }

  #[tokio::test]
  async fn a_radio_does_not_land_after_a_source_switch() {
    let mock = Mock::with_app(|app, _, _| {
      app.set_active_source(crate::core::source::Source::Local);
      Ok(watch_page(&["song-1"], None))
    })
    .await;
    let id = "ytmusic:track:song-1";
    let mut app = mock.app.lock().await;
    app.load_recommendations_for_track_id(id.to_string(), String::new(), true);
    drop(app);
    open(&mock.request(), Some(id), None).await.unwrap();
    assert!(mock.app.lock().await.track_table.tracks.is_empty());
    assert!(starts(&mock).is_empty());
  }

  #[tokio::test]
  async fn a_radio_that_a_frontend_shows_again_leaves_the_playback_alone() {
    let mock = Mock::guest(|_, _| Ok(watch_page(&["song-1"], None))).await;
    let id = "ytmusic:track:song-1".to_string();
    mock.app.lock().await.apply(Action::RecommendFromTrackId {
      id: id.clone(),
      name: String::new(),
      play: false,
    });
    open(&mock.request(), Some(&id), None).await.unwrap();
    assert_eq!(mock.app.lock().await.track_table.tracks.len(), 1);
    assert!(starts(&mock).is_empty());
  }

  #[tokio::test]
  async fn a_radio_that_a_later_radio_replaced_does_not_play() {
    let mock = Mock::guest(|_, body| {
      let ids = match body["videoId"].as_str() {
        Some("slow") => &["slow", "old"],
        _ => &["last", "new"],
      };
      Ok(watch_page(ids, None))
    })
    .await;
    let seeds = ["ytmusic:track:slow", "ytmusic:track:last"];
    for seed in seeds {
      let mut app = mock.app.lock().await;
      app.load_recommendations_for_track_id(seed.to_string(), String::new(), true);
    }
    for seed in seeds {
      open(&mock.request(), Some(seed), None).await.unwrap();
    }

    let uris = ["ytmusic:track:last", "ytmusic:track:new"].map(str::to_string);
    let app = mock.app.lock().await;
    let rows: Vec<_> = app
      .track_table
      .tracks
      .iter()
      .map(|track| &track.name)
      .collect();
    assert_eq!(rows, ["last", "new"]);
    assert_eq!(starts(&mock), [(uris.to_vec(), Some(0))]);
  }

  #[tokio::test]
  async fn each_kind_of_seed_starts_its_own_radio() {
    for (seed, list) in [
      ("ytmusic:artist:UCband", "RDEMartist"),
      ("ytmusic:playlist:PLa", "RDAMPLPLa"),
      ("ytmusic:playlist:RDTMAK5uy_a", "RDTMAK5uy_a"),
    ] {
      let mock = Mock::signed_in(|endpoint, _| match endpoint {
        "next" => Ok(watch_page(&["song-1"], None)),
        _ => Ok(artist_of_sections("Band", false, json!([]))),
      })
      .await;
      let mut app = mock.app.lock().await;
      app.load_recommendations_for_artist(seed.to_string(), String::new());
      drop(app);
      open(&mock.request(), Some(seed), None).await.unwrap();
      let last = mock.requests().pop().unwrap();
      assert_eq!(last.1["playlistId"], list);
      assert_eq!(starts(&mock).len(), 1);
    }
  }

  #[tokio::test]
  async fn the_radio_after_a_song_does_not_play_it_again() {
    let mock =
      Mock::guest(|_, _| Ok(watch_page(&["song-1", "song-2", "song-1", "song-3"], None))).await;
    let next = more(mock.request().client(), "ytmusic:track:song-1")
      .await
      .unwrap();
    let uris: Vec<_> = next.iter().filter_map(|track| track.uri.clone()).collect();
    assert_eq!(uris, ["ytmusic:track:song-2", "ytmusic:track:song-3"]);
  }
}
