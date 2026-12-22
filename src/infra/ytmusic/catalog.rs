//! The catalog: search, albums, artists, the home page and the browse pages. It works with no sign-in.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex as SyncMutex, MutexGuard};

use anyhow::{Context, Result};
use ytmusic::model::{Album, Item, Playlist, Shelf, Track, TrackKind};
use ytmusic::{ArtistPage, ArtistSection, PlaylistId, SearchFilter, YtMusic};

use super::map;
use super::service::{note_likes, Request};
use crate::core::app::{
  ActiveBlock, AlbumTableContext, App, Artist, ArtistBlock, BrowseCategory, BrowseItem, BrowsePage,
  BrowseShelf, DiscoverShelf, DisplayDomain, PluginDataKind, RouteId, SearchResult,
  SelectedFullAlbum,
};
use crate::core::pagination::Paged;
use crate::core::playlist_sync::normalize_text;
use crate::core::plugin_api::{AlbumInfo, ArtistInfo, ArtistRef, PlaylistInfo, ShowInfo};
use crate::core::source::Source;
use crate::infra::network::metadata::MetadataTtlCache;
use crate::infra::network::search::SPOTIFY_SEARCH_LIMIT;

/// The home page goes on for a long time. Each page holds a few shelves.
const HOME_PAGES: usize = 6;
const BROWSE_PAGES: usize = 3;
const TOP_SONGS: usize = 20;
const CHARTS: &str = "FEmusic_charts";

/// Numbers the requests of one kind. Only the last one can write its answer.
#[derive(Default)]
pub(super) struct Latest(AtomicU64);

impl Latest {
  pub(super) fn start(&self) -> u64 {
    self.0.fetch_add(1, Ordering::SeqCst) + 1
  }

  fn is(&self, number: u64) -> bool {
    self.0.load(Ordering::SeqCst) == number
  }
}

/// What the catalog keeps between two requests.
#[derive(Default)]
pub struct Catalog {
  pub(super) searches: Latest,
  pub(super) playlist_searches: Latest,
  albums: SyncMutex<MetadataTtlCache<AlbumInfo>>,
  artists: SyncMutex<MetadataTtlCache<Artist>>,
}

impl Catalog {
  /// Another account has other saved and followed marks, which a cached page does not bring.
  pub fn forget_pages(&self) {
    *lock(&self.albums) = MetadataTtlCache::default();
    *lock(&self.artists) = MetadataTtlCache::default();
  }
}

fn lock<T>(cache: &SyncMutex<T>) -> MutexGuard<'_, T> {
  cache
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One open of the page of `item`. Before it lands, the user can open another one or leave the screen.
pub(super) struct Open<'a> {
  item: &'a str,
  source: Source,
  route: RouteId,
  depth: usize,
}

impl<'a> Open<'a> {
  pub(super) async fn start(request: &Request, item: &'a str) -> Self {
    let app = request.app.lock().await;
    Self {
      item,
      source: app.active_source,
      route: app.get_current_route().id.clone(),
      depth: app.navigation_depth(),
    }
  }

  fn is_wanted(&self, app: &App) -> bool {
    app.page_is_wanted(self.item) && app.active_source == self.source
  }

  /// Show the screen of the page, if the user is still where the open began.
  /// False when the page can go nowhere: the user has another one on this screen.
  pub(super) fn show(&self, app: &mut App, route: RouteId, block: ActiveBlock) -> bool {
    if !self.is_wanted(app) {
      return false;
    }
    let now = &app.get_current_route().id;
    if app.navigation_depth() == self.depth && *now == self.route {
      app.push_navigation_stack(route, block);
      return true;
    }
    *now != route
  }

  /// Nobody waits for the error of an open that a later one replaced.
  pub(super) async fn finish(&self, request: &Request, result: Result<()>) -> Result<()> {
    match result {
      Err(e) if !self.is_wanted(&*request.app.lock().await) => {
        log::debug!("[ytmusic] an old page failed: {e:#}");
        Ok(())
      }
      result => result,
    }
  }
}

fn all<T>(items: Vec<T>) -> Paged<T> {
  let count = items.len() as u32;
  Paged {
    items,
    limit: count,
    total: count,
    ..Paged::default()
  }
}

fn tracks_of<'a>(items: impl IntoIterator<Item = &'a Item>) -> Vec<Track> {
  items
    .into_iter()
    .filter_map(|item| match item {
      Item::Track(track) => Some(track.clone()),
      _ => None,
    })
    .collect()
}

/// The search results by kind, each one time.
#[derive(Default)]
struct Found {
  tracks: Vec<Track>,
  albums: Vec<AlbumInfo>,
  artists: Vec<ArtistInfo>,
  playlists: Vec<PlaylistInfo>,
  shows: Vec<ShowInfo>,
}

impl Found {
  fn add(&mut self, items: impl IntoIterator<Item = Item>) {
    fn push<T, K: PartialEq>(list: &mut Vec<T>, item: T, key: impl Fn(&T) -> K) {
      if list.iter().all(|known| key(known) != key(&item)) {
        list.push(item);
      }
    }
    for item in items {
      match item {
        Item::Podcast(show) => push(&mut self.shows, map::show(&show), |show| show.uri.clone()),
        // Episodes belong to their show's list, not the song results.
        Item::Track(track) if track.kind == TrackKind::Episode => {}
        Item::Track(track) => push(&mut self.tracks, track, |track| track.video_id.clone()),
        Item::Album(album) => push(&mut self.albums, map::album(&album), |album| {
          album.uri.clone()
        }),
        Item::Artist(artist) => push(&mut self.artists, map::artist(&artist), |artist| {
          artist.uri.clone()
        }),
        Item::Playlist(list) => push(&mut self.playlists, map::playlist(&list), |list| {
          list.uri.clone()
        }),
        _ => {}
      }
    }
  }

  fn results(&self, query: &str) -> SearchResult {
    SearchResult {
      query: Some(query.to_string()),
      tracks: Some(all(map::tracks(&self.tracks))),
      albums: Some(all(self.albums.clone())),
      artists: Some(all(self.artists.clone())),
      playlists: Some(all(self.playlists.clone())),
      videos: None,
      shows: Some(all(self.shows.clone())),
    }
  }
}

/// One search, until a later one or another browse source replaces it.
struct Search<'a> {
  request: &'a Request,
  query: &'a str,
  source_rev: u64,
  liked_epoch: u64,
}

