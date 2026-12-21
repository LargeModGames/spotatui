//! Adds the plays of the app to the listening history of the account.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use super::service::Request;
use super::{account, video_id};
use crate::core::app::App;

/// Sends one finished play in the background, one time: after an error the
/// server can still have the play. Other URIs, a guest and a user who turned
/// the setting off send nothing.
pub fn report_play(app: &Arc<Mutex<App>>, uri: &str, listened: Duration) {
  let Some(id) = video_id(uri) else {
    return;
  };
  let app = Arc::clone(app);
  tokio::spawn(async move {
    let service = {
      let app = app.lock().await;
      let wanted =
        app.youtube_music_account().signed_in && app.user_config.behavior.ytmusic_history;
      app.youtube_music().filter(|_| wanted)
    };
    let Some(service) = service else {
      return;
    };
    let request = Request::new(&app, &service);
    if let Err(e) = request.client().report_play(&id, listened).await {
      log::warn!("[ytmusic] a play is not in the history: {e}");
      if e.needs_sign_in() {
        account::check_session(&request).await;
      }
    }
  });
}

#[cfg(test)]
mod tests {
  use super::super::testing::{account_menu, Mock};
  use super::*;
  use serde_json::json;

  const SONG: &str = "ytmusic:track:video-00001";

  async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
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
    report_play(&mock.app, SONG, Duration::from_secs(90));
    settle().await;

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "player");
    assert_eq!(requests[0].1["videoId"], "video-00001");
    assert_eq!(mock.app.lock().await.status_message(), None);
  }

  #[tokio::test]
  async fn a_play_is_not_sent_against_the_setting_or_for_another_source() {
    let mock = mock().await;
    report_play(&mock.app, "spotify:track:abc", Duration::from_secs(90));
    settle().await;
    mock.app.lock().await.user_config.behavior.ytmusic_history = false;
    report_play(&mock.app, SONG, Duration::from_secs(90));
    settle().await;
    assert!(mock.requests().is_empty());
  }

  #[tokio::test]
  async fn a_guest_sends_no_play() {
    let mock = Mock::guest(|_, _| Ok(json!({}))).await;
    report_play(&mock.app, SONG, Duration::from_secs(90));
    settle().await;
    assert!(mock.requests().is_empty());
  }
}
