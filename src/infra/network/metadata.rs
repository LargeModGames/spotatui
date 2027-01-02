use super::{ids, IoEvent, Network};
use crate::core::app::{
  ActiveBlock, AnalysisFetch, App, Artist, ArtistBlock, EpisodeTableContext, LockLibrary, RouteId,
  SelectedFullShow, SelectedShow,
};
use crate::core::plugin_api::{AlbumInfo, ArtistInfo, EpisodeInfo, ShowInfo, TrackInfo};
use crate::core::source::Source;
use crate::infra::network::mapping::{self, map_page};
use crate::infra::network::requests::{
  is_forbidden_error, is_not_found_error, spotify_api_request_json_for, spotify_get_typed_for,
};
use anyhow::anyhow;
use reqwest::Method;
use rspotify::model::{
  album::{FullAlbum, SimplifiedAlbum},
  artist::FullArtist,
  enums::Country,
  idtypes::{AlbumId, ArtistId, ShowId, TrackId},
  page::{CursorBasedPage, Page},
  show::SimplifiedEpisode,
  track::{FullTrack, SimplifiedTrack},
};
use rspotify::prelude::*;
use serde::{de::DeserializeOwned, Deserialize};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Minimal id-keyed TTL cache for metadata responses, so re-entering the same
/// album/artist from a list within the TTL doesn't pay a fresh round trip plus
/// the pacing tax. Deliberately tiny: no LRU crate, oldest-entry eviction at
/// capacity, entries expire on read.
pub(crate) struct MetadataTtlCache<T> {
  entries: std::collections::HashMap<String, (std::time::Instant, T)>,
}

const METADATA_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(300);
const METADATA_CACHE_CAP: usize = 32;
/// Albums per request on an artist page; the pages after the first load in parallel.
const ARTIST_ALBUM_PAGE: u32 = 50;
/// Album pages in flight at once after the first.
const ARTIST_ALBUM_PAGES_PARALLEL: usize = 4;

impl<T> Default for MetadataTtlCache<T> {
  fn default() -> Self {
    Self {
      entries: std::collections::HashMap::new(),
    }
  }
}

impl<T: Clone> MetadataTtlCache<T> {
  pub(crate) fn get(&mut self, key: &str) -> Option<T> {
    match self.entries.get(key) {
      Some((stored_at, value)) if stored_at.elapsed() < METADATA_CACHE_TTL => Some(value.clone()),
      Some(_) => {
        self.entries.remove(key);
        None
      }
      None => None,
    }
  }

  pub(crate) fn put(&mut self, key: String, value: T) {
    if self.entries.len() >= METADATA_CACHE_CAP && !self.entries.contains_key(&key) {
      if let Some(oldest) = self
        .entries
        .iter()
        .min_by_key(|(_, (stored_at, _))| *stored_at)
        .map(|(k, _)| k.clone())
      {
        self.entries.remove(&oldest);
      }
    }
    self.entries.insert(key, (std::time::Instant::now(), value));
  }
}

/// The raw responses `get_artist` assembles, cached as one unit.
#[derive(Clone)]
pub(super) struct CachedArtistData {
  image_url: Option<String>,
  top_tracks: Vec<FullTrack>,
  related_artists: Vec<FullArtist>,
  album_items: Vec<SimplifiedAlbum>,
}

#[derive(Deserialize)]
struct ArtistTopTracksResponse {
  tracks: Vec<FullTrack>,
}

#[derive(Deserialize)]
struct RelatedArtistsResponse {
  artists: Vec<FullArtist>,
}

#[derive(Deserialize)]
struct FollowedArtistsResponse {
  artists: CursorBasedPage<FullArtist>,
}

fn country_code(country: Country) -> String {
  let code: &'static str = country.into();
  code.to_string()
}

pub(super) fn next_page_offset<T: DeserializeOwned>(
  page: &Page<T>,
  requested_offset: u32,
) -> Option<u32> {
  page.next.as_ref()?;
  let next = page.offset.checked_add(page.limit)?;
  (page.offset == requested_offset && next > requested_offset).then_some(next)
}

async fn fetch_show_episode_page(
  network: &Network,
  show_id: &ShowId<'_>,
  mut offset: Option<u32>,
) -> anyhow::Result<Page<SimplifiedEpisode>> {
  let path = format!("shows/{}/episodes", show_id.id());
  loop {
    let mut query = vec![("limit", network.large_search_limit.to_string())];
    if let Some(offset) = offset {
      query.push(("offset", offset.to_string()));
    }
    let page: Page<SimplifiedEpisode> = network.spotify_get_typed(&path, &query).await?;
    if !page.items.is_empty() || page.next.is_none() {
      return Ok(page);
    }
    // The browser waits for more rows before requesting again. Cross empty
    // windows in this request and keep the returned page's raw offset.
    let next = next_page_offset(&page, offset.unwrap_or(0))
      .ok_or_else(|| anyhow!("Spotify returned a non-advancing episode page"))?;
    offset = Some(next);
  }
}

