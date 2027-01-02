//! The DJ tools on YouTube Music, against the mock service.

use super::tests::spotify_reply;
use super::*;
use crate::infra::dj::exec::{AppExecutor, ToolExecutor};
use crate::infra::ytmusic::test_answers::{self, Song};
use crate::infra::ytmusic::testing::{Answer, Mock};
use std::sync::{mpsc, Arc, Mutex as SyncMutex};

const ONE: Song = ("video-00001", "One", "Ann", true);
const TWO: Song = ("video-00002", "Two", "Ann", false);
const THREE: Song = ("video-00003", "Three", "Ann", false);
const ONE_URI: &str = "ytmusic:track:video-00001";
const TWO_URI: &str = "ytmusic:track:video-00002";
const THREE_URI: &str = "ytmusic:track:video-00003";

/// An account with one own playlist that holds `THREE`, and a saved one with `TWO`.
fn service(endpoint: &str, body: &Value) -> Answer {
  let songs = [ONE, TWO, THREE];
  Ok(match endpoint {
    "search" => test_answers::search(&songs),
    "music/get_queue" => {
      let asked = body["videoIds"].as_array().unwrap();
      let known: Vec<Song> = songs
        .into_iter()
        .filter(|song| asked.contains(&json!(song.0)))
        .collect();
      test_answers::queue(&known)
    }
    _ => match body["browseId"].as_str().unwrap_or_default() {
      "FEmusic_liked_playlists" => {
        test_answers::library_playlists(&[("PLown", "Mine", true), ("PLsaved", "Saved", false)])
      }
      "VLPLown" => test_answers::playlist("Mine", &[THREE], None),
      "VLPLsaved" => test_answers::playlist("Saved", &[TWO], None),
      id if id.starts_with("MPREb") => test_answers::album("Album", "Ann", &[ONE, TWO]),
      _ => test_answers::artist("Ann", &[ONE]),
    },
  })
}

async fn call(mock: &Mock, call: DjToolCall) -> ToolOutcome {
  Network::answer_dj_tool_call_without_spotify(&mock.app, call, None).await
}

/// The tools of a running spotatui, with its pump for YouTube Music.
async fn running_tools(mock: &mut Mock) -> AppExecutor {
  let events = std::mem::replace(&mut mock.events, mpsc::channel().1);
  let app = Arc::clone(&mock.app);
  tokio::spawn(async move {
    loop {
      match events.try_recv() {
        Ok(IoEvent::YtMusic(event)) => youtube_music::dispatch::route(&app, *event).await,
        Ok(_) => {}
        Err(mpsc::TryRecvError::Empty) => tokio::time::sleep(Duration::from_millis(1)).await,
        Err(mpsc::TryRecvError::Disconnected) => return,
      }
    }
  });
  let sender = mock.app.lock().await.io_tx_clone().unwrap();
  AppExecutor::silent(Arc::clone(&mock.app), sender)
}

/// A signed-in account that keeps the ratings, with `ONE` liked. Gives the liked ids.
async fn rated_account() -> (Mock, Arc<SyncMutex<HashSet<String>>>) {
  rated_account_that(|_| ()).await
}

async fn rated_account_that(
  before: impl Fn(&str) + Send + Sync + 'static,
) -> (Mock, Arc<SyncMutex<HashSet<String>>>) {
  let liked = Arc::new(SyncMutex::new(HashSet::from([ONE.0.to_string()])));
  let ratings = Arc::clone(&liked);
  let mock = Mock::signed_in(move |endpoint, body| {
    before(endpoint);
    let mut ratings = ratings.lock().unwrap();
    let rated = body["target"]["videoId"].as_str().unwrap_or_default();
    match endpoint {
      "like/like" => drop(ratings.insert(rated.to_string())),
      "like/removelike" => drop(ratings.remove(rated)),
      _ => {
        let asked = body["videoIds"].as_array().unwrap();
        let songs = [ONE, TWO, THREE];
        let known: Vec<Song> = songs
          .into_iter()
          .filter(|song| asked.contains(&json!(song.0)))
          .map(|(id, title, artist, _)| (id, title, artist, ratings.contains(id)))
          .collect();
        return Ok(test_answers::queue(&known));
      }
    }
    Ok(json!({}))
  })
  .await;
  (mock, liked)
}

fn like(uris: &[&str], liked: bool) -> DjToolCall {
  DjToolCall::LikeTracks {
    uris: uris.iter().map(|uri| uri.to_string()).collect(),
    liked,
  }
}

