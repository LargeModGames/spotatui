//! Adds the plays of the app to the listening history of the account.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use super::service::Request;
use super::{account, video_id};
use crate::core::app::App;

fn enabled(app: &App) -> bool {
  app.youtube_music_account().signed_in && app.user_config.behavior.ytmusic_history
}

/// Capture the account when a listen starts. A guest signing in or a user
/// switching channels halfway through a song must not inherit that listen.
pub fn recipient(app: &Arc<Mutex<App>>, guard: &App, uri: Option<&str>) -> Option<Request> {
  if enabled(guard) && uri?.starts_with("ytmusic:track:") {
    return Some(Request::new(app, &guard.youtube_music()?));
  }
  None
}

/// Send once. A failed response can still mean the server recorded the play.
pub async fn report_play(request: Request, uri: String, listened: Duration) {
  let Some(id) = video_id(&uri) else {
    return;
  };
  let result = {
    let _turn = request.service.turn().await;
    if !request.is_current() || !enabled(&*request.app.lock().await) {
      return;
    }
    request.client().report_play(&id, listened).await
  };
  if let Err(e) = result {
    log::warn!("[ytmusic] a play is not in the history: {e}");
    if e.needs_sign_in() {
      account::check_session(&request).await;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::{account_menu, Mock};
  use super::*;
  use serde_json::json;

  const SONG: &str = "ytmusic:track:video-00001";

  async fn start(mock: &Mock, uri: &str) -> Option<Request> {
    recipient(&mock.app, &*mock.app.lock().await, Some(uri))
  }

  // The crate sends a report only to a YouTube host, so the mock gives no address.
  async fn mock() -> Mock {
    Mock::signed_in(|endpoint, _| match endpoint {
      "player" => Ok(json!({})),
      _ => Ok(account_menu("Ann")),
    })
    .await
  }

  #[tokio::test]
  async fn a_play_is_sent_one_time_also_when_it_fails() {
    let mock = mock().await;
    let request = start(&mock, SONG).await.unwrap();
    report_play(request, SONG.into(), Duration::from_secs(90)).await;

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "player");
    assert_eq!(requests[0].1["videoId"], "video-00001");
    assert_eq!(mock.app.lock().await.status_message(), None);
  }

  #[tokio::test]
  async fn a_play_is_not_sent_against_the_setting_or_for_another_source() {
    let mock = mock().await;
    assert!(start(&mock, "spotify:track:abc").await.is_none());
    let request = start(&mock, SONG).await.unwrap();
    mock.app.lock().await.user_config.behavior.ytmusic_history = false;
    assert!(start(&mock, SONG).await.is_none());
    report_play(request, SONG.into(), Duration::from_secs(90)).await;
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_queued_play_cannot_land_in_a_different_channel() {
    let mock = mock().await;
    let request = start(&mock, SONG).await.unwrap();
    mock.service.new_account();
    report_play(request, SONG.into(), Duration::from_secs(90)).await;
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_guest_sends_no_play() {
    let mock = Mock::guest(|_, _| Ok(json!({}))).await;
    assert!(start(&mock, SONG).await.is_none());
    assert!(mock.requests().is_empty());
  }
}
