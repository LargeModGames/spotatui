//! The track after the current one: it is opened shortly before the current one
//! ends and waits in the same sink, so the two play with no gap.

use std::sync::Arc;
use std::time::Duration;

use tempfile::NamedTempFile;
use tokio::sync::Mutex;

use super::{announce, next_fetch_id, prepare_track, ProgressivePlayback};
use crate::core::app::App;
use crate::infra::audio::progressive::Completion;
use crate::infra::audio::QueuedTrack;
use crate::infra::network::IoEvent;
use crate::infra::queue::{DownloadAbortHandle, RepeatMode, ResumePoint, SuspendCause};

/// How long before the end of a track the next one is opened.
const LEAD: Duration = Duration::from_secs(30);

pub(super) enum Ahead {
  Idle,
  /// The pump has the request, or the radio after the last track was asked for. A
  /// track that fails to open stays `Opening`, and the track change opens it again.
  Asked,
  Opening(#[allow(dead_code)] DownloadAbortHandle),
  Waiting(NextTrack),
}

/// A track that waits in the sink, with what the session needs when it starts.
pub(super) struct NextTrack {
  queued: QueuedTrack,
  index: usize,
  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  uri: String,
  file: NamedTempFile,
  complete: Completion,
  quality: Option<String>,
}

impl ProgressivePlayback {
  /// Whether the next track must be opened now: the current one is on disk and near its end.
  fn is_near_end(&self) -> bool {
    let length = self.current().map_or(0, |track| track.duration_ms);
    self.finished_file().is_some()
      && Duration::from_millis(length).saturating_sub(self.player.position()) <= LEAD
  }

  fn is_at(&self, index: usize, uri: &str) -> bool {
    self.tracks.get(index).and_then(|t| t.uri.as_deref()) == Some(uri)
  }

  /// Make the track that started with no gap the current one. False when none did.
  pub(crate) fn take_started(&mut self) -> bool {
    if !matches!(&self.ahead, Ahead::Waiting(next) if next.queued.plays()) {
      return false;
    }
    let Ahead::Waiting(next) = std::mem::replace(&mut self.ahead, Ahead::Idle) else {
      return false;
    };
    self.index = next.index;
    self.fetch_id = next_fetch_id();
    self.tempfile = Some(next.file);
    self.complete = next.complete;
    self.quality = next.quality;
    self.failures = 0;
    // A restart that waits was for the track before.
    if let Some(start) = &mut self.resume_at {
      start.position_ms = 0;
    }
    true
  }

  /// Take the next track back. True when it started in this moment and is the current one now.
  pub(super) fn drop_ahead(&mut self) -> bool {
    if matches!(&self.ahead, Ahead::Waiting(next) if !next.queued.take_back()) {
      return self.take_started();
    }
    self.ahead = Ahead::Idle;
    false
  }

