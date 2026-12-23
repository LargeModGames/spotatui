//! Song search through YouTube Music's own web search API.
//!
//! The rows carry the artists, album and exact duration that yt-dlp's flat
//! search rows lack, and one HTTP request replaces a yt-dlp process start.
//! A search keeps the song rows or the video rows. yt-dlp stays the fallback
//! for any other failure, and it still does every download.

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, ORIGIN};
use reqwest::{redirect, StatusCode};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio::time::Instant;

const BASE_URL: &str = "https://music.youtube.com";
/// The server still accepts versions from years ago; bump it with the web client now and then.
const CLIENT_VERSION: &str = "1.20261206.14.00";
/// The "Songs" filter of the search page.
const SONGS_PARAMS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
/// The "Videos" filter of the search page.
const VIDEOS_PARAMS: &str = "EgWKAQIQAWoMEA4QChADEAQQCRAF";
const SONG_KINDS: &[&str] = &[
  "MUSIC_VIDEO_TYPE_ATV",
  "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK",
];
const VIDEO_KINDS: &[&str] = &[
  "MUSIC_VIDEO_TYPE_OMV",
  "MUSIC_VIDEO_TYPE_UGC",
  "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC",
];
const USER_AGENT: &str =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
/// A dead host falls back to yt-dlp after this, not after the whole timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TIMEOUT: Duration = Duration::from_secs(15);
/// The time between two requests, so a playlist sync cannot flood the API.
const MIN_INTERVAL: Duration = Duration::from_secs(1);
const FIRST_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_COOLDOWN: Duration = Duration::from_secs(30 * 60);
/// The cover size asked for in place of the 60 or 120 px thumbnails of a row.
const COVER_SIZE: &str = "=w544-h544-l90-rj";

/// Its text contains "429", so `is_rate_limited_error` ends a playlist sync run on it.
#[derive(Debug)]
pub(crate) struct RateLimited;

impl fmt::Display for RateLimited {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("YouTube Music rate limited this client (HTTP 429 Too Many Requests)")
  }
}

impl std::error::Error for RateLimited {}

#[derive(Debug, PartialEq)]
pub(crate) struct MusicTrack {
  pub video_id: String,
  pub title: String,
  pub artists: Vec<String>,
  pub album: Option<String>,
  pub duration_ms: u64,
  pub cover_url: Option<String>,
}

struct Gate {
  next: Instant,
  blocked_until: Instant,
  cooldown: Duration,
  visitor_id: Option<String>,
}

pub(crate) struct MusicSearch {
  http: reqwest::Client,
  base_url: String,
  gate: Mutex<Gate>,
}

