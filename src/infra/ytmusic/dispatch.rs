//! Answers the account and catalog requests of the app from YouTube Music. The
//! requests are the same `IoEvent`s as for Spotify, and the answers go into the
//! same `App` fields, through [`Request::library`].

use std::sync::Arc;

use anyhow::Result;
use tokio::sync::{mpsc, Mutex};

use super::service::{service, Request, Service};
use super::{account, catalog, edits, library, radio};
use crate::core::app::{App, YouTubeMusicRequest};
use crate::infra::network::IoEvent;

/// Take one request from the pump. Reads run beside each other. Changes run in
/// their own order, so a like and an unlike of one song cannot change places.
pub async fn route(app: &Arc<Mutex<App>>, event: IoEvent) {
  let Some(service) = service(app).await else {
    app.lock().await.is_loading = false;
    return;
  };
  if is_change(&event) {
    service.send_change(event);
    return;
  }
  let request = Request::new(app, &service);
  tokio::spawn(async move { answer(&request, event).await });
}

/// Answers one request and waits for the end, for the command line.
pub async fn answer_now(app: &Arc<Mutex<App>>, event: IoEvent) {
  if let Some(service) = service(app).await {
    answer(&Request::new(app, &service), event).await;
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

pub(super) fn spawn_change_worker(
  app: &Arc<Mutex<App>>,
  service: &Arc<Service>,
  mut queue: mpsc::UnboundedReceiver<IoEvent>,
) {
  let app = Arc::downgrade(app);
  let service = Arc::downgrade(service);
  tokio::spawn(async move {
    while let Some(event) = queue.recv().await {
      let (Some(app), Some(service)) = (app.upgrade(), service.upgrade()) else {
        return;
      };
      answer(&Request::new(&app, &service), event).await;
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

async fn answer(request: &Request, event: IoEvent) {
  if let Err(e) = run(request, event).await {
    let ended = e
      .downcast_ref::<ytmusic::Error>()
      .is_some_and(ytmusic::Error::needs_sign_in);
    super::report_error(&mut *request.app.lock().await, &e);
    if ended {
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
    IoEvent::GetPlaylistItems(uri, offset) => library::playlist_page(request, &uri, offset).await,
    IoEvent::SearchPlaylistTracks(uri, query) => {
      library::search_playlist(request, &uri, &query).await
    }
    IoEvent::FetchAllPlaylistTracksAndSort(uri) => library::sort_playlist(request, &uri).await,
    IoEvent::GetCurrentSavedTracks(offset) => library::liked_songs(request, offset).await,
    IoEvent::CurrentUserSavedTracksContains(uris) => library::check_likes(request, &uris).await,
    IoEvent::GetCurrentUserSavedAlbums(offset) => library::albums(request, offset).await,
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
    IoEvent::GetArtist(uri, name, _) => catalog::open_artist(request, &uri, &name).await,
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
