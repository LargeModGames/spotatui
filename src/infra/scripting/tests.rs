use crate::core::action::Action;
use crate::core::plugin_api::{ArtistRef, PlaybackState, TrackInfo};

use super::engine::ScriptEngine;
use super::events::{diff_events, ScriptEvent};
use super::shared::HttpResponseData;

fn track(uri: &str, name: &str) -> TrackInfo {
  TrackInfo {
    generated_name: None,
    uri: Some(uri.to_string()),
    name: name.to_string(),
    artists: vec!["Artist".to_string()],
    album: "Album".to_string(),
    duration_ms: 200_000,
    id: None,
    album_id: None,
    artist_refs: vec![ArtistRef {
      id: None,
      name: "Artist".to_string(),
    }],
    is_playable: true,
    is_local: false,
    track_number: 0,
    explicit: false,
    image_url: None,
    release_date: None,
  }
}

fn playback(track: Option<TrackInfo>, is_playing: bool, progress_ms: u64) -> PlaybackState {
  PlaybackState {
    track,
    is_playing,
    progress_ms,
    shuffle: false,
    repeat: "off".to_string(),
    volume_percent: Some(50),
    device: None,
  }
}

/// Take all currently-queued actions out of the shared buffer.
/// (Assertions pattern-match, the style this suite has always used.)
fn drain(engine: &ScriptEngine) -> Vec<Action> {
  engine.shared.effects.borrow_mut().drain(..).collect()
}

/// Assert a single action was queued and return it.
fn one(engine: &ScriptEngine) -> Action {
  let mut effects = drain(engine);
  assert_eq!(effects.len(), 1, "expected exactly one effect");
  effects.pop().unwrap()
}

// --- handler registration + emission ---

#[test]
fn track_change_handler_queues_notify() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "test",
      r#"
        spotatui.on("track_change", function(pb)
          spotatui.notify("now: " .. pb.track.name, 5)
        end)
      "#,
    )
    .unwrap();

  *engine.shared.playback.borrow_mut() = Some(playback(Some(track("uri:1", "Song A")), true, 0));
  engine.emit(ScriptEvent::TrackChange);

  match one(&engine) {
    Action::Notify(msg, ttl) => {
      assert_eq!(msg, "now: Song A");
      assert_eq!(ttl, 5);
    }
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn empty_playback_fields_reach_lua_as_nil() {
  let mut engine = ScriptEngine::new().unwrap();
  *engine.shared.playback.borrow_mut() = Some(playback(Some(track("uri:1", "Song A")), true, 0));
  engine
    .load_source(
      "test",
      r#"
        local pb = spotatui.playback()
        local t = spotatui.current_track()
        spotatui.notify(tostring(pb.device == nil) .. ":" .. tostring(pb.track.release_date == nil) .. ":" .. tostring(t.id == nil), 1)
      "#,
    )
    .unwrap();

  match one(&engine) {
    Action::Notify(msg, 1) => assert_eq!(msg, "true:true:true"),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn empty_fields_in_an_event_playback_reach_lua_as_nil() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "test",
      r#"
        spotatui.on("track_change", function(pb)
          spotatui.notify(tostring(pb.device == nil), 1)
        end)
      "#,
    )
    .unwrap();

  *engine.shared.playback.borrow_mut() = Some(playback(Some(track("uri:1", "Song A")), true, 0));
  engine.emit(ScriptEvent::TrackChange);

  match one(&engine) {
    Action::Notify(msg, 1) => assert_eq!(msg, "true"),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn erroring_handler_is_disabled_after_one_strike() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "bad",
      r#"
        spotatui.on("start", function() error("boom") end)
        spotatui.on("start", function() spotatui.notify("healthy", 1) end)
      "#,
    )
    .unwrap();

  engine.emit(ScriptEvent::Start);
  let first = drain(&engine);
  // One error notify (from the bad handler) plus the healthy notify.
  assert_eq!(first.len(), 2);
  match &first[0] {
    Action::NotifyError(m, 6) => assert!(m.contains("error in on_start")),
    _ => panic!("expected error notify first"),
  }
  match &first[1] {
    Action::Notify(m, 1) => assert_eq!(m, "healthy"),
    _ => panic!("expected healthy notify second"),
  }

  // Second emit: bad handler removed, only the healthy one fires (no new error).
  engine.emit(ScriptEvent::Start);
  match one(&engine) {
    Action::Notify(m, 1) => assert_eq!(m, "healthy"),
    _ => panic!("expected only the healthy notify"),
  }
}

#[test]
fn unknown_event_name_is_an_error() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source("test", r#"spotatui.on("bogus_event", function() end)"#);
  assert!(result.is_err());
}

// --- require_api ---

#[test]
fn require_api_at_or_below_current_succeeds() {
  use crate::core::plugin_api::API_VERSION;
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("test", &format!("spotatui.require_api({API_VERSION})"))
    .unwrap();
  engine
    .load_source("test2", "spotatui.require_api(1)")
    .unwrap();
}

#[test]
fn require_api_above_current_fails_with_clear_message() {
  use crate::core::plugin_api::API_VERSION;
  let mut engine = ScriptEngine::new().unwrap();
  let too_high = API_VERSION + 1;
  let err = engine
    .load_source("test", &format!("spotatui.require_api({too_high})"))
    .unwrap_err()
    .to_string();
  assert!(err.contains(&too_high.to_string()), "message: {err}");
  assert!(err.contains(&API_VERSION.to_string()), "message: {err}");

  // The engine is not poisoned: a later, compatible plugin still loads.
  engine.load_source("ok", "spotatui.require_api(1)").unwrap();
}

#[test]
fn require_api_rejects_non_positive_version() {
  let mut engine = ScriptEngine::new().unwrap();
  assert!(engine
    .load_source("test", "spotatui.require_api(0)")
    .is_err());
}

// --- action functions queue the right effect ---

fn run_action(src: &str) -> Action {
  let mut engine = ScriptEngine::new().unwrap();
  engine.load_source("test", src).unwrap();
  one(&engine)
}

#[test]
fn action_play_queues_play() {
  assert!(matches!(run_action("spotatui.play()"), Action::Play));
}

#[test]
fn action_pause_queues_pause() {
  assert!(matches!(run_action("spotatui.pause()"), Action::Pause));
}

#[test]
fn action_next_queues_next() {
  assert!(matches!(run_action("spotatui.next()"), Action::NextTrack));
}

#[test]
fn action_previous_queues_previous() {
  assert!(matches!(
    run_action("spotatui.previous()"),
    Action::PreviousTrack
  ));
}

#[test]
fn action_seek_queues_seek() {
  match run_action("spotatui.seek(12345)") {
    Action::SeekTo(ms) => assert_eq!(ms, 12345),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn action_set_volume_clamps_above_100() {
  match run_action("spotatui.set_volume(250)") {
    Action::SetVolume(v) => assert_eq!(v, 100),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
  match run_action("spotatui.set_volume(-10)") {
    Action::SetVolume(v) => assert_eq!(v, 0),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn action_shuffle_queues_set_shuffle() {
  match run_action("spotatui.shuffle(true)") {
    Action::SetShuffle(on) => assert!(on),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
  match run_action("spotatui.shuffle(false)") {
    Action::SetShuffle(on) => assert!(!on),
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn action_search_queues_search_effect() {
  match run_action(r#"spotatui.search("daft punk")"#) {
    Action::Search(q) => assert_eq!(q, "daft punk"),
    _ => panic!("expected a Search effect"),
  }
}

#[test]
fn action_notify_default_ttl_is_4() {
  match run_action(r#"spotatui.notify("hi")"#) {
    Action::Notify(m, ttl) => {
      assert_eq!(m, "hi");
      assert_eq!(ttl, 4);
    }
    _ => panic!("expected a Notify effect"),
  }
}

mod http_tests {
  use super::*;

  /// Run `test` inside a tokio runtime, passing a URL backed by a local listener that
  /// accepts connections but never responds. The real request spawned by `http_get` /
  /// `http_post` hangs until the client timeout, so it can never race the injected
  /// synthetic result, and no traffic leaves the machine.
  fn with_runtime_engine(test: impl FnOnce(&mut ScriptEngine, &str)) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let mut engine = ScriptEngine::new().unwrap();
    test(&mut engine, &url);
  }

  fn response(status: u16, body: &str) -> HttpResponseData {
    HttpResponseData {
      status,
      body: body.to_string(),
    }
  }

  #[test]
  fn json_round_trip() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "json",
        r#"
          local decoded = spotatui.json_decode('{"name":"Song","nested":{"ok":true},"items":[1,2]}')
          local encoded = spotatui.json_encode(decoded)
          local again = spotatui.json_decode(encoded)
          spotatui.notify(again.name .. ":" .. tostring(again.nested.ok) .. ":" .. tostring(again.items[2]), 1)
        "#,
      )
      .unwrap();

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "Song:true:2"),
      _ => panic!("expected json round-trip notify"),
    }
  }

  #[test]
  fn json_decode_invalid_input_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "json",
        r#"
          local ok = pcall(function()
            spotatui.json_decode("{")
          end)
          spotatui.notify(tostring(ok), 1)
        "#,
      )
      .unwrap();

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "false"),
      _ => panic!("expected pcall failure notify"),
    }
  }

  #[test]
  fn json_encode_non_serializable_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "json",
        r#"
          local ok = pcall(function()
            spotatui.json_encode(function() end)
          end)
          spotatui.notify(tostring(ok), 1)
        "#,
      )
      .unwrap();

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "false"),
      _ => panic!("expected pcall failure notify"),
    }
  }

  #[test]
  fn json_null_decodes_to_sentinel_not_nil() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "json",
        r#"
          local NULL = spotatui.json_decode("null")
          local decoded = spotatui.json_decode('{"x":null}')
          spotatui.notify(tostring(decoded.x == nil) .. ":" .. tostring(decoded.x == NULL), 1)
        "#,
      )
      .unwrap();

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "false:true"),
      _ => panic!("expected null sentinel notify"),
    }
  }

  #[test]
  fn http_get_callback_fires_on_synthetic_success() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              if err then
                spotatui.notify(err, 1)
              else
                spotatui.notify(resp.body, 1)
              end
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(200, "hello")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "hello"),
        _ => panic!("expected http success notify"),
      }
    });
  }

  #[tokio::test(flavor = "current_thread")]
  async fn http_get_spawn_path_delivers_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
      let (mut socket, _) = listener.accept().await.unwrap();
      let mut buf = [0_u8; 1024];
      let _ = socket.read(&mut buf).await.unwrap();
      let body = "from server";
      let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        body.len(),
        body
      );
      socket.write_all(response.as_bytes()).await.unwrap();
    });

    let mut engine = ScriptEngine::new().unwrap();
    let source = format!(
      r#"
        spotatui.http_get("http://{addr}/lyrics", function(resp, err)
          if err then
            spotatui.notify(err, 1)
          else
            spotatui.notify(tostring(resp.status) .. ":" .. resp.body, 1)
          end
        end)
      "#
    );
    engine.load_source("fetcher", &source).unwrap();

    for _ in 0..100 {
      engine.drain_http_callbacks_for_test();
      if !engine.shared.effects.borrow().is_empty() {
        break;
      }
      tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "200:from server"),
      _ => panic!("expected spawned http response notify"),
    }
    server.await.unwrap();
  }

  #[test]
  fn http_post_callback_fires_on_synthetic_success() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_post("{url}", "body", nil, function(resp, err)
              if err then
                spotatui.notify(err, 1)
              else
                spotatui.notify(tostring(resp.status) .. ":" .. resp.body, 1)
              end
            end)
          "#
      );
      engine.load_source("poster", &source).unwrap();

      engine.inject_http_result(1, Ok(response(201, "created")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "201:created"),
        _ => panic!("expected http post success notify"),
      }
    });
  }

  #[test]
  fn http_get_callback_fires_on_synthetic_error() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              if err then
                spotatui.notify(err, 1)
              else
                spotatui.notify(resp.body, 1)
              end
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Err("dns failed".to_string()));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "dns failed"),
        _ => panic!("expected http error notify"),
      }
    });
  }

  #[test]
  fn http_callback_is_one_shot() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              spotatui.notify(resp.body, 1)
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(200, "first")));
      engine.drain_http_callbacks_for_test();
      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "first"),
        _ => panic!("expected first callback notify"),
      }

      engine.inject_http_result(1, Ok(response(200, "second")));
      engine.drain_http_callbacks_for_test();
      assert!(drain(engine).is_empty());
    });
  }

  #[test]
  fn http_callbacks_keep_token_identity_after_earlier_delivery() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}a", function(resp, err)
              spotatui.notify("a:" .. resp.body, 1)
            end)
            spotatui.http_get("{url}b", function(resp, err)
              spotatui.notify("b:" .. resp.body, 1)
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(200, "one")));
      engine.drain_http_callbacks_for_test();
      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "a:one"),
        _ => panic!("expected first callback notify"),
      }

      engine.inject_http_result(2, Ok(response(200, "two")));
      engine.drain_http_callbacks_for_test();
      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "b:two"),
        _ => panic!("expected second callback notify"),
      }
    });
  }

  #[test]
  fn http_callback_attribution() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              spotatui.set_playbar(resp.body)
            end)
          "#
      );
      engine.load_source("lyrics_plugin", &source).unwrap();

      engine.inject_http_result(1, Ok(response(200, "lyrics ready")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::SetPlaybarSegment { plugin, text } => {
          assert_eq!(plugin, "lyrics_plugin");
          assert_eq!(text.as_deref(), Some("lyrics ready"));
        }
        _ => panic!("expected attributed playbar segment"),
      }
    });
  }

  #[test]
  fn http_callback_error_queues_notify_error_without_breaking_engine() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              error("callback boom")
            end)
          "#
      );
      engine.load_source("bad_fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(200, "ignored")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::NotifyError(msg, 6) => {
          assert!(msg.contains("bad_fetcher"));
          assert!(msg.contains("error in http callback"));
          assert!(msg.contains("callback boom"));
        }
        _ => panic!("expected http callback error notify"),
      }
      assert!(engine.shared.current_plugin.borrow().is_empty());

      engine
        .load_source("healthy", r#"spotatui.notify("still alive", 1)"#)
        .unwrap();
      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "still alive"),
        _ => panic!("expected engine to keep running"),
      }
    });
  }

  #[test]
  fn http_get_invalid_scheme_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    let result = engine.load_source(
      "fetcher",
      r#"spotatui.http_get("ftp://example.com", function() end)"#,
    );
    assert!(result.is_err());
    assert!(result
      .unwrap_err()
      .to_string()
      .contains("unsupported URL scheme"));
  }

  #[test]
  fn http_get_no_runtime_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    let result = engine.load_source(
      "fetcher",
      r#"spotatui.http_get("https://example.com", function() end)"#,
    );
    assert!(result.is_err());
    assert!(result
      .unwrap_err()
      .to_string()
      .contains("no tokio runtime available"));
  }

  #[test]
  fn http_resp_ok_true_for_2xx() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              spotatui.notify(tostring(resp.ok), 1)
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(204, "")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "true"),
        _ => panic!("expected ok=true notify"),
      }
    });
  }

  #[test]
  fn http_resp_ok_false_for_4xx() {
    with_runtime_engine(|engine, url| {
      let source = format!(
        r#"
            spotatui.http_get("{url}", function(resp, err)
              spotatui.notify(tostring(resp.ok) .. ":" .. tostring(err == nil), 1)
            end)
          "#
      );
      engine.load_source("fetcher", &source).unwrap();

      engine.inject_http_result(1, Ok(response(404, "not found")));
      engine.drain_http_callbacks_for_test();

      match one(engine) {
        Action::Notify(msg, 1) => assert_eq!(msg, "false:true"),
        _ => panic!("expected ok=false notify"),
      }
    });
  }
}

