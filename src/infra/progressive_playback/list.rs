//! A session that starts from the URI of a playlist, an album or an artist, and
//! the radio that goes on after the last track.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use super::{report_invalid_uri, start_queue, start_tracks, Ahead, ProgressivePlayback};
use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::infra::queue::{extend_queue, RepeatMode};
use crate::infra::ytmusic::{self, Songs};

/// Between two pages of a list, so a long one leaves room for other requests.
const PAGE_PAUSE: Duration = Duration::from_secs(1);
const TRIES: u32 = 4;

type Rows = Vec<Option<TrackInfo>>;

/// Play the list at `uri`. A known `track` starts at once, before the first
/// page of the list; without one, the row at `offset` starts.
pub(super) async fn start(
  app: &Arc<Mutex<App>>,
  uri: &str,
  track: Option<&String>,
  offset: Option<usize>,
) {
  let Some(service) = ytmusic::service(app).await else {
    return;
  };
  let Some(songs) = Songs::of(service.client(), uri) else {
    report_invalid_uri(app, Source::YouTubeMusic).await;
    return;
  };
  if let Some(track) = track {
    if let Some(list) = start_queue(app, std::slice::from_ref(track), 0, None).await {
      spawn_loader(app, list, songs, Some(Vec::new())).await;
    }
    return;
  }
  let app = Arc::clone(app);
  let number = app.lock().await.last_decoded_start();
  tokio::spawn(async move { start_from(&app, songs, offset, number).await });
}

/// Load the list as far as `offset`, start there, and load the rest behind it.
async fn start_from(app: &Arc<Mutex<App>>, mut songs: Songs, offset: Option<usize>, number: u64) {
  let mut rows = Rows::new();
  while rows.is_empty() || rows.len() <= offset.unwrap_or(0) {
    match songs.next_page().await {
      Ok(Some(page)) => rows.extend(page),
      Ok(None) => break,
      Err(e) => {
        let mut guard = app.lock().await;
        if guard.decoded_start_is_current(number) {
          ytmusic::report_error(&mut guard, &e);
        }
        return;
      }
    }
  }
  let shuffle = app.lock().await.decoded_shuffle;
  let before = &rows[..offset.unwrap_or(0).min(rows.len())];
  let mut index = before.iter().flatten().count();
  let tracks: Vec<_> = rows.into_iter().flatten().collect();
  if shuffle && offset.is_none() && !tracks.is_empty() {
    index = rand::random_range(0..tracks.len());
  }
  let is_wanted = move |app: &App| app.decoded_start_is_current(number);
  let source = Source::YouTubeMusic;
  if let Some(list) = start_tracks(app, source, tracks, index, None, is_wanted).await {
    spawn_loader(app, list, songs, None).await;
  }
}

/// Add the rest of the list to the session `list`. `head` collects the rows until
/// the one that already plays is among them.
async fn spawn_loader(
  app: &Arc<Mutex<App>>,
  list: u64,
  mut songs: Songs,
  mut head: Option<Vec<TrackInfo>>,
) {
  let app = Arc::clone(app);
  if app
    .lock()
    .await
    .list_session(list)
    .map(|s| {
      s.growing = true;
      s.context = Some(songs.uri().to_string());
    })
    .is_none()
  {
    return;
  }
  tokio::spawn(async move {
    while let Some(page) = next_page(&mut songs).await {
      let mut guard = app.lock().await;
      let Some(s) = guard.list_session(list) else {
        return;
      };
      let page = page.into_iter().flatten();
      match head.take() {
        Some(mut rows) => {
          rows.extend(page);
          head = s.put_into(rows);
        }
        None => s.extend(page, true),
      }
      drop(guard);
      if head.is_none() {
        tokio::time::sleep(PAGE_PAUSE).await;
      }
    }
    if let Some(s) = app.lock().await.list_session(list) {
      // The list does not hold the track that plays: it follows it.
      s.extend(head.into_iter().flatten(), true);
      s.growing = false;
    }
  });
}

/// The next page, or `None` at the end and when the list cannot be read.
async fn next_page(songs: &mut Songs) -> Option<Rows> {
  for attempt in 1..=TRIES {
    match songs.next_page().await {
      Ok(page) => return page,
      Err(e) => log::warn!("[ytmusic] a page of the playing list failed: {e:#}"),
    }
    pause_after(attempt).await;
  }
  None
}

async fn pause_after(attempt: u32) {
  tokio::time::sleep(PAGE_PAUSE * 4u32.pow(attempt)).await;
}

/// Add the radio of the last track, so playback goes on.
pub(super) fn spawn_radio(app: Arc<Mutex<App>>, session: &ProgressivePlayback) {
  let Some(client) = session.provider.youtube_music() else {
    return;
  };
  let Some(after) = session.current().and_then(|track| track.uri.clone()) else {
    return;
  };
  let (client, list) = (client.clone(), session.list);
  tokio::spawn(async move {
    let mut radio = Vec::new();
    for attempt in 1..=TRIES {
      match ytmusic::more(&client, &after).await {
        Ok(tracks) => {
          radio = tracks;
          break;
        }
        Err(e) => log::warn!("[ytmusic] no radio after the last track: {e:#}"),
      }
      pause_after(attempt).await;
    }
    if let Some(s) = app.lock().await.list_session(list) {
      let known: std::collections::HashSet<_> =
        s.tracks.iter().filter_map(|t| t.uri.clone()).collect();
      let is_new = |track: &TrackInfo| track.uri.as_ref().is_some_and(|uri| !known.contains(uri));
      let before = s.tracks.len();
      s.extend(radio.into_iter().filter(is_new), false);
      if s.tracks.len() > before {
        s.ahead = Ahead::Idle;
      }
    }
  });
}

