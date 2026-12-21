//! Pushes from the tick loop to every page socket, and page messages back.

use crate::core::app::{App, DisplayDomain, DisplayRevisions};
use crate::core::i18n::Language;
use crate::gui::covers::{CoverLinks, COVER_PREFIX};
use crate::gui::onboarding::BrowserOnboarding;
use crate::gui::protocol::mobile_home::{self, Home, Startup, TrackWriter};
use crate::gui::protocol::{self, ClientMessage, ServerMessage};
use futures::{SinkExt, StreamExt};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch, Mutex};
use tokio_tungstenite::{
  tungstenite::{Message as WsMessage, Utf8Bytes},
  WebSocketStream,
};

const TICK_EVERY: Duration = Duration::from_millis(250);
/// Timer jitter: a 250 ms tick loop may arrive a few ms early.
const TICK_SLACK: Duration = Duration::from_millis(20);
const NO_PAGE_LIMIT: Duration = Duration::from_secs(60);

/// The app once boot has built it: `None` while the first-launch questions run.
pub(crate) type SharedApp = watch::Receiver<Option<Arc<Mutex<App>>>>;

/// What a page socket needs: the app for its snapshots, the pushes, the questions, and the way back.
#[derive(Clone)]
pub(crate) struct Link {
  app: SharedApp,
  startup: Option<Arc<Startup>>,
  onboarding: Arc<BrowserOnboarding>,
  pushes: broadcast::Sender<Utf8Bytes>,
  request_tick: Arc<AtomicBool>,
  inbox: mpsc::UnboundedSender<ClientMessage>,
  /// A desktop shell can resize its window.
  window: bool,
  frames: watch::Receiver<Option<Utf8Bytes>>,
  watchers: Arc<AtomicUsize>,
  screen_frames: watch::Receiver<Option<Utf8Bytes>>,
  screen_watchers: Arc<AtomicUsize>,
  screen_bars: Arc<AtomicUsize>,
  covers: Arc<CoverLinks>,
}

impl Link {
  /// Boot's language is available even when the page assets are missing.
  pub(crate) async fn strings(&self) -> &'static crate::core::i18n::Strings {
    let app = self.app.borrow().clone();
    match app {
      Some(app) => app.lock().await.strings(),
      None => self.onboarding.language().strings(),
    }
  }

  /// A cover reference handed to the page, or the item it shows playing.
  pub(crate) async fn cover_source(&self, uri: &str) -> Option<CoverSource> {
    if uri.starts_with(COVER_PREFIX) {
      return self.covers.resolve(uri).map(CoverSource::Url);
    }
    let app = self.app.borrow().clone()?;
    let app = app.lock().await;
    let snapshot = app.playback_view().0.as_ref()?;
    if snapshot.item_uri.as_deref() != Some(uri) {
      return None;
    }
    if let Some(url) = crate::infra::media_metadata::cover_fetch_url(&app, snapshot) {
      return Some(CoverSource::Url(url));
    }
    #[cfg(feature = "local-files")]
    if uri.starts_with("file:") {
      return crate::infra::local::file_uri_to_path(uri)
        .ok()
        .map(CoverSource::File);
    }
    None
  }
}

pub(crate) enum CoverSource {
  Url(String),
  /// A local file, whose cover is in its tags.
  #[cfg(feature = "local-files")]
  File(std::path::PathBuf),
}

/// The tick loop's side of the bridge.
pub(crate) struct Publisher {
  startup: Option<Arc<Startup>>,
  save_home: bool,
  track_writer: TrackWriter,
  pushes: broadcast::Sender<Utf8Bytes>,
  request_tick: Arc<AtomicBool>,
  sent: DisplayRevisions,
  liked: protocol::LikedCursor,
  language: Language,
  last_tick: Instant,
  paused_tick: Option<(u64, Option<u64>)>,
  /// When the last page went away; unset while one is connected or before the first check.
  alone_since: Option<Instant>,
  /// The newest visualizer frame. Kept off `pushes`: a page that falls behind
  /// skips frames instead of filling the backlog and resyncing every channel.
  frames: watch::Sender<Option<Utf8Bytes>>,
  /// The sockets that show the visualizer.
  watchers: Arc<AtomicUsize>,
  /// The visualizer screen's frames, its watchers, and the bands the newest ask wants.
  screen_frames: watch::Sender<Option<Utf8Bytes>>,
  screen_watchers: Arc<AtomicUsize>,
  screen_bars: Arc<AtomicUsize>,
  /// The Home page's lines as last pushed: they have no revision of their own.
  welcome: Option<protocol::WelcomePayload>,
  covers: Arc<CoverLinks>,
}

/// Counts its socket among the visualizer's watchers while it lives.
struct Watching(Arc<AtomicUsize>);

impl Watching {
  fn new(watchers: &Arc<AtomicUsize>) -> Self {
    watchers.fetch_add(1, Ordering::Relaxed);
    Self(Arc::clone(watchers))
  }
}

impl Drop for Watching {
  fn drop(&mut self) {
    self.0.fetch_sub(1, Ordering::Relaxed);
  }
}