// --- drain_effects: routes through App methods ---

#[cfg(test)]
mod drain_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use chrono::Duration as ChronoDuration;
  use rspotify::model::{
    context::{Actions, CurrentPlaybackContext},
    CurrentlyPlayingType, Device, DeviceType, PlayableItem, RepeatState,
  };
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[allow(deprecated)]
  fn make_device() -> Device {
    Device {
      id: Some("dev-test".to_string()),
      is_active: true,
      is_private_session: false,
      is_restricted: false,
      name: "Test Device".to_string(),
      _type: DeviceType::Computer,
      volume_percent: Some(50),
    }
  }

  #[allow(deprecated)]
  fn make_context(is_playing: bool, shuffle_state: bool) -> CurrentPlaybackContext {
    CurrentPlaybackContext {
      device: make_device(),
      repeat_state: RepeatState::Off,
      shuffle_state,
      context: None,
      timestamp: chrono::Utc::now(),
      progress: None,
      is_playing,
      item: None,
      currently_playing_type: CurrentlyPlayingType::Unknown,
      actions: Actions::default(),
    }
  }

  #[allow(deprecated)]
  fn make_context_with_track(is_playing: bool) -> CurrentPlaybackContext {
    use crate::core::test_helpers::full_track;
    let track = full_track("4uLU6hMCjMI75M1A2tKUQC", "Test Song");
    CurrentPlaybackContext {
      device: make_device(),
      repeat_state: RepeatState::Off,
      shuffle_state: false,
      context: None,
      timestamp: chrono::Utc::now(),
      progress: Some(ChronoDuration::milliseconds(0)),
      is_playing,
      item: Some(PlayableItem::Track(track)),
      currently_playing_type: CurrentlyPlayingType::Track,
      actions: Actions::default(),
    }
  }

  fn push_effect(engine: &ScriptEngine, effect: Action) {
    engine.shared.effects.borrow_mut().push(effect);
  }

  #[test]
  fn drain_pause_while_playing_dispatches_pause_playback() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(true, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::Pause);
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::PausePlayback) => {}
      _ => panic!("expected PausePlayback, got unexpected variant (IoEvent is not Debug)"),
    }
  }

  #[test]
  fn drain_pause_while_already_paused_is_noop() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(false, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::Pause);
    engine.drain_effects(&mut app);

    assert!(rx.try_recv().is_err(), "expected no IoEvent dispatched");
  }

  #[test]
  fn drain_play_while_paused_dispatches_start_playback() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(false, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::Play);
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::StartPlayback(None, None, None)) => {}
      _ => panic!(
        "expected StartPlayback(None,None,None), got unexpected variant (IoEvent is not Debug)"
      ),
    }
  }

  #[test]
  fn drain_play_while_already_playing_is_noop() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(true, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::Play);
    engine.drain_effects(&mut app);

    assert!(rx.try_recv().is_err(), "expected no IoEvent dispatched");
  }

  #[test]
  fn drain_shuffle_true_when_off_dispatches_shuffle_true() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(false, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::SetShuffle(true));
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::Shuffle(true)) => {}
      _ => panic!("expected Shuffle(true), got unexpected variant (IoEvent is not Debug)"),
    }
  }

  #[test]
  fn drain_shuffle_false_when_already_off_is_noop() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context(false, false));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::SetShuffle(false));
    engine.drain_effects(&mut app);

    assert!(rx.try_recv().is_err(), "expected no IoEvent dispatched");
  }

  #[test]
  fn drain_set_volume_sets_pending_volume() {
    let (mut app, _rx) = make_app();

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::SetVolume(80));
    engine.drain_effects(&mut app);

    assert_eq!(app.pending_volume, Some(80));
  }

  #[test]
  fn drain_seek_with_track_context_dispatches_seek() {
    let (mut app, rx) = make_app();
    app.current_playback_context = Some(make_context_with_track(true));

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::SeekTo(30_000));
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::Seek(ms)) => assert_eq!(ms, 30_000),
      _ => panic!("expected Seek(30000), got unexpected variant (IoEvent is not Debug)"),
    }
  }

  #[test]
  fn drain_notify_error_sets_error_flag_on_app() {
    let (mut app, _rx) = make_app();

    let engine = ScriptEngine::new().unwrap();
    push_effect(
      &engine,
      Action::NotifyError("plugin crashed".to_string(), 6),
    );
    engine.drain_effects(&mut app);

    assert_eq!(app.status_message(), Some("plugin crashed"));
    assert!(app.status_message_is_error());
  }

  #[test]
  fn drain_notify_error_blocks_subsequent_normal_notify() {
    let (mut app, _rx) = make_app();

    let engine = ScriptEngine::new().unwrap();
    push_effect(&engine, Action::NotifyError("error msg".to_string(), 6));
    push_effect(&engine, Action::Notify("normal msg".to_string(), 4));
    engine.drain_effects(&mut app);

    assert_eq!(app.status_message(), Some("error msg"));
    assert!(app.status_message_is_error());
  }
}

// --- register_command ---

#[test]
fn register_command_happy_path() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "myplugin",
      r#"spotatui.register_command("hello", function() spotatui.notify("hi", 1) end)"#,
    )
    .unwrap();
  assert!(drain(&engine).is_empty());
}

#[test]
fn register_command_empty_name_is_error() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source("test", r#"spotatui.register_command("", function() end)"#);
  assert!(result.is_err());
}

#[test]
fn register_command_whitespace_name_is_error() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source(
    "test",
    r#"spotatui.register_command("bad name", function() end)"#,
  );
  assert!(result.is_err());
}

#[test]
fn register_command_duplicate_is_error() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("a", r#"spotatui.register_command("cmd", function() end)"#)
    .unwrap();
  let result = engine.load_source("b", r#"spotatui.register_command("cmd", function() end)"#);
  assert!(result.is_err());
}

// --- run_pending_commands ---

#[cfg(test)]
mod command_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn run_pending_commands_invokes_callback() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "myplugin",
        r#"spotatui.register_command("greet", function() spotatui.notify("hello", 2) end)"#,
      )
      .unwrap();
    let (mut app, _rx) = make_app();
    app.queue_plugin_command("greet".to_string());
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("hello"));
  }

  #[test]
  fn run_pending_commands_unknown_name_sets_error() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.queue_plugin_command("nonexistent".to_string());
    engine.run_pending_commands(&mut app);
    assert!(app.status_message_is_error());
    assert!(app.status_message().unwrap_or("").contains("nonexistent"));
  }

  #[test]
  fn run_pending_commands_erroring_callback_sets_error_and_stays_registered() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "badplugin",
        r#"spotatui.register_command("boom", function() error("explode") end)"#,
      )
      .unwrap();
    let (mut app, _rx) = make_app();
    app.queue_plugin_command("boom".to_string());
    engine.run_pending_commands(&mut app);
    assert!(app.status_message_is_error());

    // Second invocation: command must still be registered (not removed).
    app.pending_plugin_commands.clear();
    app.clear_status_message();
    app.queue_plugin_command("boom".to_string());
    engine.run_pending_commands(&mut app);
    assert!(app.status_message_is_error());
  }

  #[test]
  fn run_pending_commands_sets_current_plugin_during_invocation() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "myplugin",
        r#"spotatui.register_command("check_plugin", function()
          spotatui.notify("ok", 1)
        end)"#,
      )
      .unwrap();
    let (mut app, _rx) = make_app();
    app.queue_plugin_command("check_plugin".to_string());
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("ok"));
    // current_plugin is cleared after the call
    assert!(engine.shared.current_plugin.borrow().is_empty());
  }
}

// --- set_playbar ---

#[test]
fn set_playbar_queues_segment_with_current_plugin() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("myplugin", r#"spotatui.set_playbar("hello world")"#)
    .unwrap();
  match one(&engine) {
    Action::SetPlaybarSegment { plugin, text } => {
      assert_eq!(plugin, "myplugin");
      assert_eq!(text, Some("hello world".to_string()));
    }
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn set_playbar_nil_queues_clear() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("myplugin", r#"spotatui.set_playbar(nil)"#)
    .unwrap();
  match one(&engine) {
    Action::SetPlaybarSegment { plugin, text } => {
      assert_eq!(plugin, "myplugin");
      assert!(text.is_none());
    }
    other => panic!("unexpected effect: {:?}", std::mem::discriminant(&other)),
  }
}

#[cfg(test)]
mod playbar_effect_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn applying_set_playbar_segment_inserts_into_map() {
    let (mut app, _rx) = make_app();
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::SetPlaybarSegment {
        plugin: "myplugin".to_string(),
        text: Some("seg text".to_string()),
      });
    engine.drain_effects(&mut app);
    assert_eq!(
      app
        .plugin_playbar_segments
        .get("myplugin")
        .map(|s| s.as_str()),
      Some("seg text")
    );
  }

  #[test]
  fn applying_set_playbar_segment_nil_removes_from_map() {
    let (mut app, _rx) = make_app();
    app
      .plugin_playbar_segments
      .insert("myplugin".to_string(), "old".to_string());
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::SetPlaybarSegment {
        plugin: "myplugin".to_string(),
        text: None,
      });
    engine.drain_effects(&mut app);
    assert!(!app.plugin_playbar_segments.contains_key("myplugin"));
  }
}

// --- popup ---