/// Waits until the changes that were asked for until now are over.
async fn after_changes(mock: &Mock) {
  let last = "ytmusic:track:last";
  let toggle = IoEvent::ToggleSaveTrack(last.to_string());
  mock.app.lock().await.dispatch(toggle);
  let done = async {
    while !mock.app.lock().await.liked_song_ids_set().contains(last) {
      tokio::time::sleep(Duration::from_millis(1)).await;
    }
  };
  let done = tokio::time::timeout(Duration::from_secs(20), done).await;
  done.expect("the changes end");
}

fn search() -> DjToolCall {
  DjToolCall::SearchTracks {
    query: "song".to_string(),
    limit: 2,
  }
}

fn queue(items: Vec<QueueItem>, exclude_owned: bool) -> DjToolCall {
  DjToolCall::QueueTracks {
    items,
    exclude_owned,
    extra_skip_keys: Vec::new(),
  }
}

fn uris(uris: &[&str]) -> Vec<QueueItem> {
  uris
    .iter()
    .map(|uri| QueueItem::Uri(uri.to_string()))
    .collect()
}

async fn queued_uris(mock: &Mock) -> Vec<String> {
  let app = mock.app.lock().await;
  app
    .native_queue()
    .iter()
    .filter_map(|track| track.uri.clone())
    .collect()
}

#[tokio::test]
async fn a_search_marks_the_liked_songs_and_asks_for_the_playlist_index() {
  let mock = Mock::signed_in(service).await;
  while mock.events.try_recv().is_ok() {}
  let outcome = call(&mock, search()).await;
  let data = outcome.structured.unwrap();
  assert_eq!(data["tracks"][0]["uri"], ONE_URI);
  assert_eq!(data["tracks"][0]["owned"], true);
  assert_eq!(data["tracks"][1]["owned"], false);
  assert_eq!(data["tracks"].as_array().unwrap().len(), 2);
  assert_eq!(data["ownership_complete"], false);
  assert!(matches!(
    mock.events.try_recv(),
    Ok(IoEvent::YtMusic(event)) if matches!(*event, IoEvent::DjIndexLibrary)
  ));

  let mut network = Network::new(None, &mock.app);
  network.dj_index_library(Source::YouTubeMusic).await;
  let app = mock.app.lock().await;
  let index = app.dj.youtube_music_index.library.as_ref().unwrap();
  assert_eq!((index.playlists, index.tracks), (1, 1));
  assert!(index.ids.contains(THREE_URI) && !index.ids.contains(TWO_URI));
  let spotify = &app.dj.spotify_index;
  assert!(spotify.is_cold(), "the Spotify index stays its own");
}

#[tokio::test]
async fn a_guest_search_gives_no_ownership_marks() {
  let mock = Mock::guest(service).await;
  let data = call(&mock, search()).await.structured.unwrap();
  assert_eq!(data["source"], "youtube_music");
  assert_eq!(data["ownership"], "unknown");
  assert!(data["tracks"][0].get("owned").is_none());
}

#[tokio::test]
async fn spotify_answers_a_search_first_and_youtube_music_only_when_it_finds_nothing() {
  let page = |items: Value| {
    json!({ "tracks": {
      "items": items, "href": "", "limit": 2, "offset": 0, "next": null, "previous": null, "total": 1
    } })
    .to_string()
  };
  let track = crate::core::test_helpers::full_track(super::tests::TEST_TRACK_ID, "Pick");
  for (items, first_uri) in [
    (
      json!([track]),
      format!("spotify:track:{}", super::tests::TEST_TRACK_ID),
    ),
    (json!([]), ONE_URI.to_string()),
  ] {
    let mock = Mock::signed_in(service).await;
    let (login, _fake, _request, release) = spotify_reply("200 OK", page(items)).await;
    release.send(()).unwrap();
    let mut network = Network::new(Some(login), &mock.app);
    let outcome = network.dj_tool_outcome(search(), None, None).await;
    assert_eq!(outcome.structured.unwrap()["tracks"][0]["uri"], first_uri);
    let asked_youtube_music = !mock.requests().is_empty();
    assert_eq!(asked_youtube_music, first_uri == ONE_URI);
  }
}

#[tokio::test]
async fn a_queued_uri_gets_its_title_and_an_unknown_one_is_reported() {
  let mock = Mock::guest(service).await;
  let items = uris(&[TWO_URI, "ytmusic:track:video-00009"]);
  let data = call(&mock, queue(items, false)).await.structured.unwrap();
  assert_eq!(data["queued"], json!(["Two \u{2014} Ann"]));
  assert_eq!(data["not_found"], json!(["ytmusic:track:video-00009"]));
  assert_eq!(queued_uris(&mock).await, [TWO_URI]);
}

