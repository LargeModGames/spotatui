//! The changes of the library. They run one after the other.

use anyhow::{Context, Result};
use ytmusic::model::LikeStatus;

use super::map;
use super::service::Request;

pub async fn toggle_like(request: &Request, uri: &str) -> Result<()> {
  let liked = request.app.lock().await.liked_song_ids_set().contains(uri);
  set_like(request, uri, !liked).await
}

/// Rate a song as liked or not, whatever its rating is now.
pub async fn set_like(request: &Request, uri: &str, like: bool) -> Result<()> {
  let id = map::video_id(uri).context("not a YouTube Music song")?;
  let status = if like {
    LikeStatus::Liked
  } else {
    LikeStatus::Indifferent
  };
  request.client().rate_song(&id, status).await?;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if like {
    app.liked_song_ids_set_mut().insert(uri.to_string());
  } else {
    app.liked_song_ids_set_mut().remove(uri);
  }
  app.liked_state_epoch = app.liked_state_epoch.wrapping_add(1);
  Ok(())
}

pub async fn save_album(_request: &Request, _uri: &str, _save: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn follow_artists(_request: &Request, _uris: &[String], _follow: bool) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn save_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Delete an own playlist, or take another one out of the library.
pub async fn remove_playlist(_request: &Request, _uri: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn add_to_playlist(_request: &Request, _playlist: &str, _track: &str) -> Result<()> {
  anyhow::bail!("not supported yet")
}

/// Remove the row at `position`, and no other row of the same track.
pub async fn remove_from_playlist(
  _request: &Request,
  _playlist: &str,
  _track: &str,
  _position: usize,
) -> Result<()> {
  anyhow::bail!("not supported yet")
}

pub async fn create_playlist(_request: &Request, _name: &str, _tracks: &[String]) -> Result<()> {
  anyhow::bail!("not supported yet")
}