  /// Take the waiting track back when its row moved.
  #[cfg(feature = "youtube-music")]
  pub(super) fn check_ahead(&mut self) {
    if matches!(&self.ahead, Ahead::Waiting(next) if !self.is_at(next.index, &next.uri)) {
      self.drop_ahead();
    }
  }
}

/// Repeat One plays the current track again, so nothing may start behind it.
pub(crate) fn repeats_one(app: &mut App) {
  let session = app.progressive_playback.as_mut();
  if session.is_some_and(ProgressivePlayback::drop_ahead) {
    announce(app);
  }
}

/// The part of the driver's tick for this session. It must run before the
/// auto-advance, which reads the session's current track.
pub fn on_tick(app: &mut App) {
  if app.queue_owns_playback() {
    return;
  }
  let repeat = app.decoded_repeat;
  let queue_is_empty = app.native_queue().is_empty();
  let is_alone = queue_is_empty && repeat != RepeatMode::Track;
  let stops = app.stops_after_youtube_music_song();
  #[cfg(feature = "youtube-music")]
  let autoplay = app.user_config.behavior.streaming_autoplay && !app.following_youtube_music_host();
  let Some(s) = app.progressive_playback.as_mut() else {
    return;
  };
  if s.take_started() {
    announce(app);
    return;
  }
  if s.wants_row && !queue_is_empty && !s.is_paused() {
    // The list has no next row yet, so the queued song goes first. The session
    // is past its current row, also under Repeat One.
    app.suspend_active_decoded_context_for_skip(SuspendCause::ManualSkip);
    app.queue_slot_desired_playing = true;
    app.dispatch_decoded_followup(IoEvent::AdvanceNativeQueue);
    return;
  }
  if s.advancing {
    return;
  }
  let next = s.next_row(repeat, true).filter(|_| is_alone);
  let is_finished = s.player.is_finished();
  if stops {
    // Drop even a track that is already queued in the sink. On natural end the
    // normal advance still chooses the right row, but it starts paused.
    if s.drop_ahead() {
      announce(app);
      return;
    }
    if is_finished && queue_is_empty {
      s.resume_at = Some(ResumePoint {
        position_ms: 0,
        paused: true,
      });
    }
  }
  if is_alone && next.is_none() && s.growing && is_finished {
    s.wait_for_rows();
    return;
  }
  if stops {
    return;
  }
  let is_due = match &s.ahead {
    Ahead::Idle => match next {
      Some(_) => s.is_near_end(),
      #[cfg(feature = "youtube-music")]
      None => autoplay && s.wants_radio(repeat),
      #[cfg(not(feature = "youtube-music"))]
      None => false,
    },
    Ahead::Waiting(waiting) => {
      if next != Some(waiting.index) && s.drop_ahead() {
        announce(app);
        return;
      }
      false
    }
    Ahead::Asked | Ahead::Opening(_) => false,
  };
  if is_due {
    s.ahead = Ahead::Asked;
    app.dispatch_without_spinner(IoEvent::PrepareNextTrack);
  }
}

/// Open what comes after the current track: the next row, or the radio at the end of the list.
pub(super) async fn prepare(app: &Arc<Mutex<App>>) {
  let mut guard = app.lock().await;
  let guard = &mut *guard;
  let repeat = guard.decoded_repeat;
  let Some(s) = guard.progressive_playback.as_mut() else {
    return;
  };
  if s.advancing || !matches!(s.ahead, Ahead::Asked) {
    return;
  }
  let app = Arc::clone(app);
  let Some(index) = s.next_row(repeat, true) else {
    #[cfg(feature = "youtube-music")]
    super::list::spawn_radio(&app, s);
    return;
  };
  let Some(uri) = super::playable_uri(&s.provider, s.tracks.get(index)) else {
    return;
  };
  super::spawn_resolve(&app, s, index);
  let provider = Arc::clone(&s.provider);
  let quality = provider.quality(&guard.user_config.behavior);
  let fetch_id = s.fetch_id;
  let task = tokio::spawn(async move {
    let track = match prepare_track(&provider, &uri, quality).await {
      Ok(track) => track,
      Err(e) => {
        log::info!("[progressive] the next track is not ready: {e:#}");
        return;
      }
    };
    let mut guard = app.lock().await;
    let repeats_one = guard.decoded_repeat == RepeatMode::Track;
    if guard.queue_owns_playback() || repeats_one || !guard.native_queue().is_empty() {
      return;
    }
    let Some(s) = guard
      .progressive_playback
      .as_mut()
      .filter(|s| s.fetch_id == fetch_id && !s.advancing && s.is_at(index, &uri))
    else {
      return;
    };
    // The current track ended during the wait: the auto-advance has the word.
    if s.player.is_finished() {
      return;
    }
    match s.player.queue_next(track.stream) {
      Ok(queued) => {
        s.ahead = Ahead::Waiting(NextTrack {
          queued,
          index,
          uri,
          file: track.file,
          complete: track.complete,
          quality: track.quality,
        });
      }
      Err(e) => log::warn!("[progressive] queue the next track: {e:#}"),
    }
  });
  s.ahead = Ahead::Opening(DownloadAbortHandle(task.abort_handle()));
}

#[cfg(all(test, feature = "youtube-music"))]
pub(super) mod tests {
  use super::super::testing::{session_app, tone, track, wait_for, wait_for_the_end};
  use super::*;
  use crate::core::queue::SuspendedContext;

  fn ahead(app: &App) -> &Ahead {
    &app.progressive_playback.as_ref().unwrap().ahead
  }

  fn events(events: &std::sync::mpsc::Receiver<IoEvent>) -> usize {
    events
      .try_iter()
      .filter(|event| matches!(event, IoEvent::PrepareNextTrack))
      .count()
  }

  #[tokio::test]
  async fn the_next_track_is_asked_for_one_time_near_the_end() {
    let test = session_app(&["a", "b"]).await;
    let mut app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_mut().unwrap();
    session.tracks[0].duration_ms = 180_000;
    on_tick(&mut app);
    assert_eq!(events(&test.mock.events), 0, "three minutes are left");

    let session = app.progressive_playback.as_mut().unwrap();
    session.tracks[0].duration_ms = 20_000;
    on_tick(&mut app);
    on_tick(&mut app);
    assert_eq!(events(&test.mock.events), 1);
  }

  /// Puts the track at `index` behind the playing one.
  pub(in super::super) fn wait_behind(app: &mut App, index: usize) {
    let session = app.progressive_playback.as_mut().unwrap();
    let queued = session.player.queue_next(tone(0.5, 44_100)).unwrap();
    session.ahead = Ahead::Waiting(NextTrack {
      queued,
      index,
      uri: session.tracks[index].uri.clone().unwrap(),
      file: NamedTempFile::new().unwrap(),
      complete: Completion::default(),
      quality: Some("AAC 128".to_string()),
    });
  }

  #[tokio::test]
  async fn a_track_that_starts_with_no_gap_becomes_the_current_one() {
    let test = session_app(&["a", "b", "c"]).await;
    wait_behind(&mut *test.mock.app.lock().await, 1);
    test.play_out();
    wait_for(&test.mock.app, |app| {
      on_tick(app);
      app.progressive_playback.as_ref().unwrap().index == 1
    })
    .await;
    let app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_ref().unwrap();
    assert_eq!(session.quality.as_deref(), Some("AAC 128"));
    assert!(matches!(session.ahead, Ahead::Idle) && !session.advancing);
  }