#[tokio::test]
async fn exclude_owned_skips_liked_songs_and_those_of_the_own_playlists() {
  let mock = Mock::signed_in(service).await;
  let items = uris(&[ONE_URI, TWO_URI, THREE_URI]);
  let data = call(&mock, queue(items, true)).await.structured.unwrap();
  assert_eq!(data["queued"], json!(["Two \u{2014} Ann"]));
  assert_eq!(
    data["in_library"],
    json!(["One \u{2014} Ann", "Three \u{2014} Ann"])
  );
}

/// The account of [`rated_account`], with a like of another song that lands
/// while the server answers for the ratings.
async fn rated_account_with_a_like_during_each_call() -> (Mock, Arc<SyncMutex<HashSet<String>>>) {
  let app = Arc::new(std::sync::OnceLock::<
    Arc<tokio::sync::Mutex<crate::core::app::App>>,
  >::new());
  let shared = Arc::clone(&app);
  let (mock, liked) = rated_account_that(move |endpoint| {
    if endpoint == "music/get_queue" {
      let mut app = shared.get().unwrap().try_lock().unwrap();
      app.liked_state_epoch += 1;
    }
  })
  .await;
  let _ = app.set(Arc::clone(&mock.app));
  (mock, liked)
}

#[tokio::test]
async fn a_liked_song_counts_as_owned_while_another_like_lands() {
  let (mock, _) = rated_account_with_a_like_during_each_call().await;
  let index = Some(DjLibrary::default());
  mock.app.lock().await.dj.youtube_music_index.library = index;
  let items = uris(&[ONE_URI, TWO_URI]);
  let data = call(&mock, queue(items, true)).await.structured.unwrap();
  assert_eq!(data["in_library"], json!(["One \u{2014} Ann"]));
  assert_eq!(queued_uris(&mock).await, [TWO_URI]);
}