#[test]
fn popup_plain_string_lines_work() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("test", r#"spotatui.popup("My Title", "single line")"#)
    .unwrap();
  match one(&engine) {
    Action::ShowPopup(p) => {
      assert_eq!(p.title, "My Title");
      assert_eq!(p.lines.len(), 1);
      assert_eq!(p.lines[0].text, "single line");
      assert!(p.lines[0].fg.is_none());
      assert!(!p.lines[0].bold);
      assert!(!p.lines[0].italic);
    }
    other => panic!("unexpected: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn popup_array_of_strings() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source("test", r#"spotatui.popup("T", {"line 1", "line 2"})"#)
    .unwrap();
  match one(&engine) {
    Action::ShowPopup(p) => {
      assert_eq!(p.lines.len(), 2);
      assert_eq!(p.lines[0].text, "line 1");
      assert_eq!(p.lines[1].text, "line 2");
    }
    other => panic!("unexpected: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn popup_styled_table_lines() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "test",
      r#"spotatui.popup("T", {{ text = "bold red", fg = "Red", bold = true, italic = false }})"#,
    )
    .unwrap();
  match one(&engine) {
    Action::ShowPopup(p) => {
      assert_eq!(p.lines.len(), 1);
      assert_eq!(p.lines[0].text, "bold red");
      assert_eq!(p.lines[0].fg, Some(crate::core::theme::Color::Red));
      assert!(p.lines[0].bold);
      assert!(!p.lines[0].italic);
    }
    other => panic!("unexpected: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn popup_bad_color_raises() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source(
    "test",
    r#"spotatui.popup("T", {{ text = "hi", fg = "NotAColor" }})"#,
  );
  assert!(result.is_err(), "unknown named colors should raise");
  assert!(
    engine.shared.effects.borrow().is_empty(),
    "invalid popup must not be queued"
  );
}

#[test]
fn popup_missing_text_field_raises() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source("test", r#"spotatui.popup("T", {{ bold = true }})"#);
  assert!(result.is_err(), "missing 'text' field should be an error");
}

#[test]
fn popup_non_table_non_string_line_raises() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source("test", r#"spotatui.popup("T", {42})"#);
  assert!(result.is_err(), "integer line should be an error");
}

#[cfg(test)]
mod popup_effect_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::plugin_api::{PluginPopup, PopupLine};
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn applying_show_popup_sets_app_popup_and_resets_scroll() {
    let (mut app, _rx) = make_app();
    app.view.plugin_popup_scroll = 5;
    let engine = ScriptEngine::new().unwrap();
    let popup = PluginPopup {
      title: "Test".to_string(),
      lines: vec![PopupLine {
        text: "hello".to_string(),
        fg: None,
        bold: false,
        italic: false,
      }],
    };
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::ShowPopup(popup.clone()));
    engine.drain_effects(&mut app);
    assert_eq!(app.plugin_popup, Some(popup));
    assert_eq!(app.view.plugin_popup_scroll, 0);
  }
}

// --- set_theme ---

#[test]
fn set_theme_valid_field_queues_effect() {
  let mut engine = ScriptEngine::new().unwrap();
  engine
    .load_source(
      "test",
      r#"spotatui.set_theme({ playbar_text = "Magenta" })"#,
    )
    .unwrap();
  match one(&engine) {
    Action::SetTheme(pairs) => {
      assert_eq!(pairs.len(), 1);
      assert_eq!(pairs[0].0, crate::core::theme::ThemeField::PlaybarText);
      assert_eq!(pairs[0].1, crate::core::theme::Color::Magenta);
    }
    other => panic!("unexpected: {:?}", std::mem::discriminant(&other)),
  }
}

#[test]
fn set_theme_unknown_field_raises() {
  let mut engine = ScriptEngine::new().unwrap();
  let result = engine.load_source("test", r#"spotatui.set_theme({ not_a_field = "Red" })"#);
  assert!(result.is_err(), "unknown theme field should raise");
}

#[test]
fn set_theme_bad_color_raises() {
  let mut engine = ScriptEngine::new().unwrap();
  for color in ["NotAColor", "999, 999, 999", "1, 2, 3, 4"] {
    let source = format!(r#"spotatui.set_theme({{ playbar_text = "{color}" }})"#);
    let result = engine.load_source("test", &source);
    assert!(result.is_err(), "invalid color {color:?} should raise");
    assert!(
      engine.shared.effects.borrow().is_empty(),
      "invalid theme must not be queued"
    );
  }
}

#[cfg(test)]
mod theme_effect_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn applying_set_theme_mutates_app_theme_field() {
    let (mut app, _rx) = make_app();
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::SetTheme(vec![(
        crate::core::theme::ThemeField::PlaybarText,
        crate::core::theme::Color::Magenta,
      )]));
    engine.drain_effects(&mut app);
    assert_eq!(
      app.user_config.theme.playbar_text,
      crate::core::theme::Color::Magenta
    );
  }
}

// --- diff_events ---

#[test]
fn diff_none_to_some_is_track_change() {
  let new = Some(playback(Some(track("uri:1", "A")), true, 0));
  let q = Some(vec![]);
  let events = diff_events(&None, &None, &new, &q);
  assert!(events.contains(&ScriptEvent::TrackChange));
  // None -> playing also flips is_playing.
  assert!(events.contains(&ScriptEvent::PlaybackStateChange));
}

#[test]
fn diff_track_change_on_different_uri() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 0));
  let new = Some(playback(Some(track("uri:2", "B")), true, 0));
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &new, &q);
  assert!(events.contains(&ScriptEvent::TrackChange));
  assert!(!events.contains(&ScriptEvent::PlaybackStateChange));
}

#[test]
fn diff_play_pause_flip() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 1000));
  let new = Some(playback(Some(track("uri:1", "A")), false, 1000));
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &new, &q);
  assert_eq!(events, vec![ScriptEvent::PlaybackStateChange]);
}

#[test]
fn diff_seek_backward_beyond_threshold() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 10_000));
  let new = Some(playback(Some(track("uri:1", "A")), true, 5_000));
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &new, &q);
  assert!(events.contains(&ScriptEvent::Seek));
}

#[test]
fn diff_seek_forward_beyond_threshold() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 1_000));
  let new = Some(playback(Some(track("uri:1", "A")), true, 9_000));
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &new, &q);
  assert!(events.contains(&ScriptEvent::Seek));
}

#[test]
fn diff_small_forward_jump_is_not_seek() {
  // 3s forward jump is within Connect polling tolerance.
  let old = Some(playback(Some(track("uri:1", "A")), true, 1_000));
  let new = Some(playback(Some(track("uri:1", "A")), true, 4_000));
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &new, &q);
  assert!(!events.contains(&ScriptEvent::Seek));
}

#[test]
fn diff_volume_change() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 1_000));
  let mut new = playback(Some(track("uri:1", "A")), true, 1_000);
  new.volume_percent = Some(80);
  let q = Some(vec![]);
  let events = diff_events(&old, &q, &Some(new), &q);
  assert!(events.contains(&ScriptEvent::VolumeChange));
}

#[test]
fn diff_queue_change() {
  let old = Some(playback(Some(track("uri:1", "A")), true, 1_000));
  let new = old.clone();
  let old_q = Some(vec!["a".to_string()]);
  let new_q = Some(vec!["a".to_string(), "b".to_string()]);
  let events = diff_events(&old, &old_q, &new, &new_q);
  assert_eq!(events, vec![ScriptEvent::QueueChange]);
}

// --- dispatch-backed actions ---

