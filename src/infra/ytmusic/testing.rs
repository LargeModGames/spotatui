//! A mock of the YouTube Music service, with an `App` that uses it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::SystemTime;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use ytmusic::auth::Session;

use super::service::{Request, Service};
use crate::core::app::App;
use crate::core::source::Source;
use crate::core::user_config::UserConfig;
use crate::infra::network::IoEvent;

/// The body of an answer, or the HTTP status of a failure. The text `setCookie` in
/// the body also goes out as a header.
pub type Answer = Result<Value, u16>;
/// The status of a call that gets no answer.
pub const SILENT: u16 = 0;
type Requests = Arc<SyncMutex<Vec<(String, Value)>>>;

pub struct Mock {
  /// YouTube Music is the browse source.
  pub app: Arc<Mutex<App>>,
  pub service: Arc<Service>,
  pub events: std::sync::mpsc::Receiver<IoEvent>,
  pub session_file: PathBuf,
  requests: Requests,
  _dir: tempfile::TempDir,
}

impl Mock {
  /// `answer` gets the endpoint, for example `browse`, and the body of each call.
  pub async fn signed_in(answer: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static) -> Self {
    Self::start(Some(session()), answer).await
  }

  pub async fn guest(answer: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static) -> Self {
    Self::start(None, answer).await
  }

  async fn start(
    session: Option<Session>,
    answer: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
  ) -> Self {
    let requests = Requests::default();
    let url = serve(Arc::clone(&requests), answer).await;
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = std::sync::mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.state_path = Some(dir.path().join("state.yml"));
    app.set_active_source(Source::YouTubeMusic);
    let mut account = app.youtube_music_account().clone();
    account.signed_in = session.is_some();
    app.set_youtube_music_account(account);
    let app = Arc::new(Mutex::new(app));
    let session_file = dir.path().join("ytmusic_credentials.yml");
    let service = Service::mock(&url, session, &session_file);
    app.lock().await.set_youtube_music(Arc::clone(&service));
    Self {
      app,
      service,
      events,
      session_file,
      requests,
      _dir: dir,
    }
  }

  pub fn request(&self) -> Request {
    Request::new(&self.app, &self.service)
  }

  /// Waits until the changes that the user asked for until now are over.
  pub async fn after_changes(&self) {
    const LAST: &str = "ytmusic:track:last";
    let is_liked = async || self.app.lock().await.liked_song_ids_set().contains(LAST);
    let before = is_liked().await;
    super::dispatch::route(&self.app, IoEvent::ToggleSaveTrack(LAST.to_string())).await;
    let done = async {
      while is_liked().await == before {
        tokio::task::yield_now().await;
      }
    };
    let result = tokio::time::timeout(std::time::Duration::from_secs(20), done).await;
    result.expect("the changes did not end");
  }

  /// The session that the next start would use, after the background writes are over.
  pub async fn stored_session(&self) -> Option<Session> {
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    super::credentials::read(&self.session_file).session
  }

  /// The endpoint and the body of each call until now.
  pub fn requests(&self) -> Vec<(String, Value)> {
    self.requests.lock().unwrap().clone()
  }
}

pub fn session() -> Session {
  Session::from_cookie_header("SAPISID=invented; LOGIN_INFO=invented").unwrap()
}

/// The answer that names the signed-in account.
pub fn account_menu(name: &str) -> Value {
  json!({ "actions": [{ "openPopupAction": { "popup": { "multiPageMenuRenderer": { "header": {
    "activeAccountHeaderRenderer": { "accountName": { "runs": [{ "text": name }] } }
  } } } } }] })
}

/// The first page of a queue, with the token of the next one.
pub fn watch_page(ids: &[&str], next: Option<&str>) -> Value {
  json!({ "contents": { "singleColumnMusicWatchNextResultsRenderer": { "tabbedRenderer": {
    "watchNextTabbedResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
      "musicQueueRenderer": { "content": { "playlistPanelRenderer": watch_panel(ids, next) } }
    } } }] }
  } } } })
}

