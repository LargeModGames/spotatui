//! A session that starts from the URI of a playlist, an album or an artist, and
//! the radio that goes on after the last track.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use super::{go_on, report_invalid_uri, start_tracks, tracks_for_uris, Ahead, ProgressivePlayback};
use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::queue::SuspendedContext;
use crate::core::source::Source;
use crate::infra::queue::{dispatch::clear_queue_playback, extend_queue, RepeatMode, SuspendCause};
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
    app.lock().await.end_suspended_session();
    return;
  };
  let Some(songs) = Songs::for_playback(&service, uri) else {
    let mut guard = app.lock().await;
    report_invalid_uri(&mut guard, Source::YouTubeMusic);
    guard.end_suspended_session();
    return;
  };
  if let Some(track) = track {
    let source = Source::YouTubeMusic;
    let tracks = tracks_for_uris(&*app.lock().await, std::slice::from_ref(track));
    let context = Some(uri.to_string());
    if let Some(list) = start_tracks(app, source, tracks, 0, None, context, |_| true).await {
      spawn_loader(app, list, songs, Some(Vec::new())).await;
    }
    return;
  }
  let app = Arc::clone(app);
  let number = app.lock().await.last_requested_start();
  tokio::spawn(async move { start_from(&app, songs, offset, number).await });
}

