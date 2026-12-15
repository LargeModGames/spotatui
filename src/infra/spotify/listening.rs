//! Recently played from the local listening history: the internal API has no
//! route for it.

use super::json;
use super::metadata::get_many;
use super::session::SpotifySession;
use crate::infra::history::{load_listens, ListenRecord};
use librespot_metadata::Track;
use serde_json::{json, Value};

/// Spotify's own rule: a listen counts as played after 30 s.
const MIN_PLAYED_MS: u64 = 30_000;

async fn listens() -> Vec<ListenRecord> {
  tokio::task::spawn_blocking(load_listens)
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default()
}

fn played_spotify_track_uri(listen: &ListenRecord) -> Option<&str> {
  listen
    .item_uri
    .as_deref()
    .filter(|uri| uri.starts_with("spotify:track:") && listen.listened_ms >= MIN_PLAYED_MS)
}

/// The Web API's context object, which is null for a song that played on its own.
fn context(uri: &str) -> Option<Value> {
  let kind = if uri.ends_with(":collection") {
    "collection"
  } else {
    uri.split(':').nth(1)?
  };
  (!matches!(kind, "track" | "episode"))
    .then(|| json!({ "uri": uri, "type": kind, "href": "", "external_urls": {} }))
}

/// The newest `limit` played songs by start time; another instance can append an older listen late.
fn newest_played(listens: &[ListenRecord], limit: usize) -> Vec<(&str, &ListenRecord)> {
  let mut played: Vec<(&str, &ListenRecord)> = listens
    .iter()
    .rev()
    .filter_map(|listen| played_spotify_track_uri(listen).map(|uri| (uri, listen)))
    .collect();
  played.sort_by_key(|(_, listen)| std::cmp::Reverse(listen.started_at));
  played.truncate(limit);
  played
}

pub async fn recently_played(session: &SpotifySession, limit: usize) -> anyhow::Result<Value> {
  let listens = listens().await;
  let recent = newest_played(&listens, limit);
  let uris: Vec<String> = recent.iter().map(|(uri, _)| uri.to_string()).collect();
  let tracks = get_many::<Track>(session, &uris).await?;
  let items: Vec<Value> = recent
    .iter()
    .zip(tracks)
    .filter_map(|((_, listen), track)| {
      Some(json!({
        "track": json::track_full(track.as_deref()?),
        "played_at": listen.started_at.to_rfc3339(),
        "context": listen.context_uri.as_deref().and_then(context),
      }))
    })
    .collect();
  Ok(json!({ "href": "", "items": items, "limit": limit, "next": null }))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::infra::history::{HistoryItemKind, HistoryPlaybackSource};
  use chrono::Utc;

  fn listen(uri: &str, listened_ms: u64) -> ListenRecord {
    ListenRecord {
      started_at: Utc::now(),
      ended_at: Utc::now(),
      listened_ms,
      duration_ms: 200_000,
      qualified: false,
      title: "Song".to_string(),
      artists: vec!["Artist".to_string()],
      album: "Album".to_string(),
      item_kind: HistoryItemKind::Track,
      item_id: None,
      item_uri: Some(uri.to_string()),
      context_uri: None,
      source: HistoryPlaybackSource::NativeContext,
      image_url: None,
    }
  }

  #[test]
  fn recently_played_skips_stub_listens_and_other_sources() {
    let track = "spotify:track:abc";
    assert_eq!(
      played_spotify_track_uri(&listen(track, 204_915)),
      Some(track)
    );
    assert_eq!(played_spotify_track_uri(&listen(track, 994)), None);
    assert_eq!(
      played_spotify_track_uri(&listen("qobuz:track:1", 204_915)),
      None
    );
  }

  #[test]
  fn recently_played_orders_listens_by_start_time_not_by_file_order() {
    use chrono::TimeZone;
    let mut newer = listen("spotify:track:new", 60_000);
    newer.started_at = Utc.timestamp_opt(2_000, 0).unwrap();
    let mut older = listen("spotify:track:old", 60_000);
    older.started_at = Utc.timestamp_opt(1_000, 0).unwrap();

    let appended = [newer, older];

    let played = newest_played(&appended, 1);

    assert_eq!(played.len(), 1);
    assert_eq!(played[0].0, "spotify:track:new");
  }

  #[test]
  fn a_listen_gives_its_context_and_a_song_on_its_own_gives_none() {
    let playlist = context("spotify:playlist:p").unwrap();
    let parsed: rspotify::model::Context = serde_json::from_value(playlist).unwrap();
    assert_eq!(parsed.uri, "spotify:playlist:p");
    assert_eq!(
      context("spotify:user:u:collection").unwrap()["type"],
      "collection"
    );
    assert_eq!(context("spotify:track:t"), None);
    assert_eq!(context("not a uri"), None);
  }
}