impl Search<'_> {
  fn is_wanted(&self, app: &App) -> bool {
    app.source_revision() == self.source_rev
      && self
        .request
        .service
        .catalog
        .searches
        .is(self.request.search)
  }

  /// False when nobody waits for the results.
  async fn publish(&self, found: &Found) -> bool {
    let Some(mut app) = self.request.library().await else {
      return false;
    };
    if !self.is_wanted(&app) {
      return false;
    }
    note_likes(&mut app, &found.tracks, self.liked_epoch);
    app.set_search_results(found.results(self.query));
    super::podcasts::check_saved(&app, &found.shows);
    app.plugin_data_generations.bump(PluginDataKind::Search);
    true
  }

  async fn run(&self) -> Result<()> {
    let client = self.request.client();
    let mut found = Found::default();
    if let Some(uri) = map::uri_of(self.query) {
      if let Some(id) = map::show_id(&uri) {
        let (show, _) = super::podcasts::first_page(client, &id).await?;
        found.shows.push(show);
      } else if let Some(item) = linked_item(self.request, &uri).await? {
        // A pasted link can address a single episode outside its show.
        match item {
          Item::Track(track) => found.tracks.push(track),
          other => found.add([other]),
        }
      }
      self.publish(&found).await;
      return Ok(());
    }

    // The songs and the best matches of each kind come first. The other panes follow.
    let (overview, songs) = tokio::join!(
      client.search_all(self.query),
      client.search(self.query, SearchFilter::Songs)
    );
    let (overview, songs) = match (overview, songs) {
      (Err(e), Err(_)) => return Err(e.into()),
      (overview, songs) => (logged(overview), logged(songs)),
    };
    let overview = overview.unwrap_or_default();
    let songs = songs.unwrap_or_default().items;
    if overview
      .top
      .as_ref()
      .is_some_and(|top| is_video_of(top, &songs))
    {
      found.add(songs);
      found.add(overview.top);
    } else {
      found.add(overview.top);
      found.add(songs);
    }
    found.add(overview.shelves.into_iter().flat_map(|shelf| shelf.items));
    if !self.publish(&found).await {
      return Ok(());
    }

    let more = async |known: usize, filter| {
      if known >= SPOTIFY_SEARCH_LIMIT as usize {
        return Vec::new();
      }
      logged(client.search(self.query, filter).await)
        .unwrap_or_default()
        .items
    };
    let (albums, artists, playlists, podcasts) = tokio::join!(
      more(found.albums.len(), SearchFilter::Albums),
      more(found.artists.len(), SearchFilter::Artists),
      more(found.playlists.len(), SearchFilter::CommunityPlaylists),
      more(found.shows.len(), SearchFilter::Podcasts)
    );
    found.add(
      albums
        .into_iter()
        .chain(artists)
        .chain(playlists)
        .chain(podcasts),
    );
    self.publish(&found).await;
    Ok(())
  }
}

/// True for the music video of one of the `songs`.
fn is_video_of(item: &Item, songs: &[Item]) -> bool {
  let Item::Track(video) = item else {
    return false;
  };
  let is_same = |song: &Track| {
    let artists = song.artists.first().zip(video.artists.first());
    song.kind == TrackKind::Song
      && normalize_text(&song.title) == normalize_text(&video.title)
      && artists.is_some_and(|(left, right)| left.name == right.name)
  };
  video.kind == TrackKind::Video && tracks_of(songs).iter().any(is_same)
}

async fn linked_item(request: &Request, uri: &str) -> Result<Option<Item>> {
  let client = request.client();
  if let Some(id) = map::video_id(uri) {
    let tracks = client.tracks(std::slice::from_ref(&id)).await?;
    let item = tracks
      .into_iter()
      .find(|t| t.video_id.as_ref() == Some(&id));
    return Ok(item.map(|mut track| {
      if uri.starts_with("ytmusic:episode:") {
        track.kind = TrackKind::Episode;
      }
      Item::Track(track)
    }));
  }
  if let Some(id) = map::artist_id(uri) {
    return Ok(Some(Item::Artist(client.artist(&id).await?.artist)));
  }
  let album = match map::playlist_id(uri) {
    Some(list) if list.is_album_audio() => client.album_of_playlist(&list).await?,
    Some(list) => {
      return Ok(Some(Item::Playlist(linked_playlist(request, list).await?)));
    }
    None => map::album_id(uri).context("not a YouTube Music link")?,
  };
  Ok(Some(Item::Album(client.album(&album).await?.album)))
}

/// A mix with no page of its own has the name of the song that it starts with.
async fn linked_playlist(request: &Request, list: PlaylistId) -> Result<Playlist> {
  let client = request.client();
  let cache = request.service.playlist(&list);
  let error = match client.playlist(&list).await {
    Ok(page) => {
      cache.remember_first(page.tracks, page.playlist.track_count);
      return Ok(page.playlist);
    }
    Err(e) => e,
  };
  if !list.is_generated() {
    return Err(error.into());
  }
  let queue = client.watch(&super::radio::mix(list.clone())).await?;
  let first = queue.tracks.items.into_iter().next().ok_or(error)?;
  let mut playlist = Playlist::new(list, first.title);
  playlist.author = first.artists.into_iter().next();
  playlist.thumbnails = first.thumbnails;
  Ok(playlist)
}

/// The value of a part that the page can do without.
fn logged<T>(result: ytmusic::Result<T>) -> Option<T> {
  result
    .inspect_err(|e| log::debug!("[ytmusic] a part of the page failed: {e}"))
    .ok()
}

/// Search all kinds. A link to one item gives that item.
pub async fn search(request: &Request, query: &str, source_rev: u64) -> Result<()> {
  let search = Search {
    request,
    query,
    source_rev,
    liked_epoch: request.liked_epoch().await,
  };
  match search.run().await {
    Err(e) if search.is_wanted(&*request.app.lock().await) => Err(e),
    _ => Ok(()),
  }
}

/// The songs that the dialog for a new playlist offers.
pub async fn search_songs_for_playlist(request: &Request, query: &str) -> Result<()> {
  let searches = &request.service.catalog.playlist_searches;
  let found = request.client().search(query, SearchFilter::Songs).await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if searches.is(request.search) {
    app.set_create_playlist_results(map::tracks(&tracks_of(&found?.items)));
  }
  Ok(())
}

/// `uri` can also name the audio playlist of the album.
pub async fn open_album(request: &Request, uri: &str) -> Result<()> {
  let open = Open::start(request, uri).await;
  let result = async {
    let id = match map::playlist_id(uri) {
      Some(list) => request.client().album_of_playlist(&list).await?,
      None => map::album_id(uri).context("not a YouTube Music album")?,
    };
    show_album(request, &open, &id).await
  };
  open.finish(request, result.await).await
}

pub async fn open_album_of_track(request: &Request, uri: &str) -> Result<()> {
  let open = Open::start(request, uri).await;
  let result = async {
    let track = super::track_info(request.client(), uri).await?;
    if let Some(id) = track.album_id.as_deref().and_then(map::album_id) {
      return show_album(request, &open, &id).await;
    }
    let mut app = request.app.lock().await;
    if open.is_wanted(&app) {
      let message = app.strings().status.infra.ytmusic_no_album;
      app.set_status_message(message, 4);
    }
    Ok(())
  };
  open.finish(request, result.await).await
}

async fn show_album(request: &Request, open: &Open<'_>, id: &ytmusic::AlbumId) -> Result<()> {
  let uri = map::album_uri(id);
  let cache = &request.service.catalog.albums;
  let epoch = request.liked_epoch().await;
  let cached = lock(cache).get(&uri);
  let album = match cached {
    Some(album) => album,
    None => {
      let page = request.client().album(id).await?;
      let Some(mut app) = request.library().await else {
        return Ok(());
      };
      note_likes(&mut app, &page.tracks, epoch);
      if let Some(saved) = page.saved {
        note_mark(request, app.saved_album_ids_set_mut(), &uri, saved);
      }
      let album = album_info(&page);
      lock(cache).put(uri, album.clone());
      album
    }
  };
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if open.show(&mut app, RouteId::AlbumTracks, ActiveBlock::AlbumTracks) {
    app.selected_album_full = Some(SelectedFullAlbum {
      album,
      selected_index: 0,
    });
    app.album_table_context = AlbumTableContext::Full;
    app.bump_display(DisplayDomain::Album);
  }
  Ok(())
}