#[cfg(test)]
mod action_tests {
  use super::*;
  use crate::core::action::RepeatSetting;
  use crate::core::app::{App, UserInfo};
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn set_repeat_maps_all_modes() {
    for (mode, expected) in [
      ("off", RepeatSetting::Off),
      ("track", RepeatSetting::Track),
      ("context", RepeatSetting::Context),
    ] {
      match run_action(&format!(r#"spotatui.set_repeat("{mode}")"#)) {
        Action::SetRepeat(setting) => assert_eq!(setting, expected),
        _ => panic!("expected SetRepeat for mode '{mode}'"),
      }
    }
  }

  #[test]
  fn set_repeat_invalid_mode_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.set_repeat("all")"#)
      .is_err());
  }

  #[test]
  fn cycle_repeat_queues_cycle_effect() {
    assert!(matches!(
      run_action("spotatui.cycle_repeat()"),
      Action::CycleRepeat
    ));
  }

  #[test]
  fn play_uri_track_uses_uri_list() {
    match run_action(r#"spotatui.play_uri("spotify:track:abc123")"#) {
      Action::PlayUris { uris, offset: None } => {
        assert_eq!(uris, vec!["spotify:track:abc123".to_string()]);
      }
      _ => panic!("expected PlayUris"),
    }
  }

  #[test]
  fn play_uri_album_uses_context() {
    match run_action(r#"spotatui.play_uri("spotify:album:abc123")"#) {
      Action::PlayContext { uri, offset: None } => {
        assert_eq!(uri, "spotify:album:abc123");
      }
      _ => panic!("expected PlayContext"),
    }
  }

  #[test]
  fn play_uri_garbage_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.play_uri("not-a-uri")"#)
      .is_err());
  }

  #[test]
  fn youtube_music_uris_play_like_those_of_spotify() {
    assert!(matches!(
      run_action(r#"spotatui.play_uri("ytmusic:track:abc")"#),
      Action::PlayUris { uris, offset: None } if uris == ["ytmusic:track:abc"]
    ));
    for uri in [
      "ytmusic:album:MPREb_a",
      "ytmusic:playlist:PLa",
      "ytmusic:artist:UCa",
    ] {
      assert!(matches!(
        run_action(&format!(r#"spotatui.play_context("{uri}", 2)"#)),
        Action::PlayContext { uri: context, offset: Some(2) } if context == uri
      ));
    }
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.play_uri("ytmusic:page:FEmusic_home")"#)
      .is_err());
  }

  #[test]
  fn play_context_carries_offset() {
    match run_action(r#"spotatui.play_context("spotify:playlist:p1", 5)"#) {
      Action::PlayContext {
        uri,
        offset: Some(offset),
      } => {
        assert_eq!(uri, "spotify:playlist:p1");
        assert_eq!(offset, 5);
      }
      _ => panic!("expected PlayContext with offset"),
    }
  }

  #[test]
  fn play_context_rejects_track_uri() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.play_context("spotify:track:t1")"#)
      .is_err());
  }

  #[test]
  fn add_to_queue_queues_dispatch() {
    match run_action(r#"spotatui.add_to_queue("spotify:track:t1")"#) {
      Action::AddToQueue(uri) => {
        assert_eq!(uri, "spotify:track:t1");
      }
      _ => panic!("expected AddToQueue"),
    }
  }

  #[test]
  fn create_playlist_with_uris() {
    match run_action(r#"spotatui.create_playlist("Mix", {"spotify:track:a", "spotify:track:b"})"#) {
      Action::CreatePlaylist { name, track_uris } => {
        assert_eq!(name, "Mix");
        assert_eq!(track_uris.len(), 2);
      }
      _ => panic!("expected CreatePlaylist"),
    }
  }

  #[test]
  fn create_playlist_empty_name_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.create_playlist("  ")"#)
      .is_err());
  }

  #[test]
  fn playlist_remove_track_requires_position() {
    match run_action(r#"spotatui.playlist_remove_track("p1", "t1", 0)"#) {
      Action::RemoveTrackFromPlaylist {
        playlist,
        track,
        position,
      } => {
        assert_eq!(playlist, "p1");
        assert_eq!(track, "t1");
        assert_eq!(position, 0);
      }
      _ => panic!("expected RemoveTrackFromPlaylist"),
    }

    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.playlist_remove_track("p1", "t1")"#)
      .is_err());
    assert!(engine
      .load_source("test", r#"spotatui.playlist_remove_track("p1", "t1", -1)"#)
      .is_err());
  }

  #[test]
  fn transfer_playback_does_not_persist_device() {
    match run_action(r#"spotatui.transfer_playback("dev-1")"#) {
      Action::TransferPlayback { device_id, persist } => {
        assert_eq!(device_id, "dev-1");
        assert!(!persist);
      }
      _ => panic!("expected TransferPlayback"),
    }
  }

  #[test]
  fn follow_and_save_actions_map_to_events() {
    assert!(matches!(
      run_action(r#"spotatui.toggle_save_track("spotify:track:t1")"#),
      Action::ToggleSaveTrack(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.save_album("a1")"#),
      Action::SaveAlbum(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.unsave_album("a1")"#),
      Action::UnsaveAlbum(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.save_show("s1")"#),
      Action::SaveShow(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.unsave_show("s1")"#),
      Action::UnsaveShow(_)
    ));
    match run_action(r#"spotatui.follow_artist("ar1")"#) {
      Action::FollowArtist(id) => {
        assert_eq!(id, "ar1");
      }
      _ => panic!("expected FollowArtist"),
    }
    assert!(matches!(
      run_action(r#"spotatui.unfollow_artist("ar1")"#),
      Action::UnfollowArtist(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.follow_playlist("p1")"#),
      Action::FollowPlaylist(_)
    ));
    assert!(matches!(
      run_action(r#"spotatui.unfollow_playlist("p1")"#),
      Action::UnfollowPlaylist(_)
    ));
  }

  #[test]
  fn empty_string_argument_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("test", r#"spotatui.add_to_queue("")"#)
      .is_err());
  }

  #[test]
  fn drain_add_to_queue_sends_io_event() {
    let (mut app, rx) = make_app();
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::AddToQueue("spotify:track:t1".to_string()));
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::AddItemToQueue(uri)) => assert_eq!(uri, "spotify:track:t1"),
      _ => panic!("expected AddItemToQueue on channel (IoEvent is not Debug)"),
    }
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_queued_youtube_music_track_goes_to_the_queue_of_spotatui_with_its_title() {
    use crate::infra::ytmusic::{dispatch, test_answers, testing::Mock};
    let song = ("video-00001", "One", "Ann", false);
    let mock = Mock::guest(move |_, _| Ok(test_answers::queue(&[song]))).await;
    while mock.events.try_recv().is_ok() {}
    let uri = "ytmusic:track:video-00001";
    let queued = Action::AddToQueue(uri.to_string());
    let _ = mock.app.lock().await.apply(queued);
    let Ok(IoEvent::YtMusic(event)) = mock.events.try_recv() else {
      panic!("expected a request for YouTube Music");
    };

    dispatch::answer_now(&mock.app, *event).await;

    let app = mock.app.lock().await;
    let queue: Vec<_> = app
      .native_queue()
      .iter()
      .map(|track| (track.uri.as_deref(), track.name.as_str()))
      .collect();
    assert_eq!(queue, [(Some(uri), "One")]);
  }

  #[test]
  fn drain_unfollow_playlist_resolves_current_user() {
    let (mut app, rx) = make_app();
    *app.user_mut() = Some(UserInfo {
      id: "me-123".to_string(),
      display_name: None,
      country: None,
    });
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::UnfollowPlaylist("p1".to_string()));
    engine.drain_effects(&mut app);

    match rx.try_recv() {
      Ok(IoEvent::UserUnfollowPlaylist(user_id, playlist_id)) => {
        assert_eq!(user_id, "me-123");
        assert_eq!(playlist_id, "p1");
      }
      _ => panic!("expected UserUnfollowPlaylist on channel (IoEvent is not Debug)"),
    }
  }

  #[test]
  fn drain_unfollow_playlist_without_user_sets_error() {
    let (mut app, rx) = make_app();
    let engine = ScriptEngine::new().unwrap();
    engine
      .shared
      .effects
      .borrow_mut()
      .push(Action::UnfollowPlaylist("p1".to_string()));
    engine.drain_effects(&mut app);

    assert!(rx.try_recv().is_err(), "no IoEvent expected");
    assert!(app.status_message_is_error());
  }
}

// --- callback snapshots ---

mod cache_refresh_tests {
  use super::*;
  use crate::core::app::{ActiveBlock, App, NativeTrackInfo, NativeTrackKind, RouteId};
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::{channel, Receiver};
  use std::time::SystemTime;

  fn make_app() -> (App, Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.state_path = None;
    (app, rx)
  }

  fn playing(app: &mut App, name: &str) {
    app.is_streaming_active = true;
    app.native_track_info = Some(NativeTrackInfo {
      name: name.to_string(),
      artists: vec!["Artist".to_string()],
      album: "Album".to_string(),
      duration_ms: 200_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    #[allow(deprecated)]
    app.set_devices(rspotify::model::device::DevicePayload {
      devices: vec![rspotify::model::Device {
        id: Some(name.to_string()),
        name: name.to_string(),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        _type: rspotify::model::DeviceType::Computer,
        volume_percent: Some(50),
      }],
    });
  }

  #[test]
  fn a_timer_callback_reads_current_state_with_or_without_event_handlers() {
    for with_handler in [false, true] {
      let mut engine = ScriptEngine::new().unwrap();
      let (mut app, _rx) = make_app();
      if with_handler {
        engine
          .load_source("reader", r#"spotatui.on("seek", function() end)"#)
          .unwrap();
      }
      engine.on_start(&mut app);
      engine
        .load_source(
          "reader",
          r#"
            spotatui.set_timeout(0, function()
              local track = spotatui.current_track()
              spotatui.notify((track and track.name or "nil") .. ":" .. #spotatui.devices(), 1)
            end)
          "#,
        )
        .unwrap();
      playing(&mut app, "Track B");
      engine.on_tick(&mut app);
      assert_eq!(app.status_message(), Some("Track B:1"));
    }
  }

  #[test]
  fn a_screen_key_callback_reads_current_state_without_a_pending_command() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "reader",
        r#"
          spotatui.register_screen("reader", {
            on_key = function(key)
              local track = spotatui.current_track()
              spotatui.notify((track and track.name or "nil") .. ":" .. #spotatui.devices(), 1)
            end,
          })
        "#,
      )
      .unwrap();
    engine.on_start(&mut app);
    playing(&mut app, "Track B");
    app
      .pending_plugin_screen_keys
      .push(("reader".to_string(), "x".to_string()));
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("Track B:1"));
  }

  #[test]
  fn a_plugin_command_does_not_swallow_pending_playback_or_device_events() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "reader",
        r#"
          tracks, devices = 0, 0
          spotatui.on("track_change", function() tracks = tracks + 1 end)
          spotatui.on("device_change", function() devices = devices + 1 end)
          spotatui.register_command("read", function()
            spotatui.notify(spotatui.current_track().name .. ":" .. spotatui.devices()[1].name, 1)
          end)
        "#,
      )
      .unwrap();
    playing(&mut app, "Track A");
    engine.on_start(&mut app);
    playing(&mut app, "Track B");
    app.pending_plugin_commands.push("read".to_string());
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("Track B:Track B"));
    engine.on_tick(&mut app);
    engine.on_tick(&mut app);
    assert_eq!(engine.lua.globals().get::<i64>("tracks").unwrap(), 1);
    assert_eq!(engine.lua.globals().get::<i64>("devices").unwrap(), 1);
  }

  #[test]
  fn handlers_registered_by_a_command_only_receive_changes_after_unhandled_ticks() {
    let event_names = [
      "track_change",
      "playback_state_change",
      "queue_change",
      "device_change",
      "search_results",
      "route_change",
    ];
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "listener",
        r#"
          events = {}
          spotatui.register_command("listen", function()
            for _, name in ipairs({"track_change", "playback_state_change", "queue_change",
                                   "device_change", "search_results", "route_change"}) do
              events[name] = 0
              spotatui.on(name, function() events[name] = events[name] + 1 end)
            end
            spotatui.on("search_results", function()
              local first = spotatui.search_results().tracks[1]
              seen_search = first and first.name or "none"
            end)
          end)
          spotatui.register_command("read_search", function()
            local first = spotatui.search_results().tracks[1]
            spotatui.notify(first and first.name or "none", 1)
          end)
        "#,
      )
      .unwrap();
    engine.on_start(&mut app);
    app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue);
    for name in ["Track A", "Track B"] {
      playing(&mut app, name);
      app.native_is_playing = Some(true);
      app.set_spotify_queue(Some(crate::core::app::QueueState {
        currently_playing: None,
        queue: vec![crate::core::plugin_api::PlayableInfo::Track(track(
          name, name,
        ))],
      }));
      app
        .plugin_data_generations
        .bump(crate::core::app::PluginDataKind::Search);
      engine.on_tick(&mut app);
    }

    app.pending_plugin_commands.push("listen".to_string());
    engine.run_pending_commands(&mut app);
    engine.on_tick(&mut app);
    engine.on_tick(&mut app);
    let events: mlua::Table = engine.lua.globals().get("events").unwrap();
    for name in event_names {
      let count = events.get::<u64>(name).unwrap();
      assert_eq!(count, 0, "replayed {name} from before registration");
    }

    playing(&mut app, "Track C");
    app.native_is_playing = Some(false);
    app.set_spotify_queue(None);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(crate::core::pagination::Paged {
        items: vec![track("spotify:track:needle", "Needle")],
        ..Default::default()
      }),
      ..Default::default()
    });
    app
      .plugin_data_generations
      .bump(crate::core::app::PluginDataKind::Search);
    app.push_navigation_stack(RouteId::Settings, ActiveBlock::Settings);
    app.pending_plugin_commands.push("read_search".to_string());
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("Needle"));
    engine.on_tick(&mut app);
    engine.on_tick(&mut app);
    for name in event_names {
      let count = events.get::<u64>(name).unwrap();
      assert_eq!(count, 1, "expected one new {name}");
    }
    assert_eq!(
      engine.lua.globals().get::<String>("seen_search").unwrap(),
      "Needle"
    );
  }

  #[test]
  fn a_screen_opened_by_a_key_and_closed_by_a_timer_gets_on_open_and_on_close() {
    for with_handler in [false, true] {
      let mut engine = ScriptEngine::new().unwrap();
      let (mut app, _rx) = make_app();
      if with_handler {
        engine
          .load_source("pages", r#"spotatui.on("seek", function() end)"#)
          .unwrap();
      }
      engine
        .load_source(
          "pages",
          r#"
            opened, closed = 0, 0
            spotatui.register_screen("a", {
              title = "A",
              on_key = function(key)
                spotatui.show_screen("b")
                spotatui.set_timeout(0, function()
                  if spotatui.current_route() == "plugin:b" then spotatui.close_screen("b") end
                end)
              end,
            })
            spotatui.register_screen("b", {
              title = "B",
              on_key = function() end,
              on_open = function() opened = opened + 1 end,
              on_close = function() closed = closed + 1 end,
            })
          "#,
        )
        .unwrap();
      engine
        .load_source("pages", r#"spotatui.show_screen("a")"#)
        .unwrap();
      engine.drain_effects(&mut app);
      engine.on_start(&mut app);

      app
        .pending_plugin_screen_keys
        .push(("a".to_string(), "x".to_string()));
      engine.run_pending_commands(&mut app);
      engine.on_tick(&mut app);

      assert_eq!(
        app.get_current_route().id,
        RouteId::PluginScreen("a".to_string()),
        "with_handler={with_handler}"
      );
      let globals = engine.lua.globals();
      assert_eq!(
        globals.get::<i64>("opened").unwrap(),
        1,
        "with_handler={with_handler}"
      );
      assert_eq!(
        globals.get::<i64>("closed").unwrap(),
        1,
        "with_handler={with_handler}"
      );
    }
  }

  #[test]
  fn a_key_event_that_runs_no_lua_leaves_the_snapshots_alone() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "reader",
        r#"
          spotatui.register_command("read", function()
            spotatui.notify(spotatui.current_track().name, 1)
          end)
        "#,
      )
      .unwrap();
    engine.on_start(&mut app);
    playing(&mut app, "Track B");
    engine.run_pending_commands(&mut app);
    assert!(engine.shared.playback.borrow().is_none());
    assert!(engine.shared.devices.borrow().is_empty());

    app.pending_plugin_commands.push("read".to_string());
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("Track B"));
  }
}

// --- async data reads (spotatui.get_*) ---

#[cfg(test)]
mod data_read_tests {
  use super::*;
  use crate::core::app::{App, LyricsStatus, PluginDataKind};
  use crate::core::plugin_api::PlaylistInfo;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::{Duration, Instant, SystemTime};

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  fn playlist(name: &str) -> PlaylistInfo {
    PlaylistInfo {
      generated_name: None,
      uri: format!("spotify:playlist:{name}"),
      name: name.to_string(),
      owner: "owner".to_string(),
      track_count: 3,
      id: Some(name.to_string()),
      owner_id: Some("owner".to_string()),
      collaborative: false,
      public: Some(true),
      image_url: None,
    }
  }

  const GET_PLAYLISTS_NOTIFY: &str = r#"
    spotatui.get_playlists(function(data, err)
      if err then
        spotatui.notify("err: " .. err, 1)
      else
        spotatui.notify("ok: " .. #data .. ":" .. (data[1] and data[1].name or "-"), 1)
      end
    end)
  "#;

  #[test]
  fn get_playlists_dispatches_io_event_and_resolves_on_bump() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();
    engine.load_source("reader", GET_PLAYLISTS_NOTIFY).unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);

    match rx.try_recv() {
      Ok(IoEvent::GetPlaylists) => {}
      _ => panic!("expected GetPlaylists dispatch (IoEvent is not Debug)"),
    }
    // Not resolved yet: generation unchanged.
    assert!(drain(&engine).is_empty());