  #[tokio::test]
  async fn a_second_press_on_the_queue_keeps_the_place_of_the_list() {
    let test = session_app(&["a"]).await;
    let mut app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_mut().unwrap();
    session.resume_at = Some(ResumePoint {
      position_ms: 9_000,
      paused: false,
    });
    for _ in 0..2 {
      app.suspend_active_decoded_context_mid_track();
    }
    assert!(matches!(
      app.queue_suspended,
      Some(SuspendedContext::Progressive {
        resume_index: Some(0),
        resume_position_ms: 9_000
      })
    ));
  }

  #[tokio::test]
  async fn repeat_one_takes_the_next_track_back_unless_it_plays_already() {
    let test = session_app(&["a", "b"]).await;
    let app = &test.mock.app;
    wait_behind(&mut *app.lock().await, 1);
    let mut guard = app.lock().await;
    // Off, Context, Track
    guard.repeat();
    assert!(matches!(ahead(&guard), Ahead::Waiting(_)));
    guard.repeat();
    assert!(matches!(ahead(&guard), Ahead::Idle));

    wait_behind(&mut guard, 1);
    drop(guard);
    test.play_out();
    wait_for(
      app,
      |app| matches!(ahead(app), Ahead::Waiting(next) if next.queued.plays()),
    )
    .await;
    let mut guard = app.lock().await;
    let session = guard.progressive_playback.as_mut().unwrap();
    assert!(session.drop_ahead());
    assert_eq!(session.index, 1);
  }

  #[tokio::test]
  async fn a_restart_of_the_track_before_does_not_move_the_next_one() {
    let test = session_app(&["a", "b"]).await;
    wait_behind(&mut *test.mock.app.lock().await, 1);
    test.play_out();
    let restart = ResumePoint {
      position_ms: 900,
      paused: true,
    };
    wait_for(&test.mock.app, |app| {
      let session = app.progressive_playback.as_mut().unwrap();
      session.resume_at = Some(restart);
      session.take_started()
    })
    .await;
    let app = test.mock.app.lock().await;
    let start = app.progressive_playback.as_ref().unwrap().restore_point();
    assert_eq!((start.position_ms, start.paused), (0, true));
  }

  #[tokio::test]
  async fn stop_after_current_retracts_a_waiting_track_and_stages_the_next_paused() {
    let test = session_app(&["a", "b"]).await;
    {
      let mut app = test.mock.app.lock().await;
      wait_behind(&mut app, 1);
      app.user_config.behavior.stop_after_current_track = true;
      app.progressive_playback.as_mut().unwrap().tracks[0].duration_ms = 20_000;
      on_tick(&mut app);
      on_tick(&mut app);
      assert!(matches!(ahead(&app), Ahead::Idle));
      assert_eq!(events(&test.mock.events), 0);
    }
    test.play_out();
    wait_for_the_end(&test).await;
    {
      let mut app = test.mock.app.lock().await;
      on_tick(&mut app);
      let session = app.progressive_playback.as_mut().unwrap();
      assert_eq!(session.index, 0);
      assert!(session.is_paused());
      // The driver latches this before it dispatches the automatic Next.
      session.advancing = true;
      session.auto_next_pending = true;
    }
    super::super::route_event(&test.mock.app, &IoEvent::AdvanceRemoteContext).await;
    let app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_ref().unwrap();
    assert_eq!(session.index, 1);
    assert!(session.is_paused());
    assert_eq!(session.restore_point().position_ms, 0);
  }

  #[tokio::test]
  async fn stop_after_current_allows_manual_skips() {
    let test = session_app(&["a", "b"]).await;
    test
      .mock
      .app
      .lock()
      .await
      .user_config
      .behavior
      .stop_after_current_track = true;
    super::super::route_event(&test.mock.app, &IoEvent::NextTrack).await;
    let app = test.mock.app.lock().await;
    let session = app.progressive_playback.as_ref().unwrap();
    assert_eq!(session.index, 1);
    assert!(!session.is_paused());
  }

  #[tokio::test]
  async fn a_waiting_track_is_taken_back_when_something_else_comes_next() {
    let test = session_app(&["a", "b"]).await;
    let mut app = test.mock.app.lock().await;
    wait_behind(&mut app, 1);
    on_tick(&mut app);
    assert!(matches!(ahead(&app), Ahead::Waiting(_)));

    app.decoded_repeat = RepeatMode::Track;
    on_tick(&mut app);
    assert!(matches!(ahead(&app), Ahead::Idle));

    app.decoded_repeat = RepeatMode::Off;
    wait_behind(&mut app, 1);
    app.push_test_native_queue_track(track("queued"));
    on_tick(&mut app);
    assert!(matches!(ahead(&app), Ahead::Idle));

    app.pop_native_queue();
    wait_behind(&mut app, 1);
    app.progressive_playback.as_mut().unwrap().set_shuffle(true);
    assert!(matches!(ahead(&app), Ahead::Idle));
  }
}
