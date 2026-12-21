//! The lyrics of a song.

use std::sync::Arc;

use tokio::sync::Mutex;
use ytmusic::Lyrics;

use super::{map, service};
use crate::core::app::App;

/// `None` when YouTube Music has none, so another service can answer.
pub async fn lyrics(app: &Arc<Mutex<App>>, uri: &str) -> Option<Lyrics> {
  let id = map::video_id(uri)?;
  let service = service(app).await?;
  let result = service.client().lyrics(&id).await;
  result
    .inspect_err(|e| log::debug!("[ytmusic] no lyrics: {e}"))
    .ok()?
}

#[cfg(test)]
mod tests {
  use serde_json::{json, Value};

  use super::super::catalog::pages::browse_link;
  use super::super::testing::{Answer, Mock};
  use super::*;
  use crate::infra::network::utils::UtilsNetwork;
  use crate::infra::network::Network;

  fn answer(endpoint: &str, lyrics: Value) -> Answer {
    if endpoint == "browse" {
      return Ok(lyrics);
    }
    let tab = json!({ "tabRenderer": { "endpoint": browse_link("TRACK_LYRICS", "MPLYt_a") } });
    let queue = json!({ "tabRenderer": { "content": { "musicQueueRenderer": { "content": {
      "playlistPanelRenderer": { "contents": [] }
    } } } } });
    Ok(
      json!({ "contents": { "singleColumnMusicWatchNextResultsRenderer": { "tabbedRenderer": {
      "watchNextTabbedResultsRenderer": { "tabs": [queue, tab] }
    } } } }),
    )
  }

  /// The lines and whether they have times, as the lyrics view gets them.
  async fn shown(lyrics: Value) -> (Vec<(u128, String)>, bool) {
    let mock = Mock::guest(move |endpoint, _| answer(endpoint, lyrics.clone())).await;
    mock.app.lock().await.desired_lyrics_identity = Some(("Song".into(), "Band".into()));
    Network::new(None, &mock.app)
      .get_lyrics(
        "Song".to_string(),
        vec!["Band".to_string()],
        10.0,
        Some("ytmusic:track:song-1".to_string()),
      )
      .await;
    let app = mock.app.lock().await;
    (
      app.lyrics().unwrap_or_default().to_vec(),
      app.lyrics_synced(),
    )
  }

  #[tokio::test]
  async fn lyrics_with_times_keep_them_and_plain_lyrics_show_as_text() {
    let line = |start: &str, text: &str| json!({ "lyricLine": text, "cueRange": { "startTimeMilliseconds": start } });
    let timed = json!({ "contents": { "elementRenderer": { "newElement": { "type": {
      "componentType": { "model": { "timedLyricsModel": { "lyricsData": {
        "timedLyricsData": [line("1500", "One"), line("2500", "Two")]
      } } } }
    } } } } });
    let lines = |times: [u128; 2]| {
      let texts = ["One", "Two"].map(str::to_string);
      times.into_iter().zip(texts).collect::<Vec<_>>()
    };
    assert_eq!(shown(timed).await, (lines([1500, 2500]), true));

    let plain = json!({ "contents": { "sectionListRenderer": { "contents": [
      { "musicDescriptionShelfRenderer": { "description": { "runs": [{ "text": "One\r\nTwo" }] } } }
    ] } } });
    assert_eq!(shown(plain).await, (lines([0, 5000]), false));
  }

  #[tokio::test]
  async fn a_song_without_lyrics_leaves_the_answer_to_another_service() {
    let none = json!({ "contents": { "messageRenderer": {} } });
    let mock = Mock::guest(move |endpoint, _| answer(endpoint, none.clone())).await;
    assert_eq!(lyrics(&mock.app, "ytmusic:track:song-1").await, None);
  }
}