pub(crate) fn channel(
  app: SharedApp,
  onboarding: Arc<BrowserOnboarding>,
  window: bool,
) -> (Link, Publisher, mpsc::UnboundedReceiver<ClientMessage>) {
  let (pushes, _) = broadcast::channel(64);
  let request_tick = Arc::new(AtomicBool::new(true));
  let (inbox, messages) = mpsc::unbounded_channel();
  let (frames, frame) = watch::channel(None);
  let watchers = Arc::new(AtomicUsize::new(0));
  let (screen_frames, screen_frame) = watch::channel(None);
  let screen_watchers = Arc::new(AtomicUsize::new(0));
  let screen_bars = Arc::new(AtomicUsize::new(0));
  let now = Instant::now();
  let covers = Arc::new(CoverLinks::default());
  let startup = Startup::load().map(Arc::new);
  let publisher = Publisher {
    startup: startup.clone(),
    track_writer: TrackWriter::default(),
    save_home: mobile_home::enabled(),
    pushes: pushes.clone(),
    request_tick: request_tick.clone(),
    paused_tick: None,
    sent: DisplayRevisions::default(),
    liked: protocol::LikedCursor::default(),
    language: onboarding.language(),
    last_tick: now,
    alone_since: None,
    frames,
    watchers: Arc::clone(&watchers),
    screen_frames,
    screen_watchers: Arc::clone(&screen_watchers),
    screen_bars: Arc::clone(&screen_bars),
    welcome: None,
    covers: Arc::clone(&covers),
  };
  (
    Link {
      app,
      startup,
      onboarding,
      pushes,
      request_tick,
      inbox,
      window,
      frames: frame,
      watchers,
      screen_frames: screen_frame,
      screen_watchers,
      screen_bars,
      covers,
    },
    publisher,
    messages,
  )
}

impl Publisher {
  /// Snapshot one revision under the lock. Encoding a large table, queue or
  /// playlist tree must not block other users of the shared player state.
  pub(crate) fn publish(&mut self, app: tokio::sync::MutexGuard<'_, App>, tick: Option<Instant>) {
    let messages = self.changes(&app);
    let position = tick.and_then(|now| self.position(&app, now));
    // A socket subscribes before taking the app lock for its snapshot. Retire
    // old links under that lock so we cannot erase a reconnect's new links.
    if self.pushes.receiver_count() == 0 {
      if self.covers.has_references() {
        for message in &messages {
          self.covers.retire(message);
        }
      }
      return;
    }
    drop(app);
    self.broadcast(messages.into_iter().chain(position));
  }

  fn changes(&mut self, app: &App) -> Vec<ServerMessage> {
    if self.save_home {
      if let Some(snapshot) = Home::capture(app) {
        self.save_home = false;
        tokio::task::spawn_blocking(move || snapshot.save());
      }
    }
    self.track_writer.update(app);
    let expired = self
      .startup
      .as_ref()
      .and_then(|cache| cache.expire(app, Instant::now()));
    let mut messages = protocol::updates(&self.sent, app, self.language, &mut self.liked);
    messages.extend(expired);
    if let Some(cache) = &self.startup {
      for message in &mut messages {
        cache.fill(app, message);
      }
    }
    self.sent = app.display_revisions();
    self.language = app.language();
    let welcome = protocol::welcome_payload(app);
    if self.welcome.as_ref() != Some(&welcome) {
      messages.push(protocol::welcome(welcome.clone()));
      self.welcome = Some(welcome);
    }
    messages
  }

  fn broadcast(&self, messages: impl IntoIterator<Item = ServerMessage>) {
    for message in messages {
      let _ = self
        .pushes
        .send(protocol::encode(&message, &self.covers).into());
    }
  }

  /// Push the position at most every 250 ms, whatever the tick rate.
  fn position(&mut self, app: &App, now: Instant) -> Option<ServerMessage> {
    if now.saturating_duration_since(self.last_tick) + TICK_SLACK >= TICK_EVERY {
      self.last_tick = now;
      let tick = protocol::tick(app);
      let playing = app
        .playback_view()
        .0
        .as_ref()
        .is_some_and(|item| item.is_playing);
      let paused = match &tick {
        ServerMessage::Tick { payload } if !playing => Some((
          app.display_revisions().get(DisplayDomain::Playback),
          *payload,
        )),
        _ => None,
      };
      let requested = self.request_tick.swap(false, Ordering::Relaxed);
      if !requested && paused.is_some() && self.paused_tick == paused {
        return None;
      }
      self.paused_tick = paused;
      return Some(tick);
    }
    None
  }

  /// True once, for a minute, no page socket has been open and this process played nothing.
  pub(crate) fn abandoned(&mut self, now: Instant, playing: bool) -> bool {
    if playing || self.pushes.receiver_count() > 0 {
      self.alone_since = None;
      return false;
    }
    now.saturating_duration_since(*self.alone_since.get_or_insert(now)) >= NO_PAGE_LIMIT
  }

  /// Whether a page shows the visualizer.
  pub(crate) fn visualizer_watched(&self) -> bool {
    self.watchers.load(Ordering::Relaxed) > 0
  }

  /// Offer a visualizer frame to the pages that show the visualizer.
  pub(crate) fn frame(&self, message: &ServerMessage) {
    self
      .frames
      .send_replace(Some(protocol::encode(message, &self.covers).into()));
  }

  /// The bands the visualizer screen wants, while a page shows it.
  pub(crate) fn screen_watched(&self) -> Option<usize> {
    (self.screen_watchers.load(Ordering::Relaxed) > 0)
      .then(|| self.screen_bars.load(Ordering::Relaxed))
  }

