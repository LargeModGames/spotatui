//! The serial IoEvent pump: source routing by URI scheme, the service lane,
//! and the party-relay drain. Every frontend drives `App` through this.

#[cfg(test)]
use crate::core::app::SPOTIFY_NOT_CONNECTED_STATUS;
use crate::core::queue::{
  missing_source_feature, queue_item_source, source_available, QueueItemSource,
};
use crate::infra::network::{IoEvent, Network};

#[cfg(feature = "internet-radio")]
type RadioRestoreItem = crate::infra::radio::dispatch::RadioTuneIn;
#[cfg(not(feature = "internet-radio"))]
type RadioRestoreItem = ();
pub(super) type RadioRestore = tokio::task::JoinSet<RadioRestoreItem>;

/// Signalled after the pump runs an event, so a frontend that pushes its
/// changes (the GUI) does not wait for its next tick to show the result.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub(super) fn events_handled() -> &'static tokio::sync::Notify {
  static HANDLED: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
  HANDLED.get_or_init(tokio::sync::Notify::new)
}

/// The URI a `StartPlayback` addresses: the context, or the head of the list.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn start_playback_uri(event: &IoEvent) -> Option<&str> {
  match event {
    IoEvent::StartPlayback(Some(uri), _, _) => Some(uri),
    IoEvent::StartPlayback(None, Some(uris), _) => uris.first().map(String::as_str),
    _ => None,
  }
}

/// Local and radio starts retire the previous session or queue slot when ready.
/// Bypass the queue and foreign-start teardown arms while they prepare.
#[cfg(any(feature = "local-files", feature = "internet-radio"))]
#[cfg_attr(not(any(feature = "tui", feature = "gui", test)), allow(dead_code))]
async fn route_decoded_handoff(
  app: &std::sync::Arc<tokio::sync::Mutex<crate::core::app::App>>,
  event: &IoEvent,
) -> bool {
  let Some(uri) = start_playback_uri(event) else {
    return false;
  };
  {
    let guard = app.lock().await;
    if guard.active_decoded_player().is_none() && !guard.queue_now_is_spotify() {
      return false;
    }
  }
  match uri {
    #[cfg(feature = "local-files")]
    uri if uri.starts_with("file:") => {
      crate::infra::local::dispatch::route_local_event(app, event).await
    }
    #[cfg(feature = "internet-radio")]
    uri if crate::infra::radio::is_radio_uri(uri) => {
      crate::infra::radio::dispatch::route_radio_event(app, event).await
    }
    _ => false,
  }
}

/// Whether some router or the Spotify session will start `event`; a start
/// nobody takes must not reach the routers, whose foreign-start arms tear the
/// audible player down.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn start_playback_has_taker(event: &IoEvent, spotify_session: bool) -> bool {
  match event {
    IoEvent::StartPlayback(None, None, None) => true,
    IoEvent::StartPlayback(..) => match start_playback_uri(event) {
      // Radio is never queued, so `queue_item_source` does not know its scheme.
      Some(uri) if uri.starts_with("radio:") => cfg!(feature = "internet-radio"),
      Some(uri) => match queue_item_source(uri) {
        QueueItemSource::Spotify => spotify_session,
        source => source_available(source),
      },
      None => spotify_session,
    },
    _ => true,
  }
}

/// Why the gate dropped a start: the source feature this build lacks, else
/// the missing Spotify session.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn dropped_start_status(event: &IoEvent, strings: &crate::core::i18n::Strings) -> String {
  if start_playback_uri(event).is_some_and(|uri| uri.starts_with("applemusic:"))
    && !cfg!(target_os = "macos")
  {
    return strings.status.runtime.apple_music_needs_macos.to_string();
  }
  let missing_feature = match start_playback_uri(event) {
    Some(uri) if uri.starts_with("radio:") => {
      (!cfg!(feature = "internet-radio")).then_some("internet-radio")
    }
    Some(uri) => missing_source_feature(uri),
    None => None,
  };
  match missing_feature {
    Some(feature) => strings.status.runtime.feature_missing(feature),
    None => strings.status.app.spotify_not_connected.to_string(),
  }
}

/// The Spotify lane: one ordered worker, so a tool call behind a library crawl
/// finds the index built, beside the pump instead of on it.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
async fn run_spotify_lane(mut lane_rx: tokio::sync::mpsc::UnboundedReceiver<(IoEvent, Network)>) {
  while let Some((io_event, mut lane)) = lane_rx.recv().await {
    lane.handle_network_event(io_event).await;
    events_handled().notify_one();
    // A window that opened on the way: the pump holds these back and flushes
    // them to this lane again when it ends.
    lane.flush_deferred().await;
  }
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
struct HeldTransport {
  owner: crate::core::app::PlaybackOwner,
  replay_seq: Option<u64>,
  captured_target: Option<Option<crate::core::app::SpotifyCommandTarget>>,
  _guard: Option<crate::infra::network::OutstandingSeqGuard>,
  event: IoEvent,
}

/// Keep deferred replays sorted ahead of newer ordinary transports so an
/// older deferred seek/skip never runs after a newer transport or replay.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn insert_held_transport(
  held: &mut std::collections::VecDeque<HeldTransport>,
  item: HeldTransport,
) {
  match item.replay_seq {
    Some(seq) => {
      let pos = held.iter().position(|existing| match existing.replay_seq {
        Some(existing_seq) => existing_seq > seq,
        None => true,
      });
      match pos {
        Some(idx) => held.insert(idx, item),
        None => held.push_back(item),
      }
    }
    None => held.push_back(item),
  }
}