/// Take over the saved or followed mark of a page, unless the user changed it a moment ago.
fn note_mark(request: &Request, marks: &mut HashSet<String>, uri: &str, on: bool) {
  if request.service.recent_change(uri).unwrap_or(on) {
    marks.insert(uri.to_string());
  } else {
    marks.remove(uri);
  }
}

fn album_info(page: &ytmusic::AlbumPage) -> AlbumInfo {
  let mut album = map::album(&page.album);
  album.tracks = map::tracks(&page.tracks);
  for track in &mut album.tracks {
    track.release_date = album.release_date.clone();
  }
  album.total_tracks = Some(album.tracks.len() as u32);
  album
}

pub async fn open_artist(request: &Request, uri: &str) -> Result<()> {
  let open = Open::start(request, uri).await;
  let result = show_artist(request, &open, uri).await;
  open.finish(request, result).await
}

async fn show_artist(request: &Request, open: &Open<'_>, uri: &str) -> Result<()> {
  let id = map::artist_id(uri).context("not a YouTube Music artist")?;
  let cache = &request.service.catalog.artists;
  let epoch = request.liked_epoch().await;
  let cached = lock(cache).get(uri);
  let artist = match cached {
    Some(artist) => artist,
    None => {
      let page = request.client().artist(&id).await?;
      let (songs, albums, singles) = tokio::join!(
        top_songs(request.client(), &page),
        releases(request.client(), &page, ArtistSection::Albums),
        releases(request.client(), &page, ArtistSection::Singles)
      );
      let Some(mut app) = request.library().await else {
        return Ok(());
      };
      note_likes(&mut app, &songs.items, epoch);
      if let Some(subscribed) = page.subscribed {
        note_mark(request, app.followed_artist_ids_set_mut(), uri, subscribed);
      }
      let is_complete = songs.is_complete && albums.is_complete && singles.is_complete;
      let albums = albums.items.into_iter().chain(singles.items).collect();
      let artist = artist_page(uri, &page, &songs.items, albums);
      if is_complete {
        lock(cache).put(uri.to_string(), artist.clone());
      }
      artist
    }
  };
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  if open.show(&mut app, RouteId::Artist, ActiveBlock::ArtistBlock) {
    app.artist = Some(artist);
    app.bump_display(DisplayDomain::Artist);
  }
  Ok(())
}

/// One part of the artist page.
struct Part<T> {
  items: Vec<T>,
  /// False when the list behind the shelf failed, so these are the cards of the page only.
  is_complete: bool,
}

impl<T> Part<T> {
  /// `all` is the list behind the shelf, and `None` when it failed.
  fn new(all: Option<Vec<T>>, cards: impl FnOnce() -> Vec<T>) -> Self {
    let is_complete = all.is_some();
    let items = all.filter(|items| !items.is_empty()).unwrap_or_else(cards);
    Self { items, is_complete }
  }
}

/// The page shows five songs. The list behind them has more.
async fn top_songs(client: &YtMusic, page: &ArtistPage) -> Part<Track> {
  let Some(shelf) = page.shelf(ArtistSection::TopSongs) else {
    return Part::new(Some(Vec::new()), Vec::new);
  };
  let list = shelf
    .more
    .as_ref()
    .and_then(|more| PlaylistId::new(&more.browse_id).ok());
  let all = match list {
    Some(list) => logged(client.playlist(&list).await).map(|page| page.tracks.items),
    None => Some(Vec::new()),
  };
  let mut songs = Part::new(all, || tracks_of(&shelf.items));
  songs.items.truncate(TOP_SONGS);
  songs
}

async fn releases(client: &YtMusic, page: &ArtistPage, section: ArtistSection) -> Part<Album> {
  let Some(shelf) = page.shelf(section) else {
    return Part::new(Some(Vec::new()), Vec::new);
  };
  let all = match &shelf.more {
    Some(more) => logged(client.artist_releases(more).await),
    None => Some(Vec::new()),
  };
  Part::new(all, || {
    let cards = shelf.items.iter().filter_map(|item| match item {
      Item::Album(album) => Some(album.clone()),
      _ => None,
    });
    cards.collect()
  })
}

fn artist_page(uri: &str, page: &ArtistPage, songs: &[Track], albums: Vec<Album>) -> Artist {
  let name = page.artist.name.clone();
  // The cards leave out the artist of the page.
  let own_name = ArtistRef {
    id: Some(uri.to_string()),
    name: name.clone(),
  };
  let mut albums: Vec<AlbumInfo> = albums.iter().map(map::album).collect();
  for album in albums.iter_mut().filter(|album| album.artists.is_empty()) {
    album.artists.push(own_name.clone());
  }
  let related = page.shelf(ArtistSection::Related);
  let block = if songs.is_empty() {
    ArtistBlock::Albums
  } else {
    ArtistBlock::TopTracks
  };
  Artist {
    artist_id: uri.to_string(),
    artist_name: name,
    image_url: map::cover(&page.artist.thumbnails),
    albums: all(albums),
    related_artists: related
      .iter()
      .flat_map(|shelf| &shelf.items)
      .filter_map(|item| match item {
        Item::Artist(artist) => Some(map::artist(artist)),
        _ => None,
      })
      .collect(),
    top_tracks: map::tracks(songs),
    selected_album_index: 0,
    selected_related_artist_index: 0,
    selected_top_track_index: 0,
    artist_hovered_block: block.clone(),
    artist_selected_block: block,
  }
}

fn discover_shelf(shelf: &Shelf) -> Option<DiscoverShelf> {
  let playlists: Vec<_> = shelf.items.iter().filter_map(map::playlist_card).collect();
  (!playlists.is_empty()).then(|| DiscoverShelf {
    title: shelf.title.clone(),
    playlists,
  })
}

/// The home page as the shelves of Discover.
pub async fn home(request: &Request) -> Result<()> {
  let epoch = request.liked_epoch().await;
  let mut page = match request.client().home().await {
    Ok(home) => home.shelves,
    Err(e) => {
      if let Some(mut app) = request.library().await {
        app.end_discover_fetch(None);
      }
      return Err(e.into());
    }
  };
  let mut shelves = Vec::new();
  let mut is_first_visit = false;
  for number in 1..=HOME_PAGES {
    let Some(mut app) = request.library().await else {
      return Ok(());
    };
    let tracks = tracks_of(page.items.iter().flat_map(|shelf| &shelf.items));
    note_likes(&mut app, &tracks, epoch);
    shelves.extend(page.items.iter().filter_map(discover_shelf));
    let next = page.next.take().filter(|_| number < HOME_PAGES);
    let Some(next) = next else {
      app.end_discover_fetch(Some(shelves));
      return Ok(());
    };
    // A refresh leaves the shelves of the last visit in place until the end.
    is_first_visit |= number == 1 && app.discover_shelves().is_empty();
    if is_first_visit {
      app.show_discover_shelves(shelves.clone());
    }
    drop(app);
    page = logged(request.client().home_next(&next).await).unwrap_or_default();
  }
  Ok(())
}