impl MusicSearch {
  /// One client per process, so every caller shares the request spacing and the cooldown.
  pub(crate) fn shared() -> Arc<Self> {
    // A test never reaches the real API: its search fails at once and falls back to yt-dlp.
    if cfg!(test) {
      return Arc::new(Self::new("http://127.0.0.1:9"));
    }
    static SHARED: OnceLock<Arc<MusicSearch>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(Self::new(BASE_URL))).clone()
  }

  pub(crate) fn new(base_url: &str) -> Self {
    let now = Instant::now();
    MusicSearch {
      http: reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(redirect::Policy::none())
        .build()
        .unwrap_or_default(),
      base_url: base_url.trim_end_matches('/').to_string(),
      gate: Mutex::new(Gate {
        next: now,
        blocked_until: now,
        cooldown: FIRST_COOLDOWN,
        visitor_id: None,
      }),
    }
  }

  /// The song rows of the first result page, one request at a time.
  pub(crate) async fn search_songs(&self, query: &str) -> Result<Vec<MusicTrack>> {
    self.search(query, SONGS_PARAMS, SONG_KINDS).await
  }

  /// The video rows of the first result page: official videos and user uploads.
  pub(crate) async fn search_videos(&self, query: &str) -> Result<Vec<MusicTrack>> {
    self.search(query, VIDEOS_PARAMS, VIDEO_KINDS).await
  }

  async fn search(&self, query: &str, params: &str, kinds: &[&str]) -> Result<Vec<MusicTrack>> {
    let mut gate = self.gate.lock().await;
    if Instant::now() < gate.blocked_until {
      return Err(RateLimited.into());
    }
    tokio::time::sleep_until(gate.next).await;
    // Set before the request, so an aborted search still spaces the next one.
    gate.next = Instant::now() + MIN_INTERVAL;
    let result = self
      .request(query, params, kinds, &mut gate.visitor_id)
      .await;
    let now = Instant::now();
    gate.next = now + MIN_INTERVAL;
    match &result {
      Err(error) if error.is::<RateLimited>() => {
        gate.blocked_until = now + gate.cooldown;
        gate.cooldown = (gate.cooldown * 2).min(MAX_COOLDOWN);
      }
      Ok(_) => gate.cooldown = FIRST_COOLDOWN,
      Err(_) => {}
    }
    result
  }

  async fn request(
    &self,
    query: &str,
    params: &str,
    kinds: &[&str],
    visitor_id: &mut Option<String>,
  ) -> Result<Vec<MusicTrack>> {
    let body = json!({
      "context": { "client": {
        "clientName": "WEB_REMIX",
        "clientVersion": CLIENT_VERSION,
        "hl": "en",
      } },
      "query": query,
      "params": params,
    });
    let mut request = self
      .http
      .post(format!(
        "{}/youtubei/v1/search?prettyPrint=false",
        self.base_url
      ))
      .header(ORIGIN, BASE_URL)
      // Accepts the cookie notice, so EU requests get results and not a consent page.
      .header(COOKIE, "SOCS=CAI")
      .json(&body);
    if let Some(visitor_id) = visitor_id.as_deref() {
      request = request.header("X-Goog-Visitor-Id", visitor_id);
    }
    let response = request.send().await?;
    let status = response.status();
    let header = |name| {
      response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
    };
    if status == StatusCode::TOO_MANY_REQUESTS
      || status == StatusCode::FORBIDDEN
      || (status.is_redirection() && header(LOCATION).contains("/sorry"))
    {
      return Err(RateLimited.into());
    }
    if !status.is_success() {
      bail!("YouTube Music search returned HTTP {status}");
    }
    if !header(CONTENT_TYPE).contains("json") {
      let text = response.text().await?;
      if text.contains("unusual traffic") || text.contains("<title>Sorry") {
        return Err(RateLimited.into());
      }
      bail!("YouTube Music search did not answer with JSON");
    }
    let body: Value = response.json().await?;
    if let Some(id) = body
      .pointer("/responseContext/visitorData")
      .and_then(Value::as_str)
    {
      *visitor_id = Some(id.to_string());
    }
    parse_rows(&body, kinds)
      .ok_or_else(|| anyhow!("YouTube Music search answered in an unknown shape"))
  }
}

/// The rows of a search response with one of `kinds`, or `None` when the response has no section list.
fn parse_rows(body: &Value, kinds: &[&str]) -> Option<Vec<MusicTrack>> {
  let sections = body
    .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")?
    .as_array()?;
  // A search with no match has only message sections.
  let Some(shelf) = sections
    .iter()
    .find_map(|section| section.pointer("/musicShelfRenderer/contents"))
  else {
    return Some(vec![]);
  };
  let shelf = shelf.as_array()?;
  Some(
    shelf
      .iter()
      .filter_map(|item| item.get("musicResponsiveListItemRenderer"))
      .filter_map(|row| parse_row(row, kinds))
      .collect(),
  )
}