/// Load the list as far as `offset`, start there, and load the rest behind it.
async fn start_from(app: &Arc<Mutex<App>>, mut songs: Songs, offset: Option<usize>, number: u64) {
  let mut rows = Rows::new();
  while !rows.iter().skip(offset.unwrap_or(0)).any(Option::is_some) {
    match songs.next_page().await {
      Ok(Some(page)) => rows.extend(page),
      Ok(None) => break,
      Err(e) => {
        let mut guard = app.lock().await;
        if guard.requested_start_is_current(number) {
          ytmusic::report_error(&mut guard, &e);
          guard.end_suspended_session();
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
  let is_wanted = move |app: &App| app.requested_start_is_current(number);
  // The track before this start can end during the load, and a queued one then plays.
  if !tracks.is_empty() && is_wanted(&*app.lock().await) {
    clear_queue_playback(app).await;
  }
  let source = Source::YouTubeMusic;
  let context = Some(songs.uri().to_string());
  if let Some(list) =
    start_tracks(app, source, tracks.into(), index, None, context, is_wanted).await
  {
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
    .map(|s| s.growing = true)
    .is_none()
  {
    return;
  }
  tokio::spawn(async move {
    while let Some(page) = next_page(&mut songs).await {
      let page = page.into_iter().flatten();
      let is_live = change_rows(&app, list, |s| match head.take() {
        Some(mut rows) => {
          rows.extend(page);
          head = s.put_into(rows);
        }
        None => s.extend(page, true),
      })
      .await;
      if !is_live {
        return;
      }
      if head.is_none() && songs.needs_request() {
        tokio::time::sleep(PAGE_PAUSE).await;
      }
    }
    change_rows(&app, list, |s| {
      // The list does not hold the track that plays: it follows it.
      s.extend(head.into_iter().flatten(), true);
      s.growing = false;
    })
    .await;
  });
}

/// The next page, or `None` at the end and when the list cannot be read.
async fn next_page(songs: &mut Songs) -> Option<Rows> {
  for attempt in 0..TRIES {
    pause_before(attempt).await;
    match songs.next_page().await {
      Ok(page) => return page,
      Err(e) => log::warn!("[ytmusic] a page of the playing list failed: {e:#}"),
    }
  }
  None
}

async fn pause_before(attempt: u32) {
  if attempt > 0 {
    tokio::time::sleep(PAGE_PAUSE * 4u32.pow(attempt)).await;
  }
}

/// Change the rows of the session `list`, and what depends on them: the row that
/// the session resumes after the native queue, and a wait for the next row.
/// False when the session is gone.
async fn change_rows(
  app: &Arc<Mutex<App>>,
  list: u64,
  change: impl FnOnce(&mut ProgressivePlayback),
) -> bool {
  let mut guard = app.lock().await;
  let repeat = guard.decoded_repeat;
  let Some(s) = guard.list_session(list) else {
    return false;
  };
  let row = s.index;
  change(s);
  let new_row = s.index;
  let next = s.row_after_queue(repeat, SuspendCause::ManualSkip);
  if let Some(SuspendedContext::Progressive { resume_index, .. }) = &mut guard.queue_suspended {
    *resume_index = if *resume_index == Some(row) {
      Some(new_row)
    } else {
      next
    };
  }
  go_on(app, &mut guard);
  true
}

/// Add the radio of the last track that played, so playback goes on.
pub(super) fn spawn_radio(app: &Arc<Mutex<App>>, session: &mut ProgressivePlayback) {
  let Some(client) = session.provider.youtube_music().cloned() else {
    return;
  };
  let played = session.index.saturating_sub(session.failures.into());
  let Some(after) = session.tracks.get(played).and_then(|t| t.uri.clone()) else {
    return;
  };
  session.ahead = Ahead::Asked;
  session.growing = true;
  let (app, list) = (Arc::clone(app), session.list);
  tokio::spawn(async move {
    let mut radio = Vec::new();
    for attempt in 0..TRIES {
      pause_before(attempt).await;
      match ytmusic::more(&client, &after).await {
        Ok(tracks) => {
          radio = tracks;
          break;
        }
        Err(e) => log::warn!("[ytmusic] no radio after the last track: {e:#}"),
      }
    }
    change_rows(&app, list, |s| {
      let known: std::collections::HashSet<_> =
        s.tracks.iter().filter_map(|t| t.uri.clone()).collect();
      let is_new = |track: &TrackInfo| track.uri.as_ref().is_some_and(|uri| !known.contains(uri));
      let before = s.tracks.len();
      s.extend(radio.into_iter().filter(is_new), false);
      if s.tracks.len() > before {
        s.ahead = Ahead::Idle;
      } else if s.wants_row {
        // Next cleared the mark, and this radio has no more songs.
        s.ahead = Ahead::Asked;
      }
      s.growing = false;
    })
    .await;
  });
}

impl ProgressivePlayback {
  /// Whether playback stops after this track unless the radio goes on.
  pub(super) fn wants_radio(&self, repeat: RepeatMode) -> bool {
    self.provider.youtube_music().is_some()
      && self
        .current()
        .and_then(|t| t.uri.as_deref())
        .is_some_and(|uri| uri.starts_with("ytmusic:track:"))
      && repeat == RepeatMode::Off
      && !self.growing
      && self.index + 1 >= self.tracks.len()
  }

  fn extend(&mut self, tracks: impl IntoIterator<Item = TrackInfo>, mix: bool) {
    self.take_started();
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
    self.tracks = rows.into();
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
  use super::super::ahead::tests::wait_behind;
  use super::super::testing::{
    is_down, names, only_good_plays, play_index, session_app, session_app_with, track, wait_for,
    wait_for_failure,
  };
  use super::super::{on_tick, route_event};
  use super::*;
  use crate::infra::network::IoEvent;
  use crate::infra::queue::dispatch::route_queue_event;
  use crate::infra::ytmusic::testing::{next_playlist_page, playlist_page, watch_page, SILENT};

  const LIST: &str = "ytmusic:playlist:PLtest";

  /// A playlist of two pages, and a radio after the song `f`.
  async fn test_app() -> super::super::testing::SessionTest {
    session_app_with(&["old"], |endpoint, body| match endpoint {
      "browse" if body["browseId"] == "VLPLtest" => Ok(playlist_page(&["a", "b", "c"], Some("2"))),
      "browse" if body["continuation"] == "2" => Ok(next_playlist_page(&["d", "e", "f"], None)),
      "next" if body["playlistId"] == "RDAMVMf" => Ok(watch_page(&["f", "a", "g", "h"], None)),
      "browse" => Err(404),
      _ => Err(SILENT),
    })
    .await
  }

  #[tokio::test]
  async fn a_list_starts_at_its_offset_and_grows_to_its_end() {
    let test = test_app().await;
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some(LIST.to_string()), None, Some(4));
    assert!(route_event(app, &start).await);
    wait_for(app, |app| names(app) == ["a", "b", "c", "d", "e", "f"]).await;
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert_eq!((session.index, session.advancing), (4, true));
    assert_eq!(session.context.as_deref(), Some(LIST));
  }

  #[tokio::test]
  async fn a_list_starts_at_its_first_page_with_a_song_that_can_play() {
    use crate::infra::ytmusic::test_answers;
    let test = session_app_with(&["old"], |_, body| match body["continuation"].as_str() {
      Some(_) => Ok(next_playlist_page(&["a", "b"], None)),
      None => {
        let rows = vec![test_answers::deleted_row("gone")];
        Ok(test_answers::playlist_of_rows(
          "List",
          false,
          rows,
          Some("2"),
        ))
      }
    })
    .await;
    test.play_on();
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some(LIST.to_string()), None, None);
    assert!(route_event(app, &start).await);
    wait_for(app, |app| names(app) == ["a", "b"]).await;
  }

  #[tokio::test]
  async fn a_known_track_starts_before_its_list_is_there() {
    let test = test_app().await;
    let app = &test.mock.app;
    let track = Some(vec!["ytmusic:track:b".to_string()]);
    let start = IoEvent::StartPlayback(Some(LIST.to_string()), track, Some(0));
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
    let start = IoEvent::StartPlayback(Some(LIST.to_string()), None, None);
    assert!(route_event(app, &start).await);
    app.lock().await.note_requested_start();
    wait_for(app, |_| test.mock.requests().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(names(&mut *app.lock().await), ["old"]);
  }

  #[tokio::test]
  async fn next_on_the_last_loaded_row_waits_for_the_row_after_it() {
    let test = session_app(&["a"]).await;
    test.play_on();
    let app = &test.mock.app;
    let (list, fetch) = {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.growing = true;
      (session.list, session.fetch_id)
    };
    assert!(route_event(app, &IoEvent::NextTrack).await);
    {
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert!(session.wants_row && session.fetch_id != fetch);
    }
    let rows = ["a", "b"].map(track).to_vec();
    assert!(change_rows(app, list, |s| assert!(s.put_into(rows).is_none())).await);
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert_eq!((session.index, session.wants_row), (1, false));
  }

  #[tokio::test]
  async fn a_queued_song_goes_before_a_row_that_is_not_there_yet() {
    for repeat in [RepeatMode::Off, RepeatMode::Track] {
      let test = session_app(&["a"]).await;
      let mut guard = test.mock.app.lock().await;
      guard.decoded_repeat = repeat;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.growing = true;
      session.wait_for_rows();
      on_tick(&mut guard);
      assert!(guard.queue_suspended.is_none());

      guard.push_test_native_queue_track(track("queued"));
      on_tick(&mut guard);
      on_tick(&mut guard);
      assert!(matches!(
        guard.queue_suspended,
        Some(SuspendedContext::Progressive {
          resume_index: Some(1),
          ..
        })
      ));
      let advances = test.mock.events.try_iter().filter(|event| {
        matches!(event, IoEvent::DecodedFollowup(_, event) if matches!(**event, IoEvent::AdvanceNativeQueue))
      });
      assert_eq!(advances.count(), 1);
    }
  }

  #[tokio::test]
  async fn next_during_an_empty_radio_does_not_ask_for_it_again() {
    let test = session_app_with(&["a"], |endpoint, _| match endpoint {
      "next" => Ok(watch_page(&["a"], None)),
      _ => Err(SILENT),
    })
    .await;
    test.play_on();
    let app = &test.mock.app;
    on_tick(&mut *app.lock().await);
    assert!(route_event(app, &IoEvent::PrepareNextTrack).await);
    assert!(
      app
        .lock()
        .await
        .progressive_playback
        .as_ref()
        .unwrap()
        .growing
    );
    assert!(route_event(app, &IoEvent::NextTrack).await);
    wait_for(app, |app| app.progressive_playback.is_none()).await;
    let requests = test.mock.requests();
    assert_eq!(
      requests
        .iter()
        .filter(|(endpoint, _)| endpoint == "next")
        .count(),
      1
    );
  }

  #[tokio::test]
  async fn a_late_replay_leaves_the_next_track_alone() {
    let test = session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    let mut replay = Box::pin(route_event(app, &IoEvent::ReplayCurrentTrack));
    // The replay waits for a sink that nobody plays.
    let waiting = tokio::time::timeout(Duration::from_millis(50), &mut replay).await;
    assert!(waiting.is_err());
    play_index(app, 1, None).await;
    test.play_on();
    assert!(replay.await);
    let guard = app.lock().await;
    assert_eq!(guard.progressive_playback.as_ref().unwrap().index, 1);
  }

  #[tokio::test]
  async fn the_radio_goes_on_after_the_last_track_with_new_songs_only() {
    let test = test_app().await;
    let app = &test.mock.app;
    {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.tracks = ["a", "f"].map(track).to_vec().into();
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
  async fn the_end_of_a_track_does_not_cancel_a_list_that_still_loads() {
    let test = test_app().await;
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some(LIST.to_string()), None, None);
    assert!(route_event(app, &start).await);
    #[cfg(feature = "local-files")]
    app.lock().await.begin_decoded_start();
    app.lock().await.queue_suspended = Some(SuspendedContext::Progressive {
      resume_index: None,
      resume_position_ms: 0,
    });
    wait_for(app, |app| names(app).len() == 6).await;
    assert!(app.lock().await.queue_suspended.is_none());
  }

  #[tokio::test]
  async fn an_unavailable_track_waits_for_the_rest_of_its_list() {
    let test = session_app_with(&["b"], only_good_plays).await;
    let app = &test.mock.app;
    let mut guard = app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.growing = true;
    let list = session.list;
    drop(guard);
    play_index(app, 0, None).await;
    wait_for(app, |app| {
      app.progressive_playback.as_ref().unwrap().wants_row
    })
    .await;
    let rows = ["a", "b", "good"].map(track).to_vec();
    let is_live = change_rows(app, list, |s| assert!(s.put_into(rows).is_none())).await;
    let guard = app.lock().await;
    let session = guard.progressive_playback.as_ref().unwrap();
    assert!(is_live && session.fetch.is_some() && !session.wants_row);
    assert_eq!(session.current().unwrap().name, "good");
  }

  #[tokio::test]
  async fn a_list_that_grows_does_not_start_a_failed_track() {
    let test = session_app_with(&["b"], is_down).await;
    let app = &test.mock.app;
    test.play_out();
    let list = {
      let mut guard = app.lock().await;
      let session = guard.progressive_playback.as_mut().unwrap();
      session.growing = true;
      session.list
    };
    play_index(app, 0, None).await;
    wait_for_failure(app).await;
    let rows = ["a", "b", "c"].map(track).to_vec();
    let grow = |s: &mut ProgressivePlayback| {
      assert!(s.put_into(rows).is_none());
      s.growing = false;
    };
    assert!(change_rows(app, list, grow).await);
    assert_eq!(wait_for_failure(app).await, (1, 0, true));
  }

  #[tokio::test]
  async fn the_radio_goes_on_after_an_unavailable_last_track() {
    let test = session_app_with(&["f", "gone"], |endpoint, body| match endpoint {
      "next" if body["playlistId"] == "RDAMVMf" => Ok(watch_page(&["f", "good"], None)),
      _ => only_good_plays(endpoint, body),
    })
    .await;
    let app = &test.mock.app;
    play_index(app, 1, None).await;
    wait_for(app, |app| names(app) == ["f", "gone", "good"]).await;
    wait_for(app, |app| {
      app.progressive_playback.as_ref().unwrap().index == 2
    })
    .await;
  }

  #[tokio::test]
  async fn a_list_with_no_more_songs_ends_the_session_that_waits() {
    let test = test_app().await;
    let app = &test.mock.app;
    let list = {
      let mut guard = app.lock().await;
      guard.user_config.behavior.streaming_autoplay = false;
      guard.claim_decoded_sink(Source::YouTubeMusic);
      let session = guard.progressive_playback.as_mut().unwrap();
      session.growing = true;
      session.wait_for_rows();
      session.list
    };
    assert!(change_rows(app, list, |_| ()).await);
    assert!(app.lock().await.progressive_playback.is_some());
    test.play_out();
    assert!(change_rows(app, list, |s| s.growing = false).await);
    let guard = app.lock().await;
    assert!(guard.progressive_playback.is_none() && !guard.decoded_sink_claimed());
  }

  #[tokio::test]
  async fn rows_that_arrive_under_the_queue_move_the_row_to_resume() {
    let test = test_app().await;
    let app = &test.mock.app;
    let resume = |app: &App| match app.queue_suspended {
      Some(SuspendedContext::Progressive { resume_index, .. }) => resume_index,
      _ => panic!("no suspended session"),
    };
    let rows = || ["a", "b", "old", "c"].map(track).to_vec();
    let mut guard = app.lock().await;
    let list = guard.progressive_playback.as_ref().unwrap().list;
    guard.suspend_active_decoded_context_mid_track();
    assert_eq!(resume(&guard), Some(0));
    drop(guard);
    change_rows(app, list, |s| assert!(s.put_into(rows()).is_none())).await;
    assert_eq!(resume(&*app.lock().await), Some(2));

    let mut guard = app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.tracks = vec![track("old")].into();
    session.index = 0;
    guard.suspend_active_decoded_context_for_skip(SuspendCause::ManualSkip);
    assert_eq!(resume(&guard), None);
    drop(guard);
    change_rows(app, list, |s| assert!(s.put_into(rows()).is_none())).await;
    assert_eq!(resume(&*app.lock().await), Some(3));
  }

  #[tokio::test]
  async fn a_list_that_grows_waits_for_its_next_row_after_the_queue() {
    for (rows, next) in [(vec!["a", "b", "c"], "c"), (vec!["b"], "b")] {
      let test = session_app(&["b"]).await;
      let app = &test.mock.app;
      test.play_out();
      let list = suspend_a_growing_list(app).await;
      assert!(route_queue_event(app, &IoEvent::AdvanceNativeQueue).await);
      {
        let guard = app.lock().await;
        let session = guard.progressive_playback.as_ref().unwrap();
        assert!(session.wants_row && session.fetch.is_none() && !session.suspended);
      }
      let rows = rows.into_iter().map(track).collect();
      let grow = |s: &mut ProgressivePlayback| {
        assert!(s.put_into(rows).is_none());
        s.growing = false;
      };
      assert!(change_rows(app, list, grow).await);
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert!(session.fetch.is_some());
      assert_eq!(session.current().unwrap().name, next);
    }
  }

  #[tokio::test]
  async fn a_page_under_the_queue_gives_the_row_after_the_skipped_one() {
    let test = session_app(&["b"]).await;
    let app = &test.mock.app;
    let list = suspend_a_growing_list(app).await;
    let rows = ["a", "b", "c"].map(track).to_vec();
    assert!(change_rows(app, list, |s| assert!(s.put_into(rows).is_none())).await);
    assert!(route_queue_event(app, &IoEvent::AdvanceNativeQueue).await);
    let guard = app.lock().await;
    assert_eq!(guard.progressive_playback.as_ref().unwrap().index, 2);
  }

  #[tokio::test]
  async fn a_page_at_any_moment_of_the_resume_gives_the_row_after_the_skipped_one() {
    for turns in 0..10 {
      let test = session_app(&["b"]).await;
      let app = &test.mock.app;
      test.play_out();
      let list = suspend_a_growing_list(app).await;
      let held = app.lock().await;
      let page = tokio::spawn({
        let app = Arc::clone(app);
        async move {
          // The lock is fair: each turn lets the resume take one more step.
          for _ in 0..turns {
            drop(app.lock().await);
          }
          let rows = ["a", "b", "c"].map(track).to_vec();
          change_rows(&app, list, |s| assert!(s.put_into(rows).is_none())).await
        }
      });
      tokio::task::yield_now().await;
      drop(held);
      assert!(route_queue_event(app, &IoEvent::AdvanceNativeQueue).await);
      assert!(page.await.unwrap());
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      assert_eq!(session.current().unwrap().name, "c", "after {turns} turns");
    }
  }

  /// Next with a song in the native queue, in a list that repeats and has one row yet.
  async fn suspend_a_growing_list(app: &Arc<Mutex<App>>) -> u64 {
    let mut guard = app.lock().await;
    guard.decoded_repeat = RepeatMode::Context;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.growing = true;
    let list = session.list;
    guard.suspend_active_decoded_context_for_skip(SuspendCause::ManualSkip);
    list
  }

  #[tokio::test]
  async fn a_failed_start_ends_the_session_that_the_queue_left_silent() {
    let test = test_app().await;
    let app = &test.mock.app;
    let start = IoEvent::StartPlayback(Some("ytmusic:playlist:PLgone".to_string()), None, None);
    assert!(route_event(app, &start).await);
    wait_for(app, |_| test.mock.requests().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(app.lock().await.progressive_playback.is_some(), "it plays");

    app
      .lock()
      .await
      .progressive_playback
      .as_mut()
      .unwrap()
      .leave_sink();
    assert!(route_event(app, &start).await);
    wait_for(app, |app| app.progressive_playback.is_none()).await;
  }

  #[tokio::test]
  async fn a_page_after_a_start_with_no_gap_keeps_the_new_track() {
    let test = test_app().await;
    let mut guard = test.mock.app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.tracks = ["a", "b"].map(track).to_vec().into();
    session.set_shuffle(true);
    let next = session.tracks[1].name.clone();
    wait_behind(&mut guard, 1);
    test.play_out();
    drop(guard);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut guard = test.mock.app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.extend(["c", "d", "e", "f", "g", "h"].map(track), true);
    assert_eq!(session.current().unwrap().name, next);
  }

  #[tokio::test]
  async fn a_list_that_arrives_under_shuffle_keeps_the_playing_track() {
    let test = test_app().await;
    let mut guard = test.mock.app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    session.set_shuffle(true);
    let rows: Vec<_> = ["a", "b", "old", "c"].map(track).to_vec();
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