/// Charts, new releases, moods and genres as the browse tiles.
pub async fn categories(request: &Request) -> Result<()> {
  let moods = request.client().moods().await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  let groups = match moods {
    Ok(groups) => groups,
    Err(e) => {
      app.end_browse_categories_fetch(None);
      return Err(e.into());
    }
  };
  let strings = &app.strings().screens;
  let tile = |browse_id: &str, params, title: &str, color: Option<u32>| BrowseCategory {
    uri: map::page_uri(&ytmusic::model::BrowseTarget::new(browse_id, params)),
    title: title.to_string(),
    color: color.map(map::color),
    image_url: None,
  };
  let mut tiles = vec![
    tile(CHARTS, None, strings.browse_charts, None),
    tile(
      "FEmusic_new_releases",
      None,
      strings.browse_new_releases,
      None,
    ),
    tile("FEmusic_explore", None, strings.browse_explore, None),
  ];
  tiles.extend(
    groups
      .into_iter()
      .flat_map(|group| group.moods)
      .map(|mood| {
        let target = mood.target;
        tile(&target.browse_id, target.params, &mood.title, mood.color)
      }),
  );
  app.end_browse_categories_fetch(Some(tiles));
  Ok(())
}

/// One browse page, for the open with the number `generation`.
pub async fn page(request: &Request, uri: &str, generation: u64) -> Result<()> {
  match request.library().await {
    Some(app) if app.browse_page_is_current(generation) => {}
    _ => return Ok(()),
  }
  let epoch = request.liked_epoch().await;
  let result = read_page(request.client(), uri).await;
  let Some(mut app) = request.library().await else {
    return Ok(());
  };
  let (title, shelves) = match result {
    Ok(page) => page,
    Err(e) if app.end_browse_page_fetch(generation, None) => return Err(e),
    Err(_) => return Ok(()),
  };
  let tracks = tracks_of(shelves.iter().flat_map(|shelf| &shelf.items));
  note_likes(&mut app, &tracks, epoch);
  let show_all = app.strings().screens.browse_show_all;
  let tile = app.browse_category(uri);
  let page = BrowsePage {
    uri: uri.to_string(),
    title: title
      .or_else(|| tile.map(|tile| tile.title.clone()))
      .unwrap_or_default(),
    color: tile.and_then(|tile| tile.color.clone()),
    shelves: shelves
      .iter()
      .filter_map(|shelf| browse_shelf(shelf, show_all))
      .collect(),
  };
  app.end_browse_page_fetch(generation, Some(page));
  Ok(())
}

async fn read_page(client: &YtMusic, uri: &str) -> Result<(Option<String>, Vec<Shelf>)> {
  let target = map::page_target(uri).context("not a YouTube Music page")?;
  if target.browse_id == CHARTS {
    return Ok((None, client.charts(None).await?.shelves));
  }
  let page = client.browse(&target).await?;
  let mut shelves = page.shelves.items;
  let mut next = page.shelves.next;
  for _ in 1..BROWSE_PAGES {
    let Some(token) = next else { break };
    let more = logged(client.browse_next(&token).await).unwrap_or_default();
    for shelf in more.items {
      match shelves.last_mut() {
        // The rest of a long list has no title.
        Some(last) if shelf.title.is_empty() => last.items.extend(shelf.items),
        _ => shelves.push(shelf),
      }
    }
    next = more.next;
  }
  Ok((page.title, shelves))
}

/// `show_all` names the last card, which opens the whole list.
fn browse_shelf(shelf: &Shelf, show_all: &str) -> Option<BrowseShelf> {
  let mut items: Vec<BrowseItem> = shelf.items.iter().filter_map(map::browse_item).collect();
  if items.is_empty() {
    return None;
  }
  if let Some(more) = &shelf.more {
    let list = more.browse_id.strip_prefix("VL");
    items.push(BrowseItem {
      uri: match list.and_then(|list| PlaylistId::new(list).ok()) {
        Some(list) => map::playlist_uri(&list),
        None => map::page_uri(more),
      },
      name: show_all.to_string(),
      subtitle: None,
      image_url: None,
    });
  }
  Some(BrowseShelf {
    title: shelf.title.clone(),
    items,
  })
}

/// Invented answers of the service.
#[cfg(test)]
pub(super) mod pages {
  use serde_json::{json, Value};

  fn text(text: &str) -> Value {
    json!({ "runs": [{ "text": text }] })
  }

  pub fn browse_link(kind: &str, id: &str) -> Value {
    json!({ "browseEndpoint": { "browseId": id, "browseEndpointContextSupportedConfigs": {
      "browseEndpointContextMusicConfig": { "pageType": format!("MUSIC_PAGE_TYPE_{kind}") }
    } } })
  }