#[tokio::test]
async fn an_unlike_reaches_a_song_that_the_app_did_not_know_as_liked() {
  let (mut mock, liked) = rated_account_with_a_like_during_each_call().await;
  let tools = running_tools(&mut mock).await;
  let outcome = tools.call(like(&[ONE_URI], false)).await;
  assert_eq!(outcome.text, "Unliking 1 track(s); 0 already not liked");
  assert!(liked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn exclude_owned_queues_nothing_when_the_playlists_cannot_be_read() {
  let mock = Mock::signed_in(|endpoint, body| match endpoint {
    "browse" => Err(400),
    _ => service(endpoint, body),
  })
  .await;
  let outcome = call(&mock, queue(uris(&[TWO_URI]), true)).await;
  assert!(outcome.is_error, "{}", outcome.text);
  assert!(queued_uris(&mock).await.is_empty());
  assert!(!mock.app.lock().await.dj.youtube_music_index.indexing);
}

#[tokio::test]
async fn a_library_page_that_repeats_ends_the_crawl() {
  let mock = Mock::signed_in(|endpoint, body| {
    let again = json!([{ "nextContinuationData": { "continuation": "again" } }]);
    if body.get("continuation").is_some() {
      let grid = json!({ "items": [], "continuations": again });
      return Ok(json!({ "continuationContents": { "gridContinuation": grid } }));
    }
    let mut first = service(endpoint, body)?;
    first["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
      ["sectionListRenderer"]["contents"][0]["gridRenderer"]["continuations"] = again;
    Ok(first)
  })
  .await;
  let network = Network::new(None, &mock.app);
  let crawl = network.dj_library_index(Source::YouTubeMusic, true);
  let index = tokio::time::timeout(Duration::from_secs(5), crawl).await;
  assert!(index.expect("the crawl ends").is_err());
  assert_eq!(mock.requests().len(), 2);
}

#[tokio::test]
async fn exclude_owned_waits_for_the_index_that_is_being_built() {
  let mock = Mock::signed_in(service).await;
  let mut network = Network::new(None, &mock.app);
  let (_, outcome) = tokio::join!(
    network.dj_index_library(Source::YouTubeMusic),
    call(&mock, queue(uris(&[TWO_URI, THREE_URI]), true))
  );
  let data = outcome.structured.expect(&outcome.text);
  assert_eq!(data["queued"], json!(["Two \u{2014} Ann"]));
  let is_list = |(_, body): &&(String, Value)| body["browseId"] == "FEmusic_liked_playlists";
  assert_eq!(mock.requests().iter().filter(is_list).count(), 1);
}

#[tokio::test]
async fn the_playlist_list_tells_that_the_youtube_music_playlists_are_missing() {
  let mock = Mock::signed_in(|_, _| Err(400)).await;
  let spotify = crate::core::test_helpers::playlist_info("37", "Spot", "me", false);
  mock.app.lock().await.with_library(Source::Spotify, |app| {
    *app.all_playlists_mut() = vec![spotify]
  });
  let mut mock = mock;
  let tools = running_tools(&mut mock).await;
  let outcome = tools.call(DjToolCall::ListPlaylists).await;
  assert!(outcome.text.contains("Spot ["), "{}", outcome.text);
  let missing = "The YouTube Music playlists could not be read: ";
  assert!(outcome.text.contains(missing), "{}", outcome.text);
  let data = outcome.structured.unwrap();
  assert!(data["lookup_errors"][0]
    .as_str()
    .unwrap()
    .starts_with(missing));
}

#[tokio::test]
async fn a_guest_cannot_exclude_owned_songs_and_is_told_so() {
  let mock = Mock::guest(service).await;
  let outcome = call(&mock, queue(uris(&[ONE_URI]), true)).await;
  assert!(!outcome.is_error);
  assert!(outcome.text.contains("skipped nothing"), "{}", outcome.text);
}

#[tokio::test]
async fn a_name_resolves_on_youtube_music_and_an_invented_one_does_not() {
  let mock = Mock::guest(service).await;
  let named = |title: &str, artist: &str| {
    QueueItem::Named(DjSuggestion {
      title: title.to_string(),
      artist: artist.to_string(),
      why: None,
    })
  };
  let network = Network::new(None, &mock.app);
  let found = network.youtube_music_match("Two", "Ann").await.unwrap();
  assert_eq!(found.unwrap().unwrap().uri.as_deref(), Some(TWO_URI));
  let cover = network.youtube_music_match("Two", "Bob").await.unwrap();
  assert_eq!(cover.unwrap(), None);

  let data = call(&mock, queue(vec![named("Two", "Ann")], false))
    .await
    .structured
    .unwrap();
  assert_eq!(data["queued"], json!(["Two \u{2014} Ann"]));
}

#[tokio::test]
async fn play_now_starts_a_song_that_exists_and_leaves_playback_alone_for_another() {
  let mock = Mock::guest(service).await;
  while mock.events.try_recv().is_ok() {}
  let play = |uri: &str| DjToolCall::PlayNow {
    uri: uri.to_string(),
  };
  let outcome = call(&mock, play("ytmusic:track:video-00009")).await;
  assert!(outcome.is_error);
  assert!(mock.events.try_recv().is_err());

  let outcome = call(&mock, play(TWO_URI)).await;
  assert!(
    !outcome.is_error && outcome.text.contains("Two \u{2014} Ann"),
    "{}",
    outcome.text
  );
  assert!(matches!(
    mock.events.try_recv(),
    Ok(IoEvent::StartPlayback(_, Some(uris), _)) if uris == [TWO_URI]
  ));
}

#[tokio::test]
async fn liking_changes_only_the_songs_that_are_not_liked_yet() {
  let (mut mock, liked) = rated_account().await;
  let tools = running_tools(&mut mock).await;
  let outcome = tools.call(like(&[ONE_URI, TWO_URI], true)).await;
  assert_eq!(outcome.text, "Liking 1 track(s); 1 already liked");
  assert!(
    liked.lock().unwrap().contains(TWO.0),
    "the answer waits for the change"
  );
  assert_eq!(mock.requests().len(), 2);

  let mut guest = Mock::guest(service).await;
  let tools = running_tools(&mut guest).await;
  assert!(tools.call(like(&[ONE_URI], true)).await.is_error);
  assert!(guest.requests().is_empty());
}

#[tokio::test]
async fn a_rating_that_the_server_refuses_fails_the_call() {
  let mut mock = Mock::signed_in(|endpoint, body| match endpoint {
    "like/like" => Err(400),
    _ => service(endpoint, body),
  })
  .await;
  let tools = running_tools(&mut mock).await;
  let outcome = tools.call(like(&[TWO_URI], true)).await;
  assert!(outcome.is_error, "{}", outcome.text);
  assert!(!mock.app.lock().await.liked_song_ids_set().contains(TWO_URI));
}

#[tokio::test]
async fn a_second_like_call_that_waits_does_not_take_the_first_one_back() {
  let (mut mock, liked) = rated_account().await;
  let tools = running_tools(&mut mock).await;
  tokio::join!(
    tools.call(like(&[ONE_URI, TWO_URI], true)),
    tools.call(like(&[TWO_URI], true))
  );
  after_changes(&mock).await;
  assert!(liked
    .lock()
    .unwrap()
    .is_superset(&HashSet::from([ONE.0, TWO.0].map(str::to_string))));
}

#[tokio::test]
async fn a_song_that_is_named_twice_ends_up_liked() {
  let (mut mock, liked) = rated_account().await;
  let tools = running_tools(&mut mock).await;
  tools.call(like(&[TWO_URI, TWO_URI], true)).await;
  after_changes(&mock).await;
  assert!(liked.lock().unwrap().contains(TWO.0));
}

#[tokio::test]
async fn an_unlike_right_after_a_like_wins() {
  let (mut mock, liked) = rated_account().await;
  let tools = running_tools(&mut mock).await;
  tokio::join!(
    tools.call(like(&[TWO_URI], true)),
    tools.call(like(&[TWO_URI], false))
  );
  after_changes(&mock).await;
  assert!(!liked.lock().unwrap().contains(TWO.0));
}

#[tokio::test]
async fn a_like_call_knows_the_like_of_the_user_that_still_waits() {
  let (mut mock, liked) = rated_account().await;
  let tools = running_tools(&mut mock).await;
  let toggle = IoEvent::ToggleSaveTrack(TWO_URI.to_string());
  mock.app.lock().await.dispatch(toggle);
  tools.call(like(&[TWO_URI], true)).await;
  after_changes(&mock).await;
  assert!(liked.lock().unwrap().contains(TWO.0));
}

#[tokio::test]
async fn an_album_and_an_artist_give_playable_uris() {
  let mock = Mock::guest(service).await;
  let album = DjToolCall::GetAlbum {
    album: "ytmusic:album:MPREb_album00001".to_string(),
  };
  let data = call(&mock, album).await.structured.unwrap();
  assert_eq!(data["name"], "Album");
  assert_eq!(data["artists"], "Ann");
  assert_eq!(data["year"], "2020");
  assert_eq!(data["tracks"][1]["uri"], TWO_URI);

  let artist = DjToolCall::GetArtist {
    artist: "ytmusic:artist:UCabc".to_string(),
  };
  let data = call(&mock, artist).await.structured.unwrap();
  assert_eq!(data["name"], "Ann");
  assert_eq!(data["top_tracks"][0]["uri"], ONE_URI);
}

#[cfg(feature = "ai-dj")]
#[tokio::test]
async fn the_dj_filter_indexes_the_library_of_the_account_that_answers_names() {
  let mock = Mock::signed_in(service).await;
  let mut app = mock.app.lock().await;
  app.dj.avoid_library = true;
  let mut indexed = |spotify: bool| {
    app.spotify_connected = spotify;
    while mock.events.try_recv().is_ok() {}
    app.request_dj_library_index();
    let events: Vec<IoEvent> = mock.events.try_iter().collect();
    let youtube_music = events.iter().any(|e| matches!(e, IoEvent::YtMusic(_)));
    let spotify = events.iter().any(|e| matches!(e, IoEvent::DjIndexLibrary));
    (youtube_music, spotify)
  };
  assert_eq!(indexed(false), (true, false));
  assert_eq!(indexed(true), (true, true));
}

#[tokio::test]
async fn an_index_of_an_account_that_signed_out_is_not_kept() {
  let mock = Mock::signed_in(service).await;
  let network = Network::new(None, &mock.app);
  mock.app.lock().await.dj.youtube_music_index.indexing = true;
  let signed_out = || false;
  let outcome = network
    .finish_index(
      Source::YouTubeMusic,
      true,
      Ok(DjLibrary::default()),
      signed_out,
    )
    .await;
  assert!(outcome.is_err());
  let app = mock.app.lock().await;
  assert!(app.dj.youtube_music_index.is_cold());
}

#[tokio::test]
async fn a_tool_call_that_gives_up_leaves_the_crawl_running() {
  let mock = Mock::signed_in(service).await;
  let network = Network::new(None, &mock.app);
  {
    let crawl = network.dj_library_index(Source::YouTubeMusic, true);
    tokio::pin!(crawl);
    assert!(futures::poll!(&mut crawl).is_pending());
  }
  let finished = async {
    while mock
      .app
      .lock()
      .await
      .dj
      .youtube_music_index
      .library
      .is_none()
    {
      tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
  };
  tokio::time::timeout(std::time::Duration::from_secs(10), finished)
    .await
    .expect("the crawl ends without its caller");
  assert!(!mock.app.lock().await.dj.youtube_music_index.indexing);
}

#[tokio::test]
async fn the_playlist_list_reads_the_playlists_on_demand() {
  let mock = Mock::signed_in(service).await;
  let (tx, _rx) = mpsc::channel();
  let tools = AppExecutor::new(Arc::clone(&mock.app), tx);
  let outcome = tools.call(DjToolCall::ListPlaylists).await;
  let data = outcome.structured.unwrap();
  assert_eq!(data["lookup_errors"], json!([]), "{}", outcome.text);
  assert!(
    outcome.text.contains("Mine") && outcome.text.contains("Saved"),
    "{}",
    outcome.text
  );
  // No screen has read the account yet.
  assert!(mock
    .app
    .lock()
    .await
    .user_of(Source::YouTubeMusic)
    .is_none());
  let owned = |name: &str| {
    let mut rows = data["playlists"].as_array().unwrap().iter();
    rows.find(|row| row["name"] == name).unwrap()["owned"].clone()
  };
  assert_eq!((owned("Mine"), owned("Saved")), (json!(true), json!(false)));
  let calls = mock.requests().len();
  tools.call(DjToolCall::ListPlaylists).await;
  assert_eq!(mock.requests().len(), calls);
}

#[tokio::test]
async fn exclude_owned_queues_nothing_for_another_account_than_the_one_it_read() {
  let mock = Mock::with_app(|app, endpoint, body| {
    if endpoint == "music/get_queue" {
      app.clear_youtube_music_library();
    }
    service(endpoint, body)
  })
  .await;
  let result = call(&mock, queue(uris(&[TWO_URI]), true)).await;
  assert!(result.is_error, "{}", result.text);
  assert!(result.text.contains("account changed"), "{}", result.text);
  assert!(queued_uris(&mock).await.is_empty());
}

#[cfg(feature = "local-files")]
#[tokio::test]
async fn a_batch_keeps_its_order_over_the_sources() {
  let mock = Mock::guest(service).await;
  let batch = [TWO_URI, "file:/first.flac", ONE_URI];
  call(&mock, queue(uris(&batch), false)).await;
  assert_eq!(queued_uris(&mock).await, batch);
}

#[tokio::test]
async fn a_batch_whose_caller_gave_up_queues_nothing() {
  let mock = Mock::guest(service).await;
  let mut network = Network::new(None, &mock.app);
  let now = tokio::time::Instant::now();
  let batch = queue(uris(&[TWO_URI]), false);
  let late = network
    .dj_tool_outcome(batch.clone(), None, Some(now))
    .await;
  assert!(late.is_error, "{}", late.text);
  assert!(queued_uris(&mock).await.is_empty());

  let deadline = now + Duration::from_secs(30);
  network.dj_tool_outcome(batch, None, Some(deadline)).await;
  assert_eq!(queued_uris(&mock).await, [TWO_URI]);
}

#[tokio::test]
async fn the_spotify_index_has_the_own_playlists_while_youtube_music_is_shown() {
  use crate::core::auth::SpotifyLogin;
  use crate::core::test_helpers::user_info;
  use crate::infra::network::requests::fake::use_scripted_spotify;
  let _spotify = use_scripted_spotify(|_, path| {
    Ok(match path {
      "me/playlists" => json!({ "items": [
        { "id": "mine", "collaborative": false, "owner": { "id": "ann" } },
        { "id": "theirs", "collaborative": false, "owner": { "id": "bob" } }
      ], "next": null }),
      "playlists/mine/items" => json!({ "items": [], "next": null }),
      other => panic!("{other}"),
    })
  });
  let mock = Mock::signed_in(service).await;
  {
    let mut app = mock.app.lock().await;
    app.set_active_source(Source::YouTubeMusic);
    *app.user_mut() = Some(user_info("ytmusic:me"));
    app.with_library(Source::Spotify, |app| {
      *app.user_mut() = Some(user_info("ann"));
    });
  }
  let network = Network::new(Some(SpotifyLogin::new()), &mock.app);
  let index = network.dj_library_index(Source::Spotify, true).await;
  assert_eq!(index.unwrap().playlists, 1);
}