fn parse_row(row: &Value, kinds: &[&str]) -> Option<MusicTrack> {
  if row["musicItemRendererDisplayPolicy"] == "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT" {
    return None;
  }
  let watch = row
    .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint")?;
  let kind = watch
    .pointer("/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
    .and_then(Value::as_str)?;
  if !kinds.contains(&kind) {
    return None;
  }
  let video_id = watch["videoId"]
    .as_str()
    .filter(|id| super::is_valid_video_id(id))?;
  let title: String = column_runs(row, 0)?
    .iter()
    .filter_map(|run| run["text"].as_str())
    .collect();
  let details = column_runs(row, 1)?;
  let groups: Vec<&[Value]> = details
    .split(|run| run["text"] == " • ")
    .filter(|group| !group.is_empty())
    .collect();
  let (duration, groups) = groups.split_last()?;
  let duration_ms = Some(duration)
    .filter(|group| group.len() == 1 && group[0].get("navigationEndpoint").is_none())
    .and_then(|group| group[0]["text"].as_str())
    .and_then(parse_duration_ms)?;
  let artists = groups
    .first()
    .filter(|group| !is_album(group))
    .map(|group| {
      group
        .iter()
        .filter_map(|run| run["text"].as_str())
        .map(str::trim)
        .filter(|text| !matches!(*text, "" | "&" | ","))
        .map(str::to_string)
        .collect()
    })
    .unwrap_or_default();
  let album = groups
    .iter()
    .find(|group| is_album(group))
    .and_then(|group| group[0]["text"].as_str())
    .map(str::to_string);
  let cover_url = row
    .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
    .and_then(Value::as_array)
    .and_then(|thumbnails| thumbnails.last())
    .and_then(|thumbnail| thumbnail["url"].as_str())
    .map(|url| match url.rsplit_once("=w") {
      Some((base, _)) => format!("{base}{COVER_SIZE}"),
      None => url.to_string(),
    });
  Some(MusicTrack {
    video_id: video_id.to_string(),
    title: title.trim().to_string(),
    artists,
    album,
    duration_ms,
    cover_url,
  })
}

fn column_runs(row: &Value, column: usize) -> Option<&Vec<Value>> {
  row
    .pointer(&format!(
      "/flexColumns/{column}/musicResponsiveListItemFlexColumnRenderer/text/runs"
    ))?
    .as_array()
}

fn is_album(group: &[Value]) -> bool {
  group.iter().any(|run| {
    run
      .pointer("/navigationEndpoint/browseEndpoint/browseId")
      .and_then(Value::as_str)
      .is_some_and(|id| id.starts_with("MPRE"))
  })
}

/// `m:ss` or `h:mm:ss` in milliseconds. A row is asked for with `hl=en`, so the separator is `:`.
fn parse_duration_ms(text: &str) -> Option<u64> {
  let parts: Vec<&str> = text.split(':').collect();
  if !(2..=3).contains(&parts.len()) {
    return None;
  }
  let mut seconds = 0u64;
  for (index, part) in parts.iter().enumerate() {
    if !part.bytes().all(|b| b.is_ascii_digit()) {
      return None;
    }
    let value: u64 = part.parse().ok()?;
    if index > 0 && (part.len() != 2 || value > 59) {
      return None;
    }
    seconds = seconds * 60 + value;
  }
  (seconds > 0).then_some(seconds * 1000)
}

#[cfg(test)]
pub(super) mod tests {
  use super::*;
  use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
  use tokio::net::TcpListener;

  pub(in crate::infra::youtube) const FIXTURE: &str = include_str!("music_search_songs.json");
  pub(in crate::infra::youtube) const VIDEOS_FIXTURE: &str =
    include_str!("music_search_videos.json");

  fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
  }

  /// Serve `(status line, content type, body)` replies in order and return the request heads.
  pub(in crate::infra::youtube) async fn serve(
    replies: Vec<(&'static str, &'static str, &'static str)>,
  ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
      let mut heads = Vec::new();
      for (status, content_type, body) in replies {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (read_half, mut write_half) = stream.split();
        let mut reader = BufReader::new(read_half);
        let mut head = String::new();
        let mut content_length = 0usize;
        loop {
          let mut line = String::new();
          reader.read_line(&mut line).await.unwrap();
          if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
          }
          if line == "\r\n" || line.is_empty() {
            break;
          }
          head.push_str(&line);
        }
        let mut request_body = vec![0u8; content_length];
        reader.read_exact(&mut request_body).await.unwrap();
        heads.push(head + &String::from_utf8_lossy(&request_body));
        write_half
          .write_all(
            format!(
              "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
              body.len()
            )
            .as_bytes(),
          )
          .await
          .unwrap();
      }
      heads
    });
    (base_url, handle)
  }

  #[test]
  fn a_search_response_gives_its_song_rows_with_artists_album_and_duration() {
    let songs = parse_rows(&fixture(), SONG_KINDS).unwrap();
    assert_eq!(
      songs,
      vec![
        MusicTrack {
          video_id: "fixtureVid1".into(),
          title: "Song One".into(),
          artists: vec!["Artist A".into(), "Artist B".into()],
          album: Some("Album X".into()),
          duration_ms: 117_000,
          cover_url: Some("https://yt3.googleusercontent.com/fixture-0=w544-h544-l90-rj".into()),
        },
        MusicTrack {
          video_id: "fixtureVid5".into(),
          title: "Song Two".into(),
          artists: vec!["Artist C".into(), "Artist D".into()],
          album: Some("Album Y".into()),
          duration_ms: 3_663_000,
          cover_url: Some("https://yt3.googleusercontent.com/fixture-1=w544-h544-l90-rj".into()),
        },
      ]
    );
  }

  #[test]
  fn a_response_without_a_row_shelf_has_no_songs_and_one_without_sections_is_unknown() {
    let mut body = fixture();
    body["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
      ["sectionListRenderer"]["contents"]
      .as_array_mut()
      .unwrap()
      .truncate(1);
    assert_eq!(parse_rows(&body, SONG_KINDS), Some(vec![]));
    assert_eq!(parse_rows(&json!({}), SONG_KINDS), None);
  }

  #[test]
  fn a_row_with_only_a_duration_has_no_artists() {
    let row = json!({
      "overlay": { "musicItemThumbnailOverlayRenderer": { "content": { "musicPlayButtonRenderer": {
        "playNavigationEndpoint": { "watchEndpoint": {
          "videoId": "abcdefghijk",
          "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": {
            "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } },
        } } } } } },
      "flexColumns": [
        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song" }] } } },
        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "3:14" }] } } },
      ],
    });
    let song = parse_row(&row, SONG_KINDS).unwrap();
    assert_eq!((song.artists, song.duration_ms), (vec![], 194_000));
  }

  #[test]
  fn a_videos_response_gives_its_video_rows_with_artists_and_duration() {
    let body: Value = serde_json::from_str(VIDEOS_FIXTURE).unwrap();
    let videos = parse_rows(&body, VIDEO_KINDS).unwrap();
    let rows: Vec<_> = videos
      .iter()
      .map(|video| {
        (
          video.video_id.as_str(),
          video.title.as_str(),
          video.artists.join("+"),
          video.album.as_deref(),
          video.duration_ms,
        )
      })
      .collect();
    assert_eq!(
      rows,
      vec![
        (
          "fixtureOmv1",
          "Video One",
          "Artist A".to_string(),
          None,
          214_000
        ),
        (
          "fixtureUgc2",
          "Artist A - Video Two (Live)",
          "Some Channel".to_string(),
          None,
          251_000
        ),
        (
          "fixtureOsm3",
          "Video Three",
          "Artist B+Artist C".to_string(),
          None,
          186_000
        ),
      ]
    );
    assert_eq!(parse_rows(&body, SONG_KINDS).unwrap().len(), 1);
  }

  #[tokio::test]
  async fn a_video_search_sends_the_videos_filter() {
    let (base_url, server) = serve(vec![("200 OK", "application/json", VIDEOS_FIXTURE)]).await;
    let videos = MusicSearch::new(&base_url)
      .search_videos("one")
      .await
      .unwrap();
    assert_eq!(videos.len(), 3);
    let heads = server.await.unwrap();
    assert!(heads[0].contains(VIDEOS_PARAMS));
    assert!(!heads[0].contains(SONGS_PARAMS));
  }

  #[tokio::test]
  async fn an_aborted_search_still_spaces_the_next_one() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let search = Arc::new(MusicSearch::new(&format!(
      "http://{}",
      listener.local_addr().unwrap()
    )));
    let task = tokio::spawn({
      let search = search.clone();
      async move { search.search_songs("song").await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    task.abort();
    let _ = task.await;
    assert!(search.gate.lock().await.next > Instant::now());
  }

  /// Run by hand: `cargo test --features youtube -- --ignored live_music_search`
  #[tokio::test]
  #[ignore = "hits live YouTube Music"]
  async fn live_music_search_returns_song_rows() {
    let songs = MusicSearch::new(BASE_URL)
      .search_songs("bach cello suite")
      .await
      .unwrap();
    assert!(songs.len() >= 10, "{songs:?}");
    for song in &songs {
      assert!(
        !song.title.is_empty() && !song.artists.is_empty(),
        "{song:?}"
      );
      assert!(
        song.duration_ms > 0 && song.video_id.len() == 11,
        "{song:?}"
      );
    }
  }

  #[test]
  fn durations_are_minutes_or_hours_and_never_a_clock_like_text() {
    assert_eq!(parse_duration_ms("3:14"), Some(194_000));
    assert_eq!(parse_duration_ms("1:01:03"), Some(3_663_000));
    for text in ["4:4", "3.14", "1:60", "999999999", ":30", "0:00", "a:bc"] {
      assert_eq!(parse_duration_ms(text), None, "{text}");
    }
  }

  #[tokio::test]
  async fn a_search_reuses_the_visitor_id_the_server_gave() {
    let (base_url, server) = serve(vec![
      ("200 OK", "application/json", FIXTURE),
      ("200 OK", "application/json", FIXTURE),
    ])
    .await;
    let search = MusicSearch::new(&base_url);
    assert_eq!(search.search_songs("one").await.unwrap().len(), 2);
    assert_eq!(search.search_songs("two").await.unwrap().len(), 2);
    let heads = server.await.unwrap();
    assert!(heads[0].contains("\"query\":\"one\""));
    assert!(heads[0].contains(SONGS_PARAMS));
    assert!(!heads[0].to_ascii_lowercase().contains("x-goog-visitor-id"));
    assert!(heads[1]
      .to_ascii_lowercase()
      .contains("x-goog-visitor-id: fixturevisitor"));
  }

  #[tokio::test]
  async fn a_rate_limit_blocks_the_next_search_without_a_request() {
    let (base_url, server) = serve(vec![("429 Too Many Requests", "text/html", "slow")]).await;
    let search = MusicSearch::new(&base_url);
    for _ in 0..2 {
      let error = search.search_songs("song").await.unwrap_err();
      assert!(error.is::<RateLimited>());
      assert!(crate::infra::network::requests::is_rate_limited_error(
        &error
      ));
    }
    assert_eq!(server.await.unwrap().len(), 1);
  }

  #[tokio::test]
  async fn a_sorry_page_is_a_rate_limit() {
    let (base_url, server) = serve(vec![(
      "200 OK",
      "text/html",
      "<html><title>Sorry...</title></html>",
    )])
    .await;
    let error = MusicSearch::new(&base_url)
      .search_songs("song")
      .await
      .unwrap_err();
    assert!(error.is::<RateLimited>());
    server.await.unwrap();
  }
}