/// The first page of a playlist, with the token of the next one.
pub fn playlist_page(ids: &[&str], next: Option<&str>) -> Value {
  json!({ "contents": { "twoColumnBrowseResultsRenderer": { "secondaryContents": {
    "sectionListRenderer": { "contents": [
      { "musicPlaylistShelfRenderer": { "contents": playlist_rows(ids, next) } }
    ] }
  } } } })
}

pub fn next_playlist_page(ids: &[&str], next: Option<&str>) -> Value {
  json!({ "onResponseReceivedActions": [
    { "appendContinuationItemsAction": { "continuationItems": playlist_rows(ids, next) } }
  ] })
}

fn playlist_rows(ids: &[&str], next: Option<&str>) -> Vec<Value> {
  let row = |id: &&str| {
    json!({ "musicResponsiveListItemRenderer": {
      "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
        "text": id, "navigationEndpoint": { "watchEndpoint": { "videoId": id } }
      }] } } }],
      "playlistItemData": { "videoId": id }
    } })
  };
  let token = next.map(|token| {
    json!({ "continuationItemRenderer": {
      "continuationEndpoint": { "continuationCommand": { "token": token } }
    } })
  });
  ids.iter().map(row).chain(token).collect()
}

fn watch_panel(ids: &[&str], next: Option<&str>) -> Value {
  let row = |id: &&str| {
    json!({ "playlistPanelVideoRenderer": {
      "videoId": id, "title": { "runs": [{ "text": id }] }, "lengthText": { "runs": [{ "text": "3:00" }] }
    } })
  };
  let tokens: Vec<_> = next
    .iter()
    .map(|token| json!({ "nextContinuationData": { "continuation": token } }))
    .collect();
  json!({ "contents": ids.iter().map(row).collect::<Vec<_>>(), "continuations": tokens })
}

async fn serve(
  requests: Requests,
  answer: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
) -> String {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let answer = Arc::new(answer);
  tokio::spawn(async move {
    while let Ok((stream, _)) = listener.accept().await {
      let (requests, answer) = (Arc::clone(&requests), Arc::clone(&answer));
      tokio::spawn(async move {
        let _ = reply(stream, &requests, &*answer).await;
      });
    }
  });
  url
}

async fn reply(
  mut stream: TcpStream,
  requests: &Requests,
  answer: &(impl Fn(&str, &Value) -> Answer + ?Sized),
) -> std::io::Result<()> {
  let mut data = Vec::new();
  let head_end = loop {
    if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
      break at;
    }
    if stream.read_buf(&mut data).await? == 0 {
      return Ok(());
    }
  };
  let head = String::from_utf8_lossy(&data[..head_end]).to_ascii_lowercase();
  let length = head
    .lines()
    .find_map(|line| line.strip_prefix("content-length: "))
    .and_then(|length| length.parse().ok())
    .unwrap_or(0);
  let mut body = data.split_off(head_end + 4);
  while body.len() < length {
    if stream.read_buf(&mut body).await? == 0 {
      return Ok(());
    }
  }
  let path = head.split(' ').nth(1).unwrap_or_default();
  let endpoint = path
    .trim_start_matches("/youtubei/v1/")
    .split('?')
    .next()
    .unwrap_or_default();
  let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
  let result = answer(endpoint, &body);
  requests.lock().unwrap().push((endpoint.to_string(), body));
  let (status, body) = match result {
    Err(SILENT) => std::future::pending().await,
    Ok(value) => (200, value),
    Err(status) => (status, json!({})),
  };
  let cookie = body["setCookie"].as_str();
  let cookie = cookie.map(|cookie| format!("Set-Cookie: {cookie}\r\n"));
  let text = body.to_string();
  let head = format!(
    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
    text.len(),
    cookie.unwrap_or_default()
  );
  stream.write_all((head + &text).as_bytes()).await?;
  stream.shutdown().await
}
