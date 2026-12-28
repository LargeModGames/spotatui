//! Publish a prepared source and retire its predecessor on the serial pump.

use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "local-files")]
use tokio::sync::Mutex;
use tokio::sync::MutexGuard;

use super::player::{LocalPlayer, PreparedStream};
use crate::core::app::App;
#[cfg(feature = "local-files")]
use crate::core::i18n::Strings;
use crate::core::source::Source;
#[cfg(feature = "local-files")]
use crate::infra::network::IoEvent;

pub(crate) enum StartError {
  Playback(anyhow::Error),
  Output(anyhow::Error),
  OutputTask(tokio::task::JoinError),
  #[cfg(feature = "local-files")]
  Task(tokio::task::JoinError),
}

type Publish = Box<dyn FnOnce(&mut App, Arc<LocalPlayer>) + Send + Sync>;

pub(crate) struct PreparedStart {
  pub generation: u64,
  pub source: Source,
  pub player: Arc<LocalPlayer>,
  pub paused: bool,
  pub publish: Publish,
}

impl PreparedStart {
  #[cfg(feature = "local-files")]
  pub(crate) async fn submit(self, app: &Mutex<App>, restoring: bool) {
    if restoring {
      app
        .lock()
        .await
        .dispatch_without_spinner(IoEvent::CommitDecodedRestore(self));
    } else {
      self.commit(&mut *app.lock().await);
    }
  }

  pub(crate) fn commit(self, guard: &mut App) {
    if !guard.decoded_start_is_current(self.generation) {
      return;
    }
    // The paused replacement is ready. Keep the Spotify slot visible to the
    // native release decision even if we reused the suspended context's device.
    guard.claim_decoded_sink(self.source);
    #[cfg(feature = "streaming")]
    if guard.queue_now_is_spotify() {
      guard.release_native_for_decoded();
    }
    guard.retire_decoded_playback();
    self.player.set_volume(guard.runtime_state.volume_percent);
    (self.publish)(guard, Arc::clone(&self.player));
    if !self.paused {
      self.player.resume();
    }
  }
}

pub(crate) struct PreparedPlayer {
  pub player: Arc<LocalPlayer>,
  // The caller may still have to wait for the App lock before publishing.
  _start: Option<Arc<()>>,
}

pub(crate) async fn prepare_player(
  mut guard: MutexGuard<'_, App>,
  source: Source,
  queue: Option<(usize, usize)>,
  generation: u64,
  prepared: PreparedStream,
  position_ms: u64,
  open_player: impl FnOnce() -> anyhow::Result<LocalPlayer> + Send + 'static,
) -> Result<Option<PreparedPlayer>, StartError> {
  if !guard.decoded_start_is_current(generation) {
    return Ok(None);
  }
  let previous = guard
    .active_decoded_player()
    .or_else(|| guard.decoded_context_player());
  let mut start = None;
  let player = match previous {
    Some(previous) if !previous.device_lost() => {
      let replacement = previous.prepare_replacement(prepared);
      drop(guard);
      replacement
    }
    previous => {
      if previous.is_none() {
        // With no decoded device to reuse, keep the native ownership rule:
        // claim before parking so native recovery cannot reopen over us.
        start = Some(guard.claim_decoded_start(source, queue));
        #[cfg(feature = "streaming")]
        guard.release_native_for_decoded();
      }
      drop(guard);
      let player = tokio::task::spawn_blocking(open_player)
        .await
        .map_err(StartError::OutputTask)?
        .map_err(StartError::Output)?;
      player.with_prepared(prepared)
    }
  }
  .map_err(StartError::Playback)?;

  let player = Arc::new(player);
  if position_ms > 0 {
    // A seek waits for the audio callback. The replacement is still private
    // and paused, so neither the App lock nor the live player is involved.
    let target = Arc::clone(&player);
    let _ =
      tokio::task::spawn_blocking(move || target.seek(Duration::from_millis(position_ms))).await;
  }
  Ok(Some(PreparedPlayer {
    player,
    _start: start,
  }))
}

#[cfg(feature = "local-files")]
pub(crate) async fn report_start_error(
  app: &Mutex<App>,
  generation: u64,
  message: impl FnOnce(&Strings) -> String,
) {
  let mut guard = app.lock().await;
  if guard.decoded_start_is_current(generation) {
    let message = message(guard.strings());
    guard.set_status_message(message, 6);
  }
}