impl App {
  fn list_session(&mut self, list: u64) -> Option<&mut ProgressivePlayback> {
    self
      .progressive_playback
      .as_mut()
      .filter(|session| session.list == list)
  }
}

impl ProgressivePlayback {
  /// Whether playback stops after this track unless the radio goes on.
  pub(super) fn wants_radio(&self, repeat: RepeatMode) -> bool {
    self.provider.youtube_music().is_some()
      && repeat == RepeatMode::Off
      && !self.growing
      && self.index + 1 >= self.tracks.len()
  }

  fn extend(&mut self, tracks: impl IntoIterator<Item = TrackInfo>, mix: bool) {
    let backup = &mut self.shuffle_backup;
    extend_queue(&mut self.tracks, self.index, backup, tracks, mix);
    self.check_ahead();
  }

  /// Put the track that plays into its place in `rows`. Gives them back when they do not hold it.
  fn put_into(&mut self, rows: Vec<TrackInfo>) -> Option<Vec<TrackInfo>> {
    self.take_started();
    let playing = self.current().and_then(|track| track.uri.as_deref());
    let Some(index) = rows.iter().position(|row| row.uri.as_deref() == playing) else {
      return Some(rows);
    };
    let is_shuffled = self.shuffle_backup.take().is_some();
    self.tracks = rows;
    self.index = index;
    self.ahead = Ahead::Idle;
    if is_shuffled {
      self.set_shuffle(true);
    }
    None
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::{names, session_app_with, wait_for};
  use super::super::{on_tick, route_event};
  use super::*;
  use crate::infra::network::IoEvent;
  use crate::infra::ytmusic::testing::{next_watch_page, watch_page, SILENT};

  const MIX: &str = "ytmusic:playlist:RDCLAKtest";

  /// A mix of two pages, and a radio after the song `f`.
  async fn test_app() -> super::super::testing::SessionTest {
    session_app_with(&["old"], |endpoint, body| match endpoint {
      "next" if body["playlistId"] == "RDCLAKtest" => Ok(watch_page(&["a", "b", "c"], Some("2"))),
      "next" if body["continuation"] == "2" => Ok(next_watch_page(&["d", "e", "f"], None)),
      "next" if body["playlistId"] == "RDAMVMf" => Ok(watch_page(&["f", "a", "g", "h"], None)),
      _ => Err(SILENT),
    })
    .await
  }

  #[tokio::test]
  async fn a_list_starts_at_its_offset_and_grows_to_its_end() {
    let test = test_app().await;
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some(MIX.to_string()), None, Some(4));
    assert!(route_event(app, &start).await);
    wait_for(app, |app| names(app) == ["a", "b", "c", "d", "e", "f"]).await;
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert_eq!((session.index, session.advancing), (4, true));
    assert_eq!(session.context.as_deref(), Some(MIX));
  }

  #[tokio::test]
  async fn a_known_track_starts_before_its_list_is_there() {
    let test = test_app().await;
    let app = &test.mock.app;
    let track = Some(vec!["ytmusic:track:b".to_string()]);
    let start = IoEvent::StartPlayback(Some(MIX.to_string()), track, Some(0));
    assert!(route_event(app, &start).await);
    assert_eq!(names(&mut *app.lock().await), ["ytmusic:track:b"]);
    let fetch = app
      .lock()
      .await
      .progressive_playback
      .as_ref()
      .unwrap()
      .fetch_id;
    wait_for(app, |app| names(app).len() == 6).await;
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert_eq!((session.index, session.fetch_id), (1, fetch));
  }

  #[tokio::test]
  async fn a_later_start_wins_over_a_list_that_still_loads() {
    let test = test_app().await;
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some(MIX.to_string()), None, None);
    assert!(route_event(app, &start).await);
    app.lock().await.begin_decoded_start();
    wait_for(app, |_| test.mock.requests().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(names(&mut *app.lock().await), ["old"]);
  }

  #[tokio::test]
  async fn the_radio_goes_on_after_the_last_track_with_new_songs_only() {
    let test = test_app().await;
    let app = &test.mock.app;
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.tracks = ["a", "f"].map(super::super::testing::track).to_vec();
      session.index = 1;
      guard.decoded_repeat = RepeatMode::Context;
      on_tick(&mut guard);
    }
    assert!(test.mock.events.try_recv().is_err(), "the list repeats");

    app.lock().await.decoded_repeat = RepeatMode::Off;
    on_tick(&mut *app.lock().await);
    assert!(matches!(
      test.mock.events.try_recv(),
      Ok(IoEvent::PrepareNextTrack)
    ));
    assert!(route_event(app, &IoEvent::PrepareNextTrack).await);
    wait_for(app, |app| names(app) == ["a", "f", "g", "h"]).await;
  }

  #[tokio::test]
  async fn a_list_that_arrives_under_shuffle_keeps_the_playing_track() {
    let test = test_app().await;
    let mut guard = test.mock.app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.set_shuffle(true);
    let rows: Vec<_> = ["a", "b", "old", "c"]
      .map(super::super::testing::track)
      .to_vec();
    assert!(session.put_into(rows).is_none());
    assert_eq!(session.current().unwrap().name, "old");
    session.set_shuffle(false);
    assert_eq!(
      (session.index, names(&mut guard)),
      (
        2,
        vec!["a", "b", "old", "c"]
          .into_iter()
          .map(String::from)
          .collect()
      )
    );
  }
}