/// Fetch an album's tracklist from `offset` onward, following pagination until
/// the API reports no further page. Spotify caps each response at 50 tracks,
/// so albums longer than that need this loop to come back complete.
pub(super) async fn fetch_album_tracks_from(
  network: &Network,
  album_id: &str,
  mut offset: u32,
) -> anyhow::Result<Vec<SimplifiedTrack>> {
  let path = format!("albums/{}/tracks", album_id);
  let limit = 50u32;
  let mut items = Vec::new();
  loop {
    let page = network
      .spotify_get_typed::<Page<SimplifiedTrack>>(
        &path,
        &[("limit", limit.to_string()), ("offset", offset.to_string())],
      )
      .await?;
    let has_next = page.next.is_some();
    items.extend(page.items);
    if !has_next {
      break;
    }
    offset += limit;
  }
  Ok(items)
}

pub trait MetadataNetwork {
  async fn get_artist(
    &mut self,
    artist_id: ArtistId<'static>,
    input_artist_name: String,
    country: Option<Country>,
  );
  async fn get_album_tracks(&mut self, album: Box<SimplifiedAlbum>);
  async fn get_album(&mut self, album_id: AlbumId<'static>);
  async fn get_show_episodes(&mut self, show: Box<ShowInfo>);
  async fn get_show(&mut self, show_id: ShowId<'static>);
  async fn get_current_show_episodes(&mut self, show_id: ShowId<'static>, offset: Option<u32>);
  async fn get_followed_artists(&mut self, after: Option<ArtistId<'static>>);
  async fn user_unfollow_artists(&mut self, artist_ids: Vec<ArtistId<'static>>);
  async fn user_follow_artists(&mut self, artist_ids: Vec<ArtistId<'static>>);
  async fn user_artist_check_follow(&mut self, artist_ids: Vec<ArtistId<'static>>);
  #[allow(dead_code)]
  async fn get_album_for_track(&mut self, track_id: TrackId<'static>);
}

/// An artist page from Spotify, and whether its portrait came back (only then is it cached).
async fn fetch_artist_data(
  artist_id: &str,
  country: Option<Country>,
) -> anyhow::Result<(CachedArtistData, bool)> {
  let artist_path = format!("artists/{artist_id}");
  let top_tracks_path = format!("{}/top-tracks", artist_path);
  let related_artists_path = format!("{}/related-artists", artist_path);
  let albums_path = format!("{}/albums", artist_path);
  let mut top_tracks_query = Vec::new();
  if let Some(country) = country {
    top_tracks_query.push(("market", country_code(country)));
  }
  let albums_query = |offset: u32| {
    let mut query = vec![
      ("limit", ARTIST_ALBUM_PAGE.to_string()),
      ("offset", offset.to_string()),
    ];
    if let Some(country) = country {
      query.push(("market", country_code(country)));
    }
    query
  };
  let first_albums_query = albums_query(0);

  // A refused or missing half leaves its list empty and keeps the other.
  let (artist_res, top_tracks_res, related_artists_res, first_albums_res) = tokio::join!(
    spotify_get_typed_for::<FullArtist>(&artist_path, &[]),
    spotify_get_typed_for::<ArtistTopTracksResponse>(&top_tracks_path, &top_tracks_query),
    spotify_get_typed_for::<RelatedArtistsResponse>(&related_artists_path, &[]),
    spotify_get_typed_for::<Page<SimplifiedAlbum>>(&albums_path, &first_albums_query)
  );
  let portrait_fetched = artist_res.is_ok();
  let image_url = artist_res
    .ok()
    .and_then(|artist| ArtistInfo::from(&artist).image_url);
  let top_tracks = match top_tracks_res {
    Ok(res) => res.tracks,
    Err(e) if is_not_found_error(&e) || is_forbidden_error(&e) => Vec::new(),
    Err(e) => return Err(e),
  };
  let related_artists = match related_artists_res {
    Ok(res) => res.artists,
    Err(e) if is_not_found_error(&e) || is_forbidden_error(&e) => Vec::new(),
    Err(e) => return Err(e),
  };

  let first_albums = first_albums_res?;
  // The first page gives the total, so the rest load at the same time.
  let rest_queries: Vec<_> = if first_albums.next.is_some() {
    (ARTIST_ALBUM_PAGE..first_albums.total)
      .step_by(ARTIST_ALBUM_PAGE as usize)
      .map(albums_query)
      .collect()
  } else {
    Vec::new()
  };
  let mut album_items = first_albums.items;
  for group in rest_queries.chunks(ARTIST_ALBUM_PAGES_PARALLEL) {
    let pages = futures::future::try_join_all(
      group
        .iter()
        .map(|query| spotify_get_typed_for::<Page<SimplifiedAlbum>>(&albums_path, query)),
    )
    .await?;
    for page in pages {
      album_items.extend(page.items);
    }
  }

  let data = CachedArtistData {
    image_url,
    top_tracks,
    related_artists,
    album_items,
  };
  Ok((data, portrait_fetched))
}

impl MetadataNetwork for Network {
  async fn get_artist(
    &mut self,
    artist_id: ArtistId<'static>,
    input_artist_name: String,
    country: Option<Country>,
  ) {
    let artist_id_str = artist_id.id().to_string();
    let cache_key = format!("{}:{:?}", artist_id_str, country);

    let cached = self.artist_cache.get(&cache_key);
    let fetch_id = artist_id_str.clone();
    let fetch = async move {
      match cached {
        Some(data) => Ok((data, false)),
        None => fetch_artist_data(&fetch_id, country).await,
      }
    };
    // The follow button is right on the first paint, on a cache hit too.
    let artist_uri = artist_id.uri();
    let (fetched, follows) = tokio::join!(
      fetch,
      self.library_contains_uris(std::slice::from_ref(&artist_uri))
    );
    let (data, portrait_fetched) = match fetched {
      Ok(fetched) => fetched,
      Err(e) => {
        self.handle_error(e).await;
        return;
      }
    };
    // The portrait is decoration: a failed fetch only leaves it out, and is not cached.
    if portrait_fetched {
      self.artist_cache.put(cache_key, data.clone());
    }
    let CachedArtistData {
      image_url,
      top_tracks,
      related_artists,
      album_items,
    } = data;

    // Convert rspotify types to domain types before storing — conversion stays
    // inside infra/network per the multi-source boundary contract.
    let albums_rspotify_page = Page {
      items: album_items,
      href: String::new(),
      limit: 50,
      next: None,
      offset: 0,
      previous: None,
      total: 0,
    };
    let albums = map_page(&albums_rspotify_page, |a| AlbumInfo::from(a));
    let domain_related_artists: Vec<ArtistInfo> =
      related_artists.iter().map(ArtistInfo::from).collect();
    let domain_top_tracks: Vec<TrackInfo> = top_tracks.iter().map(TrackInfo::from).collect();

    let mut app = self.app.lock_library(Source::Spotify).await;

    // Check if the top tracks are liked.
    let track_check = ids::track_check_ids(top_tracks.iter().map(|t| t.id.as_ref()));
    if !track_check.is_empty() {
      app.dispatch(IoEvent::CurrentUserSavedTracksContains(track_check));
    }

    // Check if the artist's albums are saved.
    let album_check: Vec<String> = albums_rspotify_page
      .items
      .iter()
      .filter_map(|album| album.id.as_ref().map(|id| id.id().to_string()))
      .collect();
    if !album_check.is_empty() {
      app.dispatch(IoEvent::CurrentUserSavedAlbumsContains(album_check));
    }

    match follows.as_deref() {
      Ok([follows]) => {
        let followed = app.followed_artist_ids_set_mut();
        if *follows {
          followed.insert(artist_id_str.clone());
        } else {
          followed.remove(&artist_id_str);
        }
      }
      // A failed check keeps the last known state, as the follow check does.
      _ => log::debug!("artist follow check failed: {follows:?}"),
    }

    // Check if the related artists are followed.
    let follow_check: Vec<String> = related_artists
      .iter()
      .map(|artist| artist.id.id().to_string())
      .collect();
    if !follow_check.is_empty() {
      app.dispatch(IoEvent::UserArtistFollowCheck(follow_check));
    }

    app.artist = Some(Artist {
      artist_id: artist_id_str,
      artist_name: input_artist_name,
      image_url,
      albums,
      related_artists: domain_related_artists,
      top_tracks: domain_top_tracks,
      selected_album_index: 0,
      selected_related_artist_index: 0,
      selected_top_track_index: 0,
      artist_selected_block: if top_tracks.is_empty() {
        ArtistBlock::Albums
      } else {
        ArtistBlock::TopTracks
      },
      artist_hovered_block: if top_tracks.is_empty() {
        ArtistBlock::Albums
      } else {
        ArtistBlock::TopTracks
      },
    });
    app.bump_display(crate::core::app::DisplayDomain::Artist);
    app.push_navigation_stack(RouteId::Artist, ActiveBlock::ArtistBlock);
  }

  async fn get_album_tracks(&mut self, album: Box<SimplifiedAlbum>) {
    let album_id = album.id.clone();
    if let Some(id) = album_id {
      let fetched = match self.album_tracks_cache.get(id.id()) {
        Some(tracks) => Ok(tracks),
        None => match fetch_album_tracks_from(self, id.id(), 0).await {
          Ok(tracks) => {
            self
              .album_tracks_cache
              .put(id.id().to_string(), tracks.clone());
            Ok(tracks)
          }
          Err(e) => Err(e),
        },
      };
      match fetched {
        Ok(track_items) => {
          let album_info = crate::core::plugin_api::AlbumInfo::from(album.as_ref());
          // Check if these tracks are liked (before `track_items` is consumed).
          let track_check = ids::track_check_ids(track_items.iter().map(|t| t.id.as_ref()));
          let total = track_items.len() as u32;
          let tracks = Page {
            items: track_items,
            href: String::new(),
            limit: total,
            next: None,
            offset: 0,
            previous: None,
            total,
          };
          let mut tracks_domain =
            map_page(&tracks, |t| crate::core::plugin_api::TrackInfo::from(t));
          // The album-tracks endpoint omits each track's album, so the
          // release-year column reads the date of the album opened here.
          for track in &mut tracks_domain.items {
            if track.release_date.is_none() {
              track.release_date = album_info.release_date.clone();
            }
          }
          let mut app = self.app.lock_library(Source::Spotify).await;
          if !track_check.is_empty() {
            app.dispatch(IoEvent::CurrentUserSavedTracksContains(track_check));
          }
          app.dispatch(IoEvent::CurrentUserSavedAlbumsContains(vec![id
            .id()
            .to_string()]));
          app.selected_album_simplified = Some(crate::core::app::SelectedAlbum {
            album: album_info,
            tracks: tracks_domain,
            selected_index: 0,
          });
          app.album_table_context = crate::core::app::AlbumTableContext::Simplified;
          app.bump_display(crate::core::app::DisplayDomain::Album);
          app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
        }
        Err(e) => self.handle_error(anyhow!(e)).await,
      }
    }
  }

  async fn get_album(&mut self, album_id: AlbumId<'static>) {
    let fetched = if let Some(album) = self.album_cache.get(album_id.id()) {
      Ok(album)
    } else {
      self
        .spotify_get_typed::<FullAlbum>(&format!("albums/{}", album_id.id()), &[])
        .await
    };
    match fetched {
      Ok(mut album) => {
        // A full album embeds only the first page of its tracklist (50 tracks
        // max); fetch the rest so longer albums render completely.
        if album.tracks.next.is_some() {
          let offset = album.tracks.items.len() as u32;
          match fetch_album_tracks_from(self, album_id.id(), offset).await {
            Ok(rest) => {
              album.tracks.items.extend(rest);
              // Mark the tracklist complete so a cache hit doesn't re-page.
              album.tracks.next = None;
            }
            Err(e) => {
              self.handle_error(anyhow!(e)).await;
              return;
            }
          }
        }
        self
          .album_cache
          .put(album_id.id().to_string(), album.clone());
        let album_info = crate::core::plugin_api::AlbumInfo::from(&album);
        let mut app = self.app.lock_library(Source::Spotify).await;
        // Check if these tracks are liked.
        let track_check = ids::track_check_ids(album.tracks.items.iter().map(|t| t.id.as_ref()));
        if !track_check.is_empty() {
          app.dispatch(IoEvent::CurrentUserSavedTracksContains(track_check));
        }
        app.dispatch(IoEvent::CurrentUserSavedAlbumsContains(vec![album_id
          .id()
          .to_string()]));
        app.selected_album_full = Some(crate::core::app::SelectedFullAlbum {
          album: album_info,
          selected_index: 0,
        });
        app.album_table_context = crate::core::app::AlbumTableContext::Full;
        app.bump_display(crate::core::app::DisplayDomain::Album);
        app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
      }
      Err(e) => self.handle_error(anyhow!(e)).await,
    }
  }

  async fn get_show_episodes(&mut self, show: Box<ShowInfo>) {
    let Some(show_id) = show.id.as_deref().and_then(|id| ShowId::from_id(id).ok()) else {
      return;
    };
    match fetch_show_episode_page(self, &show_id, Some(0)).await {
      Ok(episodes) => {
        let domain_page = map_page(&episodes, |e| EpisodeInfo::from(e));
        let mut app = self.app.lock_library(Source::Spotify).await;
        app.dispatch(IoEvent::CurrentUserSavedShowsContains(vec![show_id
          .id()
          .to_string()]));
        let has_episodes = !domain_page.items.is_empty();
        app.store_show_episodes_page(domain_page, true);
        app.selected_show_simplified = Some(SelectedShow { show: *show });
        app.episode_table_context = EpisodeTableContext::Simplified;
        if has_episodes && app.library_is_shown() {
          app.push_navigation_stack(RouteId::PodcastEpisodes, ActiveBlock::EpisodeTable);
        }
      }
      Err(e) => {
        self.handle_error(anyhow!(e)).await;
      }
    }
  }

  async fn get_show(&mut self, show_id: ShowId<'static>) {
    let path = format!("shows/{}", show_id.id());
    match self
      .spotify_get_typed::<rspotify::model::show::FullShow>(&path, &[])
      .await
    {
      Ok(show) => {
        let selected_show = SelectedFullShow {
          show: ShowInfo::from(&show),
        };

        let mut app = self.app.lock_library(Source::Spotify).await;

        app.selected_show_full = Some(selected_show);

        app.episode_table_context = EpisodeTableContext::Full;
        // The episodes in the cache belong to the show opened before this one.
        let id = show_id.id().to_string();
        app.clear_show_episodes();
        app.dispatch(IoEvent::GetCurrentShowEpisodes(id.clone(), None));
        app.dispatch(IoEvent::CurrentUserSavedShowsContains(vec![id]));
        if app.library_is_shown() {
          app.push_navigation_stack(RouteId::PodcastEpisodes, ActiveBlock::EpisodeTable);
        }
      }
      Err(e) => {
        self.handle_error(anyhow!(e)).await;
      }
    }
  }

  async fn get_current_show_episodes(&mut self, show_id: ShowId<'static>, offset: Option<u32>) {
    match fetch_show_episode_page(self, &show_id, offset).await {
      Ok(episodes) => {
        let first = offset.unwrap_or(0) == 0;
        let domain_page = map_page(&episodes, |e| EpisodeInfo::from(e));
        let mut app = self.app.lock_library(Source::Spotify).await;
        // Another show may have opened while this page was in flight.
        if app.selected_show_id() == Some(show_id.id()) {
          app.store_show_episodes_page(domain_page, first);
        }
      }
      Err(e) => {
        self.handle_error(anyhow!(e)).await;
      }
    }
  }

  async fn get_followed_artists(&mut self, after: Option<ArtistId<'static>>) {
    let generation = {
      let app = self.app.lock_library(Source::Spotify).await;
      app.saved_artists_prefetch_generation()
    };

    let limit = self.large_search_limit;
    let mut query = vec![("type", "artist".to_string()), ("limit", limit.to_string())];
    if let Some(after) = after.as_ref() {
      query.push(("after", after.id().to_string()));
    }

    match self
      .spotify_get_typed::<FollowedArtistsResponse>("me/following", &query)
      .await
    {
      Ok(res) => {
        let mut app = self.app.lock_library(Source::Spotify).await;
        let page =
          crate::infra::network::mapping::map_cursor_page(&res.artists, |a| ArtistInfo::from(a));
        app.store_saved_artists_page(generation, after.as_ref().map(|after| after.id()), page);
      }
      Err(e) => {
        let mut app = self.app.lock_library(Source::Spotify).await;
        if app.saved_artists_prefetch_generation() == generation {
          app.clear_saved_artists_in_flight();
        }
        drop(app);
        self.handle_error(anyhow!(e)).await;
      }
    }
  }
  async fn user_unfollow_artists(&mut self, artist_ids: Vec<ArtistId<'static>>) {
    let uris: Vec<String> = artist_ids.iter().map(|id| id.uri()).collect();
    if let Err(e) = self.library_remove_uris(&uris).await {
      self.handle_error(e).await;
      return;
    }
    let mut app = self.app.lock_library(Source::Spotify).await;
    let followed = app.followed_artist_ids_set_mut();
    for id in &artist_ids {
      followed.remove(id.id());
    }
    app.dispatch(IoEvent::GetFollowedArtists(None));
  }

  async fn user_follow_artists(&mut self, artist_ids: Vec<ArtistId<'static>>) {
    let uris: Vec<String> = artist_ids.iter().map(|id| id.uri()).collect();
    if let Err(e) = self.library_save_uris(&uris).await {
      self.handle_error(e).await;
      return;
    }
    let mut app = self.app.lock_library(Source::Spotify).await;
    let followed = app.followed_artist_ids_set_mut();
    for id in &artist_ids {
      followed.insert(id.id().to_string());
    }
    app.dispatch(IoEvent::GetFollowedArtists(None));
  }

  async fn user_artist_check_follow(&mut self, artist_ids: Vec<ArtistId<'static>>) {
    let uris: Vec<String> = artist_ids.iter().map(|id| id.uri()).collect();
    match self.library_contains_uris(&uris).await {
      Ok(is_following) => {
        let mut app = self.app.lock_library(Source::Spotify).await;
        let followed = app.followed_artist_ids_set_mut();
        for (id, is_following) in artist_ids.iter().zip(is_following) {
          if is_following {
            followed.insert(id.id().to_string());
          } else {
            followed.remove(id.id());
          }
        }
      }
      // Bookkeeping for the follow marker: a failed check must not take over
      // the screen.
      Err(e) => log::debug!("artist follow check failed: {e}"),
    }
  }

  async fn get_album_for_track(&mut self, track_id: TrackId<'static>) {
    match self
      .spotify_get_typed::<FullTrack>(&format!("tracks/{}", track_id.id()), &[])
      .await
    {
      Ok(track) => {
        // FullTrack.album is SimplifiedAlbum (not Option) in rspotify 0.14
        let album = track.album;
        self.get_album_tracks(Box::new(album)).await;
      }
      Err(e) => self.handle_error(anyhow!(e)).await,
    }
  }
}

/// Fetches the audio analysis of `track_id` off the pump. Never the error screen:
/// the pitch view shows its own empty state.
pub(super) async fn fetch_audio_analysis(app: Arc<Mutex<App>>, track_id: String) {
  if !app.lock().await.audio_analysis_pending(&track_id) {
    return;
  }
  let path = format!("audio-analysis/{track_id}");
  let fetch = match spotify_api_request_json_for(Method::GET, &path, &[], None).await {
    Ok(value) => match mapping::track_analysis(value) {
      Ok(analysis) => AnalysisFetch::Found(analysis),
      Err(e) => {
        log::warn!("unreadable audio analysis for {track_id}: {e:#}");
        AnalysisFetch::Missing
      }
    },
    Err(e) if is_not_found_error(&e) => AnalysisFetch::Missing,
    Err(_) => AnalysisFetch::Failed,
  };
  app.lock().await.set_audio_analysis(&track_id, fetch);
}

#[cfg(test)]
pub(crate) mod tests {
  use super::*;
  use crate::core::app::{App, RouteId};
  use crate::core::user_config::UserConfig;
  use rspotify::model::idtypes::ArtistId;
  use std::sync::Arc;
  use std::time::Duration;
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;
  use tokio::sync::Mutex;

  /// A login whose Spotify calls go to `base_url` while the guard lives.
  pub(crate) fn fake_spotify_login(
    base_url: String,
  ) -> (
    crate::core::auth::SpotifyLogin,
    crate::infra::network::requests::fake::FakeSpotify,
  ) {
    (
      crate::core::auth::SpotifyLogin::new(),
      crate::infra::network::requests::fake::use_fake_spotify(base_url),
    )
  }
  pub(crate) async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
    let mut buf = vec![0; 4096];
    let n = stream.read(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf[..n]).to_string()
  }

  #[cfg(feature = "spotify-session")]
  #[tokio::test]
  async fn simplified_podcast_opens_on_an_empty_first_window_with_continuation() {
    use crate::infra::spotify::paging_tests::{
      app_with_network, with_filtered_pages, EPISODE_NAME, PAGE_SIZE, SHOW_ID,
    };

    let (app, mut network, _rx) = app_with_network();
    let show = ShowInfo {
      id: Some(SHOW_ID.to_string()),
      ..Default::default()
    };
    with_filtered_pages(network.handle_network_event(IoEvent::GetShowEpisodes(Box::new(show))))
      .await;

    let app = app.lock_library(Source::Spotify).await;
    let page = app.library().show_episodes.get_results(None).unwrap();
    assert_eq!(app.get_current_route().id, RouteId::PodcastEpisodes);
    assert_eq!(page.offset, 2 * PAGE_SIZE);
    assert_eq!(page.items[0].name, EPISODE_NAME);
    assert!(!page.has_next());
  }

  #[cfg(feature = "spotify-session")]
  #[tokio::test]
  async fn a_late_spotify_show_opens_no_screen_over_youtube_music() {
    use crate::infra::spotify::paging_tests::{app_with_network, with_filtered_pages, SHOW_ID};

    let (app, mut network, _rx) = app_with_network();
    let dir = tempfile::tempdir().unwrap();
    {
      let mut app = app.lock().await;
      app.state_path = Some(dir.path().join("state.yml"));
      app.set_active_source(Source::YouTubeMusic);
    }
    let show = ShowInfo {
      id: Some(SHOW_ID.to_string()),
      ..Default::default()
    };
    with_filtered_pages(network.handle_network_event(IoEvent::GetShowEpisodes(Box::new(show))))
      .await;

    let mut app = app.lock().await;
    assert_eq!(app.get_current_route().id, RouteId::Home);
    assert!(app.selected_show_id().is_none());
    app.with_library(Source::Spotify, |app| {
      assert_eq!(app.selected_show_id(), Some(SHOW_ID));
    });
  }

  #[cfg(feature = "spotify-session")]
  #[tokio::test]
  async fn podcast_episodes_cross_an_empty_middle_window_and_stop_at_the_last() {
    use crate::core::action::{Action, ListTarget};
    use crate::infra::spotify::paging_tests::{
      app_with_network, with_filtered_pages, EPISODE_NAME, FIRST_EPISODE_NAME, PAGE_SIZE,
      SHOW_WITH_FIRST_EPISODE_ID,
    };

    let (app, mut network, rx) = app_with_network();
    let show_id = SHOW_WITH_FIRST_EPISODE_ID;
    {
      let mut app = app.lock_library(Source::Spotify).await;
      app.selected_show_full = Some(SelectedFullShow {
        show: ShowInfo {
          id: Some(show_id.to_string()),
          ..Default::default()
        },
      });
      app.episode_table_context = EpisodeTableContext::Full;
    }

    with_filtered_pages(async {
      network
        .handle_network_event(IoEvent::GetCurrentShowEpisodes(show_id.to_string(), None))
        .await;
      let next = {
        let mut app = app.lock_library(Source::Spotify).await;
        let page = app.library().show_episodes.get_results(None).unwrap();
        assert_eq!(page.items[0].name, FIRST_EPISODE_NAME);
        assert!(page.has_next());
        app.apply(Action::LoadMore(ListTarget::ShowEpisodes));
        rx.try_recv().expect("request for the next episode window")
      };
      assert!(
        matches!(&next, IoEvent::GetCurrentShowEpisodes(id, Some(PAGE_SIZE)) if id == show_id)
      );
      network.handle_network_event(next).await;

      let mut app = app.lock_library(Source::Spotify).await;
      let page = app.library().show_episodes.get_results(None).unwrap();
      assert_eq!(
        page.offset,
        2 * PAGE_SIZE,
        "one request must cross the empty window"
      );
      assert_eq!(page.items[0].name, EPISODE_NAME);
      assert!(!page.has_next());
      app.apply(Action::LoadMore(ListTarget::ShowEpisodes));
      assert!(rx.try_recv().is_err(), "the last page needs no fetch");
      app.get_episode_table_previous();
      assert_eq!(
        app
          .library()
          .show_episodes
          .get_results(None)
          .unwrap()
          .offset,
        0
      );
    })
    .await;
  }

  #[cfg(feature = "spotify-session")]
  #[tokio::test]
  async fn album_tracks_continue_past_empty_catalogue_windows() {
    use crate::infra::spotify::paging_tests::{
      app_with_network, with_filtered_pages, ALBUM_ID, TRACK_NAME,
    };

    let (_app, network, _rx) = app_with_network();
    let tracks = with_filtered_pages(fetch_album_tracks_from(&network, ALBUM_ID, 0))
      .await
      .unwrap();
    assert_eq!(
      tracks
        .iter()
        .map(|track| track.name.as_str())
        .collect::<Vec<_>>(),
      [TRACK_NAME]
    );
  }

  #[cfg(feature = "spotify-session")]
  #[tokio::test]
  async fn artist_albums_continue_past_empty_catalogue_windows() {
    use crate::infra::spotify::paging_tests::{with_filtered_pages, ALBUM_NAME, ARTIST_ID};

    let (artist, _) = with_filtered_pages(fetch_artist_data(ARTIST_ID, None))
      .await
      .unwrap();
    assert_eq!(
      artist
        .album_items
        .iter()
        .map(|album| album.name.as_str())
        .collect::<Vec<_>>(),
      [ALBUM_NAME]
    );
  }

  const ARTIST_JSON: &str = r#"{"external_urls":{},"followers":{"href":null,"total":0},"genres":[],"href":"","id":"artist","images":[{"url":"https://i.scdn.co/image/portrait","width":640,"height":640}],"name":"Test Artist","popularity":0}"#;

  async fn get_artist_recovers_from_related_artists(
    related_status: &'static str,
    related_status_code: u16,
  ) {
    // Generous: every HTTP test shares the API pacing limiter.
    tokio::time::timeout(Duration::from_secs(30), async {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let local_addr = listener.local_addr().unwrap();
      let base_url = format!("http://{local_addr}/v1/");

      let server = tokio::spawn(async move {
        for _ in 0..5 {
          let (mut stream, _) = listener.accept().await.unwrap();
          let request = read_http_request(&mut stream).await;

          let (status, body) = if request.contains("/me/library/contains") {
            ("200 OK", "[false]".to_string())
          } else if request.contains("/top-tracks") {
            ("200 OK", r#"{"tracks":[]}"#.to_string())
          } else if request.contains("/related-artists") {
            (
              related_status,
              format!(
                r#"{{"error":{{"status":{related_status_code},"message":"mock error"}}}}"#
              ),
            )
          } else if request.contains("/albums") {
            (
              "200 OK",
              r#"{"items":[],"total":0,"limit":50,"offset":0,"href":"","next":null,"previous":null}"#
                .to_string(),
            )
          } else if request.lines().next().unwrap_or_default().contains("/artists/artist ") {
            ("200 OK", ARTIST_JSON.to_string())
          } else {
            panic!("unexpected request: {request}");
          };

          let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
          );
          stream.write_all(response.as_bytes()).await.unwrap();
        }
      });

      let (tx, _rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      )));

      let (spotify, _fake) = fake_spotify_login(base_url);

      let mut network = Network::new(Some(spotify), &app);

      let artist_id = ArtistId::from_id("artist").unwrap();
      let before = app.lock_library(Source::Spotify).await
        .display_revisions()
        .get(crate::core::app::DisplayDomain::Artist);

      network
        .get_artist(artist_id, "Test Artist".to_string(), None)
        .await;

      server.await.unwrap();

      let app_guard = app.lock_library(Source::Spotify).await;

      let artist = app_guard
        .artist
        .as_ref()
        .expect("app.artist should be populated for a recoverable related-artists error");
      assert_eq!(artist.artist_name, "Test Artist");
      assert_eq!(
        artist.image_url.as_deref(),
        Some("https://i.scdn.co/image/portrait")
      );
      assert!(
        app_guard
          .display_revisions()
          .get(crate::core::app::DisplayDomain::Artist)
          > before
      );
      assert!(
        artist.related_artists.is_empty(),
        "related_artists should be empty when error is recovered"
      );

      assert_eq!(app_guard.get_current_route().id, RouteId::Artist);
      assert_ne!(app_guard.get_current_route().id, RouteId::Error);
    })
      .await
      .expect("test timed out");
  }

  #[tokio::test]
  async fn get_artist_recovers_from_related_artists_404() {
    get_artist_recovers_from_related_artists("404 Not Found", 404).await;
  }

  #[tokio::test]
  async fn get_artist_recovers_from_related_artists_403() {
    get_artist_recovers_from_related_artists("403 Forbidden", 403).await;
  }

  fn album_json(n: u32) -> String {
    format!(
      r#"{{"album_type":"album","artists":[],"external_urls":{{}},"href":null,"id":"album{n}","images":[],"name":"Album {n}"}}"#
    )
  }

  #[tokio::test]
  async fn get_artist_loads_album_pages_in_parallel_and_keeps_every_album_in_order() {
    tokio::time::timeout(Duration::from_secs(10), async {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());

      let server = tokio::spawn(async move {
        let mut held = Vec::new();
        for _ in 0..7 {
          let (mut stream, _) = listener.accept().await.unwrap();
          let request = read_http_request(&mut stream).await;
          let request_line = request.lines().next().unwrap_or_default().to_string();

          let (status, body) = if request_line.contains("/me/library/contains") {
            ("200 OK", "[true]".to_string())
          } else if request_line.contains("/top-tracks") {
            ("200 OK", r#"{"tracks":[]}"#.to_string())
          } else if request_line.contains("/related-artists") {
            ("200 OK", r#"{"artists":[]}"#.to_string())
          } else if request_line.contains("/albums") {
            let query = request_line
              .split_whitespace()
              .nth(1)
              .and_then(|path| path.split_once('?'))
              .map_or("", |(_, query)| query);
            let param = |key: &str| {
              query
                .split('&')
                .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
            };
            match (param("limit"), param("offset")) {
              (Some("50"), Some("0")) => {
                let items: Vec<String> = (0..50).map(album_json).collect();
                (
                  "200 OK",
                  format!(
                    r#"{{"items":[{}],"total":120,"limit":50,"offset":0,"href":"","next":"more","previous":null}}"#,
                    items.join(",")
                  ),
                )
              }
              (Some("50"), Some(offset @ ("50" | "100"))) => {
                let start: u32 = offset.parse().unwrap();
                let end = (start + 50).min(120);
                let next = if end < 120 { r#""more""# } else { "null" };
                let items: Vec<String> = (start..end).map(album_json).collect();
                (
                  "200 OK",
                  format!(
                    r#"{{"items":[{}],"total":120,"limit":50,"offset":{start},"href":"","next":{next},"previous":null}}"#,
                    items.join(",")
                  ),
                )
              }
              _ => (
                "400 Bad Request",
                r#"{"error":{"status":400,"message":"Invalid limit"}}"#.to_string(),
              ),
            }
          } else if request_line.contains("/artists/artist ") {
            ("200 OK", ARTIST_JSON.to_string())
          } else {
            panic!("unexpected request: {request}");
          };

          let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
          );
          // Both later pages must be in flight before either is answered.
          if request_line.contains("offset=50") || request_line.contains("offset=100") {
            held.push((stream, response));
            if held.len() == 2 {
              for (mut stream, response) in held.drain(..) {
                stream.write_all(response.as_bytes()).await.unwrap();
              }
            }
          } else {
            stream.write_all(response.as_bytes()).await.unwrap();
          }
        }
      });

      let (tx, _rx) = std::sync::mpsc::channel();
      let app = Arc::new(Mutex::new(App::new(
        tx,
        UserConfig::new(),
        Some(std::time::SystemTime::now()),
      )));

      let (spotify, _fake) = fake_spotify_login(base_url);
      let mut network = Network::new(Some(spotify), &app);

      network
        .get_artist(ArtistId::from_id("artist").unwrap(), "Test Artist".to_string(), None)
        .await;

      server.await.unwrap();

      let app_guard = app.lock_library(Source::Spotify).await;
      assert_eq!(app_guard.get_current_route().id, RouteId::Artist);
      let artist = app_guard
        .artist
        .as_ref()
        .expect("the artist page must open");
      let names: Vec<&str> = artist.albums.items.iter().map(|album| album.name.as_str()).collect();
      let expected: Vec<String> = (0..120).map(|n| format!("Album {n}")).collect();
      assert_eq!(names, expected);
      assert!(
        app_guard.followed_artist_ids_set().contains("artist"),
        "the follow state must be known when the page opens"
      );
    })
    .await
    .expect("test timed out");
  }

  /// Fetches the analysis of `track1` from a server that answers once with `status` and `body`.
  async fn audio_analysis_from(status: &'static str, body: &'static str) -> App {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
      let (mut stream, _) = listener.accept().await.unwrap();
      let request = read_http_request(&mut stream).await;
      assert!(request.contains("/audio-analysis/track1"), "{request}");
      let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
      );
      stream.write_all(response.as_bytes()).await.unwrap();
    });
    let (tx, _rx) = std::sync::mpsc::channel();
    let app = Arc::new(Mutex::new(App::new(
      tx,
      UserConfig::new(),
      Some(std::time::SystemTime::now()),
    )));
    app
      .lock_library(Source::Spotify)
      .await
      .want_audio_analysis(Some("track1"));
    let (_spotify, _fake) = fake_spotify_login(base_url);

    fetch_audio_analysis(Arc::clone(&app), "track1".to_string()).await;

    server.await.unwrap();
    Arc::try_unwrap(app).ok().unwrap().into_inner()
  }

  #[tokio::test]
  async fn an_audio_analysis_reply_lands_for_the_wanted_track() {
    let app = tokio::time::timeout(
      Duration::from_secs(30),
      audio_analysis_from("200 OK", r#"{"sections":[],"segments":[{"start":0.5}]}"#),
    )
    .await
    .expect("test timed out");

    match app.audio_analysis() {
      crate::core::app::AnalysisState::Ready(id, analysis) => {
        assert_eq!(id, "track1");
        assert_eq!(analysis.segments[0].start_ms, 500);
      }
      other => panic!("expected the analysis, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn a_missing_audio_analysis_marks_the_track_without_opening_the_error_screen() {
    let app = tokio::time::timeout(
      Duration::from_secs(30),
      audio_analysis_from(
        "404 Not Found",
        r#"{"error":{"status":404,"message":"not found"}}"#,
      ),
    )
    .await
    .expect("test timed out");

    assert_eq!(
      *app.audio_analysis(),
      crate::core::app::AnalysisState::Unavailable("track1".into())
    );
    assert!(app.api_error().is_empty());
    assert_ne!(app.get_current_route().id, RouteId::Error);
  }

  #[tokio::test]
  async fn a_failed_audio_analysis_fetch_is_not_read_as_a_missing_analysis() {
    let app = tokio::time::timeout(
      Duration::from_secs(30),
      audio_analysis_from(
        "503 Service Unavailable",
        r#"{"error":{"status":503,"message":"down"}}"#,
      ),
    )
    .await
    .expect("test timed out");

    assert!(matches!(
      app.audio_analysis(),
      crate::core::app::AnalysisState::Failed(id, _) if id == "track1"
    ));
    assert!(app.api_error().is_empty());
  }
}