  /// A row of a list. `like` is the rating that a signed-in account sees.
  pub fn song_row(id: &str, like: &str) -> Value {
    json!({ "musicResponsiveListItemRenderer": {
      "playlistItemData": { "videoId": id },
      "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": text(id) } }],
      "menu": { "menuRenderer": { "topLevelButtons": [{ "likeButtonRenderer": {
        "likeStatus": like, "serviceEndpoints": [{}]
      } }] } }
    } })
  }

  /// A card that opens a page. `subtitle` is its second line.
  pub fn card(kind: &str, id: &str, subtitle: Value) -> Value {
    json!({ "musicTwoRowItemRenderer": {
      "title": text(id),
      "subtitle": { "runs": subtitle },
      "navigationEndpoint": browse_link(kind, id)
    } })
  }

  /// A card of a mix, which starts a queue and has no page.
  pub fn mix_card(id: &str) -> Value {
    json!({ "musicTwoRowItemRenderer": {
      "title": text(id),
      "subtitle": text("Mix"),
      "navigationEndpoint": { "watchPlaylistEndpoint": { "playlistId": id } }
    } })
  }

  pub fn shelf(title: &str, cards: Value, more: Option<Value>) -> Value {
    json!({ "musicCarouselShelfRenderer": {
      "header": { "musicCarouselShelfBasicHeaderRenderer": {
        "title": text(title),
        "moreContentButton": { "buttonRenderer": { "navigationEndpoint": more } }
      } },
      "contents": cards
    } })
  }

  pub fn sections(contents: Value, next: Option<&str>) -> Value {
    let next = next.map(|token| json!([{ "nextContinuationData": { "continuation": token } }]));
    json!({ "contents": contents, "continuations": next })
  }

  /// A page with one column of shelves.
  pub fn shelf_page(contents: Value, next: Option<&str>) -> Value {
    json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
      "content": { "sectionListRenderer": sections(contents, next) }
    } }] } } })
  }

  pub fn next_page(contents: Value, next: Option<&str>) -> Value {
    json!({ "continuationContents": { "sectionListContinuation": sections(contents, next) } })
  }

  pub fn album(title: &str, saved: bool, rows: Value) -> Value {
    json!({ "contents": { "twoColumnBrowseResultsRenderer": {
      "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
        { "musicResponsiveHeaderRenderer": {
          "title": text(title),
          "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "1999" }] },
          "straplineTextOne": { "runs": [
            { "text": "Band", "navigationEndpoint": browse_link("ARTIST", "UCband") }
          ] },
          "buttons": [{ "toggleButtonRenderer": {
            "isToggled": saved,
            "defaultServiceEndpoint": { "likeEndpoint": { "status": "LIKE" } }
          } }]
        } }
      ] } } } }],
      "secondaryContents": { "sectionListRenderer": { "contents": [
        { "musicShelfRenderer": { "contents": rows } }
      ] } }
    } } })
  }

  pub fn artist(name: &str, subscribed: bool, sections: Value) -> Value {
    let mut page = shelf_page(sections, None);
    page["header"] = json!({ "musicImmersiveHeaderRenderer": {
      "title": text(name),
      "subscriptionButton": { "subscribeButtonRenderer": {
        "channelId": "UCband", "subscribed": subscribed
      } },
      "startRadioButton": { "buttonRenderer": { "navigationEndpoint": {
        "watchEndpoint": { "videoId": "song-1", "playlistId": "RDEMartist", "params": "wAEB" }
      } } }
    } });
    page
  }

  pub fn search_results(rows: Value) -> Value {
    json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [{ "tabRenderer": {
      "selected": true,
      "content": { "sectionListRenderer": { "contents": [
        { "itemSectionRenderer": { "contents": rows } }
      ] } }
    } }] } } })
  }

  /// A song in the queue, with the page of its album.
  pub fn queue_row(id: &str, album: Option<&str>) -> Value {
    let mut byline =
      vec![json!({ "text": "Band", "navigationEndpoint": browse_link("ARTIST", "UCband") })];
    if let Some(album) = album {
      byline.push(json!({ "text": " • " }));
      byline.push(json!({ "text": album, "navigationEndpoint": browse_link("ALBUM", album) }));
    }
    json!({ "playlistPanelVideoRenderer": {
      "videoId": id, "title": text(id), "longBylineText": { "runs": byline }
    } })
  }

  /// The queue of a radio.
  pub fn queue(ids: &[&str]) -> Value {
    let rows: Vec<Value> = ids.iter().map(|id| queue_row(id, None)).collect();
    json!({ "contents": { "singleColumnMusicWatchNextResultsRenderer": { "tabbedRenderer": {
      "watchNextTabbedResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
        "musicQueueRenderer": { "content": { "playlistPanelRenderer": { "contents": rows } } }
      } } }] }
    } } } })
  }

  /// The answer to a lookup of songs by id.
  pub fn songs(rows: &[Value]) -> Value {
    let rows: Vec<Value> = rows.iter().map(|row| json!({ "content": row })).collect();
    json!({ "queueDatas": rows })
  }
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::AtomicBool;
  use std::sync::{Arc, OnceLock};

  use serde_json::{json, Value};
  use tokio::sync::Mutex;

  use super::super::testing::{Answer, Mock};
  use super::pages::*;
  use super::*;
  use crate::core::action::{Action, OpenTarget};
  use crate::infra::network::IoEvent;

  fn uris<'a, T: 'a>(rows: &'a Option<Paged<T>>, uri: impl Fn(&'a T) -> &'a str) -> Vec<&'a str> {
    rows.iter().flat_map(|page| &page.items).map(uri).collect()
  }

  fn track_uris(tracks: &[crate::core::plugin_api::TrackInfo]) -> Vec<&str> {
    tracks
      .iter()
      .filter_map(|track| track.uri.as_deref())
      .collect()
  }

  /// The answers can change the app, like a user who does something while a call runs.
  type AppSlot = Arc<OnceLock<Arc<Mutex<App>>>>;

  async fn mock_with_app(
    answer: impl Fn(&App, &str, &Value) -> Answer + Send + Sync + 'static,
    change: impl Fn(&mut App, &str, &Value) + Send + Sync + 'static,
  ) -> Mock {
    let slot = AppSlot::default();
    let seen = Arc::clone(&slot);
    let mock = Mock::signed_in(move |endpoint, body| {
      let mut app = seen.get().unwrap().try_lock().unwrap();
      change(&mut app, endpoint, body);
      answer(&app, endpoint, body)
    })
    .await;
    let _ = slot.set(Arc::clone(&mock.app));
    mock
  }

  fn search_answer(body: &Value) -> Answer {
    const SONGS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
    const ALBUMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";
    const ARTISTS: &str = "EgWKAQIgAWoMEA4QChADEAQQCRAF";
    const PODCASTS: &str = "EgWKAQJQAWoMEA4QChADEAQQCRAF";
    Ok(search_results(match body["params"].as_str() {
      None => json!([
        card("ARTIST", "UCband", json!([{ "text": "Artist" }])),
        song_row("video-1", "LIKE"),
        song_row("song-1", "INDIFFERENT"),
      ]),
      Some(SONGS) => json!([
        song_row("song-1", "INDIFFERENT"),
        song_row("song-2", "LIKE")
      ]),
      Some(ALBUMS) => json!([card("ALBUM", "MPREb_a", json!([{ "text": "Album" }]))]),
      Some(ARTISTS) => json!([
        card("ARTIST", "UCband", json!([])),
        card("ARTIST", "UCother", json!([]))
      ]),
      Some(PODCASTS) => json!([card("PODCAST_SHOW_DETAIL_PAGE", "MPSPPLtalk", json!([]))]),
      Some(_) => json!([card("PLAYLIST", "VLPLa", json!([]))]),
    }))
  }

  #[tokio::test]
  async fn a_search_fills_each_pane_and_shows_no_row_two_times() {
    let mock = Mock::signed_in(|_, body| search_answer(body)).await;
    let source_rev = mock.app.lock().await.source_revision();
    search(&mock.request(), "band", source_rev).await.unwrap();

    let app = mock.app.lock().await;
    let results = app.search_results();
    assert_eq!(results.query.as_deref(), Some("band"));
    let track_page = results.tracks.as_ref().unwrap();
    assert_eq!(
      track_uris(&track_page.items),
      [
        "ytmusic:track:song-1",
        "ytmusic:track:song-2",
        "ytmusic:track:video-1"
      ]
    );
    assert_eq!(track_page.total, 3);
    assert_eq!(
      uris(&results.artists, |artist| artist.uri.as_deref().unwrap()),
      ["ytmusic:artist:UCband", "ytmusic:artist:UCother"]
    );
    assert_eq!(
      uris(&results.albums, |album| album.uri.as_deref().unwrap()),
      ["ytmusic:album:MPREb_a"]
    );
    assert_eq!(
      uris(&results.playlists, |list| &list.uri),
      ["ytmusic:playlist:PLa"]
    );
    assert_eq!(
      uris(&results.shows, |show| show.uri.as_deref().unwrap()),
      ["ytmusic:show:PLtalk"]
    );
    let mut liked: Vec<_> = app.liked_song_ids_set().iter().cloned().collect();
    liked.sort();
    assert_eq!(liked, ["ytmusic:track:song-2", "ytmusic:track:video-1"]);
  }

  #[test]
  fn a_video_comes_after_its_songs_only_when_the_song_is_there() {
    let row = |kind, title: &str, artist: &str| {
      let mut track = Track::default();
      track.kind = kind;
      track.title = title.to_string();
      track.artists = vec![ytmusic::model::ArtistRef {
        name: artist.to_string(),
        id: None,
      }];
      Item::Track(track)
    };
    let songs = [row(TrackKind::Song, "One More Time", "Daft Punk")];
    let is_behind = |top: Item| is_video_of(&top, &songs);
    assert!(is_behind(row(
      TrackKind::Video,
      "One more time!",
      "Daft Punk"
    )));
    assert!(!is_behind(row(
      TrackKind::Song,
      "One More Time",
      "Daft Punk"
    )));
    assert!(!is_behind(row(
      TrackKind::Video,
      "One More Time",
      "Another"
    )));
    assert!(!is_behind(row(
      TrackKind::Video,
      "Daft Punk live",
      "Daft Punk"
    )));
  }

  #[tokio::test]
  async fn a_search_with_one_failed_part_shows_the_others() {
    let mock = Mock::signed_in(|_, body| match body["params"].as_str() {
      None => Err(400),
      Some(_) => search_answer(body),
    })
    .await;
    let source_rev = mock.app.lock().await.source_revision();
    search(&mock.request(), "band", source_rev).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.search_results().tracks.as_ref().unwrap().items.len(), 2);
  }

  #[tokio::test]
  async fn a_search_of_another_browse_source_is_dropped_with_its_error() {
    for fails in [false, true] {
      let mock = mock_with_app(
        move |_, _, body| if fails { Err(400) } else { search_answer(body) },
        |app, _, _| app.set_active_source(Source::Spotify),
      )
      .await;
      let source_rev = mock.app.lock().await.source_revision();
      search(&mock.request(), "band", source_rev).await.unwrap();
      assert!(mock.app.lock().await.search_results().tracks.is_none());
    }
  }

  #[tokio::test]
  async fn a_later_search_wins_over_a_slow_earlier_one() {
    let mock = Mock::signed_in(|_, body| search_answer(body)).await;
    let source_rev = mock.app.lock().await.source_revision();
    let request = async |query: &str| {
      let event = IoEvent::GetSearchResults(query.to_string(), None, source_rev);
      Request::for_event(&mock.app, &mock.service, &event).await
    };
    let (old, new) = (request("old").await, request("new").await);
    search(&new, "new", source_rev).await.unwrap();
    search(&old, "old", source_rev).await.unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.search_results().query.as_deref(), Some("new"));
  }

  #[tokio::test]
  async fn a_link_in_the_search_gives_its_song() {
    let mock = Mock::guest(|_, _| Ok(songs(&[queue_row("video-00001", Some("MPREb_a"))]))).await;
    let source_rev = mock.app.lock().await.source_revision();
    let link = "https://youtu.be/video-00001?si=x";
    search(&mock.request(), link, source_rev).await.unwrap();
    let app = mock.app.lock().await;
    let tracks = &app.search_results().tracks.as_ref().unwrap().items;
    assert_eq!(track_uris(tracks), ["ytmusic:track:video-00001"]);
    assert_eq!(mock.requests().len(), 1);
  }

  #[tokio::test]
  async fn an_episode_link_keeps_its_identity_when_the_queue_omits_its_kind() {
    let mock = Mock::guest(|_, _| Ok(songs(&[queue_row("episode0001", None)]))).await;
    let source_rev = mock.app.lock().await.source_revision();
    search(
      &mock.request(),
      "https://music.youtube.com/podcast/episode0001",
      source_rev,
    )
    .await
    .unwrap();
    let app = mock.app.lock().await;
    let tracks = &app.search_results().tracks.as_ref().unwrap().items;
    assert_eq!(track_uris(tracks), ["ytmusic:episode:episode0001"]);
  }

  #[tokio::test]
  async fn opening_a_pasted_playlist_uses_the_rows_that_came_with_its_title() {
    let mock =
      Mock::guest(|_, _| Ok(super::super::testing::playlist_page(&["a", "b"], None))).await;
    let rev = mock.app.lock().await.source_revision();
    search(
      &mock.request(),
      "https://music.youtube.com/playlist?list=PLdemo",
      rev,
    )
    .await
    .unwrap();
    let mut app = mock.app.lock().await;
    app.open_playlist_tracks(
      "ytmusic:playlist:PLdemo".into(),
      crate::core::app::TrackTableContext::PlaylistSearch,
    );
    assert_eq!(app.track_table.tracks.len(), 2);
    assert!(app.playlist_track_pages.is_complete());
    assert_eq!(mock.requests().len(), 1);
  }

  #[tokio::test]
  async fn a_link_to_a_mix_without_a_page_gives_the_mix() {
    let mock = Mock::guest(|endpoint, _| match endpoint {
      "next" => Ok(queue(&["song-1", "song-2"])),
      _ => Ok(json!({})),
    })
    .await;
    let source_rev = mock.app.lock().await.source_revision();
    let link = "https://music.youtube.com/watch?list=RDAMVMsong-1";
    search(&mock.request(), link, source_rev).await.unwrap();
    let app = mock.app.lock().await;
    let mixes = &app.search_results().playlists.as_ref().unwrap().items;
    assert_eq!(mixes[0].uri, "ytmusic:playlist:RDAMVMsong-1");
    assert_eq!(mixes[0].name, "song-1");
  }

  fn album_answer() -> Answer {
    Ok(album(
      "Record",
      true,
      json!([
        song_row("song-1", "LIKE"),
        song_row("song-2", "INDIFFERENT")
      ]),
    ))
  }

  #[tokio::test]
  async fn an_album_opens_with_its_songs_and_its_marks() {
    let mock = Mock::signed_in(|_, _| album_answer()).await;
    open_album(&mock.request(), "ytmusic:album:MPREb_a")
      .await
      .unwrap();
    {
      let app = mock.app.lock().await;
      let album = &app.selected_album_full.as_ref().unwrap().album;
      assert_eq!(album.id.as_deref(), Some("ytmusic:album:MPREb_a"));
      assert_eq!(
        track_uris(&album.tracks),
        ["ytmusic:track:song-1", "ytmusic:track:song-2"]
      );
      assert_eq!(album.tracks[0].album, "Record");
      assert_eq!(album.tracks[0].release_date.as_deref(), Some("1999"));
      assert_eq!(app.get_current_route().id, RouteId::AlbumTracks);
      assert!(app.saved_album_ids_set().contains("ytmusic:album:MPREb_a"));
      assert!(app.liked_song_ids_set().contains("ytmusic:track:song-1"));
    }

    // The user removes the album, and the page from the cache does not bring the mark back.
    mock.app.lock().await.saved_album_ids_set_mut().clear();
    open_album(&mock.request(), "ytmusic:album:MPREb_a")
      .await
      .unwrap();
    assert!(mock.app.lock().await.saved_album_ids_set().is_empty());
    assert_eq!(mock.requests().len(), 1);
  }

  #[tokio::test]
  async fn a_page_does_not_undo_a_new_change_of_the_user() {
    let mock = Mock::signed_in(|_, body| match body["browseId"].as_str() {
      Some("UCband") => Ok(artist("Band", false, json!([]))),
      _ => album_answer(),
    })
    .await;
    let (band, record) = ("ytmusic:artist:UCband", "ytmusic:album:MPREb_a");
    mock.service.remember_change(band, true);
    mock.service.remember_change(record, false);
    open_artist(&mock.request(), band).await.unwrap();
    open_album(&mock.request(), record).await.unwrap();
    let app = mock.app.lock().await;
    assert!(app.followed_artist_ids_set().contains(band));
    assert!(!app.saved_album_ids_set().contains(record));
  }

  #[tokio::test]
  async fn an_album_does_not_open_over_the_screen_the_user_went_to() {
    let mock = mock_with_app(
      |_, _, _| album_answer(),
      |app, _, _| app.push_navigation_stack(RouteId::Queue, ActiveBlock::Queue),
    )
    .await;
    open_album(&mock.request(), "ytmusic:album:MPREb_a")
      .await
      .unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.get_current_route().id, RouteId::Queue);
  }

  fn ask_for_album(app: &mut App, id: &str) {
    app.apply(Action::Open(OpenTarget::Album {
      id: id.to_string(),
      from_search: false,
    }));
  }

  /// The answer to the open of an album of any provider.
  fn show_other_album(app: &mut App, id: &str) {
    app.selected_album_full = Some(SelectedFullAlbum {
      album: AlbumInfo {
        id: Some(id.to_string()),
        ..Default::default()
      },
      selected_index: 0,
    });
    app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
  }

  fn open_album_id(app: &App) -> Option<&str> {
    let selected = app.selected_album_full.as_ref()?;
    selected.album.id.as_deref()
  }

  #[tokio::test]
  async fn a_page_that_a_later_open_replaced_is_dropped_with_its_error() {
    for fails in [false, true] {
      let mock = mock_with_app(
        move |_, _, _| if fails { Err(400) } else { album_answer() },
        |app, _, _| {
          ask_for_album(app, "spotify-album");
          show_other_album(app, "spotify-album");
        },
      )
      .await;
      ask_for_album(&mut *mock.app.lock().await, "ytmusic:album:MPREb_a");
      open_album(&mock.request(), "ytmusic:album:MPREb_a")
        .await
        .unwrap();
      let app = mock.app.lock().await;
      assert_eq!(open_album_id(&app), Some("spotify-album"));
    }
  }

  #[tokio::test]
  async fn an_album_does_not_replace_the_album_the_user_went_back_to() {
    let mock = mock_with_app(
      |_, _, _| album_answer(),
      |app, _, _| {
        app.pop_navigation_stack();
      },
    )
    .await;
    {
      let mut app = mock.app.lock().await;
      show_other_album(&mut app, "first");
      app.push_navigation_stack(RouteId::Artist, ActiveBlock::ArtistBlock);
      ask_for_album(&mut app, "ytmusic:album:MPREb_a");
    }
    open_album(&mock.request(), "ytmusic:album:MPREb_a")
      .await
      .unwrap();
    assert_eq!(open_album_id(&*mock.app.lock().await), Some("first"));
  }

  #[tokio::test]
  async fn an_album_page_of_an_account_that_left_is_dropped() {
    let mock = Mock::signed_in(|_, _| album_answer()).await;
    let request = mock.request();
    mock.service.new_account();
    open_album(&request, "ytmusic:album:MPREb_a").await.unwrap();
    assert!(mock.app.lock().await.selected_album_full.is_none());
  }

  #[tokio::test]
  async fn the_audio_playlist_of_an_album_opens_the_album() {
    let mock = Mock::guest(|endpoint, _| match endpoint {
      "navigation/resolve_url" => Ok(json!({ "endpoint": browse_link("ALBUM", "MPREb_a") })),
      _ => album_answer(),
    })
    .await;
    open_album(&mock.request(), "ytmusic:playlist:OLAK5uy_a")
      .await
      .unwrap();
    assert!(mock.app.lock().await.selected_album_full.is_some());
  }

  #[tokio::test]
  async fn a_song_opens_its_album_and_a_video_without_one_says_so() {
    let mock = Mock::guest(|endpoint, body| match endpoint {
      "music/get_queue" if body["videoIds"][0] == "song-1" => {
        Ok(songs(&[queue_row("song-1", Some("MPREb_a"))]))
      }
      "music/get_queue" => Ok(songs(&[queue_row("video-1", None)])),
      _ => album_answer(),
    })
    .await;
    open_album_of_track(&mock.request(), "ytmusic:track:video-1")
      .await
      .unwrap();
    {
      let app = mock.app.lock().await;
      assert!(app.selected_album_full.is_none());
      assert_eq!(
        app.status_message(),
        Some("YouTube Music: this song has no album page")
      );
    }
    open_album_of_track(&mock.request(), "ytmusic:track:song-1")
      .await
      .unwrap();
    let app = mock.app.lock().await;
    assert_eq!(app.get_current_route().id, RouteId::AlbumTracks);
  }

  fn artist_answer(body: &Value) -> Answer {
    let album_card = |id: &str| card("ALBUM", id, json!([{ "text": "1999" }]));
    let single_card = |id: &str| {
      card(
        "ALBUM",
        id,
        json!([{ "text": "Single" }, { "text": " • " }, { "text": "2001" }]),
      )
    };
    Ok(match body["browseId"].as_str() {
      Some("UCband") => artist(
        "Band",
        true,
        json!([
          { "musicShelfRenderer": {
            "title": { "runs": [{ "text": "Top songs" }] },
            "contents": [song_row("song-1", "LIKE")]
          } },
          shelf(
            "Albums",
            json!([album_card("MPREb_a")]),
            Some(json!({ "browseEndpoint": { "browseId": "MPADUCband", "params": "ggMIegYIARoCAQI" } })),
          ),
          shelf("Singles", json!([single_card("MPREb_s")]), None),
          shelf("Fans might also like", json!([card("ARTIST", "UCother", json!([]))]), None),
        ]),
      ),
      _ => shelf_page(
        json!([{ "gridRenderer": { "items": [album_card("MPREb_a"), album_card("MPREb_b")] } }]),
        None,
      ),
    })
  }

  #[tokio::test]
  async fn an_artist_page_has_all_albums_with_the_name_of_the_artist() {
    let mock = Mock::signed_in(|_, body| artist_answer(body)).await;
    open_artist(&mock.request(), "ytmusic:artist:UCband")
      .await
      .unwrap();
    {
      let app = mock.app.lock().await;
      let artist = app.artist.as_ref().unwrap();
      assert_eq!(artist.artist_id, "ytmusic:artist:UCband");
      assert_eq!(artist.artist_name, "Band");
      assert_eq!(track_uris(&artist.top_tracks), ["ytmusic:track:song-1"]);
      let albums: Vec<_> = artist
        .albums
        .items
        .iter()
        .map(|album| {
          (
            album.uri.as_deref().unwrap(),
            album.artists[0].name.as_str(),
          )
        })
        .collect();
      assert_eq!(
        albums,
        [
          ("ytmusic:album:MPREb_a", "Band"),
          ("ytmusic:album:MPREb_b", "Band"),
          ("ytmusic:album:MPREb_s", "Band")
        ]
      );
      assert_eq!(
        artist.related_artists[0].uri.as_deref(),
        Some("ytmusic:artist:UCother")
      );
      assert_eq!(app.get_current_route().id, RouteId::Artist);
      assert!(app
        .followed_artist_ids_set()
        .contains("ytmusic:artist:UCband"));
      assert!(app.liked_song_ids_set().contains("ytmusic:track:song-1"));
    }
    let calls = mock.requests().len();
    open_artist(&mock.request(), "ytmusic:artist:UCband")
      .await
      .unwrap();
    assert_eq!(mock.requests().len(), calls);
  }

  #[tokio::test]
  async fn an_artist_page_with_a_failed_part_is_read_again() {
    let fails = Arc::new(AtomicBool::new(true));
    let failing = Arc::clone(&fails);
    let mock = Mock::signed_in(move |_, body| {
      if body["browseId"] != "UCband" && failing.load(Ordering::SeqCst) {
        return Err(400);
      }
      artist_answer(body)
    })
    .await;
    let mut counts = Vec::new();
    for part_fails in [true, false, true] {
      fails.store(part_fails, Ordering::SeqCst);
      open_artist(&mock.request(), "ytmusic:artist:UCband")
        .await
        .unwrap();
      let app = mock.app.lock().await;
      counts.push(app.artist.as_ref().unwrap().albums.items.len());
    }
    // The last one comes from the cache.
    assert_eq!(counts, [2, 3, 3]);
  }

  fn home_shelf(title: &str, id: &str) -> Value {
    shelf(title, json!([mix_card(id)]), None)
  }

  fn titles(app: &App) -> Vec<String> {
    app
      .discover_shelves()
      .iter()
      .map(|shelf| shelf.title.clone())
      .collect()
  }

  /// The home page has two pages. `seen` gets the shelves on screen before the second one.
  async fn home_mock(seen: Arc<SyncMutex<Vec<String>>>) -> Mock {
    mock_with_app(
      |_, _, body| {
        if body["browseId"] == "FEmusic_home" {
          let quick_picks = shelf("Quick picks", json!([song_row("song-1", "LIKE")]), None);
          Ok(shelf_page(
            json!([home_shelf("Mixed for you", "RDTMAK5uy_a"), quick_picks]),
            Some("next"),
          ))
        } else {
          Ok(next_page(json!([home_shelf("Radios", "RDEMa")]), None))
        }
      },
      move |app, _, body| {
        if body["browseId"] != "FEmusic_home" {
          app.with_library(Source::YouTubeMusic, |app| {
            *seen.lock().unwrap() = titles(app);
          });
        }
      },
    )
    .await
  }

  #[tokio::test]
  async fn the_first_home_shelves_show_before_the_next_ones_land() {
    let seen = Arc::default();
    let mock = home_mock(Arc::clone(&seen)).await;
    mock.app.lock().await.fetch_discover();
    home(&mock.request()).await.unwrap();

    let app = mock.app.lock().await;
    assert_eq!(*seen.lock().unwrap(), ["Mixed for you", "Quick picks"]);
    assert_eq!(titles(&app), ["Mixed for you", "Quick picks", "Radios"]);
    assert!(!app.discover_loading());
    let uri = |index| app.discover_playlist(index).unwrap().uri.as_str();
    assert_eq!(uri(0), "ytmusic:playlist:RDTMAK5uy_a");
    assert_eq!(uri(1), "ytmusic:playlist:RDAMVMsong-1");
    assert!(app.liked_song_ids_set().contains("ytmusic:track:song-1"));
    drop(app);

    // A refresh keeps the old shelves until its last page is there.
    home(&mock.request()).await.unwrap();
    assert_eq!(
      *seen.lock().unwrap(),
      ["Mixed for you", "Quick picks", "Radios"]
    );
  }

  #[tokio::test]
  async fn a_home_page_that_fails_can_be_asked_again() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    mock.app.lock().await.fetch_discover();
    assert!(home(&mock.request()).await.is_err());
    assert!(!mock.app.lock().await.discover_loading());
  }

  fn mood(title: &str, params: &str) -> Value {
    json!({ "musicNavigationButtonRenderer": {
      "buttonText": { "runs": [{ "text": title }] },
      "solid": { "leftStripeColor": 0xff11_2233u32 },
      "clickCommand": { "browseEndpoint": {
        "browseId": "FEmusic_moods_and_genres_category", "params": params
      } }
    } })
  }

  fn browse_answer(body: &Value) -> Answer {
    let more = |id: &str| Some(json!({ "browseEndpoint": { "browseId": id } }));
    Ok(match body["browseId"].as_str() {
      Some("FEmusic_moods_and_genres") => shelf_page(
        json!([{ "gridRenderer": { "items": [mood("Chill", "ggMPchill%3D%3D")] } }]),
        None,
      ),
      _ => shelf_page(
        json!([
          shelf(
            "Playlists",
            json!([card("PLAYLIST", "VLPLa", json!([]))]),
            more("FEmusic_all")
          ),
          shelf(
            "Songs",
            json!([song_row("song-1", "LIKE")]),
            more("VLPLsongs")
          ),
          shelf("Albums", json!([card("ALBUM", "MPREb_a", json!([]))]), None),
          shelf("Artists", json!([card("ARTIST", "UCa", json!([]))]), None),
        ]),
        None,
      ),
    })
  }

  #[tokio::test]
  async fn a_mood_tile_opens_a_page_of_cards() {
    let mock = Mock::guest(|_, body| browse_answer(body)).await;
    categories(&mock.request()).await.unwrap();
    let uri = {
      let mut app = mock.app.lock().await;
      app.note_display_changes();
      let tiles = app.browse_view().categories.as_ref().unwrap();
      let names: Vec<_> = tiles.iter().map(|tile| tile.title.as_str()).collect();
      assert_eq!(names, ["Charts", "New releases", "Explore", "Chill"]);
      assert_eq!(tiles[3].color.as_deref(), Some("#112233"));
      tiles[3].uri.clone()
    };

    mock.app.lock().await.open_browse_page(uri.clone());
    page_of(&mock, &uri).await;
    let mut app = mock.app.lock().await;
    app.note_display_changes();
    let page = app.browse_view().page.as_ref().unwrap();
    assert_eq!(page.title, "Chill");
    assert_eq!(page.color.as_deref(), Some("#112233"));
    let cards: Vec<_> = page
      .shelves
      .iter()
      .flat_map(|shelf| &shelf.items)
      .map(|item| item.uri.as_str())
      .collect();
    assert_eq!(
      cards,
      [
        "ytmusic:playlist:PLa",
        "ytmusic:page:FEmusic_all",
        "ytmusic:playlist:RDAMVMsong-1",
        "ytmusic:playlist:PLsongs",
        "ytmusic:album:MPREb_a"
      ]
    );
    let asked = &mock.requests()[1].1;
    assert_eq!(asked["params"], "ggMPchill%3D%3D");
  }

  /// Answers the open that the app sent last.
  async fn page_of(mock: &Mock, uri: &str) {
    let generation = mock
      .events
      .try_iter()
      .find_map(|event| match event {
        crate::infra::network::IoEvent::YtMusic(event) => match *event {
          crate::infra::network::IoEvent::GetBrowsePage(_, generation) => Some(generation),
          _ => None,
        },
        _ => None,
      })
      .unwrap();
    super::page(&mock.request(), uri, generation).await.unwrap();
  }
}
