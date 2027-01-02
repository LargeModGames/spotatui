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
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(request) => request.context_uri.as_deref().or_else(|| {
      request
        .uris
        .as_ref()
        .and_then(|uris| uris.first())
        .map(String::as_str)
    }),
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
    #[cfg(feature = "streaming")]
    IoEvent::ReplayStartPlayback(..) => match start_playback_uri(event) {
      Some(uri) if uri.starts_with("radio:") => cfg!(feature = "internet-radio"),
      Some(uri) => match queue_item_source(uri) {
        QueueItemSource::Spotify => spotify_session,
        source => source_available(source),
      },
      None => spotify_session,
    },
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
  while let Some((io_event, lane)) = lane_rx.recv().await {
    run_spotify_event(io_event, lane).await;
  }
}

async fn run_spotify_event(io_event: IoEvent, mut lane: Network) {
  lane.handle_network_event(io_event).await;
  events_handled().notify_one();
  // A window that opened on the way: the pump holds these back and flushes
  // them to this lane again when it ends.
  lane.flush_deferred().await;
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

  // Spotify-bound events that meet a rate limit are held back on the
  // `Network` and flushed here when the window ends, so the pump never sleeps.
  network.defers_rate_limited = true;
  // Music commands run on this router's own worker, never on the pump.
  #[cfg(all(feature = "apple-music", target_os = "macos"))]
  let apple_music = crate::infra::apple_music::dispatch::Router::new(&network.app);
  let (lane_tx, lane_rx) = tokio::sync::mpsc::unbounded_channel();
  tokio::spawn(run_spotify_lane(lane_rx));
  let mut lyrics_request = None;
  #[cfg(any(feature = "local-files", feature = "subsonic"))]
  let mut playlist_read = None;
  #[cfg(feature = "art-decode")]
  let mut cover_request = None;

  loop {
    let deferred_deadline = network.deferred_deadline();
    let io_event = tokio::select! {
      maybe_event = bridge_rx.recv() => match maybe_event {
        Some(io_event) => io_event,
        None => break,
      },
      message = network.next_party_message(), if network.party_incoming_rx.is_some() => {
        network.process_party_messages(Some(message)).await;
        events_handled().notify_one();
        continue;
      }
      _ = tokio::time::sleep_until(tokio::time::Instant::from_std(
        deferred_deadline.unwrap_or_else(std::time::Instant::now)
      )), if deferred_deadline.is_some() => {
        network.flush_deferred().await;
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

    // The account and catalog requests of YouTube Music need neither the
    // Spotify login nor an order against transport events. Their router gets
    // them in the order of the user and answers them on its own tasks.
    #[cfg(feature = "youtube-music")]
    let io_event = match io_event {
      IoEvent::YtMusic(event) => {
        crate::infra::ytmusic::dispatch::route(&network.app, *event).await;
        events_handled().notify_one();
        continue;
      }
      event => event,
    };
    // Reading folder tags or waiting for a Subsonic playlist must not hold
    // up playback commands. These reads have their own table epoch and no
    // writes to order against the pump. Keep login and playlist edits serial.
    #[cfg(any(feature = "local-files", feature = "subsonic"))]
    if let IoEvent::GetLocalTracks(_, epoch) | IoEvent::GetSubsonicTracks(_, epoch) = io_event {
      let app = network.app.clone();
      {
        let mut state = app.lock().await;
        if !state.is_current_source_track_table_load(epoch) {
          state.finish_source_track_table_load(epoch);
          continue;
        }
      }
      let task = tokio::spawn(async move {
        match &io_event {
          #[cfg(feature = "local-files")]
          IoEvent::GetLocalTracks(..) => {
            crate::infra::local::dispatch::route_local_event(&app, &io_event).await;
          }
          #[cfg(feature = "subsonic")]
          IoEvent::GetSubsonicTracks(..) => {
            crate::infra::subsonic::dispatch::route_subsonic_event(&app, &io_event).await;
          }
          _ => {}
        }
        let mut app = app.lock().await;
        app.finish_source_track_table_load(epoch);
        app.note_display_changes();
        events_handled().notify_one();
      });
      if let Some(old) = playlist_read.replace(task) {
        old.abort();
      }
      continue;
    }

    // Source-agnostic service events (lyrics, cover art, telemetry,
    // announcements, friends, stats/recap) only touch `App` and their own HTTP
    // clients — never the Spotify login or `Network` state — so they
    // run concurrently on a detached task instead of queueing behind
    // rate-limited Spotify calls on this serial pump (and vice versa). The one
    // Spotify call here, the lyrics of a Spotify track, goes through the free
    // request funnel, so it keeps the shared rate window and the deadline.
    // Resolve the YouTube fallbacks using the pump's current login before
    // moving their read-only search to the lane that has no Spotify client.
    let use_service_lane = Network::runs_on_service_lane(&io_event);
    #[cfg(all(feature = "youtube", any(feature = "ai-dj", feature = "mcp-server")))]
    let use_service_lane = use_service_lane
      || matches!(&io_event, IoEvent::DjToolCall(request) if network.uses_youtube_tool_search(&request.call));
    if use_service_lane {
      // Only the latest track needs these reads. Keep their independent
      // identity checks too, since an older task may already be finishing.
      let latest = match &io_event {
        IoEvent::GetLyrics(..) => Some(&mut lyrics_request),
        #[cfg(feature = "art-decode")]
        IoEvent::FetchCoverArt(_) => Some(&mut cover_request),
        _ => None,
      };
      let mut service_network = Network::new(None, &network.app);
      let task = tokio::spawn(async move {
        service_network.handle_network_event(io_event).await;
        events_handled().notify_one();
      });
      if let Some(previous) = latest.and_then(|slot| slot.replace(task)) {
        previous.abort();
      }
      continue;
    }

    // Slow Spotify work that needs no order against transport events: a crawl
    // or a catalogue lookup must not hold a Qobuz skip or a seek behind it. A
    // rate-limit window holds it back here, so one flusher keeps the order.
    if io_event.runs_on_spotify_lane() {
      if let Some(io_event) = network.hold_back_if_rate_limited(io_event).await {
        let lane = network.spotify_lane_network();
        if io_event.runs_unordered_on_spotify_lane() {
          tokio::spawn(run_spotify_event(io_event, lane));
        } else {
          let _ = lane_tx.send((io_event, lane));
        }
      }
      continue;
    }

    {
      if !start_playback_has_taker(&io_event, network.spotify.is_some()) {
        let mut app = network.app.lock().await;
        let message = dropped_start_status(&io_event, app.strings());
        app.set_status_message(message, 6);
        app.is_loading = false;
        events_handled().notify_one();
        continue;
      }
      #[cfg(feature = "internet-radio")]
      if !radio_restore.is_empty() && io_event.supersedes_startup_restore() {
        // Startup has only one saved station. Dropping its join set aborts
        // the work and discards even a result that is already ready. A result
        // the pump took first meets the request count in `finish_radio`.
        radio_restore = RadioRestore::new();
      }
      // A new start overtakes a startup restore and a list that still loads.
      if start_playback_uri(&io_event).is_some() {
        network.app.lock().await.note_requested_start();
      }
      #[cfg(any(feature = "local-files", feature = "internet-radio"))]
      if matches!(
        io_event,
        IoEvent::AdvanceNativeQueue | IoEvent::SkipToNativeQueue(_)
      ) {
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
          let mut app = network.app.lock().await;
          app.is_loading = false;
          app.note_display_changes();
          continue;
        };
        if !start_playback_has_taker(&io_event, network.spotify.is_some()) {
          let mut app = network.app.lock().await;
          let message = dropped_start_status(&io_event, app.strings());
          app.set_status_message(message, 6);
          app.is_loading = false;
          events_handled().notify_one();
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
      // The Qobuz browse and login events, then the playback of the progressive
      // sources: a `qobuz:` or `ytmusic:` URI falls through the earlier
      // dispatches and is caught here (see infra::progressive_playback).
      #[cfg(feature = "qobuz")]
      let handled_qobuz = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && crate::infra::qobuz::dispatch::route_qobuz_event(&network.app, &io_event).await;
      #[cfg(not(feature = "qobuz"))]
      let handled_qobuz = false;
      #[cfg(feature = "progressive-playback")]
      let handled_progressive = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && crate::infra::progressive_playback::route_event(&network.app, &io_event).await;
      #[cfg(not(feature = "progressive-playback"))]
      let handled_progressive = false;
      // Internet radio comes near the end of the source routers. A `radio:`
      // URI falls through every earlier dispatch and is caught here
      // (see infra::radio::dispatch). Skipped when already consumed.
      #[cfg(feature = "internet-radio")]
      let handled_radio = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && !handled_progressive
        && crate::infra::radio::dispatch::route_radio_event(&network.app, &io_event).await;
      #[cfg(not(feature = "internet-radio"))]
      let handled_radio = false;
      // YouTube is intercepted last before the Spotify network. A `youtube:`
      // URI falls through every earlier dispatch and is caught here
      // (see infra::youtube::dispatch). Skipped when already consumed.
      #[cfg(feature = "youtube")]
      let handled_youtube = !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && !handled_progressive
        && !handled_radio
        && crate::infra::youtube::dispatch::route_youtube_event(&network.app, &io_event).await;
      #[cfg(not(feature = "youtube"))]
      let handled_youtube = false;
      if !handled_before_sources
        && !handled_locally
        && !handled_subsonic
        && !handled_qobuz
        && !handled_progressive
        && !handled_radio
        && !handled_youtube
      {
        network.handle_network_event(io_event).await;
      } else {
        // A routed event skips the network handler's spinner cleanup.
        let mut app = network.app.lock().await;
        match Network::source_track_table_load_epoch(&io_event) {
          Some(epoch) => app.finish_source_track_table_load(epoch),
          None => app.is_loading = false,
        }
        app.note_display_changes();
      }
    }
    network.process_party_messages(None).await;
    events_handled().notify_one();
  }
  #[cfg(any(feature = "local-files", feature = "subsonic"))]
  if let Some(task) = playlist_read {
    let _ = task.await;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(feature = "art-decode")]
  mod covers {
    use super::*;
    use crate::core::{app::App, art::CoverArtRequest};
    use std::{sync::Arc, time::Duration};
    use tokio::{
      io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
      net::{TcpListener, TcpStream},
      sync::Mutex,
    };

    // Wait for each GET before switching tracks, so all requests reach the server.
    async fn request(
      app: &Mutex<App>,
      listener: &TcpListener,
      tx: &std::sync::mpsc::Sender<IoEvent>,
      id: usize,
    ) -> (String, TcpStream) {
      let url = format!("http://{}/{id}", listener.local_addr().unwrap());
      app.lock().await.desired_cover_art_key = Some(url.clone());
      tx.send(IoEvent::FetchCoverArt(CoverArtRequest::Url(url.clone())))
        .unwrap();
      let (mut socket, _) = listener.accept().await.unwrap();
      let mut reader = BufReader::new(&mut socket);
      let mut line = String::new();
      loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
          break;
        }
      }
      (url, socket)
    }

    fn png_response() -> Vec<u8> {
      let mut png = std::io::Cursor::new(Vec::new());
      image::DynamicImage::new_rgb8(640, 640)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
      let mut body = png.into_inner();
      body.resize(256 * 1024, 0);
      let mut reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n",
        body.len()
      )
      .into_bytes();
      reply.extend(body);
      reply
    }

    #[tokio::test]
    async fn a_new_cover_cancels_the_old_download_and_still_displays() {
      let app = Arc::new(Mutex::new(App::default()));
      let mut network = Network::new(None, &app);
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let (tx, rx) = std::sync::mpsc::channel();
      let pump = tokio::spawn(async move {
        start_tokio(rx, &mut network, RadioRestore::new()).await;
      });
      tokio::time::timeout(Duration::from_secs(5), async {
        let (_, mut first) = request(&app, &listener, &tx, 1).await;
        let (key, mut second) = request(&app, &listener, &tx, 2).await;
        // The slow server has sent no headers yet.
        assert!(!matches!(first.read(&mut [0]).await, Ok(n) if n != 0));
        second.write_all(&png_response()).await.unwrap();
        while app.lock().await.cover_art.key() != Some(&key) {
          tokio::task::yield_now().await;
        }
      })
      .await
      .unwrap();
      drop(tx);
      pump.await.unwrap();
    }
  }

  #[tokio::test]
  async fn home_and_the_sidebar_load_while_connect_is_still_starting() {
    use crate::core::{app::App, driver::Driver, user_config::UserConfig};
    use crate::infra::network::metadata::tests::{fake_spotify_login, read_http_request};
    use std::{sync::Arc, time::Duration};
    use tokio::{io::AsyncWriteExt, sync::Mutex};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (spotify, _fake) =
      fake_spotify_login(format!("http://{}/", listener.local_addr().unwrap()));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), Some(std::time::SystemTime::now()));
    // Exercise Home on desktop test hosts too.
    if !cfg!(any(target_os = "android", target_os = "ios")) {
      app.fetch_home_shelves();
    }
    Driver::new(None, None).dispatch_startup(&mut app);
    // Send only the startup Spotify reads, in the order the frontend issued them.
    let (pump_tx, pump_rx) = std::sync::mpsc::channel();
    for event in rx.try_iter().filter(|e| {
      matches!(
        e,
        IoEvent::GetCurrentPlayback
          | IoEvent::GetPlaylists
          | IoEvent::GetUser
          | IoEvent::GetMadeForYou
          | IoEvent::GetHomeRecentlyPlayed
      )
    }) {
      pump_tx.send(event).unwrap();
    }
    let app = Arc::new(Mutex::new(app));
    let mut network = Network::new(Some(spotify), &app);
    let pump = tokio::spawn(async move {
      start_tokio(pump_rx, &mut network, RadioRestore::new()).await;
    });
    async fn respond(mut stream: tokio::net::TcpStream, body: &str) {
      let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
      );
      stream.write_all(response.as_bytes()).await.unwrap();
    }
    let no_playlists = r#"{"href":"","items":[],"limit":50,"offset":0,"total":0}"#;
    let profile_body = r#"{"id":"listener","type":"user","uri":"spotify:user:listener",
      "href":"","external_urls":{},"images":[],"followers":{"total":0}}"#;

    tokio::time::timeout(Duration::from_secs(3), async {
      // Neither Home request should wait for Connect or playlist owners.
      let (mut playback, mut sidebar, mut recent, mut made) = (None, None, None, None);
      for _ in 0..4 {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;
        if request.starts_with("GET /me/player?") {
          playback = Some(stream);
        } else if request.starts_with("GET /me/player/recently-played?") {
          recent = Some(stream);
        } else if request.starts_with("GET /views/made-for-x ") {
          made = Some(stream);
        } else {
          assert!(request.starts_with("GET /me/playlists?"));
          sidebar = Some(stream);
        }
      }
      respond(
        recent.unwrap(),
        r#"{"href":"","items":[],"limit":50,"next":null}"#,
      )
      .await;
      respond(made.unwrap(), r#"{"sections":[]}"#).await;
      respond(sidebar.unwrap(), no_playlists).await;
      let (mut profile, _) = listener.accept().await.unwrap();
      assert!(read_http_request(&mut profile)
        .await
        .starts_with("GET /me "));
      respond(profile, profile_body).await;
      loop {
        let app = app.lock().await;
        assert!(app.api_error().is_empty(), "{}", app.api_error());
        if app.playlists().is_some()
          && app.user().is_some()
          && app.recently_played.is_some()
          && !app.discover_loading()
        {
          assert!(app.is_loading, "Connect still owns the spinner");
          break;
        }
        drop(app);
        tokio::task::yield_now().await;
      }
      playback
        .unwrap()
        .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
        .await
        .unwrap();
      drop(pump_tx);
      pump.await.unwrap();
      assert!(!app.lock().await.is_loading);
    })
    .await
    .expect("the sidebar and Connect must load independently");
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test(flavor = "multi_thread")]
  async fn the_changes_of_youtube_music_go_out_in_the_order_of_the_user() {
    let mock = crate::infra::ytmusic::testing::Mock::signed_in(|_, _| {
      Ok(serde_json::json!({ "status": "STATUS_SUCCEEDED" }))
    })
    .await;
    let (tx, rx) = std::sync::mpsc::channel();
    let songs: Vec<String> = (0..10).map(|number| format!("song{number}")).collect();
    for song in &songs {
      let playlist = "ytmusic:playlist:PLown".to_string();
      let add = IoEvent::AddTrackToPlaylist(playlist, format!("ytmusic:track:{song}"));
      tx.send(IoEvent::YtMusic(Box::new(add))).unwrap();
    }
    drop(tx);
    let mut network = Network::new(None, &mock.app);
    start_tokio(rx, &mut network, RadioRestore::new()).await;
    while mock.requests().len() < songs.len() {
      tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let sent = mock.requests().into_iter();
    let sent = sent.map(|(_, body)| body["actions"][0]["addedVideoId"].clone());
    assert_eq!(sent.collect::<Vec<_>>(), songs);
  }

  #[cfg(all(
    unix,
    feature = "youtube",
    any(feature = "ai-dj", feature = "mcp-server")
  ))]
  mod youtube_tool_search {
    use super::*;
    use crate::core::app::App;
    use crate::core::i18n::Language;
    use crate::infra::dj::exec::{AppExecutor, ToolExecutor, ToolRequest};
    use crate::infra::dj::tools::{parse_call, DjToolCall};
    use serde_json::json;
    use std::{
      os::unix::fs::PermissionsExt,
      path::{Path, PathBuf},
      sync::{mpsc, Arc},
      time::Duration,
    };
    use tokio::sync::Mutex;
    use tokio::time::Instant;

    fn fake_ytdlp(dir: &Path, commands: &str) -> PathBuf {
      let probe = dir.join("yt-fixture");
      std::fs::write(&probe, format!("#!/bin/sh\n{commands}\n")).unwrap();
      std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o700)).unwrap();
      probe
    }

    fn tool_pump(
      probe: &Path,
    ) -> (
      AppExecutor,
      mpsc::Sender<IoEvent>,
      tokio::task::JoinHandle<()>,
    ) {
      let mut app = App::default();
      app.user_config.behavior.ytdlp_path = Some(probe.to_str().unwrap().to_owned());
      let app = Arc::new(Mutex::new(app));
      let (tx, rx) = mpsc::channel();
      let executor = AppExecutor::silent(Arc::clone(&app), tx.clone());
      let pump = tokio::spawn(async move {
        start_tokio(rx, &mut Network::new(None, &app), RadioRestore::new()).await;
      });
      (executor, tx, pump)
    }

    async fn started_pid(probe: &Path) -> libc::pid_t {
      let started = probe.with_extension("started");
      tokio::time::timeout(Duration::from_secs(5), async {
        loop {
          if let Ok(pid) = std::fs::read_to_string(&started) {
            if let Ok(pid) = pid.trim().parse() {
              return pid;
            }
          }
          tokio::time::sleep(Duration::from_millis(10)).await;
        }
      })
      .await
      .expect("the YouTube search must be in flight")
    }

    fn search_call() -> DjToolCall {
      DjToolCall::SearchTracks {
        query: "night".into(),
        limit: 1,
      }
    }

    #[tokio::test]
    async fn a_search_without_spotify_uses_youtube_through_the_pump() {
      let dir = tempfile::tempdir().unwrap();
      let probe = fake_ytdlp(
        dir.path(),
        r#"
query=
for argument do
  query="$argument"
done
[ "$query" = "ytsearch20:night" ] || exit 2
printf '%s\n' '{"id":"MV_3Dpw-BRY","title":"Nightcall","channel":"Kavinsky","duration":258}' '{"id":"5NV6Rdv1a3I","title":"Get Lucky","channel":"Daft Punk","duration":249}'
"#,
      );
      let (executor, tx, pump) = tool_pump(&probe);
      let call = parse_call("search_tracks", &json!({"query":"night", "limit":1})).unwrap();
      let outcome = executor.call(call).await;
      drop(executor);
      drop(tx);
      pump.await.unwrap();

      assert!(!outcome.is_error, "{}", outcome.text);
      let structured = outcome.structured.unwrap();
      assert_eq!(structured["source"], "youtube");
      assert_eq!(structured["ownership"], "unknown");
      assert_eq!(structured["tracks"].as_array().unwrap().len(), 1);
      assert_eq!(structured["tracks"][0]["uri"], "youtube:MV_3Dpw-BRY");
      assert!(structured["tracks"][0].get("owned").is_none());
    }

    #[tokio::test]
    async fn a_slow_youtube_search_leaves_the_spotify_lane_free() {
      let dir = tempfile::tempdir().unwrap();
      let probe = fake_ytdlp(
        dir.path(),
        r#"printf '%s\n' "$$" > "$0.started"
exec sleep 30"#,
      );
      let (executor, tx, pump) = tool_pump(&probe);
      let executor = Arc::new(executor);
      let searching = Arc::clone(&executor);
      let search = tokio::spawn(async move { searching.call(search_call()).await });
      started_pid(&probe).await;

      let spotify = tokio::time::timeout(
        Duration::from_secs(2),
        executor.call(DjToolCall::ListDevices),
      )
      .await;
      let search_pending = !search.is_finished();
      search.abort();
      let _ = search.await;
      drop(executor);
      drop(tx);
      pump.await.unwrap();

      assert!(search_pending);
      assert!(
        spotify
          .expect("Spotify lane must answer while YouTube is running")
          .is_error
      );
    }

    #[tokio::test]
    async fn a_youtube_search_past_its_deadline_does_not_start_a_child() {
      let dir = tempfile::tempdir().unwrap();
      let probe = fake_ytdlp(dir.path(), r#"printf '%s\n' "$$" > "$0.started""#);
      let (executor, tx, pump) = tool_pump(&probe);
      let (responder, response) = tokio::sync::oneshot::channel();
      let request = ToolRequest {
        call: search_call(),
        responder,
        turn: None,
        deadline: Instant::now(),
      };
      tx.send(IoEvent::DjToolCall(Box::new(request))).unwrap();
      let outcome = response.await.unwrap();
      drop(tx);
      drop(executor);
      pump.await.unwrap();

      assert!(!probe.with_extension("started").exists());
      assert!(outcome.is_error);
      assert_eq!(outcome.text, Language::En.strings().status.tools.timed_out);
    }

    #[tokio::test]
    async fn a_running_youtube_search_stops_at_the_callers_deadline() {
      let dir = tempfile::tempdir().unwrap();
      let probe = fake_ytdlp(
        dir.path(),
        r#"printf '%s\n' "$$" > "$0.started"
exec sleep 30"#,
      );
      let (executor, tx, pump) = tool_pump(&probe);
      let (responder, response) = tokio::sync::oneshot::channel();
      let request = ToolRequest {
        call: search_call(),
        responder,
        turn: None,
        deadline: Instant::now() + Duration::from_secs(1),
      };
      tx.send(IoEvent::DjToolCall(Box::new(request))).unwrap();
      let pid = started_pid(&probe).await;
      let outcome = tokio::time::timeout(Duration::from_secs(3), response).await;
      drop(tx);
      drop(executor);
      pump.await.unwrap();

      let outcome = outcome
        .expect("the child must use the queued deadline")
        .unwrap();
      assert!(outcome.is_error);
      assert_eq!(outcome.text, Language::En.strings().status.tools.timed_out);
      tokio::time::timeout(Duration::from_secs(3), async {
        // Signal zero only queries the verified fixture process.
        while unsafe { libc::kill(pid, 0) } == 0 {
          tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
          std::io::Error::last_os_error().raw_os_error(),
          Some(libc::ESRCH)
        );
      })
      .await
      .expect("the yt-dlp fixture child must be gone");
    }
  }

  #[test]
  fn a_bare_resume_always_has_a_taker() {
    let resume = IoEvent::StartPlayback(None, None, None);

    assert!(start_playback_has_taker(&resume, false));
    assert!(start_playback_has_taker(&resume, true));
  }

  /// A replay carries its press time, and the gate must still read its URI: the
  /// `_ => true` arm it used to fall into let a sessionless replay through to
  /// the Spotify handler instead of being dropped.
  #[cfg(feature = "streaming")]
  #[test]
  fn a_replayed_start_is_gated_like_the_press_it_replays() {
    let replay = IoEvent::ReplayStartPlayback(crate::core::app::StartPlaybackRequest::pressed(
      None,
      Some(vec!["spotify:track:x".to_string()]),
      Some(0),
    ));

    assert_eq!(start_playback_uri(&replay), Some("spotify:track:x"));
    assert!(start_playback_has_taker(&replay, true));
    assert!(
      !start_playback_has_taker(&replay, false),
      "a replay without a session has no taker"
    );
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

  #[cfg(feature = "local-files")]
  #[test]
  fn a_blocked_folder_read_allows_transport_and_only_the_latest_folder_publishes() {
    use crate::core::app::App;
    use crate::core::user_config::UserConfig;
    use std::{
      sync::{mpsc::channel, Arc},
      time::Duration,
    };
    use tokio::sync::Mutex;

    let rt = tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .max_blocking_threads(1)
      .build()
      .unwrap();
    rt.block_on(async {
      let root = tempfile::tempdir().unwrap();
      let uri = |name: &str| {
        let path = root.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join(format!("{name}.wav")), []).unwrap();
        url::Url::from_directory_path(path).unwrap().to_string()
      };
      let old = uri("first");
      let latest = uri("latest");
      let mut config = UserConfig::new();
      config.behavior.local_music_path = Some(root.path().to_string_lossy().into_owned());
      let (app_tx, app_rx) = channel();
      let mut app = App::new(app_tx, config, None);
      app.open_source_playlist_tracks(old);
      let app = Arc::new(Mutex::new(app));
      let mut network = Network::new(None, &app);

      // Occupy the only blocking worker. No tag read can complete until release.
      let (release, wait) = channel();
      let (ready, entered) = tokio::sync::oneshot::channel();
      let worker = tokio::task::spawn_blocking(move || {
        ready.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(8)).unwrap()
      });
      entered.await.unwrap();
      let (tx, rx) = channel();
      let pump = tokio::spawn(async move {
        start_tokio(rx, &mut network, RadioRestore::new()).await;
      });
      tx.send(app_rx.try_recv().unwrap()).unwrap();
      tx.send(IoEvent::PausePlayback).unwrap();
      tokio::time::timeout(Duration::from_secs(4), async {
        while app.lock().await.status_message().is_none() {
          tokio::task::yield_now().await;
        }
      })
      .await
      .unwrap();
      {
        let mut app = app.lock().await;
        assert!(app.is_source_track_table_loading());
        assert_eq!(
          app.status_message().unwrap(),
          app.strings().status.infra.spotify_not_connected
        );
        app.open_source_playlist_tracks(latest);
      }
      tx.send(app_rx.try_recv().unwrap()).unwrap();
      drop(tx);
      release.send(()).unwrap();
      worker.await.unwrap();
      pump.await.unwrap();
      let app = app.lock().await;
      assert!(!app.is_source_track_table_loading());
      assert_eq!(app.track_table.tracks.len(), 1);
      assert_eq!(app.track_table.tracks[0].name, "latest");
    });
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

    #[tokio::test]
    async fn a_manual_queue_start_supersedes_an_in_flight_decoded_start() {
      let mut app = App::default();
      let restore = app.begin_decoded_start();

      let app = run_events(app, [IoEvent::SkipToNativeQueue(0)]).await;

      assert!(!app.lock().await.decoded_start_is_current(restore));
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
      app.track_table.tracks = vec![queued_track("file:///browsed.wav", "Browsed")].into();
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

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_restored_list_does_not_replace_a_start_that_came_after_it() {
    use crate::core::persisted_playback::PersistedPlayback;
    use crate::core::test_helpers::youtube_music_track;
    use crate::core::user_config::StartupBehavior;
    use crate::infra::queue::{toggle_shuffle, RepeatMode};
    use crate::runtime::startup::prepare_playback_restore;
    for overtaken in [true, false] {
      let test = crate::infra::progressive_playback::testing::session_app(&["now"]).await;
      let app = &test.mock.app;
      let mut shuffle = None;
      toggle_shuffle(&mut vec!["Saved"], &mut 0, &mut shuffle, true);
      let saved = PersistedPlayback::YouTubeMusic {
        context: None,
        tracks: vec![youtube_music_track("saved", "Saved")].into(),
        index: 0,
        position_ms: 0,
        paused: true,
        repeat: RepeatMode::Context,
        shuffle_on: true,
        shuffle,
      };
      let restore =
        prepare_playback_restore(std::sync::Arc::clone(app), saved, StartupBehavior::Continue)
          .await;
      if overtaken {
        app.lock().await.note_requested_start();
      }
      restore.await;
      let guard = app.lock().await;
      let session = guard.progressive_playback.as_ref().unwrap();
      let name = if overtaken { "now" } else { "Saved" };
      assert_eq!(session.current().unwrap().name, name);
      assert_eq!(session.shuffle_backup.is_none(), overtaken);
      assert_eq!(guard.decoded_shuffle, !overtaken);
    }
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test(flavor = "multi_thread")]
  async fn queued_youtube_music_songs_keep_the_order_of_the_calls() {
    use crate::infra::ytmusic::{test_answers, testing::Mock};
    use std::time::Duration;
    let mock = Mock::guest(|_, body| {
      let id = body["videoIds"][0].as_str().unwrap();
      // The first songs take the longest to answer.
      let number: u64 = id[id.len() - 1..].parse().unwrap();
      std::thread::sleep(Duration::from_millis((5 - number) * 30));
      Ok(test_answers::queue(&[(id, id, "Ann", false)]))
    })
    .await;
    let songs: Vec<String> = (1..=5).map(|n| format!("video-0000{n}")).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    for song in &songs {
      let add = IoEvent::AddItemToQueue(format!("ytmusic:track:{song}"));
      tx.send(IoEvent::YtMusic(Box::new(add))).unwrap();
    }
    drop(tx);
    let mut network = Network::new(None, &mock.app);
    start_tokio(rx, &mut network, RadioRestore::new()).await;
    let queued = async {
      loop {
        let app = mock.app.lock().await;
        if app.native_queue().len() == songs.len() {
          let names = app.native_queue().iter().map(|track| track.name.clone());
          return names.collect::<Vec<_>>();
        }
        drop(app);
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    };
    let queued = tokio::time::timeout(Duration::from_secs(20), queued).await;
    assert_eq!(queued.expect("all songs are queued"), songs);
  }
}