    // Simulate the network write + bump, then the next engine pass resolves.
    *app.all_playlists_mut() = vec![playlist("Jams")];
    app.plugin_data_generations.bump(PluginDataKind::Playlists);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(500));

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "ok: 1:Jams"),
      _ => panic!("expected data callback notify"),
    }
  }

  #[test]
  fn data_request_times_out_with_distinct_error() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("reader", GET_PLAYLISTS_NOTIFY).unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);
    assert!(drain(&engine).is_empty());

    // Never bump; jump past the deadline.
    engine.process_data_requests_for_test(&mut app, now + Duration::from_secs(16));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "err: request timed out"),
      _ => panic!("expected timeout notify"),
    }
  }

  #[test]
  fn erroring_data_callback_queues_notify_error_and_is_one_shot() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "bad_reader",
        r#"spotatui.get_playlists(function(data, err) error("data boom") end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);
    app.plugin_data_generations.bump(PluginDataKind::Playlists);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(1));

    match one(&engine) {
      Action::NotifyError(msg, 6) => {
        assert!(msg.contains("bad_reader"));
        assert!(msg.contains("data boom"));
      }
      _ => panic!("expected data callback error notify"),
    }
    assert!(engine.shared.current_plugin.borrow().is_empty());

    // The slot is cleared: another bump must not re-fire the callback.
    app.plugin_data_generations.bump(PluginDataKind::Playlists);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(2));
    assert!(drain(&engine).is_empty());
  }

  #[test]
  fn two_same_kind_requests_both_resolve_on_one_bump() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "reader",
        r#"
          spotatui.get_playlists(function(data, err) spotatui.notify("first", 1) end)
          spotatui.get_playlists(function(data, err) spotatui.notify("second", 1) end)
        "#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);
    app.plugin_data_generations.bump(PluginDataKind::Playlists);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(1));

    let effects = drain(&engine);
    let messages: Vec<String> = effects
      .into_iter()
      .filter_map(|e| match e {
        Action::Notify(m, _) => Some(m),
        _ => None,
      })
      .collect();
    assert_eq!(messages, vec!["first".to_string(), "second".to_string()]);
  }

  #[test]
  fn get_search_results_dispatches_query() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();
    engine
      .load_source(
        "searcher",
        r#"spotatui.get_search_results("daft punk", function(data, err) end)"#,
      )
      .unwrap();

    engine.process_data_requests_for_test(&mut app, Instant::now());
    match rx.try_recv() {
      Ok(IoEvent::GetSearchResults(q, _, _)) => assert_eq!(q, "daft punk"),
      _ => panic!("expected GetSearchResults dispatch (IoEvent is not Debug)"),
    }
  }

  #[cfg(feature = "youtube")]
  #[test]
  fn get_search_results_supersedes_the_running_youtube_search() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    let generation = app.begin_youtube_search();
    let rev = app.source_revision();
    engine
      .load_source(
        "searcher",
        r#"spotatui.get_search_results("daft punk", function(data, err) end)"#,
      )
      .unwrap();

    engine.process_data_requests_for_test(&mut app, Instant::now());

    assert!(!app.is_newest_youtube_search(generation, rev));
  }

  #[test]
  fn get_search_results_empty_query_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    let result = engine.load_source(
      "searcher",
      r#"spotatui.get_search_results("", function() end)"#,
    );
    assert!(result.is_err());
  }

  #[test]
  fn get_lyrics_terminal_status_delivers_immediately_without_dispatch() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();
    app.set_lyrics(
      LyricsStatus::Found,
      Some(vec![(1500, "hello lyrics".to_string())]),
      false,
    );

    engine
      .load_source(
        "lyricist",
        r#"
          spotatui.get_lyrics(function(data, err)
            spotatui.notify(data.status .. ":" .. data.lines[1].text .. ":" .. data.lines[1].time_ms, 1)
          end)
        "#,
      )
      .unwrap();

    engine.process_data_requests_for_test(&mut app, Instant::now());
    assert!(
      rx.try_recv().is_err(),
      "lyrics must not dispatch an IoEvent"
    );
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "found:hello lyrics:1500"),
      _ => panic!("expected immediate lyrics notify"),
    }
  }

  #[test]
  fn get_lyrics_pending_resolves_when_fetch_completes() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();
    app.set_lyrics(LyricsStatus::Loading, None, false);

    engine
      .load_source(
        "lyricist",
        r#"spotatui.get_lyrics(function(data, err) spotatui.notify(data.status, 1) end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);
    assert!(
      rx.try_recv().is_err(),
      "lyrics must not dispatch an IoEvent"
    );
    assert!(drain(&engine).is_empty());

    app.set_lyrics(LyricsStatus::NotFound, None, false);
    app.plugin_data_generations.bump(PluginDataKind::Lyrics);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(1));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "not_found"),
      _ => panic!("expected pending lyrics notify"),
    }
  }

  /// The driver ticks the script engine *before* its track-change detector, so
  /// on the tick a track changes `lyrics_status` is still `Found` for the
  /// previous track. `get_lyrics` from a `track_change` handler must wait for
  /// the new lyrics rather than resolving with the old ones.
  #[test]
  fn get_lyrics_waits_when_the_stored_lyrics_are_for_the_previous_track() {
    use crate::core::app::{NativeTrackInfo, NativeTrackKind};

    fn playing(app: &mut App, name: &str) {
      app.is_streaming_active = true;
      app.native_track_info = Some(NativeTrackInfo {
        name: name.to_string(),
        artists: vec!["The Artist".to_string()],
        album: "The Album".to_string(),
        duration_ms: 180_000,
        kind: NativeTrackKind::Track,
        image_url: None,
      });
    }

    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();

    // Track A is playing and its lyrics have landed.
    playing(&mut app, "Track A");
    app.desired_lyrics_identity = Some(("Track A".to_string(), "The Artist".to_string()));
    app.set_lyrics(
      LyricsStatus::Found,
      Some(vec![(0, "lyrics for A".to_string())]),
      false,
    );

    // Playback moves to track B. The detector has NOT run yet, so the lyrics
    // state still describes A - this is the exact window the bug lived in.
    playing(&mut app, "Track B");

    engine
      .load_source(
        "lyricist",
        r#"spotatui.get_lyrics(function(data, err) spotatui.notify(data.lines[1].text, 1) end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);
    assert!(
      rx.try_recv().is_err(),
      "lyrics must not dispatch an IoEvent"
    );
    assert!(
      drain(&engine).is_empty(),
      "must not resolve with the previous track's lyrics"
    );

    // The detector then runs and B's lyrics land, bumping the generation.
    app.desired_lyrics_identity = Some(("Track B".to_string(), "The Artist".to_string()));
    app.set_lyrics(
      LyricsStatus::Found,
      Some(vec![(0, "lyrics for B".to_string())]),
      false,
    );
    app.plugin_data_generations.bump(PluginDataKind::Lyrics);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(1));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "lyrics for B"),
      _ => panic!("expected B's lyrics"),
    }
  }

  /// The currency check must not stall the normal case: lyrics that belong to
  /// the track actually playing still resolve in the same pass.
  #[test]
  fn get_lyrics_for_the_current_track_still_delivers_immediately() {
    use crate::core::app::{NativeTrackInfo, NativeTrackKind};

    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.is_streaming_active = true;
    app.native_track_info = Some(NativeTrackInfo {
      name: "Track A".to_string(),
      artists: vec!["The Artist".to_string()],
      album: "The Album".to_string(),
      duration_ms: 180_000,
      kind: NativeTrackKind::Track,
      image_url: None,
    });
    app.desired_lyrics_identity = Some(("Track A".to_string(), "The Artist".to_string()));
    app.set_lyrics(
      LyricsStatus::Found,
      Some(vec![(0, "lyrics for A".to_string())]),
      false,
    );

    engine
      .load_source(
        "lyricist",
        r#"spotatui.get_lyrics(function(data, err) spotatui.notify(data.lines[1].text, 1) end)"#,
      )
      .unwrap();

    engine.process_data_requests_for_test(&mut app, Instant::now());
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "lyrics for A"),
      _ => panic!("expected immediate delivery"),
    }
  }

  #[cfg(feature = "youtube-music")]
  #[tokio::test]
  async fn a_youtube_music_queue_read_resolves_locally_in_playback_order() {
    let test = crate::infra::progressive_playback::testing::session_app(&["Now", "Later"]).await;
    let mut app = test.mock.app.lock().await;
    app.push_test_native_queue_track(track("ytmusic:track:queued", "Queued"));
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "reader",
        r#"
      spotatui.get_queue(function(data, err)
        spotatui.notify(data.currently_playing.track.name .. ":" ..
          data.items[1].track.name .. ":" .. data.items[2].track.name, 1)
      end)
    "#,
      )
      .unwrap();
    engine.process_data_requests_for_test(&mut app, Instant::now());
    assert!(matches!(one(&engine), Action::Notify(msg, 1) if msg == "Now:Queued:Later"));
    assert!(test.mock.events.try_recv().is_err());
  }

  #[test]
  fn get_queue_resolves_with_flattened_items() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "queuer",
        r#"
          spotatui.get_queue(function(data, err)
            local current = data.currently_playing and data.currently_playing.track.name or "-"
            spotatui.notify(current .. ":" .. #data.items .. ":" .. data.items[1].kind, 1)
          end)
        "#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_data_requests_for_test(&mut app, now);

    app.set_spotify_queue(Some(crate::core::app::QueueState {
      currently_playing: Some(crate::core::plugin_api::PlayableInfo::Track(track(
        "uri:now",
        "Now Playing",
      ))),
      queue: vec![crate::core::plugin_api::PlayableInfo::Track(track(
        "uri:next", "Next Up",
      ))],
    }));
    app.plugin_data_generations.bump(PluginDataKind::Queue);
    engine.process_data_requests_for_test(&mut app, now + Duration::from_millis(1));

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "Now Playing:1:track"),
      _ => panic!("expected queue notify"),
    }
  }

  #[test]
  fn cached_playlists_read_refreshes_on_generation_change() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();

    // First tick: sentinel forces a refresh of the (empty) snapshot.
    engine.on_tick(&mut app);
    engine
      .load_source(
        "sync",
        r#"spotatui.notify("n=" .. #spotatui.playlists(), 1)"#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "n=0"),
      _ => panic!("expected empty cached read"),
    }

    // Data lands without a bump: the cache must NOT refresh.
    *app.all_playlists_mut() = vec![playlist("A")];
    engine.on_tick(&mut app);
    engine
      .load_source(
        "sync2",
        r#"spotatui.notify("n=" .. #spotatui.playlists(), 1)"#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "n=0"),
      _ => panic!("expected stale cached read before bump"),
    }

    // After the bump the next tick refreshes.
    app.plugin_data_generations.bump(PluginDataKind::Playlists);
    engine.on_tick(&mut app);
    engine
      .load_source(
        "sync3",
        r#"spotatui.notify("n=" .. #spotatui.playlists(), 1)"#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "n=1"),
      _ => panic!("expected refreshed cached read"),
    }
  }
}

// --- timers ---

#[cfg(test)]
mod timer_tests {
  use super::*;
  use std::time::{Duration, Instant};

  #[test]
  fn set_timeout_fires_once() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "timer",
        r#"spotatui.set_timeout(100, function() spotatui.notify("fired", 1) end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_timers_for_test(now); // arms; not due yet
    assert!(drain(&engine).is_empty());

    engine.process_timers_for_test(now + Duration::from_millis(150));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "fired"),
      _ => panic!("expected timeout notify"),
    }

    // One-shot: never fires again.
    engine.process_timers_for_test(now + Duration::from_millis(500));
    assert!(drain(&engine).is_empty());
  }

  #[test]
  fn set_interval_repeats_and_skips_missed_periods() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "timer",
        r#"spotatui.set_interval(100, function() spotatui.notify("tick", 1) end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_timers_for_test(now); // arm
    engine.process_timers_for_test(now + Duration::from_millis(150));
    assert_eq!(drain(&engine).len(), 1);

    engine.process_timers_for_test(now + Duration::from_millis(260));
    assert_eq!(drain(&engine).len(), 1);

    // A long stall fires ONCE (no catch-up burst), rescheduled from `now`.
    engine.process_timers_for_test(now + Duration::from_millis(2000));
    assert_eq!(drain(&engine).len(), 1);
  }

  #[test]
  fn cancel_timer_before_due_prevents_firing() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "timer",
        r#"
          local h = spotatui.set_timeout(100, function() spotatui.notify("nope", 1) end)
          spotatui.cancel_timer(h)
        "#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_timers_for_test(now);
    engine.process_timers_for_test(now + Duration::from_millis(500));
    assert!(drain(&engine).is_empty());
  }

  #[test]
  fn erroring_interval_is_removed_with_notify_error() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "bad_timer",
        r#"spotatui.set_interval(100, function() error("interval boom") end)"#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_timers_for_test(now);
    engine.process_timers_for_test(now + Duration::from_millis(150));
    match one(&engine) {
      Action::NotifyError(msg, 6) => {
        assert!(msg.contains("bad_timer"));
        assert!(msg.contains("interval boom"));
      }
      _ => panic!("expected timer error notify"),
    }

    // One strike: the interval is gone.
    engine.process_timers_for_test(now + Duration::from_millis(1000));
    assert!(drain(&engine).is_empty());
  }

  #[test]
  fn timer_set_inside_event_handler_fires() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "timer",
        r#"
          spotatui.on("start", function()
            spotatui.set_timeout(50, function() spotatui.notify("deferred", 1) end)
          end)
        "#,
      )
      .unwrap();

    engine.emit(ScriptEvent::Start);
    assert!(drain(&engine).is_empty());

    let now = Instant::now();
    engine.process_timers_for_test(now); // arms next pass
    engine.process_timers_for_test(now + Duration::from_millis(100));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "deferred"),
      _ => panic!("expected deferred timer notify"),
    }
  }

  #[test]
  fn timer_set_inside_timer_callback_fires_next_pass() {
    let mut engine = ScriptEngine::new().unwrap();
    engine
      .load_source(
        "timer",
        r#"
          spotatui.set_timeout(10, function()
            spotatui.set_timeout(10, function() spotatui.notify("nested", 1) end)
          end)
        "#,
      )
      .unwrap();

    let now = Instant::now();
    engine.process_timers_for_test(now);
    engine.process_timers_for_test(now + Duration::from_millis(20));
    assert!(drain(&engine).is_empty(), "outer fired, nested only queued");
    // The nested timer arms on the NEXT pass; its delay counts from there.
    engine.process_timers_for_test(now + Duration::from_millis(50));
    assert!(drain(&engine).is_empty(), "nested armed, not yet due");
    engine.process_timers_for_test(now + Duration::from_millis(100));
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "nested"),
      _ => panic!("expected nested timer notify"),
    }
  }

  #[test]
  fn negative_ms_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("timer", r#"spotatui.set_timeout(-5, function() end)"#)
      .is_err());
    assert!(engine
      .load_source("timer", r#"spotatui.set_interval(0, function() end)"#)
      .is_err());
  }
}

// --- plugin_id sanitizer ---

#[test]
fn plugin_id_strips_lua_suffix_and_sanitizes() {
  use super::shared::plugin_id;
  assert_eq!(plugin_id("stats.lua"), "stats");
  assert_eq!(plugin_id("my-plugin"), "my-plugin");
  assert_eq!(plugin_id("weird name!.lua"), "weird_name_");
  assert_eq!(plugin_id("dir.plugin"), "dir_plugin");
  assert_eq!(plugin_id("под.lua"), "___");
}

// --- directory plugin loading (spotatui plugin add) ---

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static TMP_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Fresh, unique temp directory to act as a config dir.
fn temp_config_dir() -> PathBuf {
  let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
  let dir = std::env::temp_dir().join(format!("spotatui_lua_load_{}_{}", std::process::id(), n));
  let _ = std::fs::remove_dir_all(&dir);
  std::fs::create_dir_all(&dir).unwrap();
  dir
}

fn write_file(path: &Path, contents: &str) {
  std::fs::create_dir_all(path.parent().unwrap()).unwrap();
  std::fs::write(path, contents).unwrap();
}

