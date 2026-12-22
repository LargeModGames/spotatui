//! Answers the account and catalog requests of the app from YouTube Music. The
//! requests are the same `IoEvent`s as for Spotify, and the answers go into the
//! same `App` fields, through [`Request::library`].

use std::sync::Arc;

use anyhow::Result;
use tokio::sync::{mpsc, Mutex};

use super::service::{service, Request};
use super::{account, catalog, edits, library, podcasts, radio};
use crate::core::app::{App, YouTubeMusicRequest};
use crate::infra::network::IoEvent;

/// Take one request from the pump, which waits for no answer. Reads run beside
/// each other. Changes run in the order of the calls to this function, so a like
/// and an unlike of one song cannot change places.
pub async fn route(app: &Arc<Mutex<App>>, event: IoEvent) {
  let Some(service) = service(app).await else {
    app.lock().await.is_loading = false;
    return;
  };
  let request = Request::for_event(app, &service, &event).await;
  if is_change(&event) {
    service.send_change(request, event);
  } else {
    tokio::spawn(async move { answer(&request, event).await });
  }
}

/// Answers one request and waits for the end, for the command line.
pub async fn answer_now(app: &Arc<Mutex<App>>, event: IoEvent) {
  if let Some(service) = service(app).await {
    let request = Request::for_event(app, &service, &event).await;
    answer(&request, event).await;
  }
}

/// Answers one read for a caller that shows its failure itself.
#[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
pub async fn try_answer(app: &Arc<Mutex<App>>, event: IoEvent) -> Result<()> {
  let service = service(app)
    .await
    .ok_or_else(|| anyhow::anyhow!("YouTube Music did not start"))?;
  run(&Request::new(app, &service), event).await
}

pub(super) fn spawn_change_worker(mut queue: mpsc::UnboundedReceiver<(Request, IoEvent)>) {
  tokio::spawn(async move {
    while let Some((request, event)) = queue.recv().await {
      answer(&request, event).await;
    }
  });
}

fn is_change(event: &IoEvent) -> bool {
  #[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
  if matches!(event, IoEvent::DjToolCall(_)) {
    return true;
  }
  matches!(
    event,
    IoEvent::ToggleSaveTrack(_)
      | IoEvent::CurrentUserSavedShowAdd(_)
      | IoEvent::CurrentUserSavedShowDelete(_)
      | IoEvent::CurrentUserSavedAlbumAdd(_)
      | IoEvent::CurrentUserSavedAlbumDelete(_)
      | IoEvent::UserFollowArtists(_)
      | IoEvent::UserUnfollowArtists(_)
      | IoEvent::UserFollowPlaylist(..)
      | IoEvent::UserUnfollowPlaylist(..)
      | IoEvent::AddTrackToPlaylist(..)
      | IoEvent::RemoveTrackFromPlaylistAtPosition(..)
      | IoEvent::CreateNewPlaylist(..)
      | IoEvent::AddItemToQueue(_)
  )
}

/// Runs one change to its end, unless the account changed before its turn.
async fn change(request: &Request, event: IoEvent) -> Result<()> {
  let _turn = request.service.turn().await;
  if request.is_current() {
    run(request, event).await
  } else {
    Ok(())
  }
}

async fn answer(request: &Request, event: IoEvent) {
  // A prefetch owns no spinner or error surface. An actual open retries a
  // failure and reports it through the normal path.
  if matches!(event, IoEvent::PrefetchPlaylist(..)) {
    let _ = run(request, event).await;
    return;
  }
  let result = if is_change(&event) {
    change(request, event).await
  } else {
    run(request, event).await
  };
  if let Some(e) = result.err().filter(|_| request.is_current()) {
    super::report_error(&mut *request.app.lock().await, &e);
    if super::needs_sign_in(&e) {
      account::check_session(request).await;
    }
  }
  request.app.lock().await.is_loading = false;
}