  /// Offer a frame to the pages that show the visualizer screen.
  pub(crate) fn screen_frame(&self, message: &ServerMessage) {
    self
      .screen_frames
      .send_replace(Some(protocol::encode(message, &self.covers).into()));
  }
}

async fn resync(
  app: &SharedApp,
  startup: Option<&Startup>,
  language: Option<Language>,
) -> Vec<ServerMessage> {
  let app = app.borrow().clone();
  match app {
    Some(app) => {
      let app = app.lock().await;
      let mut messages = protocol::resync(&app, language);
      if let Some(cache) = startup {
        cache.fill_resync(&app, &mut messages);
      }
      messages
    }
    None => Vec::new(),
  }
}

/// Serve one upgraded page socket until either side closes it.
pub(crate) async fn run_socket<S>(socket: WebSocketStream<S>, link: Link, token: Option<String>)
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let (mut sink, mut stream) = socket.split();
  let _page = link.onboarding.page_connected();
  // Subscribe before the snapshot: a push racing it is older and the page drops it.
  let mut pushes = link.pushes.subscribe();
  let mut views = link.onboarding.subscribe();
  let mut apps = link.app.clone();
  let mut frames = link.frames.clone();
  let mut watching = None;
  let mut screen_frames = link.screen_frames.clone();
  let mut screen_watching = None;
  let app = apps.borrow_and_update().clone();
  let (revisions, language) = match app {
    Some(app) => {
      let app = app.lock().await;
      (app.display_revisions(), app.language())
    }
    None => (DisplayRevisions::default(), link.onboarding.language()),
  };
  let mut outgoing = vec![
    protocol::hello(revisions, token, link.window, language),
    protocol::onboarding(views.borrow_and_update().clone()),
  ];
  outgoing.extend(resync(&apps, link.startup.as_deref(), Some(language)).await);
  // One full list per revision: a repeated request would rebuild the same rows under the app lock.
  let mut liked_answered = None;
  let mut marks_answered = None;
  loop {
    // A new or resynced page needs an anchor even if playback stays paused.
    if !outgoing.is_empty() {
      link.request_tick.store(true, Ordering::Relaxed);
    }
    for message in outgoing.drain(..) {
      if sink
        .send(WsMessage::text(protocol::encode(&message, &link.covers)))
        .await
        .is_err()
      {
        return;
      }
    }
    tokio::select! {
      push = pushes.recv() => match push {
        Ok(text) => {
          if sink.send(WsMessage::text(text)).await.is_err() {
            return;
          }
        }
        Err(RecvError::Lagged(_)) => {
          // Stale ticks carry no revision; drop the backlog and start over.
          pushes = pushes.resubscribe();
          outgoing = resync(&apps, link.startup.as_deref(), None).await;
        }
        Err(RecvError::Closed) => return,
      },
      Ok(()) = views.changed() => {
        outgoing.push(protocol::onboarding(views.borrow_and_update().clone()));
      }
      Ok(()) = apps.changed() => {
        apps.borrow_and_update();
        outgoing = resync(&apps, link.startup.as_deref(), Some(language)).await;
      }
      Ok(()) = frames.changed(), if watching.is_some() => {
        let frame = frames.borrow_and_update().clone();
        if let Some(frame) = frame {
          if sink.send(WsMessage::text(frame)).await.is_err() {
            return;
          }
        }
      }
      Ok(()) = screen_frames.changed(), if screen_watching.is_some() => {
        let frame = screen_frames.borrow_and_update().clone();
        if let Some(frame) = frame {
          if sink.send(WsMessage::text(frame)).await.is_err() {
            return;
          }
        }
      }
      incoming = stream.next() => match incoming {
        Some(Ok(WsMessage::Text(text))) => match protocol::decode(&text, &link.covers) {
          // Answered here: boot waits on it before the tick loop exists.
          Ok(ClientMessage::Onboarding { reply }) => link.onboarding.answer(reply),
          // Per socket: the inbox does not know which page asked.
          Ok(ClientMessage::Visualizer { on }) => {
            if !on {
              watching = None;
            } else if watching.is_none() {
              // A frame from before the page asked is stale.
              frames.borrow_and_update();
              watching = Some(Watching::new(&link.watchers));
            }
          }
          Ok(ClientMessage::VisualizerScreen { bars: None }) => screen_watching = None,
          Ok(ClientMessage::VisualizerScreen { bars: Some(bars) }) => {
            link
              .screen_bars
              .store(usize::from(bars), Ordering::Relaxed);
            if screen_watching.is_none() {
              screen_frames.borrow_and_update();
              screen_watching = Some(Watching::new(&link.screen_watchers));
            }
          }
          // Only the page that asked gets the 240 KB answer.
          Ok(ClientMessage::Changelog) => outgoing.push(protocol::changelog()),
          Ok(ClientMessage::RefreshLikedMarks) => {
            let app = apps.borrow().clone();
            if let Some(app) = app {
              let app = app.lock().await;
              let rev = app.display_revisions().get(DisplayDomain::LikedMarks);
              if marks_answered.replace(rev) != Some(rev) {
                outgoing.push(protocol::liked_marks(&app, &mut protocol::LikedCursor::default()));
              }
            }
          }
          Ok(ClientMessage::RefreshLiked) => {
            let app = apps.borrow().clone();
            if let Some(app) = app {
              let app = app.lock().await;
              let rev = app.display_revisions().get(DisplayDomain::LikedSongs);
              if liked_answered.replace(rev) != Some(rev) {
                outgoing.push(protocol::liked_snapshot(&app));
              }
            }
          }
          Ok(message) => {
            let _ = link.inbox.send(message);
          }
          Err(error) => log::warn!("gui: unreadable page message: {error}"),
        },
        Some(Ok(_)) => {}
        Some(Err(_)) | None => return,
      },
    }
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use super::*;
  use crate::core::user_config::UserConfig;
  use std::time::SystemTime;

  impl Publisher {
    fn tick(&mut self, app: &App, now: Instant) {
      let tick = self.position(app, now);
      self.broadcast(tick);
    }
  }

  fn shared_app() -> Arc<Mutex<App>> {
    let (tx, _rx) = std::sync::mpsc::channel();
    Arc::new(Mutex::new(App::new(
      tx,
      UserConfig::new(),
      Some(SystemTime::now()),
    )))
  }

  /// A bridge over an app that has finished booting.
  pub(crate) fn booted(
    app: Arc<Mutex<App>>,
  ) -> (Link, Publisher, mpsc::UnboundedReceiver<ClientMessage>) {
    let (_boot, apps) = watch::channel(Some(app));
    channel(apps, Arc::new(BrowserOnboarding::new()), false)
  }

  #[tokio::test]
  #[ignore = "offline performance benchmark"]
  async fn perf_liked_paging() {
    use crate::core::{pagination::Paged, test_helpers::perf_tracks};
    for (name, count) in [("liked_paging_1k", 1_000), ("liked_paging_20k", 20_000)] {
      let mut rows = perf_tracks(count);
      if count == 20_000 {
        // Keep unique IDs, but avoid best-case ordered inserts.
        for (i, row) in rows.iter_mut().enumerate() {
          let n = (i * 7919) % count;
          row.id = Some(format!("{n:022}"));
          row.uri = Some(format!("spotify:track:{n:022}"));
        }
      }
      let load = || {
        let state = shared_app();
        let (link, mut publisher, _inbox) = booted(state.clone());
        let mut rx = link.pushes.subscribe();
        let mut bytes = 0;
        for (index, items) in rows.chunks(50).enumerate() {
          let mut app = state.try_lock().unwrap();
          app.store_saved_tracks_page(Paged {
            items: items.to_vec(),
            offset: (index * 50) as u32,
            limit: 50,
            total: rows.len() as u32,
            next: ((index + 1) * 50 < rows.len()).then(|| "next".into()),
            previous: None,
          });
          app.set_saved_tracks_to_table_continuous();
          app.note_display_changes();
          publisher.publish(app, None);
          while let Ok(message) = rx.try_recv() {
            bytes += message.len();
          }
        }
        assert_eq!(
          state.try_lock().unwrap().track_table.tracks.len(),
          rows.len()
        );
        bytes
      };
      println!("{name} bytes={}", load());
      crate::core::test_helpers::measure(name, 1, load);
    }
  }

  #[tokio::test]
  #[ignore = "offline performance benchmark"]
  async fn perf_bridge_fanout() {
    let app = shared_app();
    let (link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let mut rx = link.pushes.subscribe();
    let app = app.lock().await;
    // Measure delivery separately from publication. Batched timings keep
    // sub-microsecond deliveries above the host clock's resolution.
    const BATCH: usize = 64;
    let payload: Utf8Bytes = "x".repeat(8 * 1024 * 1024).into();
    let mut times = [0; 31];
    for time in &mut times {
      for _ in 0..BATCH {
        link.pushes.send(payload.clone()).unwrap();
      }
      let start = Instant::now();
      for _ in 0..BATCH {
        let message = WsMessage::text(rx.try_recv().unwrap());
        assert_eq!(message.len(), payload.len());
      }
      *time = start.elapsed().as_nanos() / BATCH as u128;
    }
    let mut pushes = 0;
    let mut now = publisher.last_tick;
    for _ in 0..240 {
      now += TICK_EVERY;
      publisher.tick(&app, now);
      pushes += usize::from(rx.try_recv().is_ok());
    }
    println!("perf bridge_delivery_8m batch={BATCH} ns={times:?}");
    times.sort_unstable();
    println!(
      "perf bridge_delivery_8m median={} p95={} ns idle_pushes={pushes}",
      times[15], times[29]
    );
  }

  #[tokio::test]
  #[ignore = "offline performance benchmark"]
  async fn perf_queue_publication() {
    use crate::core::test_helpers::{measure, perf_tracks};

    let state = shared_app();
    state
      .try_lock()
      .unwrap()
      .restore_native_queue(perf_tracks(20_000));
    for (name, watching, disconnected) in [
      ("queue_subscribed_20k", true, false),
      ("queue_before_socket_20k", false, false),
      ("queue_after_disconnect_20k", false, true),
    ] {
      let (link, mut publisher, _inbox) = booted(state.clone());
      let mut receiver = watching.then(|| link.pushes.subscribe());
      if disconnected {
        let page = link.pushes.subscribe();
        let mut rows = perf_tracks(1);
        rows[0].image_url = Some("https://example.test/rest/getCoverArt.view?u=a&t=secret".into());
        link.covers.rewrite_tracks("track_table", 1, &mut rows);
        drop(page);
      }
      measure(name, 1, || {
        let mut app = state.try_lock().unwrap();
        let uri = app.native_queue()[0].uri.clone().unwrap();
        app.move_queue_item(&uri, 0, 1);
        publisher.publish(app, None);
        if let Some(rx) = &mut receiver {
          let mut bytes = 0;
          while let Ok(message) = rx.try_recv() {
            bytes += message.len();
          }
          assert!(bytes > 1_000_000);
        }
      });
      if disconnected {
        assert!(link.covers.has_references());
      }
    }
  }

  #[tokio::test]
  async fn the_first_page_gets_a_private_queue_and_departed_pages_lose_stale_references() {
    let state = shared_app();
    let (link, mut publisher, _inbox) = booted(state.clone());
    let mut tracks = crate::core::test_helpers::perf_tracks(1);
    let cover = "https://example.test/rest/getCoverArt.view?u=viewer&t=private";
    tracks[0].image_url = Some(cover.to_owned());
    let mut app = state.lock().await;
    app.restore_native_queue(tracks);
    publisher.publish(app, None);
    assert!(!link.covers.has_references());

    let mut client = connected(link.clone()).await;
    let queue = tokio::time::timeout(Duration::from_secs(3), async {
      loop {
        let message = next_json(&mut client).await;
        if message["kind"] == "queue" {
          return message;
        }
      }
    })
    .await
    .unwrap();
    let reference = queue["payload"]["native"][0]["image_url"].as_str().unwrap();
    assert!(!reference.contains("private"));
    assert_eq!(link.covers.resolve(reference).as_deref(), Some(cover));
    drop(client);
    tokio::time::timeout(Duration::from_secs(3), async {
      while link.pushes.receiver_count() != 0 {
        tokio::task::yield_now().await;
      }
    })
    .await
    .unwrap();
    let mut app = state.lock().await;
    app.clear_native_queue();
    publisher.publish(app, None);
    assert!(link.covers.resolve(reference).is_none());
  }

  #[tokio::test]
  async fn a_waiting_transport_is_woken_before_the_queue_and_position_are_broadcast() {
    use std::{
      future::Future,
      task::{Context, Wake, Waker},
    };

    struct Transport(broadcast::Sender<Utf8Bytes>);
    impl Wake for Transport {
      fn wake(self: Arc<Self>) {
        assert!(self.0.is_empty());
      }
    }

    let state = shared_app();
    let (link, mut publisher, _inbox) = booted(state.clone());
    let mut rx = link.pushes.subscribe();
    let mut app = state.lock().await;
    app.restore_native_queue(crate::core::test_helpers::perf_tracks(4));
    let mut waiting = std::pin::pin!(state.lock());
    let waker = Waker::from(Arc::new(Transport(link.pushes.clone())));
    let mut cx = Context::from_waker(&waker);
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    publisher.publish(app, Some(publisher.last_tick + TICK_EVERY));
    assert!(waiting.as_mut().poll(&mut cx).is_ready());

    let mut kinds = Vec::new();
    while let Ok(message) = rx.try_recv() {
      let value: serde_json::Value = serde_json::from_str(&message).unwrap();
      kinds.push(value["kind"].as_str().unwrap().to_string());
    }
    assert!(kinds.iter().any(|kind| kind == "queue"));
    assert_eq!(kinds.last().unwrap(), "tick");
  }

  #[tokio::test]
  async fn ticks_are_paced_and_repeat_a_paused_position_only_for_a_new_snapshot() {
    let app = shared_app();
    let (link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let t0 = publisher.last_tick;
    let mut rx = link.pushes.subscribe();
    let mut app = app.lock().await;

    publisher.tick(&app, t0 + Duration::from_millis(100));
    assert!(rx.try_recv().is_err());
    publisher.tick(&app, t0 + Duration::from_millis(249));
    assert!(rx.try_recv().unwrap().contains("\"kind\":\"tick\""));
    assert!(rx.try_recv().is_err());
    publisher.tick(&app, t0 + Duration::from_millis(498));
    assert!(rx.try_recv().is_err());
    link.request_tick.store(true, Ordering::Relaxed);
    publisher.tick(&app, t0 + Duration::from_millis(750));
    assert!(rx.try_recv().is_ok());
    app.song_progress_ms = 42;
    publisher.tick(&app, t0 + Duration::from_millis(1000));
    assert!(rx.try_recv().unwrap().contains("\"payload\":42"));
    app.bump_display(DisplayDomain::Playback);
    publisher.tick(&app, t0 + Duration::from_millis(1250));
    assert!(rx.try_recv().is_ok());
  }

  #[tokio::test]
  async fn a_new_socket_requests_a_fresh_tick_after_an_idle_period() {
    let app = shared_app();
    let (link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let t0 = publisher.last_tick;
    publisher.tick(&*app.lock().await, t0 + TICK_EVERY);
    let mut rx = link.pushes.subscribe();
    let _client = connected(link).await;
    publisher.tick(&*app.lock().await, t0 + TICK_EVERY * 2);
    assert!(rx.try_recv().unwrap().contains("\"kind\":\"tick\""));
  }

  #[test]
  fn a_bridge_with_no_page_for_a_minute_is_abandoned() {
    let t0 = Instant::now();
    let (link, mut publisher, _inbox) = booted(shared_app());

    assert!(!publisher.abandoned(t0 + Duration::from_secs(30), false));
    let page = link.pushes.subscribe();
    assert!(!publisher.abandoned(t0 + Duration::from_secs(120), false));
    drop(page);
    assert!(!publisher.abandoned(t0 + Duration::from_secs(150), false));
    assert!(!publisher.abandoned(t0 + Duration::from_secs(209), false));
    assert!(publisher.abandoned(t0 + Duration::from_secs(210), false));
  }

  #[test]
  fn a_bridge_with_no_page_stays_while_it_plays_and_quits_a_minute_after() {
    let t0 = Instant::now();
    let (_link, mut publisher, _inbox) = booted(shared_app());

    assert!(!publisher.abandoned(t0, false));
    assert!(!publisher.abandoned(t0 + Duration::from_secs(120), true));
    assert!(!publisher.abandoned(t0 + Duration::from_secs(150), false));
    assert!(!publisher.abandoned(t0 + Duration::from_secs(209), false));
    assert!(publisher.abandoned(t0 + Duration::from_secs(210), false));
  }
  #[tokio::test]
  async fn a_lagging_socket_drops_the_backlog_and_gets_a_fresh_resync() {
    use tokio_tungstenite::tungstenite::protocol::Role;
    let (link, _publisher, _inbox) = booted(shared_app());
    let (server_end, client_end) = tokio::io::duplex(64);
    let server = WebSocketStream::from_raw_socket(server_end, Role::Server, None).await;
    let mut client = WebSocketStream::from_raw_socket(client_end, Role::Client, None).await;
    tokio::spawn(run_socket(server, link.clone(), None));

    // The first frame proves the socket subscribed; the tiny pipe then stalls it.
    let first = client.next().await.unwrap().unwrap();
    assert!(first.to_text().unwrap().contains("\"kind\":\"hello\""));
    for _ in 0..70 {
      link.pushes.send("stale".into()).unwrap();
    }

    let mut frames = Vec::new();
    while let Ok(Some(Ok(frame))) =
      tokio::time::timeout(Duration::from_millis(500), client.next()).await
    {
      frames.push(frame.to_text().unwrap().to_string());
    }
    assert!(frames.iter().all(|frame| frame != "stale"));
    let routes = frames
      .iter()
      .filter(|frame| frame.contains("\"kind\":\"route\""))
      .count();
    assert_eq!(routes, 2, "{frames:?}");
  }

  type Client = WebSocketStream<tokio::io::DuplexStream>;

  /// A page socket that `link` serves, past its first message.
  async fn connected(link: Link) -> Client {
    use tokio_tungstenite::tungstenite::protocol::Role;
    let (server_end, client_end) = tokio::io::duplex(1 << 20);
    let server = WebSocketStream::from_raw_socket(server_end, Role::Server, None).await;
    let mut client = WebSocketStream::from_raw_socket(client_end, Role::Client, None).await;
    tokio::spawn(run_socket(server, link, None));
    client.next().await.unwrap().unwrap();
    client
  }

  async fn next_json(client: &mut Client) -> serde_json::Value {
    let frame = client.next().await.unwrap().unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
  }

  #[tokio::test]
  async fn a_socket_recovers_all_liked_ids_after_an_incremental_update() {
    let app = shared_app();
    let (link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let mut client = connected(link).await;
    let rows = crate::core::test_helpers::perf_tracks(2);
    tokio::time::timeout(Duration::from_secs(3), async {
      while next_json(&mut client).await["kind"] != "welcome" {}
      let mut revision = None;
      for (i, row) in rows.iter().enumerate() {
        {
          let mut app = app.lock().await;
          app.store_saved_tracks_page(crate::core::pagination::Paged {
            items: vec![row.clone()],
            offset: i as u32,
            limit: 1,
            total: 2,
            next: (i == 0).then(|| "next".into()),
            previous: None,
          });
          app.note_display_changes();
          publisher.publish(app, None);
        }
        loop {
          let msg = next_json(&mut client).await;
          if msg["kind"] == "liked_marks" {
            assert_eq!(msg["payload"], serde_json::json!([row.id]));
            assert_eq!(msg["since"].as_u64(), revision);
            revision = msg["rev"].as_u64();
            break;
          }
        }
      }
      client
        .send(WsMessage::text(r#"{"type":"refresh_liked_marks"}"#))
        .await
        .unwrap();
      loop {
        let msg = next_json(&mut client).await;
        if msg["kind"] == "liked_marks" {
          assert!(msg.get("since").is_none());
          assert_eq!(msg["payload"], serde_json::json!([rows[0].id, rows[1].id]));
          break;
        }
      }
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn a_socket_can_recover_the_full_liked_list_after_an_append() {
    let app = shared_app();
    let (link, mut publisher, _inbox) = booted(app.clone());
    let mut client = connected(link.clone()).await;
    let rows = crate::core::test_helpers::perf_tracks(2);
    tokio::time::timeout(Duration::from_secs(3), async {
      while next_json(&mut client).await["kind"] != "welcome" {}
      for (i, row) in rows.into_iter().enumerate() {
        {
          let mut app = app.lock().await;
          app.store_saved_tracks_page(crate::core::pagination::Paged {
            items: vec![row],
            offset: i as u32,
            limit: 1,
            total: 2,
            next: (i == 0).then(|| "next".into()),
            previous: None,
          });
          publisher.publish(app, None);
        }
        loop {
          let message = next_json(&mut client).await;
          if message["kind"] == "liked" {
            let payload = &message["payload"];
            assert_eq!(payload["tracks"].as_array().unwrap().len(), 1);
            assert_eq!(payload["prefix_len"].as_u64(), (i == 1).then_some(1));
            break;
          }
        }
      }
      client
        .send(WsMessage::text(r#"{"type":"refresh_liked"}"#))
        .await
        .unwrap();
      for mut page in [client, connected(link).await] {
        loop {
          let message = next_json(&mut page).await;
          if message["kind"] == "liked" {
            let payload = &message["payload"];
            assert_eq!(payload["tracks"].as_array().unwrap().len(), 2);
            assert!(payload.get("prefix_len").is_none());
            break;
          }
        }
      }
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn a_repeated_liked_request_gets_one_full_answer_per_revision() {
    let app = shared_app();
    let (link, _publisher, _inbox) = booted(app.clone());
    let mut client = connected(link).await;
    tokio::time::timeout(Duration::from_secs(3), async {
      while next_json(&mut client).await["kind"] != "welcome" {}
      let mut answers = Vec::new();
      for _ in 0..2 {
        for ask in [
          "refresh_liked",
          "refresh_liked",
          "refresh_liked_marks",
          "refresh_liked_marks",
          "changelog",
        ] {
          let frame = format!(r#"{{"type":"{ask}"}}"#);
          client.send(WsMessage::text(frame)).await.unwrap();
        }
        loop {
          let message = next_json(&mut client).await;
          match message["kind"].as_str().unwrap() {
            "changelog" => break,
            kind @ ("liked" | "liked_marks") => answers.push(kind.to_owned()),
            _ => {}
          }
        }
        app.lock().await.saved_tracks_mut();
      }
      assert_eq!(answers, ["liked", "liked_marks", "liked"]);
    })
    .await
    .unwrap();
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_mobile_socket_shows_the_last_track_before_live_playback_without_faking_play_state() {
    let app = shared_app();
    let (mut link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let dir = tempfile::tempdir().unwrap();
    let mut previous = App::default();
    previous.spotify_connected = true;
    *previous.user_mut() = Some(crate::core::test_helpers::user_info("listener"));
    previous.is_streaming_active = true;
    previous.last_track_id = Some("0000000000000000000001".into());
    previous.native_track_info = Some(crate::core::app::NativeTrackInfo {
      name: "Previous".into(),
      artists: vec!["Singer".into()],
      image_url: Some("https://i.scdn.co/image/cover".into()),
      ..Default::default()
    });
    previous.note_display_changes();
    mobile_home::SavedTrack::capture(&previous)
      .unwrap()
      .save(dir.path());
    let saved = mobile_home::Startup::read(dir.path(), "listener");
    link.startup = Some(Arc::new(saved));
    publisher.startup = link.startup.clone();
    let mut socket = connected(link).await;
    let playback = async |socket: &mut Client| loop {
      let message = next_json(socket).await;
      if message["kind"] == "playback" {
        break message["payload"].clone();
      }
    };
    tokio::time::timeout(Duration::from_secs(2), async {
      let initial = playback(&mut socket).await;
      assert!(initial["item"].is_null());
      assert_eq!(initial["preview"]["title"], "Previous");
      assert_eq!(initial["preview"]["artists"][0], "Singer");
      assert_eq!(
        initial["preview"]["image_url"],
        "https://i.scdn.co/image/cover"
      );
      let state = app;
      let mut app = state.lock().await;
      assert!(app.playback_view().0.is_none());
      app.is_streaming_active = true;
      app.last_track_id = Some("0000000000000000000002".into());
      app.native_track_info = Some(crate::core::app::NativeTrackInfo {
        name: "Live".into(),
        ..Default::default()
      });
      app.note_display_changes();
      publisher.publish(app, None);
      let live = playback(&mut socket).await;
      assert_eq!(live["item"]["title"], "Live");
      assert!(live.get("preview").is_none());
      let mut app = state.lock().await;
      app.native_track_info = None;
      app.note_display_changes();
      publisher.publish(app, None);
      let stopped = playback(&mut socket).await;
      assert!(stopped["item"].is_null());
      assert!(stopped.get("preview").is_none());
    })
    .await
    .unwrap();
  }

  #[cfg(feature = "streaming")]
  #[tokio::test]
  async fn a_mobile_socket_shows_cached_shelves_before_network_results_and_then_replaces_them() {
    use crate::core::test_helpers::{discover_shelves, playlist_info, queued_track, user_info};
    let mut previous = App::default();
    previous.spotify_connected = true;
    *previous.user_mut() = Some(user_info("listener"));
    *previous.playlists_mut() = Some(Default::default());
    let mut playlist = playlist_info("id", "Home", "listener", false);
    playlist.image_url = Some("https://i.scdn.co/image/cover".into());
    previous.all_playlists_mut().push(playlist);
    previous.recently_played = Some(crate::core::pagination::CursorPaged {
      items: vec![queued_track("spotify:track:song", "Song")],
      ..Default::default()
    });
    previous.end_discover_fetch(Some(discover_shelves()));
    previous.note_display_changes();
    let app = shared_app();
    let (mut link, mut publisher, _inbox) = booted(Arc::clone(&app));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
      dir.path().join(mobile_home::HOME_FILE),
      serde_json::to_vec(&Home::capture(&previous).unwrap()).unwrap(),
    )
    .unwrap();
    link.startup = Some(Arc::new(Startup::read(dir.path(), "listener")));
    publisher.startup = link.startup.clone();
    {
      let mut app = app.lock().await;
      app.fetch_discover();
      app.note_display_changes();
    }
    let mut socket = connected(link).await;
    tokio::time::timeout(Duration::from_secs(2), async {
      let mut initial = serde_json::json!({});
      loop {
        let message = next_json(&mut socket).await;
        let kind = message["kind"].as_str().unwrap();
        if kind == "welcome" {
          break;
        }
        initial[kind] = message["payload"].clone();
      }
      assert_eq!(
        initial["library"]["spotify"][0]["image_url"],
        "https://i.scdn.co/image/cover"
      );
      assert_eq!(initial["library"]["editable"], serde_json::json!([]));
      assert_eq!(initial["discover"]["shelves"][0]["title"], "Daily");
      assert_eq!(initial["recently_played"]["tracks"][0]["name"], "Song");
      {
        let mut app = app.lock().await;
        assert!(app.playlists().is_none());
        *app.playlists_mut() = Some(Default::default());
        publisher.publish(app, None);
      }
      loop {
        let message = next_json(&mut socket).await;
        if message["kind"] == "library" {
          assert_eq!(message["payload"]["spotify"], serde_json::json!([]));
          break;
        }
      }
      {
        let mut app = app.lock().await;
        app.end_discover_fetch(None);
        app.note_display_changes();
        publisher.publish(app, None);
      }
      loop {
        let message = next_json(&mut socket).await;
        if message["kind"] == "discover" && message["payload"]["loading"] == false {
          assert!(message["payload"]["shelves"].is_null());
          break;
        }
      }
    })
    .await
    .unwrap();
  }

  /// Sends `ask` and waits until `taken` says the socket handled it.
  async fn ask(client: &mut Client, ask: &str, taken: impl Fn() -> bool) {
    client.send(WsMessage::text(ask)).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !taken() {
      assert!(Instant::now() < deadline, "the socket never took {ask}");
      tokio::time::sleep(Duration::from_millis(1)).await;
    }
  }

  /// The visualizer frames of either kind that arrive within 300 ms.
  async fn visualizer_frames(client: &mut Client) -> Vec<String> {
    let mut frames = Vec::new();
    while let Ok(Some(Ok(frame))) =
      tokio::time::timeout(Duration::from_millis(300), client.next()).await
    {
      let text = frame.to_text().unwrap().to_string();
      if text.contains("\"kind\":\"visualizer") {
        frames.push(text);
      }
    }
    frames
  }

  #[tokio::test]
  async fn a_socket_gets_visualizer_frames_only_while_its_page_shows_the_visualizer() {
    let (link, publisher, _inbox) = booted(shared_app());
    let mut client = connected(link).await;

    // Offered before the page asked: stale by the time it does.
    publisher.frame(&protocol::visualizer(&[0.5], &[]));
    ask(&mut client, r#"{"type":"visualizer","on":true}"#, || {
      publisher.visualizer_watched()
    })
    .await;
    publisher.frame(&protocol::visualizer(&[1.0], &[]));
    let shown = visualizer_frames(&mut client).await;
    ask(&mut client, r#"{"type":"visualizer","on":false}"#, || {
      !publisher.visualizer_watched()
    })
    .await;
    publisher.frame(&protocol::visualizer(&[1.0], &[]));
    let hidden = visualizer_frames(&mut client).await;

    assert_eq!(
      shown,
      [protocol::encode(
        &protocol::visualizer(&[1.0], &[]),
        &CoverLinks::default()
      )]
    );
    assert!(hidden.is_empty(), "{hidden:?}");
  }

  #[tokio::test]
  async fn the_screen_gets_its_own_frames_at_the_band_count_it_asked_for() {
    let (link, publisher, _inbox) = booted(shared_app());
    let mut client = connected(link).await;
    let offer = || {
      publisher.frame(&protocol::visualizer(&[1.0], &[]));
      publisher.screen_frame(&protocol::visualizer_screen(&[1.0], &[]));
    };

    ask(
      &mut client,
      r#"{"type":"visualizer_screen","bars":24}"#,
      || publisher.screen_watched() == Some(24),
    )
    .await;
    offer();
    let shown = visualizer_frames(&mut client).await;
    ask(
      &mut client,
      r#"{"type":"visualizer_screen","bars":40}"#,
      || publisher.screen_watched() == Some(40),
    )
    .await;
    ask(
      &mut client,
      r#"{"type":"visualizer_screen","bars":null}"#,
      || publisher.screen_watched().is_none(),
    )
    .await;
    offer();
    let hidden = visualizer_frames(&mut client).await;

    assert_eq!(
      shown,
      [protocol::encode(
        &protocol::visualizer_screen(&[1.0], &[]),
        &CoverLinks::default()
      )]
    );
    assert!(hidden.is_empty(), "{hidden:?}");
    assert!(!publisher.visualizer_watched());
  }
}