/// True if any queued effect is a successful Notify carrying `needle`.
fn has_notify(engine: &ScriptEngine, needle: &str) -> bool {
  drain(engine).into_iter().any(|e| match e {
    Action::Notify(msg, _) => msg.contains(needle),
    _ => false,
  })
}

#[test]
fn dir_plugin_main_lua_is_loaded() {
  let cfg = temp_config_dir();
  write_file(
    &cfg.join("plugins").join("foo").join("main.lua"),
    r#"spotatui.notify("loaded foo", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 1);
  assert!(has_notify(&engine, "loaded foo"));
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn dir_plugin_init_lua_is_used_as_fallback() {
  let cfg = temp_config_dir();
  write_file(
    &cfg.join("plugins").join("bar").join("init.lua"),
    r#"spotatui.notify("loaded bar", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 1);
  assert!(has_notify(&engine, "loaded bar"));
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn dir_plugin_without_entry_point_is_skipped() {
  let cfg = temp_config_dir();
  // Directory exists but has no main.lua/init.lua, plus a hidden dir that must be ignored.
  std::fs::create_dir_all(cfg.join("plugins").join("empty")).unwrap();
  write_file(
    &cfg.join("plugins").join(".hidden").join("main.lua"),
    r#"spotatui.notify("should not load", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 0);
  assert!(drain(&engine).is_empty());
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn dir_plugin_can_require_sibling_module() {
  let cfg = temp_config_dir();
  let plugin = cfg.join("plugins").join("qux");
  write_file(
    &plugin.join("helper.lua"),
    r#"return { msg = "from helper" }"#,
  );
  write_file(
    &plugin.join("main.lua"),
    r#"
      local helper = require("helper")
      spotatui.notify(helper.msg, 1)
    "#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  // A successful load proves `require` resolved the sibling module via package.path.
  assert_eq!(loaded, 1);
  assert!(has_notify(&engine, "from helper"));
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn single_file_and_directory_plugins_both_load() {
  let cfg = temp_config_dir();
  write_file(
    &cfg.join("plugins").join("flat.lua"),
    r#"spotatui.notify("flat", 1)"#,
  );
  write_file(
    &cfg.join("plugins").join("nested").join("main.lua"),
    r#"spotatui.notify("nested", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 2);
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn directory_named_with_lua_extension_loads_once_without_error() {
  // A directory literally named `weird.lua` must be treated only as a directory plugin,
  // not also fed to the single-file path (which would raise a spurious load error).
  let cfg = temp_config_dir();
  write_file(
    &cfg.join("plugins").join("weird.lua").join("main.lua"),
    r#"spotatui.notify("weird ok", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 1);
  let effects = drain(&engine);
  assert!(
    !effects
      .iter()
      .any(|e| matches!(e, Action::NotifyError(_, _))),
    "a .lua-named directory must not produce a load error"
  );
  std::fs::remove_dir_all(&cfg).unwrap();
}

#[test]
fn hidden_single_file_plugin_is_skipped() {
  // Hidden files (e.g. macOS `._foo.lua` cruft) must be ignored, matching the directory branch.
  let cfg = temp_config_dir();
  write_file(
    &cfg.join("plugins").join(".secret.lua"),
    r#"spotatui.notify("should not load", 1)"#,
  );

  let mut engine = ScriptEngine::new().unwrap();
  let loaded = engine.load_user_scripts(&cfg);

  assert_eq!(loaded, 0);
  assert!(drain(&engine).is_empty());
  std::fs::remove_dir_all(&cfg).unwrap();
}

// --- plugin storage ---

#[cfg(test)]
mod storage_tests {
  use super::*;

  /// Engine with a temp config dir registered (empty plugins dir is fine).
  fn engine_with_dir(cfg: &Path) -> ScriptEngine {
    let mut engine = ScriptEngine::new().unwrap();
    engine.load_user_scripts(cfg);
    engine
  }

  #[test]
  fn storage_round_trip_within_one_engine() {
    let cfg = temp_config_dir();
    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source(
        "a.lua",
        r#"
          spotatui.storage_set("count", 42)
          spotatui.storage_set("nested", { x = 1, tags = {"a", "b"} })
          spotatui.notify(spotatui.storage_get("count") .. ":" .. spotatui.storage_get("nested").tags[2], 1)
        "#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "42:b"),
      _ => panic!("expected storage round-trip notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_flushes_and_reloads_in_new_engine() {
    let cfg = temp_config_dir();
    {
      let mut engine = engine_with_dir(&cfg);
      engine
        .load_source("a.lua", r#"spotatui.storage_set("song", "Nightcall")"#)
        .unwrap();
      engine.flush_storage(true);
    }

    // The file exists under the sanitized plugin id.
    let file = cfg.join("plugin-data").join("a.json");
    assert!(file.is_file(), "expected {}", file.display());

    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source(
        "a.lua",
        r#"spotatui.notify(spotatui.storage_get("song") or "missing", 1)"#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "Nightcall"),
      _ => panic!("expected persisted value notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_set_nil_deletes_key() {
    let cfg = temp_config_dir();
    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source(
        "a.lua",
        r#"
          spotatui.storage_set("gone", "soon")
          spotatui.storage_set("gone", nil)
          spotatui.notify(tostring(spotatui.storage_get("gone")) .. ":" .. #spotatui.storage_keys(), 1)
        "#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "nil:0"),
      _ => panic!("expected nil-delete notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_remove_and_keys() {
    let cfg = temp_config_dir();
    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source(
        "a.lua",
        r#"
          spotatui.storage_set("one", 1)
          spotatui.storage_set("two", 2)
          spotatui.storage_remove("one")
          local keys = spotatui.storage_keys()
          spotatui.notify(#keys .. ":" .. keys[1], 1)
        "#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "1:two"),
      _ => panic!("expected remove/keys notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_set_function_value_raises() {
    let cfg = temp_config_dir();
    let mut engine = engine_with_dir(&cfg);
    let result = engine.load_source("a.lua", r#"spotatui.storage_set("f", function() end)"#);
    assert!(result.is_err(), "functions must not be storable");
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_isolated_per_plugin() {
    let cfg = temp_config_dir();
    {
      let mut engine = engine_with_dir(&cfg);
      engine
        .load_source("a.lua", r#"spotatui.storage_set("who", "plugin a")"#)
        .unwrap();
      engine
        .load_source("b", r#"spotatui.storage_set("who", "plugin b")"#)
        .unwrap();
      engine.flush_storage(true);
    }

    assert!(cfg.join("plugin-data").join("a.json").is_file());
    assert!(cfg.join("plugin-data").join("b.json").is_file());

    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source("b", r#"spotatui.notify(spotatui.storage_get("who"), 1)"#)
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "plugin b"),
      _ => panic!("expected isolated namespace notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn similarly_named_plugins_keep_separate_storage() {
    let cfg = tempfile::tempdir().unwrap();
    write_file(
      &cfg.path().join("plugins/mix.notes.lua"),
      r#"
        pre_dotted = spotatui.storage_get("name") or "missing"
        if spotatui.storage_get("name") == nil then
          spotatui.storage_set("name", "dotted")
        end
        spotatui.on("start", function() dotted = spotatui.storage_get("name") end)
      "#,
    );
    write_file(
      &cfg.path().join("plugins/mix_notes.lua"),
      r#"
        pre_underscored = spotatui.storage_get("name") or "missing"
        if spotatui.storage_get("name") == nil then
          spotatui.storage_set("name", "underscored")
        end
        spotatui.on("start", function() underscored = spotatui.storage_get("name") end)
      "#,
    );

    {
      let mut engine = ScriptEngine::new().unwrap();
      assert_eq!(engine.load_user_scripts(cfg.path()), 2);
      engine.emit(ScriptEvent::Start);
      let globals = engine.lua.globals();
      assert_eq!(globals.get::<String>("pre_dotted").unwrap(), "missing");
      assert_eq!(globals.get::<String>("pre_underscored").unwrap(), "missing");
      assert_eq!(globals.get::<String>("underscored").unwrap(), "underscored");
      assert_eq!(globals.get::<String>("dotted").unwrap(), "dotted");
      engine.flush_storage(true);
    }

    assert!(cfg
      .path()
      .join("plugin-data")
      .join("mix_notes.json")
      .is_file());
    let mut engine = ScriptEngine::new().unwrap();
    assert_eq!(engine.load_user_scripts(cfg.path()), 2);
    let globals = engine.lua.globals();
    assert_eq!(globals.get::<String>("pre_dotted").unwrap(), "dotted");
    assert_eq!(
      globals.get::<String>("pre_underscored").unwrap(),
      "underscored"
    );
  }

  #[test]
  fn hashed_namespaces_stay_distinct_from_clean_names() {
    use super::super::shared::storage_namespace_id;

    let dotted_ns = storage_namespace_id("..lua");
    let clean_ns = storage_namespace_id("__af63a34c86018bb1.lua");
    assert_ne!(dotted_ns, clean_ns);
    assert!(dotted_ns.contains('.'));
    assert_eq!(clean_ns, "__af63a34c86018bb1");

    let cfg = temp_config_dir();
    {
      let mut engine = engine_with_dir(&cfg);
      engine
        .load_source("..lua", r#"spotatui.storage_set("v", "dot")"#)
        .unwrap();
      engine
        .load_source(
          "__af63a34c86018bb1.lua",
          r#"spotatui.storage_set("v", "clean")"#,
        )
        .unwrap();
      engine.flush_storage(true);
    }

    let mut reload = engine_with_dir(&cfg);
    reload
      .load_source("..lua", r#"pre_dot = spotatui.storage_get("v")"#)
      .unwrap();
    reload
      .load_source(
        "__af63a34c86018bb1.lua",
        r#"pre_clean = spotatui.storage_get("v")"#,
      )
      .unwrap();
    let globals = reload.lua.globals();
    assert_eq!(globals.get::<String>("pre_dot").unwrap(), "dot");
    assert_eq!(globals.get::<String>("pre_clean").unwrap(), "clean");
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn legacy_save_migrates_for_renamed_plugin() {
    use super::super::shared::storage_namespace_id;

    let cfg = temp_config_dir();
    write_file(
      &cfg.join("plugin-data").join("my_plugin.json"),
      r#"{"theme":"nord","count":3}"#,
    );

    let ns = storage_namespace_id("my plugin.lua");
    assert!(ns.starts_with("my_plugin."));

    {
      let mut engine = engine_with_dir(&cfg);
      engine
        .load_source(
          "my plugin.lua",
          r#"
            migrated_theme = spotatui.storage_get("theme")
            migrated_count = spotatui.storage_get("count")
            spotatui.storage_set("count", 4)
          "#,
        )
        .unwrap();
      let globals = engine.lua.globals();
      assert_eq!(globals.get::<String>("migrated_theme").unwrap(), "nord");
      assert_eq!(globals.get::<i64>("migrated_count").unwrap(), 3);
      engine.flush_storage(true);
    }

    assert!(cfg.join("plugin-data").join(format!("{ns}.json")).is_file());
    // Subsequent runs read the new hashed file instead of the untouched legacy file.
    let mut reload = engine_with_dir(&cfg);
    reload
      .load_source(
        "my plugin.lua",
        r#"reloaded_count = spotatui.storage_get("count")"#,
      )
      .unwrap();
    let globals = reload.lua.globals();
    assert_eq!(globals.get::<i64>("reloaded_count").unwrap(), 4);
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn legacy_save_skipped_when_clean_plugin_loaded() {
    let cfg = tempfile::tempdir().unwrap();
    write_file(
      &cfg.path().join("plugins/mix_notes.lua"),
      r#"
        existing = spotatui.storage_get("token")
        if existing == nil then
          spotatui.storage_set("token", "clean-secret")
        end
      "#,
    );

    {
      let mut engine = ScriptEngine::new().unwrap();
      assert_eq!(engine.load_user_scripts(cfg.path()), 1);
      engine.flush_storage(true);
    }

    // Adding `mix.notes.lua` alongside `mix_notes.lua` (and loading it first
    // alphabetically in a fresh engine without a hashed save) must not seed it
    // from `mix_notes.json`.
    write_file(
      &cfg.path().join("plugins/mix.notes.lua"),
      r#"dotted_seen = spotatui.storage_get("token") or "missing""#,
    );

    let mut fresh = ScriptEngine::new().unwrap();
    assert_eq!(fresh.load_user_scripts(cfg.path()), 2);
    let globals = fresh.lua.globals();
    assert_eq!(globals.get::<String>("dotted_seen").unwrap(), "missing");
    assert_eq!(globals.get::<String>("existing").unwrap(), "clean-secret");
  }

  #[test]
  fn legacy_save_skipped_when_case_alias_clean_plugin_loaded() {
    let cfg = tempfile::tempdir().unwrap();
    write_file(
      &cfg.path().join("plugins/Mix_Notes.lua"),
      r#"
        existing = spotatui.storage_get("token")
        if existing == nil then
          spotatui.storage_set("token", "upper-secret")
        end
      "#,
    );

    {
      let mut engine = ScriptEngine::new().unwrap();
      assert_eq!(engine.load_user_scripts(cfg.path()), 1);
      engine.flush_storage(true);
    }

    // On case-insensitive volumes `mix_notes.json` aliases `Mix_Notes.json`;
    // `mix.notes.lua` must not treat it as its own legacy save while
    // `Mix_Notes.lua` is installed.
    write_file(
      &cfg.path().join("plugins/mix.notes.lua"),
      r#"dotted_seen = spotatui.storage_get("token") or "missing""#,
    );

    let mut fresh = ScriptEngine::new().unwrap();
    assert_eq!(fresh.load_user_scripts(cfg.path()), 2);
    let globals = fresh.lua.globals();
    assert_eq!(globals.get::<String>("dotted_seen").unwrap(), "missing");
    assert_eq!(globals.get::<String>("existing").unwrap(), "upper-secret");
  }

  #[test]
  fn legacy_save_migrates_distinct_case_save_on_case_sensitive_volume() {
    let cfg = tempfile::tempdir().unwrap();
    write_file(
      &cfg.path().join("plugins/Mix_Notes.lua"),
      r#"
        existing = spotatui.storage_get("token")
        if existing == nil then
          spotatui.storage_set("token", "upper-secret")
        end
      "#,
    );

    {
      let mut engine = ScriptEngine::new().unwrap();
      assert_eq!(engine.load_user_scripts(cfg.path()), 1);
      engine.flush_storage(true);
    }

    let lower_legacy = cfg.path().join("plugin-data/mix_notes.json");
    if lower_legacy.exists() {
      // Case-insensitive volumes cannot store two distinct case-variant saves side by side.
      return;
    }

    write_file(&lower_legacy, r#"{"token":"lower-secret"}"#);
    write_file(
      &cfg.path().join("plugins/mix.notes.lua"),
      r#"dotted_seen = spotatui.storage_get("token") or "missing""#,
    );

    let mut fresh = ScriptEngine::new().unwrap();
    assert_eq!(fresh.load_user_scripts(cfg.path()), 2);
    let globals = fresh.lua.globals();
    assert_eq!(
      globals.get::<String>("dotted_seen").unwrap(),
      "lower-secret"
    );
    assert_eq!(globals.get::<String>("existing").unwrap(), "upper-secret");
  }

  #[test]
  fn corrupt_storage_file_starts_empty() {
    let cfg = temp_config_dir();
    write_file(&cfg.join("plugin-data").join("a.json"), "{not json");

    let mut engine = engine_with_dir(&cfg);
    engine
      .load_source(
        "a.lua",
        r#"spotatui.notify(tostring(spotatui.storage_get("anything")), 1)"#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "nil"),
      _ => panic!("expected empty-after-corruption notify"),
    }
    std::fs::remove_dir_all(&cfg).unwrap();
  }

  #[test]
  fn storage_outside_plugin_context_raises() {
    // current_plugin is empty outside load/callback paths; simulate by loading
    // a chunk with an empty plugin name.
    let cfg = temp_config_dir();
    let mut engine = engine_with_dir(&cfg);
    let result = engine.load_source("", r#"spotatui.storage_get("x")"#);
    assert!(result.is_err());
    std::fs::remove_dir_all(&cfg).unwrap();
  }
}

// --- state events (route/device/search) + shuffle/repeat diffs ---

#[cfg(test)]
mod state_event_tests {
  use super::*;
  use crate::core::app::{ActiveBlock, App, RouteId};
  use crate::core::plugin_api::DeviceInfo;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use crate::infra::scripting::events::diff_state_events;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  fn device(id: &str, active: bool) -> DeviceInfo {
    DeviceInfo {
      id: Some(id.to_string()),
      name: id.to_string(),
      kind: "computer".to_string(),
      is_active: active,
      volume_percent: Some(50),
    }
  }

  #[test]
  fn diff_shuffle_change() {
    let old = Some(playback(Some(track("uri:1", "A")), true, 0));
    let mut new_pb = playback(Some(track("uri:1", "A")), true, 0);
    new_pb.shuffle = true;
    let q = Some(vec![]);
    let events = diff_events(&old, &q, &Some(new_pb), &q);
    assert_eq!(events, vec![ScriptEvent::ShuffleChange]);
  }

  #[test]
  fn diff_repeat_change() {
    let old = Some(playback(Some(track("uri:1", "A")), true, 0));
    let mut new_pb = playback(Some(track("uri:1", "A")), true, 0);
    new_pb.repeat = "track".to_string();
    let q = Some(vec![]);
    let events = diff_events(&old, &q, &Some(new_pb), &q);
    assert_eq!(events, vec![ScriptEvent::RepeatChange]);
  }

  #[test]
  fn diff_none_to_some_is_not_shuffle_or_repeat_change() {
    let mut new_pb = playback(Some(track("uri:1", "A")), false, 0);
    new_pb.shuffle = true;
    new_pb.repeat = "context".to_string();
    let q = Some(vec![]);
    let events = diff_events(&None, &q, &Some(new_pb), &q);
    assert!(!events.contains(&ScriptEvent::ShuffleChange));
    assert!(!events.contains(&ScriptEvent::RepeatChange));
  }

  #[test]
  fn diff_state_route_change_carries_new_name() {
    let events = diff_state_events("home", "queue", &[], &[], false);
    assert_eq!(events, vec![ScriptEvent::RouteChange("queue".to_string())]);
  }

  #[test]
  fn diff_state_device_change_on_active_flip() {
    let old = [device("a", true), device("b", false)];
    let new = [device("a", false), device("b", true)];
    let events = diff_state_events("home", "home", &old, &new, false);
    assert_eq!(events, vec![ScriptEvent::DeviceChange]);
  }

  #[test]
  fn diff_state_no_events_when_identical() {
    let devs = [device("a", true)];
    assert!(diff_state_events("home", "home", &devs, &devs, false).is_empty());
  }

  #[test]
  fn diff_state_search_advance() {
    let events = diff_state_events("home", "home", &[], &[], true);
    assert_eq!(events, vec![ScriptEvent::SearchResults]);
  }

  #[test]
  fn route_change_event_fires_after_key_navigation() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "router",
        r#"spotatui.on("route_change", function(ev) spotatui.notify("now at " .. ev.name, 1) end)"#,
      )
      .unwrap();

    // Baseline the route (as on_start would), then navigate like a key handler.
    engine.run_pending_commands(&mut app);
    let _ = drain(&engine);
    app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue);
    engine.run_pending_commands(&mut app);

    assert_eq!(app.status_message(), Some("now at queue"));
  }

  #[test]
  fn current_route_sync_read_tracks_navigation() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.push_navigation_stack(RouteId::Settings, ActiveBlock::Settings);
    engine.on_tick(&mut app);
    engine
      .load_source("reader", r#"spotatui.notify(spotatui.current_route(), 1)"#)
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "settings"),
      _ => panic!("expected current_route notify"),
    }
  }

  #[test]
  fn navigate_unknown_target_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source("nav", r#"spotatui.navigate("narnia")"#)
      .is_err());
  }

  #[test]
  fn navigate_queue_pushes_route_and_fetches() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, rx) = make_app();
    engine
      .load_source("nav", r#"spotatui.navigate("queue")"#)
      .unwrap();
    engine.drain_effects(&mut app);

    assert_eq!(app.get_current_route().id, RouteId::Queue);
    match rx.try_recv() {
      Ok(IoEvent::GetQueue) => {}
      _ => panic!("expected GetQueue dispatch (IoEvent is not Debug)"),
    }
  }

  #[test]
  fn back_pops_navigation_stack() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue);
    engine.load_source("nav", r#"spotatui.back()"#).unwrap();
    engine.drain_effects(&mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn device_change_event_fires_on_active_device_swap() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "dev",
        r#"spotatui.on("device_change", function() spotatui.notify("devices moved", 1) end)"#,
      )
      .unwrap();

    engine.on_tick(&mut app); // baseline: no devices
    let _ = drain(&engine);

    #[allow(deprecated)]
    let payload = rspotify::model::device::DevicePayload {
      devices: vec![rspotify::model::Device {
        id: Some("dev-1".to_string()),
        is_active: true,
        is_private_session: false,
        is_restricted: false,
        name: "Desk".to_string(),
        _type: rspotify::model::DeviceType::Computer,
        volume_percent: Some(30),
      }],
    };
    app.set_devices(payload);
    engine.on_tick(&mut app);
    assert_eq!(app.status_message(), Some("devices moved"));
  }
}

// --- custom plugin screens ---

#[cfg(test)]
mod screen_tests {
  use super::*;
  use crate::core::app::{ActiveBlock, App, RouteId};
  use crate::core::plugin_api::{PluginCoverArtFit, PluginLength, PluginWidgetKind};
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  const STATS_SCREEN: &str = r#"
    spotatui.register_screen("stats", {
      title = "Stats",
      on_key = function(key)
        spotatui.notify("key: " .. key, 1)
      end,
      on_open = function() spotatui.notify("opened", 1) end,
      on_close = function() spotatui.notify("closed", 1) end,
    })
  "#;

  #[test]
  fn show_screen_pushes_route_and_close_pops() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    engine
      .load_source("stats.lua", r#"spotatui.show_screen("stats")"#)
      .unwrap();
    engine.drain_effects(&mut app);

    assert_eq!(
      app.get_current_route().id,
      RouteId::PluginScreen("stats".to_string())
    );
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::PluginScreen
    );

    engine
      .load_source("stats.lua", r#"spotatui.close_screen("stats")"#)
      .unwrap();
    engine.drain_effects(&mut app);
    assert!(!matches!(
      app.get_current_route().id,
      RouteId::PluginScreen(_)
    ));
  }

  #[test]
  fn set_screen_publishes_widgets() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    engine
      .load_source(
        "stats.lua",
        r#"
          spotatui.set_screen("stats", {
            { type = "paragraph", lines = {"hello", { text = "styled", bold = true }}, height = 4 },
            { type = "list", title = "Songs", items = {"one", "two"}, selected = 2 },
            { type = "gauge", ratio = 1.7, label = "70%" },
          })
        "#,
      )
      .unwrap();
    engine.drain_effects(&mut app);

    let content = app.plugin_screens.get("stats").expect("content published");
    assert_eq!(content.title, "Stats");
    assert_eq!(content.widgets.len(), 3);
    match &content.widgets[0].kind {
      PluginWidgetKind::Paragraph { lines, scroll } => {
        assert_eq!(lines.len(), 2);
        assert!(lines[1].bold);
        // Paragraphs scroll by default, matching the api_version = 5 behavior.
        assert!(*scroll);
      }
      _ => panic!("expected paragraph widget"),
    }
    assert_eq!(content.widgets[0].height, Some(PluginLength::Cells(4)));
    assert_eq!(content.widgets[0].width, None);
    match &content.widgets[1].kind {
      PluginWidgetKind::List {
        title,
        items,
        selected,
      } => {
        assert_eq!(title.as_deref(), Some("Songs"));
        assert_eq!(items.len(), 2);
        // Lua-side selected is 1-based; stored 0-based.
        assert_eq!(*selected, Some(1));
      }
      _ => panic!("expected list widget"),
    }
    match &content.widgets[2].kind {
      PluginWidgetKind::Gauge { ratio, label } => {
        assert_eq!(*ratio, 1.0, "ratio must be clamped");
        assert_eq!(label.as_deref(), Some("70%"));
      }
      _ => panic!("expected gauge widget"),
    }
  }

  #[test]
  fn set_screen_rejects_unknown_widget_type_and_bad_selected() {
    let mut engine = ScriptEngine::new().unwrap();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    assert!(engine
      .load_source(
        "stats.lua",
        r#"spotatui.set_screen("stats", {{ type = "table" }})"#
      )
      .is_err());
    assert!(engine
      .load_source(
        "stats.lua",
        r#"spotatui.set_screen("stats", {{ type = "list", items = {"x"}, selected = 0 }})"#
      )
      .is_err());
  }

  /// Publishes `widgets` on the "stats" screen and returns the stored content.
  fn publish_widgets(widgets: &str) -> crate::core::plugin_api::PluginScreenContent {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    engine
      .load_source(
        "stats.lua",
        &format!(r#"spotatui.set_screen("stats", {widgets})"#),
      )
      .unwrap();
    engine.drain_effects(&mut app);
    app
      .plugin_screens
      .remove("stats")
      .expect("content published")
  }

  /// Asserts publishing `widgets` fails, and returns the error text.
  fn publish_widgets_err(widgets: &str) -> String {
    let mut engine = ScriptEngine::new().unwrap();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    engine
      .load_source(
        "stats.lua",
        &format!(r#"spotatui.set_screen("stats", {widgets})"#),
      )
      .expect_err("expected set_screen to fail")
      .to_string()
  }

  #[test]
  fn set_screen_parses_nested_row_and_column_containers() {
    let content = publish_widgets(
      r#"{
        {
          type = "row",
          height_percent = 60,
          children = {
            { type = "cover_art", source = "current", fit = "scale", width_percent = 40 },
            {
              type = "column",
              width = 30,
              children = {
                { type = "paragraph", lines = {"a"}, scroll = false },
                { type = "paragraph", lines = {"b"} },
              },
            },
          },
        },
      }"#,
    );

    assert_eq!(content.widgets.len(), 1);
    let row = &content.widgets[0];
    assert_eq!(row.height, Some(PluginLength::Percent(60)));
    let PluginWidgetKind::Row { children } = &row.kind else {
      panic!("expected row container");
    };
    assert_eq!(children.len(), 2);

    assert_eq!(children[0].width, Some(PluginLength::Percent(40)));
    assert!(matches!(
      children[0].kind,
      PluginWidgetKind::CoverArt {
        fit: PluginCoverArtFit::Scale
      }
    ));

    assert_eq!(children[1].width, Some(PluginLength::Cells(30)));
    let PluginWidgetKind::Column { children: inner } = &children[1].kind else {
      panic!("expected column container");
    };
    assert_eq!(inner.len(), 2);
    assert!(matches!(
      inner[0].kind,
      PluginWidgetKind::Paragraph { scroll: false, .. }
    ));
    assert!(matches!(
      inner[1].kind,
      PluginWidgetKind::Paragraph { scroll: true, .. }
    ));
  }

  #[test]
  fn cover_art_defaults_to_contain_and_the_current_source() {
    let content = publish_widgets(r#"{ { type = "cover_art" } }"#);
    assert!(matches!(
      content.widgets[0].kind,
      PluginWidgetKind::CoverArt {
        fit: PluginCoverArtFit::Contain
      }
    ));
  }

  #[test]
  fn set_screen_rejects_a_second_cover_art_widget_anywhere_in_the_tree() {
    let err = publish_widgets_err(
      r#"{
        { type = "cover_art" },
        { type = "row", children = { { type = "cover_art" } } },
      }"#,
    );
    assert!(err.contains("at most one cover_art widget"), "got: {err}");
  }

  #[test]
  fn set_screen_rejects_unknown_cover_art_source_and_fit() {
    let err = publish_widgets_err(r#"{ { type = "cover_art", source = "album" } }"#);
    assert!(err.contains("unknown cover_art source"), "got: {err}");

    let err = publish_widgets_err(r#"{ { type = "cover_art", fit = "cover" } }"#);
    assert!(err.contains("unknown cover_art fit"), "got: {err}");
  }

  #[test]
  fn set_screen_rejects_conflicting_or_out_of_range_size_hints() {
    let err = publish_widgets_err(
      r#"{ { type = "paragraph", lines = {"x"}, height = 4, height_percent = 50 } }"#,
    );
    assert!(err.contains("at most one of"), "got: {err}");

    for percent in ["0", "101"] {
      let err = publish_widgets_err(&format!(
        r#"{{ {{ type = "paragraph", lines = {{"x"}}, width_percent = {percent} }} }}"#
      ));
      assert!(err.contains("must be between 1 and 100"), "got: {err}");
    }
  }

  /// `height = 0` was legal in v5 (it produced a `Length(0)` constraint and so
  /// an invisible widget). v6 must keep accepting it, or plugins that compute a
  /// height and land on zero start failing their whole `set_screen` call.
  #[test]
  fn set_screen_accepts_a_zero_cell_count_as_a_hidden_widget() {
    let content =
      publish_widgets(r#"{ { type = "paragraph", lines = {"x"}, height = 0, width = 0 } }"#);

    assert_eq!(content.widgets.len(), 1);
    assert_eq!(content.widgets[0].height, Some(PluginLength::Cells(0)));
    assert_eq!(content.widgets[0].width, Some(PluginLength::Cells(0)));
  }

  #[test]
  fn set_screen_rejects_a_container_without_children() {
    let err = publish_widgets_err(r#"{ { type = "row" } }"#);
    assert!(err.contains("must have a 'children' array"), "got: {err}");
  }

  #[test]
  fn set_screen_rejects_over_deep_nesting() {
    // 9 nested rows: one past MAX_WIDGET_DEPTH.
    let mut lua = String::from(r#"{ type = "paragraph", lines = {"x"} }"#);
    for _ in 0..9 {
      lua = format!(r#"{{ type = "row", children = {{ {lua} }} }}"#);
    }
    let err = publish_widgets_err(&format!("{{ {lua} }}"));
    assert!(err.contains("nested more than"), "got: {err}");

    // 8 levels is still accepted.
    let mut lua = String::from(r#"{ type = "paragraph", lines = {"x"} }"#);
    for _ in 0..8 {
      lua = format!(r#"{{ type = "row", children = {{ {lua} }} }}"#);
    }
    let content = publish_widgets(&format!("{{ {lua} }}"));
    assert_eq!(content.widgets.len(), 1);
  }

  #[test]
  fn set_screen_rejects_too_many_widget_nodes() {
    let one = r#"{ type = "paragraph", lines = {"x"} },"#;
    let err = publish_widgets_err(&format!("{{ {} }}", one.repeat(257)));
    assert!(err.contains("at most 256 widgets"), "got: {err}");

    let content = publish_widgets(&format!("{{ {} }}", one.repeat(256)));
    assert_eq!(content.widgets.len(), 256);
  }

  #[test]
  fn set_screen_unregistered_or_foreign_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();

    // Not registered at all.
    assert!(engine
      .load_source("stats.lua", r#"spotatui.set_screen("nope", {})"#)
      .is_err());

    // Registered, but owned by another plugin.
    let err = engine
      .load_source("intruder.lua", r#"spotatui.show_screen("stats")"#)
      .unwrap_err()
      .to_string();
    assert!(err.contains("belongs to plugin"), "got: {err}");
  }

  #[test]
  fn duplicate_screen_name_raises() {
    let mut engine = ScriptEngine::new().unwrap();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();
    assert!(engine
      .load_source(
        "other.lua",
        r#"spotatui.register_screen("stats", { on_key = function() end })"#
      )
      .is_err());
  }

  #[test]
  fn register_screen_requires_on_key() {
    let mut engine = ScriptEngine::new().unwrap();
    assert!(engine
      .load_source(
        "stats.lua",
        r#"spotatui.register_screen("stats", { title = "T" })"#
      )
      .is_err());
  }

  #[test]
  fn pending_screen_key_reaches_on_key() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();

    app
      .pending_plugin_screen_keys
      .push(("stats".to_string(), "ctrl-x".to_string()));
    engine.run_pending_commands(&mut app);

    assert_eq!(app.status_message(), Some("key: ctrl-x"));
  }

  #[test]
  fn erroring_on_key_is_one_strike() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "bad.lua",
        r#"spotatui.register_screen("boom", { on_key = function() error("kaput") end })"#,
      )
      .unwrap();

    app
      .pending_plugin_screen_keys
      .push(("boom".to_string(), "a".to_string()));
    engine.run_pending_commands(&mut app);
    assert!(app.status_message_is_error());
    assert!(app.status_message().unwrap_or("").contains("kaput"));

    // Second key: the erroring on_key was removed, nothing fires.
    app.clear_status_message();
    app
      .pending_plugin_screen_keys
      .push(("boom".to_string(), "a".to_string()));
    engine.run_pending_commands(&mut app);
    assert!(app.status_message().is_none());
  }

  #[test]
  fn on_open_and_on_close_fire_on_route_transitions() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine.load_source("stats.lua", STATS_SCREEN).unwrap();

    // Baseline route tracking.
    engine.run_pending_commands(&mut app);

    engine
      .load_source("stats.lua", r#"spotatui.show_screen("stats")"#)
      .unwrap();
    engine.drain_effects(&mut app);
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("opened"));

    app.pop_navigation_stack();
    engine.run_pending_commands(&mut app);
    assert_eq!(app.status_message(), Some("closed"));
  }

  /// The shipped example is the reference for the v6 widget API, so it is
  /// loaded and driven through the real engine rather than only eyeballed.
  #[test]
  fn now_playing_example_publishes_a_cover_art_row() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    engine
      .load_source(
        "now-playing.lua",
        include_str!("../../../examples/plugins/now-playing.lua"),
      )
      .unwrap();

    // Baseline route tracking, then open the screen via its command.
    engine.run_pending_commands(&mut app);
    app.queue_plugin_command("now_playing".to_string());
    engine.run_pending_commands(&mut app);
    engine.drain_effects(&mut app);
    assert_eq!(
      app.get_current_route().id,
      RouteId::PluginScreen("now_playing".to_string())
    );

    // The route change fires on_open, which renders the screen.
    engine.run_pending_commands(&mut app);
    engine.drain_effects(&mut app);

    let content = app
      .plugin_screens
      .get("now_playing")
      .expect("content published");
    assert_eq!(content.title, "Now Playing");
    assert_eq!(content.widgets.len(), 2);
    assert!(matches!(
      content.widgets[0].kind,
      PluginWidgetKind::Paragraph { scroll: false, .. }
    ));

    let PluginWidgetKind::Row { children } = &content.widgets[1].kind else {
      panic!("expected the lyrics row");
    };
    assert_eq!(children.len(), 2);
    assert!(matches!(
      children[0].kind,
      PluginWidgetKind::CoverArt {
        fit: PluginCoverArtFit::Contain
      }
    ));
    assert_eq!(children[0].width, Some(PluginLength::Percent(45)));
    assert!(matches!(
      children[1].kind,
      PluginWidgetKind::Paragraph { .. }
    ));
    assert_eq!(children[1].width, Some(PluginLength::Percent(55)));
  }

  #[test]
  fn route_name_for_plugin_screen_is_prefixed() {
    use crate::core::app::Route;
    let route = Route {
      id: RouteId::PluginScreen("stats".to_string()),
      active_block: ActiveBlock::PluginScreen,
      hovered_block: ActiveBlock::PluginScreen,
    };
    assert_eq!(crate::core::plugin_api::route_name(&route), "plugin:stats");
  }
}

// --- config() read ---

#[cfg(test)]
mod config_tests {
  use super::*;
  use crate::core::app::App;
  use crate::core::source::Source;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::channel;
  use std::time::SystemTime;

  fn make_app() -> (App, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = channel();
    let app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    (app, rx)
  }

  #[test]
  fn config_exposes_theme_and_behavior_scalars() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.user_config.theme.playbar_text = crate::core::theme::Color::Magenta;
    app.user_config.behavior.seek_milliseconds = 12345;
    engine.on_tick(&mut app);

    engine
      .load_source(
        "cfg",
        r#"
          local c = spotatui.config()
          spotatui.notify(c.theme.playbar_text .. ":" .. c.behavior.seek_milliseconds, 1)
        "#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "Magenta:12345"),
      _ => panic!("expected config notify"),
    }
  }

  #[test]
  fn config_exposes_runtime_backed_behavior_scalars() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.user_config.behavior.sidebar_width_percent = Some(20);
    app.user_config.behavior.playbar_height_rows = Some(6);
    app.user_config.behavior.library_height_percent = Some(30);
    app.runtime_state.shuffle_enabled = true;
    app.runtime_state.sidebar_width_percent = 42;
    app.runtime_state.playbar_height_rows = 12;
    app.runtime_state.library_height_percent = 64;
    app.runtime_state.active_source = Source::Radio;
    engine.on_tick(&mut app);

    engine
      .load_source(
        "cfg",
        r#"
          local c = spotatui.config()
          spotatui.notify(
            table.concat({
              tostring(c.behavior.shuffle_enabled),
              tostring(c.behavior.sidebar_width_percent),
              tostring(c.behavior.playbar_height_rows),
              tostring(c.behavior.library_height_percent),
              c.behavior.active_source
            }, ":"),
            1
          )
        "#,
      )
      .unwrap();

    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "true:42:12:64:radio"),
      _ => panic!("expected runtime-backed config notify"),
    }
    assert_eq!(app.user_config.behavior.sidebar_width_percent, Some(20));
    assert_eq!(app.user_config.behavior.playbar_height_rows, Some(6));
    assert_eq!(app.user_config.behavior.library_height_percent, Some(30));
  }

  #[test]
  fn config_excludes_secrets() {
    let mut engine = ScriptEngine::new().unwrap();
    let (mut app, _rx) = make_app();
    app.user_config.behavior.sync_token = Some("SECRET".to_string());
    engine.on_tick(&mut app);

    engine
      .load_source(
        "cfg",
        r#"
          local c = spotatui.config()
          spotatui.notify(tostring(c.behavior.sync_token) .. ":" .. tostring(c.behavior.relay_server_url), 1)
        "#,
      )
      .unwrap();
    match one(&engine) {
      Action::Notify(msg, 1) => assert_eq!(msg, "nil:nil"),
      _ => panic!("expected secrets-excluded notify"),
    }
  }
}

/// The load error of `source`, from a thread, so a time limit that fails cannot hang the run.
fn load_error_within_limit(source: &'static str) -> String {
  let (tx, rx) = std::sync::mpsc::channel();
  std::thread::spawn(move || {
    let mut engine = ScriptEngine::new().unwrap();
    let _ = tx.send(
      engine
        .load_source("spin", source)
        .map_err(|e| e.to_string()),
    );
  });
  rx.recv_timeout(std::time::Duration::from_secs(10))
    .expect("the time limit did not stop the plugin")
    .unwrap_err()
}

#[test]
fn a_plugin_that_loops_forever_is_stopped() {
  let err = load_error_within_limit("while true do end");
  assert!(err.contains("stopped after running"), "{err}");
  ScriptEngine::new()
    .unwrap()
    .load_source("fine", "local x = 0 for i = 1, 1000 do x = x + i end")
    .unwrap();
}

#[test]
fn a_protected_call_cannot_catch_the_time_limit() {
  for source in [
    "while true do pcall(function() while true do end end) end",
    "while true do xpcall(function() while true do end end, function() end) end",
    "while true do coroutine.resume(coroutine.create(function() while true do end end)) end",
  ] {
    let err = load_error_within_limit(source);
    assert!(err.contains("stopped after running"), "{source}: {err}");
  }
  ScriptEngine::new()
    .unwrap()
    .load_source(
      "fine",
      "assert(not pcall(error, 'x')); assert(select('#', pcall(print)) == 1)",
    )
    .unwrap();
}
