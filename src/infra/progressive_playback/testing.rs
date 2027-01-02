//! A session on a player with no device, for tests.

use std::sync::{Arc, Mutex as SyncMutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::Mutex;

pub(super) use crate::infra::audio::tone;

use super::{begin_index, ProgressivePlayback, Provider};
use crate::core::app::App;
use crate::core::plugin_api::TrackInfo;
use crate::core::source::Source;
use crate::infra::audio::LocalPlayer;
use crate::infra::queue::{snapshot_tracks, ResumePoint};
use crate::infra::ytmusic::testing::{Answer, Mock, SILENT};

pub(crate) struct SessionTest {
  pub mock: Mock,
  mixer: SyncMutex<Option<Box<dyn Iterator<Item = f32> + Send>>>,
}

impl SessionTest {
  /// Plays the sink to its end, faster than a device.
  pub fn play_out(&self) {
    let mixer = self.mixer.lock().unwrap().take().unwrap();
    std::thread::spawn(move || mixer.take(44_100 * 3).count());
  }

  /// Plays the sink until the test ends, faster than a device.
  pub fn play_on(&self) {
    let mut mixer = self.mixer.lock().unwrap().take().unwrap();
    std::thread::spawn(move || {
      while mixer.by_ref().take(4_410).count() > 0 {
        std::thread::sleep(Duration::from_millis(1));
      }
    });
  }
}

pub(super) fn track(name: &str) -> TrackInfo {
  let uri = format!("ytmusic:track:{name}");
  let mut track = snapshot_tracks(&[], None, &[uri]).remove(0);
  track.name = name.to_string();
  track.duration_ms = 180_000;
  track
}

pub(super) fn names(app: &mut App) -> Vec<String> {
  let session = app.progressive_playback.as_ref();
  session.map_or(Vec::new(), |s| {
    s.tracks.iter().map(|t| t.name.clone()).collect()
  })
}

/// A service that refuses each song except `good`, which gets no answer.
pub(super) fn only_good_plays(endpoint: &str, body: &Value) -> Answer {
  match endpoint {
    "player" if body["videoId"] != "good" => Ok(serde_json::json!({
      "playabilityStatus": { "status": "UNPLAYABLE", "reason": "Video unavailable" }
    })),
    _ => Err(SILENT),
  }
}

/// A service that is down.
pub(super) fn is_down(_: &str, _: &Value) -> Answer {
  Err(503)
}

/// [`begin_index`] with a lock of its own.
pub(super) async fn play_index(app: &Arc<Mutex<App>>, target: usize, resume: Option<ResumePoint>) {
  begin_index(app, &mut *app.lock().await, target, resume);
}

/// Waits until the open of a track failed, and gives the row and its start.
pub(super) async fn wait_for_failure(app: &Arc<Mutex<App>>) -> (usize, u64, bool) {
  let mut state = None;
  wait_for(app, |app| {
    let session = app.progressive_playback.as_ref().expect("a session");
    let start = session.restore_point();
    state = Some((session.index, start.position_ms, start.paused));
    session.fetch.is_none() && session.tempfile.is_none()
  })
  .await;
  state.unwrap()
}

/// A session with a silent sink whose second track did not open, at 90 seconds.
pub(crate) async fn failed_session() -> SessionTest {
  let test = session_app_with(&["a", "b", "c"], is_down).await;
  test.play_on();
  let start = ResumePoint {
    position_ms: 90_000,
    paused: false,
  };
  play_index(&test.mock.app, 1, Some(start)).await;
  assert_eq!(wait_for_failure(&test.mock.app).await, (1, 90_000, true));
  wait_for_the_end(&test).await;
  test
}

/// Waits until the sink has nothing more to play.
pub(super) async fn wait_for_the_end(test: &SessionTest) {
  wait_for(&test.mock.app, |app| {
    app
      .progressive_playback
      .as_ref()
      .unwrap()
      .player
      .is_finished()
  })
  .await;
}

/// A [`session_app`] whose first track is over.
pub(crate) async fn finished_session(tracks: &[&str]) -> SessionTest {
  let test = session_app(tracks).await;
  test.play_out();
  wait_for_the_end(&test).await;
  test
}

pub(crate) async fn session_app(tracks: &[&str]) -> SessionTest {
  session_app_with(tracks, |_, _| Err(SILENT)).await
}

/// An app whose session plays the first one of `tracks` from a whole file.
pub(super) async fn session_app_with(
  tracks: &[&str],
  answer: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
) -> SessionTest {
  let mock = Mock::guest(answer).await;
  let (player, mixer) = LocalPlayer::on_mixer();
  player.stage_prepared(tone(0.25, 44_100)).unwrap();
  player.resume();
  let provider = Provider::new(&mock.app, Source::YouTubeMusic)
    .await
    .unwrap();
  let tracks: Vec<_> = tracks.iter().map(|name| track(name)).collect();
  let mut session = ProgressivePlayback::new(Arc::new(player), provider, tracks.into(), 0);
  session.advancing = false;
  session.tempfile = Some(tempfile::NamedTempFile::new().unwrap());
  session.complete = Arc::new(true.into());
  mock.app.lock().await.progressive_playback = Some(session);
  let mixer = SyncMutex::new(Some(Box::new(mixer) as Box<_>));
  SessionTest { mock, mixer }
}

/// Waits until `check` is true, for some seconds.
pub(super) async fn wait_for(app: &Arc<Mutex<App>>, mut check: impl FnMut(&mut App) -> bool) {
  for _ in 0..500 {
    if check(&mut *app.lock().await) {
      return;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  panic!("nothing happened");
}