// CLI mode never starts the pump; only a frontend launch does.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub(super) async fn start_tokio(
  io_rx: std::sync::mpsc::Receiver<IoEvent>,
  network: &mut Network,
  mut radio_restore: RadioRestore,
) {
  // Bridge the sync dispatch channel onto the async runtime: a dedicated
  // thread does blocking recv() and forwards into a tokio channel the pump can
  // await, replacing the old try_recv() + 5ms sleep poll (which added 0-5ms
  // latency to every event and busy-woke the task while idle).
  let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<IoEvent>();
  std::thread::spawn(move || {
    while let Ok(io_event) = io_rx.recv() {
      if bridge_tx.send(io_event).is_err() {
        break;
      }
    }
  });

  // Party relay messages used to piggyback on the 5ms poll loop; with the pump
  // parked on recv(), drain them on an interval instead.
  let mut party_poll = tokio::time::interval(std::time::Duration::from_millis(25));
  party_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

  // Spotify-bound events that meet a rate limit are held back on the
  // `Network` and flushed here when the window ends, so the pump never sleeps.
  network.defers_rate_limited = true;
  // Music commands run on this router's own worker, never on the pump.
  #[cfg(all(feature = "apple-music", target_os = "macos"))]
  let apple_music = crate::infra::apple_music::dispatch::Router::new(&network.app);
  let (lane_tx, lane_rx) = tokio::sync::mpsc::unbounded_channel();
  tokio::spawn(run_spotify_lane(lane_rx));
  let (flush_tx, mut flush_rx) =
    tokio::sync::mpsc::unbounded_channel::<crate::infra::network::DeferredFlushBatch>();
  #[cfg(all(test, feature = "spotify-session"))]
  let test_session = crate::infra::spotify::session::try_current();
  tokio::spawn(async move {
    let run = async move {
      while let Some(batch) = flush_rx.recv().await {
        batch.run().await;
      }
    };
    #[cfg(all(test, feature = "spotify-session"))]
    if let Some(session) = test_session {
      crate::infra::spotify::session::with_test_session(session, run).await;
      return;
    }
    run.await;
  });
  let mut held_transports: std::collections::VecDeque<HeldTransport> =
    std::collections::VecDeque::new();
  let mut bridge_closed = false;
  let outstanding_notify = std::sync::Arc::clone(network.outstanding_notify());

  loop {
    let mut ready_held: Option<(IoEvent, Option<crate::infra::network::OutstandingSeqGuard>)> =
      None;
    while let Some(front) = held_transports.front() {
      let owner_now = network.app.lock().await.playback_owner();
      if !crate::infra::network::owner_still_owns(front.owner, owner_now) {
        let dropped = held_transports.pop_front().unwrap();
        if let IoEvent::DeferredReplay { id, .. } = &dropped.event {
          network.discard_verified_target(*id);
        }
        let mut app = network.app.lock().await;
        app.is_loading = false;
        if matches!(dropped.event, IoEvent::ChangeVolume(_)) {
          app.cancel_volume_change();
        }
        app.note_display_changes();
        events_handled().notify_one();
        continue;
      }
      let blocked = match front.replay_seq {
        Some(seq) => network.has_older_outstanding_deferred_for(seq, owner_now),
        None => network.has_outstanding_deferred_for(owner_now),
      };
      if blocked {
        break;
      }
      let popped = held_transports.pop_front().unwrap();
      if let Some(target) = popped.captured_target {
        network.enqueue_deferred_captured(popped.event, popped.owner, target);
        continue;
      }
      ready_held = Some((popped.event, popped._guard));
      break;
    }

    let (io_event, mut held_guard, from_held) = if let Some((held, guard)) = ready_held {
      (held, guard, true)
    } else {
      let deferred_deadline = network.deferred_deadline();
      if bridge_closed && held_transports.is_empty() && deferred_deadline.is_none() {
        break;
      }
      tokio::select! {
        maybe_event = bridge_rx.recv(), if !bridge_closed => match maybe_event {
          Some(io_event) => (io_event, None, false),
          None => {
            bridge_closed = true;
            if held_transports.is_empty() && deferred_deadline.is_none() {
              break;
            }
            continue;
          }
        },
        _ = outstanding_notify.notified(), if !held_transports.is_empty() => {
          continue;
        }
        _ = party_poll.tick(), if network.party_incoming_rx.is_some() => {
          network.process_party_messages().await;
          continue;
        }
        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(
          deferred_deadline.unwrap_or_else(std::time::Instant::now)
        )), if deferred_deadline.is_some() => {
          if let Some(batch) = network.take_deferred_flush() {
            let _ = flush_tx.send(batch);
          }
          continue;
        }
        restored = radio_restore.join_next(), if !radio_restore.is_empty() => {
          #[cfg(feature = "internet-radio")]
          if let Some(Ok(tune_in)) = restored {
            crate::infra::radio::dispatch::finish_radio(&network.app, tune_in).await;
            network.app.lock().await.note_display_changes();
            events_handled().notify_one();
          }
          #[cfg(not(feature = "internet-radio"))]
          let _ = restored;
          continue;
        }
      }
    };

    #[cfg(feature = "local-files")]
    let io_event = match io_event {
      IoEvent::CommitDecodedRestore(ready) => {
        let mut app = network.app.lock().await;
        ready.commit(&mut app);
        app.note_display_changes();
        events_handled().notify_one();
        continue;
      }
      event => event,
    };

    // Unwrap automatic decoded transports before lane and auth classification.
    // A ready handoff replaces the player identity. A failed one keeps it.
    #[cfg(feature = "audio-decode-queue")]
    let io_event = match io_event {
      IoEvent::DecodedFollowup(previous, event) => {
        let mut app = network.app.lock().await;
        if !app
          .active_decoded_player()
          .is_some_and(|player| std::ptr::eq(previous.as_ptr(), std::sync::Arc::as_ptr(player)))
        {
          app.is_loading = false;
          continue;
        }
        *event
      }
      event => event,
    };

    // Keep newer transports and newer deferred replays behind any older
    // deferred transport (queued in `network.deferred`, flushing in
    // `flush_tx`, or replaying on the pump) for the same playback owner.
    // Non-transport events, cross-source starts, and missing-target replays
    // proceed immediately.
    let replay_seq = match &io_event {
      IoEvent::DeferredReplay { id, .. } => network.deferred_replay_seq(*id),
      IoEvent::DeferredTransport { seq, .. } => Some(*seq),
      _ => None,
    };
    let deferred_owner = match &io_event {
      IoEvent::DeferredReplay { id, .. } => network.deferred_replay_owner(*id),
      IoEvent::DeferredTransport { owner, .. } => Some(*owner),
      _ => None,
    };
    let mut _outstanding_guard = held_guard
      .take()
      .or_else(|| Some(network.claim_outstanding_guard(replay_seq)));
    let is_deferred_item = matches!(
      io_event,
      IoEvent::DeferredReplay { .. } | IoEvent::DeferredTransport { .. }
    );
    let cross_source_start =
      start_playback_uri(&io_event).is_some_and(|uri| !uri.starts_with("spotify:"));
    if !from_held
      && !cross_source_start
      && Network::event_is_transport(&io_event)
      && (!is_deferred_item || replay_seq.is_some())
      && (is_deferred_item || network.has_any_outstanding_deferred() || !held_transports.is_empty())
    {
      let owner_now = network.app.lock().await.playback_owner();
      let blocked = match replay_seq {
        Some(seq) => {
          deferred_owner.is_some_and(|o| crate::infra::network::owner_still_owns(o, owner_now))
            && network.has_older_outstanding_deferred_for(seq, owner_now)
        }
        None => {
          if network.bypasses_transport_hold(&io_event).await {
            false
          } else {
            held_transports
              .iter()
              .any(|h| crate::infra::network::owner_still_owns(h.owner, owner_now))
              || network.has_outstanding_deferred_for(owner_now)
          }
        }
      };
      if blocked {
        let hold_owner = deferred_owner.unwrap_or(owner_now);
        let captured_target = network
          .capture_seek_or_skip_target(&io_event, owner_now)
          .await;
        insert_held_transport(
          &mut held_transports,
          HeldTransport {
            owner: hold_owner,
            replay_seq,
            captured_target,
            _guard: _outstanding_guard.take(),
            event: io_event,
          },
        );
        continue;
      }
    }

    // Reject missing-target replays and mismatched deferred transports before
    // source routers inspect them, so a newly active local/decoded source cannot
    // execute a stale Spotify control event.
    let (io_event, replay_id, deferred_transport) = match io_event {
      IoEvent::DeferredReplay { id, event } => {
        if !network.accept_deferred_replay(id).await {
          network.app.lock().await.note_display_changes();
          events_handled().notify_one();
          continue;
        }
        (*event, Some(id), None)
      }
      IoEvent::DeferredTransport { owner, seq, event } => {
        let owner_matches = {
          let mut app = network.app.lock().await;
          let owner_now = app.playback_owner();
          if !crate::infra::network::owner_still_owns(owner, owner_now) {
            app.is_loading = false;
            if matches!(*event, IoEvent::ChangeVolume(_)) {
              app.cancel_volume_change();
            }
            app.note_display_changes();
            false
          } else {
            true
          }
        };
        if !owner_matches {
          events_handled().notify_one();
          continue;
        }
        (*event, None, Some((owner, seq)))
      }
      event => (event, None, None),
    };

    // Source-agnostic service events (lyrics, cover art, telemetry,
    // announcements, friends, stats/recap) only touch `App` and their own HTTP
    // clients — never the Spotify login or `Network` state — so they
    // run concurrently on a detached task instead of queueing behind
    // rate-limited Spotify calls on this serial pump (and vice versa). The one
    // Spotify call here, the lyrics of a Spotify track, goes through the free
    // request funnel, so it keeps the shared rate window and the deadline.
    if Network::runs_on_service_lane(&io_event) {
      let mut service_network = Network::new(None, &network.app);
      tokio::spawn(async move {
        service_network.handle_network_event(io_event).await;
        events_handled().notify_one();
      });
      continue;
    }

    // Slow Spotify work that needs no order against transport events: a crawl
    // or a catalogue lookup must not hold a Qobuz skip or a seek behind it. A
    // rate-limit window holds it back here, so one flusher keeps the order.
    if Network::runs_on_spotify_lane(&io_event) {
      if let Some(io_event) = network.hold_back_if_rate_limited(io_event).await {
        let _ = lane_tx.send((io_event, network.spotify_lane_network()));
      }
      continue;
    }

    {
      if !start_playback_has_taker(&io_event, network.spotify.is_some()) {
        if let Some(id) = replay_id {
          network.discard_verified_target(id);
        }
        let mut app = network.app.lock().await;
        let message = dropped_start_status(&io_event, app.strings());
        app.set_status_message(message, 6);
        app.is_loading = false;
        continue;
      }
      #[cfg(feature = "internet-radio")]
      if !radio_restore.is_empty() && io_event.supersedes_radio_restore() {
        // Startup has only one saved station. Dropping its join set aborts
        // the work and discards even a result that is already ready. A result
        // the pump took first meets the request count in `finish_radio`.
        radio_restore = RadioRestore::new();
      }
      // A new explicit start can overtake a local startup restore off the pump.
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      if start_playback_uri(&io_event).is_some() || matches!(io_event, IoEvent::AdvanceNativeQueue)
      {
        network.app.lock().await.begin_decoded_start();
      }
      // The Apple Music router runs before every other router: while Music owns
      // playback it takes the transport events, and it holds a start for
      // another player back until Music acknowledges a pause or a failure
      // proves that its Apple Event was not delivered. That start
      // comes back here as `AppleMusicHandoff` and meets the claim gate again.
      #[cfg(all(feature = "apple-music", target_os = "macos"))]
      let io_event = {
        let Some(io_event) = apple_music.route_apple_music_event(io_event).await else {
          if let Some(id) = replay_id {
            network.discard_verified_target(id);
          }
          let mut app = network.app.lock().await;
          app.is_loading = false;
          app.note_display_changes();
          continue;
        };
        if !start_playback_has_taker(&io_event, network.spotify.is_some()) {
          if let Some(id) = replay_id {
            network.discard_verified_target(id);
          }
          let mut app = network.app.lock().await;
          let message = dropped_start_status(&io_event, app.strings());
          app.set_status_message(message, 6);
          app.is_loading = false;
          continue;
        }
        io_event
      };
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      let handled_handoff = route_decoded_handoff(&network.app, &io_event).await;
      #[cfg(not(any(feature = "local-files", feature = "internet-radio")))]
      let handled_handoff = false;
      // The queue handles its slot's transport controls and relinquishes it on
      // unrelated starts, except when the destination handles its own handoff.
      let handled_before_sources = handled_handoff
        || crate::infra::queue::dispatch::route_queue_event(&network.app, &io_event).await;
      // Local-file playback is intercepted before the Spotify network so the
      // network stays Spotify-only (see infra::local::dispatch).
      let handled_locally = !handled_before_sources && {
        #[cfg(feature = "local-files")]
        {
          crate::infra::local::dispatch::route_local_event(&network.app, &io_event).await
        }
        #[cfg(not(feature = "local-files"))]
        {
          false
        }
      };
      // Subsonic is intercepted after local and before the Spotify network. A
      // `subsonic:` URI falls through the local dispatch (its `is_file_uri` is
      // false) and is caught here (see infra::subsonic::dispatch). Skipped when
      // local already consumed the event.
      #[cfg(feature = "subsonic")]
      let handled_subsonic = !handled_before_sources
        && !handled_locally
        && crate::infra::subsonic::dispatch::route_subsonic_event(&network.app, &io_event).await;
      #[cfg(not(feature = "subsonic"))]
      let handled_subsonic = false;
      // Qobuz is intercepted after Subsonic. A `qobuz:` URI falls through the
      // earlier dispatches and is caught here (see infra::qobuz::dispatch).
      #[cfg(feature = "qobuz")]
      let handled_qobuz = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && crate::infra::qobuz::dispatch::route_qobuz_event(&network.app, &io_event).await;
      #[cfg(not(feature = "qobuz"))]
      let handled_qobuz = false;
      // Internet radio is intercepted last before the Spotify network. A
      // `radio:` URI falls through both earlier dispatches and is caught here
      // (see infra::radio::dispatch). Skipped when already consumed.
      #[cfg(feature = "internet-radio")]
      let handled_radio = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && crate::infra::radio::dispatch::route_radio_event(&network.app, &io_event).await;
      #[cfg(not(feature = "internet-radio"))]
      let handled_radio = false;
      // YouTube is intercepted last before the Spotify network. A `youtube:`
      // URI falls through the three earlier dispatches and is caught here
      // (see infra::youtube::dispatch). Skipped when already consumed.
      #[cfg(feature = "youtube")]
      let handled_youtube = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && !handled_radio
        && crate::infra::youtube::dispatch::route_youtube_event(&network.app, &io_event).await;
      #[cfg(not(feature = "youtube"))]
      let handled_youtube = false;
      if !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && !handled_radio
        && !handled_youtube
      {
        let io_event = match (replay_id, deferred_transport) {
          (Some(id), _) => IoEvent::DeferredReplay {
            id,
            event: Box::new(io_event),
          },
          (None, Some((owner, seq))) => IoEvent::DeferredTransport {
            owner,
            seq,
            event: Box::new(io_event),
          },
          (None, None) => io_event,
        };
        network.handle_network_event(io_event).await;
      } else {
        if let Some(id) = replay_id {
          network.discard_verified_target(id);
        }
        // A routed event skips the network handler's spinner cleanup.
        let mut app = network.app.lock().await;
        match Network::source_track_table_load_epoch(&io_event) {
          Some(epoch) => app.finish_source_track_table_load(epoch),
          None => app.is_loading = false,
        }
        app.note_display_changes();
      }
    }
    network.process_party_messages().await;
    events_handled().notify_one();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_bare_resume_always_has_a_taker() {
    let resume = IoEvent::StartPlayback(None, None, None);

    assert!(start_playback_has_taker(&resume, false));
    assert!(start_playback_has_taker(&resume, true));
  }

  #[test]
  fn a_spotify_start_needs_a_session() {
    let start = IoEvent::StartPlayback(None, Some(vec!["spotify:track:x".to_string()]), Some(0));

    assert!(start_playback_has_taker(&start, true));
    assert!(!start_playback_has_taker(&start, false));
  }

  #[test]
  fn an_empty_start_has_no_taker_without_a_session() {
    let empty = IoEvent::StartPlayback(None, Some(vec![]), Some(0));

    assert!(!start_playback_has_taker(&empty, false));
  }

  #[cfg(feature = "local-files")]
  #[test]
  fn a_local_start_has_a_taker_without_a_session() {
    let list = IoEvent::StartPlayback(None, Some(vec!["file:///a.mp3".to_string()]), Some(0));
    let context = IoEvent::StartPlayback(Some("file:///album".to_string()), None, None);

    assert!(start_playback_has_taker(&list, false));
    assert!(start_playback_has_taker(&context, false));
  }

  #[cfg(feature = "internet-radio")]
  #[test]
  fn a_radio_start_has_a_taker_without_a_session() {
    let start = IoEvent::StartPlayback(Some("radio:https://x.example/s".to_string()), None, None);

    assert!(start_playback_has_taker(&start, false));
  }

  #[cfg(not(feature = "local-files"))]
  #[test]
  fn a_compiled_out_source_has_no_taker_and_names_the_feature() {
    let start = IoEvent::StartPlayback(None, Some(vec!["file:///a.mp3".to_string()]), Some(0));

    assert!(!start_playback_has_taker(&start, true));
    assert!(dropped_start_status(&start, &crate::core::i18n::EN).contains("`local-files`"));
  }

  #[test]
  fn an_apple_music_start_never_needs_a_spotify_session() {
    let start = IoEvent::StartPlayback(
      None,
      Some(vec!["applemusic:0123456789ABCDEF".to_string()]),
      Some(0),
    );
    let available = cfg!(all(feature = "apple-music", target_os = "macos"));

    assert_eq!(start_playback_has_taker(&start, false), available);
    assert_eq!(start_playback_has_taker(&start, true), available);
    if !cfg!(target_os = "macos") {
      assert_eq!(
        dropped_start_status(&start, &crate::core::i18n::EN),
        "Apple Music playback needs macOS"
      );
    } else if !available {
      assert!(dropped_start_status(&start, &crate::core::i18n::EN).contains("`apple-music`"));
    }
  }

  #[test]
  fn a_spotify_start_without_a_session_reports_the_missing_session() {
    let start = IoEvent::StartPlayback(None, Some(vec!["spotify:track:x".to_string()]), Some(0));

    assert_eq!(
      dropped_start_status(&start, &crate::core::i18n::EN),
      SPOTIFY_NOT_CONNECTED_STATUS
    );
  }

  #[test]
  fn a_non_start_event_always_has_a_taker() {
    assert!(start_playback_has_taker(&IoEvent::NextTrack, false));
  }

  #[cfg(feature = "internet-radio")]
  #[tokio::test]
  async fn a_playback_request_cancels_an_in_flight_radio_restore() {
    use crate::core::app::App;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{oneshot, Mutex};

    let (pump_tx, pump_rx) = std::sync::mpsc::channel();
    let app = Arc::new(Mutex::new(App::default()));
    let mut network = Network::new(None, &app);
    let mut restore = RadioRestore::new();
    let (started, running) = oneshot::channel();
    let (cancelled, finished) = oneshot::channel::<()>();
    restore.spawn(async move {
      let _cancelled = cancelled;
      started.send(()).unwrap();
      std::future::pending().await
    });
    running.await.unwrap();
    let pump = tokio::spawn(async move { start_tokio(pump_rx, &mut network, restore).await });

    pump_tx
      .send(IoEvent::StartPlayback(None, None, None))
      .unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(2), finished)
      .await
      .unwrap()
      .is_err());
    drop(pump_tx);
    pump.await.unwrap();
    assert!(!app.lock().await.decoded_sink_claimed());
  }

  #[tokio::test]
  async fn a_stale_source_playlist_load_leaves_the_search_spinner_in_place() {
    use crate::core::app::{App, TrackTableContext};
    use crate::core::user_config::UserConfig;
    use std::sync::{mpsc::channel, Arc};
    use tokio::sync::Mutex;

    let (app_tx, app_rx) = channel();
    let mut app = App::new(app_tx, UserConfig::new(), None);
    app.open_source_playlist_tracks("subsonic:playlist:1".into());
    assert!(!app.is_loading);
    app.set_track_table(Vec::new(), TrackTableContext::SavedTracks);
    let rev = app.source_revision();
    app.dispatch(IoEvent::GetSubsonicSearchResults("new search".into(), rev));

    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(None, &app);
    let (pump_tx, pump_rx) = channel();
    pump_tx.send(app_rx.try_recv().unwrap()).unwrap();
    drop(pump_tx);

    start_tokio(pump_rx, &mut network, RadioRestore::new()).await;

    assert!(app.lock().await.is_loading);
  }

  #[tokio::test]
  async fn the_pump_ends_a_source_playlist_loading_flag_when_the_load_finishes() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::sync::{mpsc::channel, Arc};
    use tokio::sync::Mutex;

    let (app_tx, app_rx) = channel();
    let mut app = App::new(app_tx, UserConfig::new(), None);
    app.open_source_playlist_tracks("subsonic:playlist:1".into());
    assert!(app.is_source_track_table_loading());

    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(None, &app);
    let (pump_tx, pump_rx) = channel();
    pump_tx.send(app_rx.try_recv().unwrap()).unwrap();
    drop(pump_tx);

    start_tokio(pump_rx, &mut network, RadioRestore::new()).await;

    assert!(!app.lock().await.is_source_track_table_loading());
  }

  #[cfg(feature = "gui")]
  #[tokio::test]
  async fn a_spotify_start_without_a_session_pushes_the_status_channel() {
    use crate::core::app::{App, SPOTIFY_NOT_CONNECTED_STATUS};
    use crate::core::user_config::UserConfig;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    let (app_tx, _app_rx) = std::sync::mpsc::channel();
    let app = App::new(app_tx, UserConfig::new(), None);
    let before = app.display_revisions();
    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(None, &app);
    let (pump_tx, pump_rx) = std::sync::mpsc::channel();
    pump_tx
      .send(IoEvent::StartPlayback(
        None,
        Some(vec!["spotify:track:x".to_string()]),
        Some(0),
      ))
      .unwrap();
    drop(pump_tx);

    start_tokio(pump_rx, &mut network, RadioRestore::new()).await;

    let app = app.lock().await;
    let status = crate::gui::protocol::pushed(
      &crate::gui::protocol::diff(&before, &app, crate::core::i18n::Language::En),
      "status",
    );
    assert_eq!(status["payload"]["message"], SPOTIFY_NOT_CONNECTED_STATUS);
    assert_eq!(status["payload"]["is_error"], false);
  }

  #[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
  #[tokio::test]
  async fn a_routed_event_runs_while_the_dj_crawl_is_in_flight() {
    use crate::core::app::{App, DisplayDomain};
    use crate::core::user_config::UserConfig;
    use crate::infra::network::metadata::tests::fake_spotify_login;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Mutex;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
      let (_stream, _) = listener.accept().await.unwrap();
      tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let (app_tx, _app_rx) = std::sync::mpsc::channel();
    let mut app = App::new(
      app_tx,
      UserConfig::new(),
      Some(std::time::SystemTime::now()),
    );
    app.is_streaming_active = true;
    app.native_track_info = Some(crate::core::app::NativeTrackInfo {
      name: "Suspended".to_string(),
      ..Default::default()
    });
    app.claim_decoded_sink(crate::core::source::Source::Qobuz);
    app.note_display_changes();
    let seen = app.display_revisions().get(DisplayDomain::Playback);
    let app = Arc::new(Mutex::new(app));
    let (spotify, _fake) = fake_spotify_login(base_url);
    let mut network = Network::new(Some(spotify), &app);
    let (pump_tx, pump_rx) = std::sync::mpsc::channel();
    pump_tx.send(IoEvent::DjIndexLibrary).unwrap();
    pump_tx.send(IoEvent::FinishNativeQueue).unwrap();
    drop(pump_tx);

    tokio::time::timeout(
      Duration::from_secs(2),
      start_tokio(pump_rx, &mut network, RadioRestore::new()),
    )
    .await
    .expect("the crawl must not hold the pump");

    assert_eq!(
      app
        .lock()
        .await
        .display_revisions()
        .get(DisplayDomain::Playback),
      seen + 1
    );
    tokio::time::timeout(Duration::from_secs(2), async {
      while !app.lock().await.dj.library_indexing {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    })
    .await
    .expect("the crawl runs on the lane");
    server.abort();
  }

  #[cfg(all(feature = "local-files", feature = "internet-radio"))]
  mod decoded_handoff {
    use super::*;
    use crate::core::app::App;
    use crate::core::queue::SuspendedContext;
    use crate::core::source::Source;
    use crate::core::test_helpers::queued_track;
    use crate::infra::audio::{write_wav, LocalPlayer};
    use crate::infra::local::LocalPlaybackState;
    use crate::infra::queue::{DecodedQueuePlayback, QueueNowPlaying};
    use std::path::Path;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    fn local_session(player: &Arc<LocalPlayer>) -> App {
      let mut app = App::default();
      app.runtime_state.volume_percent = 100;
      app.local_playback = Some(LocalPlaybackState {
        player: Arc::clone(player),
        queue: vec!["file:///playing.wav".into()],
        index: 0,
        name: "Playing".into(),
        generated_name: None,
        artists: String::new(),
        album: String::new(),
        duration_ms: 1_000,
        advancing: false,
        shuffle_backup: None,
        failed_since_played: Default::default(),
        resume_at: None,
      });
      app.claim_decoded_sink(Source::Local);
      app
    }

    fn with_queue_slot(mut app: App, player: &Arc<LocalPlayer>) -> App {
      app.local_playback.as_mut().unwrap().advancing = true;
      app.queue_suspended = Some(SuspendedContext::Local {
        resume_index: Some(0),
        resume_position_ms: 0,
      });
      app.queue_now = Some(QueueNowPlaying::Decoded(DecodedQueuePlayback {
        player: Arc::clone(player),
        track: queued_track("file:///queued.wav", "Queued"),
        advancing: false,
        fetch_id: 0,
        #[cfg(feature = "queue-download")]
        tempfile: None,
        #[cfg(feature = "queue-download")]
        abort_handle: None,
        quality: None,
      }));
      app
    }

    async fn run_events(app: App, events: impl IntoIterator<Item = IoEvent>) -> Arc<Mutex<App>> {
      let app = Arc::new(Mutex::new(app));
      let mut network = Network::new(None, &app);
      let (tx, rx) = std::sync::mpsc::channel();
      for event in events {
        tx.send(event).unwrap();
      }
      drop(tx);
      start_tokio(rx, &mut network, RadioRestore::new()).await;
      app
    }

    fn start_file(path: &Path) -> IoEvent {
      let uri = url::Url::from_file_path(path).unwrap().to_string();
      IoEvent::StartPlayback(Some(uri), None, None)
    }

    #[cfg(feature = "streaming")]
    fn with_spotify_queue_slot(player: &Arc<LocalPlayer>) -> App {
      let mut app = with_queue_slot(local_session(player), player);
      player.pause();
      app.queue_now = Some(QueueNowPlaying::Spotify {
        track: queued_track("spotify:track:queued", "Queued Spotify"),
      });
      app.native_is_playing = Some(true);
      app.set_native_playback_intent(true);
      app
    }

    #[cfg(feature = "streaming")]
    #[tokio::test]
    async fn decoded_handoff_releases_the_spotify_queue_over_a_suspended_local_session() {
      let (player, _output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let next = dir.path().join("next.wav");
      write_wav(&next, 44_100, 44_100);

      let app = run_events(with_spotify_queue_slot(&player), [start_file(&next)]).await;
      let app = app.lock().await;
      assert!(app.local_playback.as_ref().unwrap().queue[0].ends_with("/next.wav"));
      assert!(!app.queue_owns_playback());
      assert_eq!(app.native_is_playing, Some(false));
    }

    #[cfg(feature = "streaming")]
    #[tokio::test]
    async fn decoded_handoff_keeps_the_spotify_queue_when_the_new_file_cannot_play() {
      let (player, _output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let corrupt = dir.path().join("corrupt.wav");
      std::fs::write(&corrupt, b"not an audio file").unwrap();

      let app = run_events(with_spotify_queue_slot(&player), [start_file(&corrupt)]).await;
      let app = app.lock().await;
      assert!(app.queue_now_is_spotify());
      assert!(app.queue_suspended.is_some());
      assert_eq!(app.native_is_playing, Some(true));
    }

    #[cfg(any(feature = "tui", feature = "gui"))]
    fn saved_file(
      path: &Path,
      position_ms: u64,
    ) -> crate::core::persisted_playback::PersistedPlayback {
      crate::core::persisted_playback::PersistedPlayback::Local {
        queue: vec![url::Url::from_file_path(path).unwrap().to_string()],
        index: 0,
        position_ms,
        paused: true,
        repeat: Default::default(),
        shuffle_on: false,
        shuffle: None,
      }
    }

    #[cfg(any(feature = "tui", feature = "gui"))]
    #[tokio::test]
    async fn a_delayed_startup_restore_does_not_replace_a_manual_start() {
      use crate::core::user_config::StartupBehavior;
      use crate::runtime::startup::prepare_playback_restore;

      let (player, _output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let saved = dir.path().join("saved.wav");
      let manual = dir.path().join("manual.wav");
      write_wav(&saved, 44_100, 44_100);
      write_wav(&manual, 44_100, 44_100);

      let (tx, rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        crate::core::user_config::UserConfig::new(),
        None,
      )));
      let initial = local_session(&player);
      {
        let mut app = app.lock().await;
        app.local_playback = initial.local_playback;
        app.claim_decoded_sink(Source::Local);
      }
      let restore = prepare_playback_restore(
        Arc::clone(&app),
        saved_file(&saved, 0),
        StartupBehavior::Continue,
      )
      .await;

      let (manual_tx, manual_rx) = std::sync::mpsc::channel();
      manual_tx.send(start_file(&manual)).unwrap();
      drop(manual_tx);
      let mut network = Network::new(None, &app);
      start_tokio(manual_rx, &mut network, RadioRestore::new()).await;
      restore.await;
      app.lock().await.close_io_channel();
      start_tokio(rx, &mut network, RadioRestore::new()).await;

      let app = app.lock().await;
      assert!(app.local_playback.as_ref().unwrap().queue[0].ends_with("/manual.wav"));
    }

    #[tokio::test]
    async fn a_radio_startup_restore_leaves_the_browse_rows_in_place() {
      use crate::infra::radio::dispatch::{finish_radio, prepare_radio};

      let mut app = App::default();
      app.track_table.tracks = vec![queued_track("file:///browsed.wav", "Browsed")];
      let requests = app.playback_requests();
      let app = Arc::new(Mutex::new(app));
      let tune_in = prepare_radio(
        queued_track("not-a-radio-uri", "Saved station"),
        true,
        Some(requests),
      )
      .await;
      finish_radio(&app, tune_in).await;

      assert_eq!(app.lock().await.track_table.tracks[0].name, "Browsed");
    }

    #[cfg(any(feature = "tui", feature = "gui"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_startup_restore_does_not_hold_the_app_lock_during_seek() {
      use crate::core::user_config::StartupBehavior;
      use crate::runtime::startup::prepare_playback_restore;
      use std::time::Duration;

      let (player, _output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let saved = dir.path().join("saved.wav");
      write_wav(&saved, 44_100, 44_100);
      let (seeking_tx, seeking_rx) = tokio::sync::oneshot::channel();
      let (finish_tx, finish_rx) = std::sync::mpsc::channel();
      player.probe_seek_for_test(move || {
        seeking_tx.send(()).unwrap();
        finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
      });

      let (tx, rx) = std::sync::mpsc::channel();
      let mut state = App::new(tx, crate::core::user_config::UserConfig::new(), None);
      state.local_playback = local_session(&player).local_playback;
      state.claim_decoded_sink(Source::Local);
      let app = Arc::new(Mutex::new(state));
      let restore = prepare_playback_restore(
        Arc::clone(&app),
        saved_file(&saved, 300),
        StartupBehavior::Continue,
      )
      .await;
      let task = tokio::spawn(restore);
      tokio::time::timeout(Duration::from_secs(5), seeking_rx)
        .await
        .unwrap()
        .unwrap();
      let original_still_current = app.try_lock().ok().map(|app| {
        app
          .active_decoded_player()
          .is_some_and(|current| Arc::ptr_eq(current, &player))
      });
      finish_tx.send(()).unwrap();
      task.await.unwrap();

      assert_eq!(original_still_current, Some(true));
      app.lock().await.close_io_channel();
      start_tokio(rx, &mut Network::new(None, &app), RadioRestore::new()).await;
      let app = app.lock().await;
      let local = app.local_playback.as_ref().unwrap();
      assert!(local.queue[0].ends_with("/saved.wav"));
      assert!(local.player.is_paused());
    }

    #[tokio::test]
    async fn decoded_handoff_keeps_local_playing_when_the_radio_start_fails() {
      let (player, mut output) = LocalPlayer::playing_for_test();
      assert!(output.by_ref().take(1024).any(|sample| sample == 0.25));
      let app = run_events(
        local_session(&player),
        [IoEvent::StartPlayback(
          None,
          Some(vec![
            "radio:https://example.invalid".into(),
            "not-a-station".into(),
          ]),
          Some(1),
        )],
      )
      .await;

      let app = app.lock().await;
      assert!(app
        .local_playback
        .as_ref()
        .is_some_and(|s| Arc::ptr_eq(&s.player, &player)));
      assert!(app.radio_playback.is_none());
      assert_eq!(
        app.status_message(),
        Some(app.strings().status.infra.radio_uri_invalid)
      );
      assert_eq!(player.stop_calls(), 0);
      assert_eq!(output.next(), Some(0.25));
    }

    #[tokio::test]
    async fn decoded_handoff_keeps_the_playing_queue_slot_when_local_decode_fails() {
      let (player, mut output) = LocalPlayer::playing_for_test();
      assert!(output.by_ref().take(1024).any(|sample| sample == 0.25));
      let dir = tempfile::tempdir().unwrap();
      let corrupt = dir.path().join("corrupt.wav");
      std::fs::write(&corrupt, b"not an audio file").unwrap();

      let app = run_events(
        with_queue_slot(local_session(&player), &player),
        [start_file(&corrupt)],
      )
      .await;

      let app = app.lock().await;
      assert!(app.queue_owns_playback());
      assert!(app.queue_suspended.is_some());
      assert!(Arc::ptr_eq(app.active_decoded_player().unwrap(), &player));
      assert!(app
        .status_message()
        .unwrap()
        .contains("decoding audio file"));
      assert_eq!(player.stop_calls(), 0);
      assert_eq!(output.next(), Some(0.25));
    }

    #[tokio::test]
    async fn decoded_handoff_stops_a_shared_queue_player_once_when_local_decode_succeeds() {
      let (player, mut output) = LocalPlayer::playing_for_test();
      assert!(output.by_ref().take(1024).any(|sample| sample == 0.25));
      let dir = tempfile::tempdir().unwrap();
      let next = dir.path().join("next.wav");
      write_wav(&next, 44_100, 44_100);

      let app = run_events(
        with_queue_slot(local_session(&player), &player),
        [
          start_file(&next),
          IoEvent::DecodedFollowup(
            Arc::downgrade(&player),
            Box::new(IoEvent::AdvanceNativeQueue),
          ),
        ],
      )
      .await;

      let app = app.lock().await;
      assert!(!app.queue_owns_playback());
      assert!(app.queue_suspended.is_none());
      // The queued advance was for the outgoing player. If it ran with no
      // queue slot or suspended context, it would release the new sink claim.
      assert!(app.decoded_sink_claimed());
      let replacement = &app.local_playback.as_ref().unwrap().player;
      assert!(!Arc::ptr_eq(replacement, &player));
      assert!(!replacement.is_paused());
      assert!(!replacement.is_finished());
      assert_eq!(player.stop_calls(), 1);
      player.resume(); // a late command on the retired handle is harmless
      assert!(player.is_paused());
      for _ in output.by_ref().take(2048) {}
      assert!(player.is_finished());
      assert!(!replacement.is_finished());
    }

    #[tokio::test]
    async fn decoded_handoff_ignores_prepared_audio_from_a_superseded_start() {
      let (player, mut output) = LocalPlayer::playing_for_test();
      assert!(output.by_ref().take(1024).any(|sample| sample == 0.25));
      let dir = tempfile::tempdir().unwrap();
      let next = dir.path().join("next.wav");
      write_wav(&next, 44_100, 44_100);
      let mut app = local_session(&player);
      let old_generation = app.begin_decoded_start();
      let prepared = LocalPlayer::prepare_file(&next).unwrap();
      app.begin_decoded_start();
      let app = Mutex::new(app);

      let result = crate::infra::audio::handoff::prepare_player(
        app.lock().await,
        Source::Local,
        old_generation,
        prepared,
        0,
        || panic!("a superseded start must not open an audio device"),
      )
      .await;

      assert!(matches!(result, Ok(None)));
      assert_eq!(player.stop_calls(), 0);
      assert_eq!(output.next(), Some(0.25));
    }

    #[tokio::test]
    async fn replayed_spotify_command_drops_before_local_routing_when_local_claims_sink() {
      use crate::core::app::SpotifyCommandTarget;

      let (player, _output) = LocalPlayer::playing_for_test();
      let dir = tempfile::tempdir().unwrap();
      let first = dir.path().join("first.wav");
      let second = dir.path().join("second.wav");
      write_wav(&first, 44_100, 44_100);
      write_wav(&second, 44_100, 44_100);

      let (io_tx, io_rx) = std::sync::mpsc::channel();
      let mut seeded = local_session(&player);
      let first_uri = url::Url::from_file_path(&first).unwrap().to_string();
      let second_uri = url::Url::from_file_path(&second).unwrap().to_string();
      seeded.local_playback.as_mut().unwrap().queue = vec![first_uri, second_uri];
      seeded.is_loading = true;
      let app = Arc::new(Mutex::new(seeded));

      let mut network = Network::new(None, &app);
      network.insert_verified_target_for_test(
        42,
        SpotifyCommandTarget {
          device_id: "device-a".into(),
          item_uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
        },
      );

      io_tx
        .send(IoEvent::DeferredReplay {
          id: 42,
          event: Box::new(IoEvent::NextTrack),
        })
        .unwrap();
      io_tx
        .send(IoEvent::DeferredReplay {
          id: 99,
          event: Box::new(IoEvent::Seek(12_000)),
        })
        .unwrap();
      io_tx
        .send(IoEvent::DeferredTransport {
          owner: crate::core::app::PlaybackOwner::Spotify,
          seq: 1,
          event: Box::new(IoEvent::PausePlayback),
        })
        .unwrap();
      drop(io_tx);

      start_tokio(io_rx, &mut network, RadioRestore::new()).await;

      let app = app.lock().await;
      let local = app.local_playback.as_ref().unwrap();
      assert_eq!(local.index, 0);
      assert!(!local.advancing);
      assert!(!app.is_loading);
      assert_eq!(player.stop_calls(), 0);
      assert!(!player.is_paused());
    }
  }

  #[tokio::test]
  async fn a_routed_event_that_returns_the_sink_moves_the_playback_revision() {
    use crate::core::app::{App, DisplayDomain, NativeTrackInfo};
    use crate::core::user_config::UserConfig;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    let (app_tx, _app_rx) = std::sync::mpsc::channel();
    let mut app = App::new(
      app_tx,
      UserConfig::new(),
      Some(std::time::SystemTime::now()),
    );
    app.is_streaming_active = true;
    app.native_track_info = Some(NativeTrackInfo {
      name: "Suspended".to_string(),
      ..Default::default()
    });
    app.claim_decoded_sink(crate::core::source::Source::Qobuz);
    app.note_display_changes();
    let seen = app.display_revisions().get(DisplayDomain::Playback);
    #[cfg(feature = "gui")]
    let before = app.display_revisions();
    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(None, &app);
    let (pump_tx, pump_rx) = std::sync::mpsc::channel();
    pump_tx.send(IoEvent::FinishNativeQueue).unwrap();
    drop(pump_tx);

    start_tokio(pump_rx, &mut network, RadioRestore::new()).await;

    let app = app.lock().await;
    assert_eq!(
      app.display_revisions().get(DisplayDomain::Playback),
      seen + 1
    );
    assert_eq!(
      crate::infra::media_metadata::current_playback_snapshot(&app).map(|s| s.metadata.title),
      Some("Suspended".to_string())
    );
    #[cfg(feature = "gui")]
    {
      let playback = crate::gui::protocol::pushed(
        &crate::gui::protocol::diff(&before, &app, crate::core::i18n::Language::En),
        "playback",
      );
      assert_eq!(playback["payload"]["item"]["title"], "Suspended");
    }
  }

  #[cfg(all(feature = "tui", feature = "local-files", feature = "spotify-session"))]
  #[tokio::test]
  async fn newer_spotify_transport_waits_for_in_flight_deferred_seek_while_source_events_run() {
    use crate::core::app::App;
    use crate::core::auth::SpotifyLogin;
    use crate::core::user_config::UserConfig;
    use crate::infra::network::requests;
    use crate::infra::spotify::{session, Observer};
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    const TRACK_ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
    const TRACK_URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_seeks = Arc::new(StdMutex::new(Vec::<u64>::new()));
    let seen_seeks_server = Arc::clone(&seen_seeks);
    let server = tokio::spawn(async move {
      for _ in 0..2 {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        if let Some(first_line) = req.lines().next() {
          if let Some(pos_str) = first_line
            .split("position_ms=")
            .nth(1)
            .and_then(|s| s.split(['&', ' ']).next())
          {
            if let Ok(pos) = pos_str.parse::<u64>() {
              seen_seeks_server.lock().unwrap().push(pos);
            }
          }
        }
        let reply = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(reply).await;
      }
    });

    let _fake = requests::fake::use_fake_spotify(format!("http://{addr}/v1/"));
    let mut cluster = librespot_protocol::connect::Cluster::new();
    cluster.active_device_id = "device-a".into();
    cluster
      .player_state
      .mut_or_insert_default()
      .track
      .mut_or_insert_default()
      .uri = TRACK_URI.into();
    cluster.device.insert(
      "device-a".into(),
      librespot_protocol::connect::DeviceInfo {
        device_id: "device-a".into(),
        name: "Desk".into(),
        ..Default::default()
      },
    );
    let observer = Observer::from_cluster_for_test(cluster);
    let test_session = Arc::new(session::SpotifySession::with_observer_for_test(observer));

    session::with_test_session(test_session, async {
      let (io_tx, io_rx) = std::sync::mpsc::channel();
      let mut app = App::new(
        io_tx.clone(),
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      );
      let mut ctx = crate::core::test_helpers::playing_with_art(TRACK_ID, "");
      ctx.device.id = Some("device-a".into());
      app.current_playback_context = Some(ctx);
      app.open_source_playlist_tracks("file:///nonexistent_playlist_dir".into());
      assert!(app.is_source_track_table_loading());
      // Drain the dispatched GetLocalTracks from `open_source_playlist_tracks`
      // so the hook injects it deterministically while Seek(10_000) verifies.
      let source_event = loop {
        match io_rx.try_recv() {
          Ok(ev @ IoEvent::GetLocalTracks(..)) => break ev,
          Ok(_) => continue,
          Err(_) => panic!("expected queued GetLocalTracks"),
        }
      };
      let app = Arc::new(Mutex::new(app));

      let mut network = Network::new(Some(SpotifyLogin::new()), &app);
      network.defers_rate_limited = true;
      network.reset_rate_gate_for_test(std::time::Duration::from_millis(5));
      assert!(network
        .hold_back_if_rate_limited(IoEvent::Seek(10_000))
        .await
        .is_none());

      let replay_gate = Arc::new(tokio::sync::Notify::new());
      network.test_wait_before_replay = Some(Arc::clone(&replay_gate));
      let io_tx_hook = StdMutex::new(Some(io_tx.clone()));
      let source_event = StdMutex::new(Some(source_event));
      network.test_on_target_verify = Some(Arc::new(move |_| {
        // Take and drop the hook's sender on first invocation so bridge EOF
        // isn't held open once the test controller closes `io_tx`.
        if let Some(tx) = io_tx_hook.lock().unwrap().take() {
          // Sent while the deferred Seek(10_000) is verifying and BEFORE
          // DeferredReplay is emitted back to the pump.
          let _ = tx.send(IoEvent::Seek(30_000));
          if let Some(ev) = source_event.lock().unwrap().take() {
            let _ = tx.send(ev);
          }
        }
      }));

      let seen_seeks_check = Arc::clone(&seen_seeks);
      let app_check = Arc::clone(&app);
      let replay_gate_ctrl = Arc::clone(&replay_gate);
      let ctrl = tokio::spawn(async move {
        // Wait for the source event (`GetLocalTracks`) to execute on the pump
        // while `replay_gate` holds back `Seek(10_000)` replay emission and
        // `Seek(30_000)` waits in `held_transports`.
        loop {
          let source_done = !app_check.lock().await.is_source_track_table_loading();
          if source_done {
            assert!(
              seen_seeks_check.lock().unwrap().is_empty(),
              "newer Seek(30_000) must stay blocked while Seek(10_000) is outstanding"
            );
            break;
          }
          tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        replay_gate_ctrl.notify_one();
        // Now wait until both seeks execute on the fake server.
        while seen_seeks_check.lock().unwrap().len() < 2 {
          tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        drop(io_tx);
        app_check.lock().await.close_io_channel();
      });

      let pump_res = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        start_tokio(io_rx, &mut network, RadioRestore::new()),
      )
      .await;
      assert!(
        pump_res.is_ok(),
        "pump must finish before timeout; seen_seeks={:?}, deferred={}",
        *seen_seeks.lock().unwrap(),
        network.has_any_outstanding_deferred()
      );
      tokio::time::timeout(std::time::Duration::from_secs(2), ctrl)
        .await
        .expect("controller timed out")
        .expect("controller assertion failed");
      tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .expect("server timed out")
        .expect("server failed");
      assert_eq!(*seen_seeks.lock().unwrap(), vec![10_000, 30_000]);
    })
    .await;
  }

  #[cfg(all(feature = "tui", feature = "spotify-session"))]
  #[tokio::test]
  async fn newer_deferred_replay_waits_behind_older_queued_seek() {
    use crate::core::app::{App, PlaybackOwner, SpotifyCommandTarget};
    use crate::core::auth::SpotifyLogin;
    use crate::core::user_config::UserConfig;
    use crate::infra::network::requests;
    use crate::infra::spotify::{session, Observer};
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    const TRACK_ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
    const TRACK_URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_seeks = Arc::new(StdMutex::new(Vec::<u64>::new()));
    let seen_seeks_server = Arc::clone(&seen_seeks);
    let server = tokio::spawn(async move {
      for _ in 0..2 {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        if let Some(first_line) = req.lines().next() {
          if let Some(pos_str) = first_line
            .split("position_ms=")
            .nth(1)
            .and_then(|s| s.split(['&', ' ']).next())
          {
            if let Ok(pos) = pos_str.parse::<u64>() {
              seen_seeks_server.lock().unwrap().push(pos);
            }
          }
        }
        let reply = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(reply).await;
      }
    });

    let _fake = requests::fake::use_fake_spotify(format!("http://{addr}/v1/"));
    let mut cluster = librespot_protocol::connect::Cluster::new();
    cluster.active_device_id = "device-a".into();
    cluster
      .player_state
      .mut_or_insert_default()
      .track
      .mut_or_insert_default()
      .uri = TRACK_URI.into();
    cluster.device.insert(
      "device-a".into(),
      librespot_protocol::connect::DeviceInfo {
        device_id: "device-a".into(),
        name: "Desk".into(),
        ..Default::default()
      },
    );
    let observer = Observer::from_cluster_for_test(cluster);
    let test_session = Arc::new(session::SpotifySession::with_observer_for_test(observer));

    session::with_test_session(test_session, async {
      let (io_tx, io_rx) = std::sync::mpsc::channel();
      let mut app = App::new(
        io_tx.clone(),
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      );
      let mut ctx = crate::core::test_helpers::playing_with_art(TRACK_ID, "");
      ctx.device.id = Some("device-a".into());
      app.current_playback_context = Some(ctx);
      assert_eq!(
        app.spotify_command_target(),
        Some(SpotifyCommandTarget {
          device_id: "device-a".into(),
          item_uri: TRACK_URI.into(),
        })
      );
      let app = Arc::new(Mutex::new(app));

      let mut network = Network::new(Some(SpotifyLogin::new()), &app);
      network.defers_rate_limited = true;
      network.reset_rate_gate_for_test(std::time::Duration::from_millis(20));
      // Older Seek(10_000) is queued first (seq = 1).
      assert!(network
        .hold_back_if_rate_limited(IoEvent::Seek(10_000))
        .await
        .is_none());
      // Newer DeferredReplay (seq = 5) arrives ahead of the deadline flush.
      network.insert_verified_replay_for_test(
        99,
        5,
        PlaybackOwner::Spotify,
        SpotifyCommandTarget {
          device_id: "device-a".into(),
          item_uri: TRACK_URI.into(),
        },
      );
      io_tx
        .send(IoEvent::DeferredReplay {
          id: 99,
          event: Box::new(IoEvent::Seek(20_000)),
        })
        .unwrap();

      let seen_seeks_check = Arc::clone(&seen_seeks);
      let app_check = Arc::clone(&app);
      let ctrl = tokio::spawn(async move {
        while seen_seeks_check.lock().unwrap().len() < 2 {
          tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        drop(io_tx);
        app_check.lock().await.close_io_channel();
      });

      let pump_res = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        start_tokio(io_rx, &mut network, RadioRestore::new()),
      )
      .await;
      assert!(
        pump_res.is_ok(),
        "pump must finish before timeout; seen_seeks={:?}, deferred={}",
        *seen_seeks.lock().unwrap(),
        network.has_any_outstanding_deferred()
      );
      tokio::time::timeout(std::time::Duration::from_secs(2), ctrl)
        .await
        .expect("controller timed out")
        .expect("controller failed");
      tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .expect("server timed out")
        .expect("server failed");
      assert_eq!(*seen_seeks.lock().unwrap(), vec![10_000, 20_000]);
    })
    .await;
  }

  #[cfg(all(feature = "tui", feature = "spotify-session"))]
  async fn read_http_request_head(stream: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
      let n = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
        .await
        .expect("timed out reading HTTP request")
        .expect("HTTP read failed");
      assert!(
        n > 0,
        "unexpected EOF before HTTP header terminator: {:?}",
        String::from_utf8_lossy(&buf)
      );
      buf.extend_from_slice(&chunk[..n]);
      assert!(buf.len() <= 16 * 1024, "HTTP request exceeded header limit");
      if buf.windows(4).any(|w| w == b"\r\n\r\n") {
        break;
      }
    }
    String::from_utf8(buf).expect("non-UTF8 HTTP request")
  }

  #[cfg(all(feature = "tui", feature = "spotify-session"))]
  #[tokio::test]
  async fn later_blocked_seek_does_not_delay_earlier_held_pause_and_keeps_target() {
    use crate::core::app::App;
    use crate::core::auth::SpotifyLogin;
    use crate::core::user_config::UserConfig;
    use crate::infra::network::requests;
    use crate::infra::spotify::{session, Observer};
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    const TRACK_ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
    const TRACK_URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_ops = Arc::new(StdMutex::new(Vec::<String>::new()));
    let seen_ops_server = Arc::clone(&seen_ops);
    let server = tokio::spawn(async move {
      for _ in 0..3 {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request_head(&mut stream).await;
        let first_line = req.lines().next().expect("missing HTTP request line");
        if first_line.contains("me/player/pause") {
          seen_ops_server.lock().unwrap().push("pause".into());
        } else if let Some(pos) = first_line
          .split("position_ms=")
          .nth(1)
          .and_then(|s| s.split(['&', ' ']).next())
          .filter(|s| s.parse::<u64>().is_ok())
        {
          seen_ops_server.lock().unwrap().push(format!("seek:{pos}"));
        } else {
          let err = b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
          let _ = stream.write_all(err).await;
          panic!("unexpected HTTP request line: {first_line}");
        }
        let reply = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(reply).await;
      }
    });

    let _fake = requests::fake::use_fake_spotify(format!("http://{addr}/v1/"));
    let mut cluster = librespot_protocol::connect::Cluster::new();
    cluster.active_device_id = "device-a".into();
    cluster
      .player_state
      .mut_or_insert_default()
      .track
      .mut_or_insert_default()
      .uri = TRACK_URI.into();
    cluster.device.insert(
      "device-a".into(),
      librespot_protocol::connect::DeviceInfo {
        device_id: "device-a".into(),
        name: "Desk".into(),
        ..Default::default()
      },
    );
    let observer = Observer::from_cluster_for_test(cluster);
    let test_session = Arc::new(session::SpotifySession::with_observer_for_test(observer));

    session::with_test_session(test_session, async {
      let (io_tx, io_rx) = std::sync::mpsc::channel();
      let mut app = App::new(
        io_tx.clone(),
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      );
      let mut ctx = crate::core::test_helpers::playing_with_art(TRACK_ID, "");
      ctx.device.id = Some("device-a".into());
      app.current_playback_context = Some(ctx);
      let app = Arc::new(Mutex::new(app));

      let mut network = Network::new(Some(SpotifyLogin::new()), &app);
      network.defers_rate_limited = true;
      network.reset_rate_gate_for_test(std::time::Duration::from_millis(5));
      assert!(network
        .hold_back_if_rate_limited(IoEvent::Seek(10_000))
        .await
        .is_none());

      let io_tx_hook = StdMutex::new(Some(io_tx.clone()));
      network.test_on_target_verify = Some(Arc::new(move |_| {
        if let Some(tx) = io_tx_hook.lock().unwrap().take() {
          // Arrival order while Seek(10_000) is verifying: Pause first, then Seek(30_000).
          let _ = tx.send(IoEvent::PausePlayback);
          let _ = tx.send(IoEvent::Seek(30_000));
        }
      }));

      let seen_ops_check = Arc::clone(&seen_ops);
      let app_check = Arc::clone(&app);
      let ctrl = tokio::spawn(async move {
        while seen_ops_check.lock().unwrap().len() < 3 {
          tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        drop(io_tx);
        app_check.lock().await.close_io_channel();
      });

      let pump_res = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        start_tokio(io_rx, &mut network, RadioRestore::new()),
      )
      .await;
      assert!(pump_res.is_ok(), "pump timed out");
      tokio::time::timeout(std::time::Duration::from_secs(2), ctrl)
        .await
        .expect("controller timed out")
        .expect("controller failed");
      tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .expect("server timed out")
        .expect("server failed");
      assert_eq!(
        *seen_ops.lock().unwrap(),
        vec!["seek:10000", "pause", "seek:30000"]
      );
    })
    .await;
  }

  #[cfg(all(feature = "tui", feature = "spotify-session"))]
  #[tokio::test]
  async fn later_blocked_seek_captures_target_and_drops_after_device_switch() {
    use crate::core::app::App;
    use crate::core::auth::SpotifyLogin;
    use crate::core::user_config::UserConfig;
    use crate::infra::network::requests;
    use crate::infra::spotify::{session, Observer};
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    const TRACK_ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
    const TRACK_URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_ops = Arc::new(StdMutex::new(Vec::<String>::new()));
    let make_cluster = |active: &str| {
      let mut cluster = librespot_protocol::connect::Cluster::new();
      cluster.active_device_id = active.into();
      cluster
        .player_state
        .mut_or_insert_default()
        .track
        .mut_or_insert_default()
        .uri = TRACK_URI.into();
      for id in ["device-a", "device-b"] {
        cluster.device.insert(
          id.into(),
          librespot_protocol::connect::DeviceInfo {
            device_id: id.into(),
            name: id.into(),
            ..Default::default()
          },
        );
      }
      cluster
    };
    let observer = Observer::from_cluster_for_test(make_cluster("device-a"));
    let observer_server = observer.clone();
    let seen_ops_server = Arc::clone(&seen_ops);
    let server = tokio::spawn(async move {
      for _ in 0..3 {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request_head(&mut stream).await;
        let first_line = req.lines().next().expect("missing HTTP request line");
        if first_line.contains("me/player/pause") {
          seen_ops_server.lock().unwrap().push("pause".into());
          // Switch live Connect device to `device-b` while Seek(30_000) waits in
          // `held_transports` with its earlier `device-a` capture.
          observer_server.set_cluster_for_test(make_cluster("device-b"));
        } else if let Some(pos) = first_line
          .split("position_ms=")
          .nth(1)
          .and_then(|s| s.split(['&', ' ']).next())
          .filter(|s| s.parse::<u64>().is_ok())
        {
          seen_ops_server.lock().unwrap().push(format!("seek:{pos}"));
        } else if first_line.contains("GET /v1/me/player") {
          seen_ops_server.lock().unwrap().push("refresh".into());
        } else {
          let err = b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
          let _ = stream.write_all(err).await;
          panic!("unexpected HTTP request line: {first_line}");
        }
        let reply = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(reply).await;
      }
    });

    let _fake = requests::fake::use_fake_spotify(format!("http://{addr}/v1/"));
    let test_session = Arc::new(session::SpotifySession::with_observer_for_test(
      observer.clone(),
    ));

    session::with_test_session(test_session, async {
      let (io_tx, io_rx) = std::sync::mpsc::channel();
      let mut app = App::new(
        io_tx.clone(),
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      );
      let mut ctx = crate::core::test_helpers::playing_with_art(TRACK_ID, "");
      ctx.device.id = Some("device-a".into());
      app.current_playback_context = Some(ctx);
      let app = Arc::new(Mutex::new(app));

      let mut network = Network::new(Some(SpotifyLogin::new()), &app);
      network.defers_rate_limited = true;
      network.reset_rate_gate_for_test(std::time::Duration::from_millis(5));
      assert!(network
        .hold_back_if_rate_limited(IoEvent::Seek(10_000))
        .await
        .is_none());

      let replay_gate = Arc::new(tokio::sync::Notify::new());
      let capture_notify = Arc::new(tokio::sync::Notify::new());
      network.test_wait_before_replay = Some(Arc::clone(&replay_gate));
      network.test_on_hold_capture = Some(Arc::clone(&capture_notify));

      let io_tx_hook = StdMutex::new(Some(io_tx.clone()));
      network.test_on_target_verify = Some(Arc::new(move |_| {
        if let Some(tx) = io_tx_hook.lock().unwrap().take() {
          let _ = tx.send(IoEvent::PausePlayback);
          let _ = tx.send(IoEvent::Seek(30_000));
        }
      }));

      let seen_ops_check = Arc::clone(&seen_ops);
      let app_check = Arc::clone(&app);
      let ctrl = tokio::spawn(async move {
        // Wait until Seek(30_000) has captured `device-a` while held, then
        // release Seek(10_000); the fake server switches Connect to `device-b`
        // when PausePlayback executes before Seek(30_000) flushes.
        capture_notify.notified().await;
        replay_gate.notify_one();

        while seen_ops_check.lock().unwrap().len() < 3 {
          tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        drop(io_tx);
        app_check.lock().await.close_io_channel();
      });

      let pump_res = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        start_tokio(io_rx, &mut network, RadioRestore::new()),
      )
      .await;
      assert!(pump_res.is_ok(), "pump timed out");
      tokio::time::timeout(std::time::Duration::from_secs(2), ctrl)
        .await
        .expect("controller timed out")
        .expect("controller failed");
      tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .expect("server timed out")
        .expect("server failed");
      assert_eq!(
        *seen_ops.lock().unwrap(),
        vec!["seek:10000", "pause", "refresh"]
      );
    })
    .await;
  }
}