async fn run(request: &Request, event: IoEvent) -> Result<()> {
  match event {
    IoEvent::YtMusicAccount(event) => match event {
      YouTubeMusicRequest::SignIn => account::sign_in(request).await,
      YouTubeMusicRequest::CancelSignIn => {
        account::cancel_sign_in(request);
        Ok(())
      }
      YouTubeMusicRequest::SignOut => account::sign_out(request).await,
      YouTubeMusicRequest::UseChannel { id } => account::use_channel(request, id).await,
    },
    IoEvent::GetUser => account::user(request).await,
    #[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
    IoEvent::DjIndexLibrary => {
      crate::infra::network::Network::new(None, &request.app)
        .dj_index_library(crate::core::source::Source::YouTubeMusic)
        .await;
      Ok(())
    }

    #[cfg(any(feature = "mcp-server", feature = "ai-dj"))]
    IoEvent::DjToolCall(call) => {
      let mut network = crate::infra::network::Network::new(None, &request.app);
      network.run_dj_tool_call(*call).await;
      Ok(())
    }

    IoEvent::GetPlaylists => library::playlists(request).await,
    IoEvent::PrefetchPlaylist(uri, library) => {
      let (Some(id), Ok(_one)) = (
        super::map::playlist_id(&uri),
        request.service.prefetching.try_lock(),
      ) else {
        return Ok(());
      };
      let list = {
        let app = request.app.lock().await;
        if !request.is_current() || app.shown_youtube_music_library() != Some(library) {
          return Ok(());
        }
        request.service.playlist(&id)
      };
      list.read(request.client(), None).await?;
      Ok(())
    }
    IoEvent::GetPlaylistItems(uri, offset) => library::playlist_page(request, &uri, offset).await,
    IoEvent::SearchPlaylistTracks(uri, query) => {
      library::search_playlist(request, &uri, &query).await
    }
    IoEvent::FetchAllPlaylistTracksAndSort(uri) => library::sort_playlist(request, &uri).await,
    IoEvent::GetCurrentSavedTracks(offset) => library::liked_songs(request, offset).await,
    IoEvent::CurrentUserSavedTracksContains(uris) => library::check_likes(request, &uris).await,
    IoEvent::GetCurrentUserSavedAlbums(offset) => library::albums(request, offset).await,
    IoEvent::GetCurrentUserSavedShows(_) => podcasts::saved(request, true).await,
    IoEvent::CurrentUserSavedShowsContains(_) => podcasts::saved(request, false).await,
    IoEvent::GetShowEpisodes(show) => {
      let uri = show.id.clone().unwrap_or_default();
      podcasts::open(request, &uri, Some(*show)).await
    }
    IoEvent::GetShow(uri) => podcasts::open(request, &uri, None).await,
    IoEvent::GetCurrentShowEpisodes(uri, offset) => {
      podcasts::more(request, &uri, offset.unwrap_or_default()).await
    }
    IoEvent::CurrentUserSavedShowAdd(uri) => edits::save_show(request, &uri, true).await,
    IoEvent::CurrentUserSavedShowDelete(uri) => edits::save_show(request, &uri, false).await,
    IoEvent::GetFollowedArtists(after) => library::artists(request, after).await,
    IoEvent::GetRecentlyPlayed => library::history(request, true).await,
    IoEvent::GetRecentlyPlayedSilent | IoEvent::GetHomeRecentlyPlayed => {
      library::history(request, false).await
    }
    // The album and artist pages bring this state with them.
    IoEvent::CurrentUserSavedAlbumsContains(_) | IoEvent::UserArtistFollowCheck(_) => Ok(()),

    IoEvent::GetSearchResults(query, _, source_rev) => {
      catalog::search(request, &query, source_rev).await
    }
    IoEvent::SearchTracksForPlaylist(query) => {
      catalog::search_songs_for_playlist(request, &query).await
    }
    IoEvent::GetAlbum(uri) => catalog::open_album(request, &uri).await,
    IoEvent::GetAlbumForTrack(uri) => catalog::open_album_of_track(request, &uri).await,
    IoEvent::GetArtist(uri, ..) => catalog::open_artist(request, &uri).await,
    IoEvent::GetMadeForYou => catalog::home(request).await,
    IoEvent::GetBrowseCategories => catalog::categories(request).await,
    IoEvent::GetBrowsePage(uri, generation) => catalog::page(request, &uri, generation).await,

    IoEvent::GetRecommendationsForSeed(artists, tracks, first, _) => {
      let seed = artists.into_iter().chain(tracks).flatten().next();
      radio::open(request, seed.as_deref(), *first).await
    }
    IoEvent::GetRecommendationsForTrackId(uri, _) => radio::open(request, Some(&uri), None).await,

    IoEvent::AddItemToQueue(uri) => {
      let track = super::track_info(request.client(), &uri).await?;
      request.app.lock().await.add_track_to_native_queue(track);
      Ok(())
    }

    IoEvent::ToggleSaveTrack(uri) => edits::toggle_like(request, &uri).await,
    IoEvent::CurrentUserSavedAlbumAdd(uri) => edits::save_album(request, &uri, true).await,
    IoEvent::CurrentUserSavedAlbumDelete(uri) => edits::save_album(request, &uri, false).await,
    IoEvent::UserFollowArtists(uris) => edits::follow_artists(request, &uris, true).await,
    IoEvent::UserUnfollowArtists(uris) => edits::follow_artists(request, &uris, false).await,
    IoEvent::UserFollowPlaylist(_, uri, _) => edits::save_playlist(request, &uri).await,
    IoEvent::UserUnfollowPlaylist(_, uri) => edits::remove_playlist(request, &uri).await,
    IoEvent::AddTrackToPlaylist(playlist, track) => {
      edits::add_to_playlist(request, &playlist, &track).await
    }
    IoEvent::RemoveTrackFromPlaylistAtPosition(playlist, track, position) => {
      edits::remove_from_playlist(request, &playlist, &track, position).await
    }
    IoEvent::CreateNewPlaylist(name, tracks) => {
      edits::create_playlist(request, &name, &tracks).await
    }
    _ => {
      log::warn!("[ytmusic] no answer for this request");
      Ok(())
    }
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::{account_menu, Mock};
  use super::*;
  use serde_json::{json, Value};

  /// A user with a second channel, `1001`, and one artist page.
  async fn mock() -> Mock {
    Mock::signed_in(|endpoint, _| match endpoint {
      "account/account_menu" => Ok(account_menu("Ann")),
      "browse" => Ok(json!({ "header": { "musicImmersiveHeaderRenderer": {
        "title": { "runs": [{ "text": "Band" }] },
        "subscriptionButton": { "subscribeButtonRenderer": { "channelId": "UCband" } },
      } } })),
      _ => Ok(json!({})),
    })
    .await
  }

  fn other_channel() -> IoEvent {
    let id = Some("1001".to_string());
    IoEvent::YtMusicAccount(YouTubeMusicRequest::UseChannel { id })
  }

  /// The channel and the body of each call to `endpoint`.
  fn sent(mock: &Mock, endpoint: &str) -> Vec<(Value, Value)> {
    let calls = mock.requests().into_iter();
    let calls = calls.filter(|(name, _)| name == endpoint);
    calls
      .map(|(_, body)| (body["context"]["user"]["onBehalfOfUser"].clone(), body))
      .collect()
  }

  #[tokio::test]
  async fn a_change_of_two_calls_goes_to_one_channel() {
    let mock = mock().await;
    let artists = vec!["ytmusic:artist:UCpage".to_string()];
    route(&mock.app, IoEvent::UserFollowArtists(artists)).await;
    while mock.requests().is_empty() {
      tokio::task::yield_now().await;
    }
    answer_now(&mock.app, other_channel()).await;
    mock.after_changes().await;
    let follows = sent(&mock, "subscription/subscribe");
    assert_eq!(follows.len(), 1);
    assert_eq!(follows[0].0, Value::Null);
  }

  #[tokio::test]
  async fn a_change_that_waits_during_a_switch_does_not_go_to_the_new_channel() {
    let mock = mock().await;
    let like = IoEvent::ToggleSaveTrack("ytmusic:track:old".to_string());
    tokio::join!(
      answer_now(&mock.app, other_channel()),
      route(&mock.app, like)
    );
    mock.after_changes().await;
    let likes = sent(&mock, "like/like");
    assert_eq!(likes.len(), 1);
    assert_eq!(likes[0].1["target"]["videoId"], "last");
    assert_eq!(likes[0].0, "1001");
  }

  #[tokio::test]
  async fn a_failure_of_the_old_account_shows_no_message() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    let request = mock.request();
    mock.service.new_account();
    answer(&request, IoEvent::GetUser).await;
    let app = mock.app.lock().await;
    assert_eq!(app.status_message(), None);
  }
}
