use super::common_key_events;
use crate::core::action::{Action, OpenTarget};
use crate::core::app::{ActiveBlock, App, DialogContext, RouteId, SearchResultBlock};
use crate::core::plugin_api::{ShowInfo, TrackInfo};
use crate::core::source::Source;
use crate::tui::event::Key;

fn handle_down_press_on_selected_block(app: &mut App) {
  // Start selecting within the selected block
  match app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {
      if let Some(result) = &app.search_results().albums {
        let next_index = common_key_events::on_down_press_handler(
          &result.items,
          app.view.search_selected_album_index,
        );
        app.view.search_selected_album_index = Some(next_index);
      }
    }
    SearchResultBlock::SongSearch => {
      if let Some(result) = &app.search_results().tracks {
        let next_index = common_key_events::on_down_press_handler(
          &result.items,
          app.view.search_selected_tracks_index,
        );
        app.view.search_selected_tracks_index = Some(next_index);
      }
    }
    SearchResultBlock::ArtistSearch => {
      if let Some(result) = &app.search_results().artists {
        let next_index = common_key_events::on_down_press_handler(
          &result.items,
          app.view.search_selected_artists_index,
        );
        app.view.search_selected_artists_index = Some(next_index);
      }
    }
    SearchResultBlock::PlaylistSearch => {
      if let Some(result) = &app.search_results().playlists {
        let next_index = common_key_events::on_down_press_handler(
          &result.items,
          app.view.search_selected_playlists_index,
        );
        app.view.search_selected_playlists_index = Some(next_index);
      }
    }
    SearchResultBlock::ShowSearch => {
      if let Some(result) = &app.search_results().shows {
        let next_index = common_key_events::on_down_press_handler(
          &result.items,
          app.view.search_selected_shows_index,
        );
        app.view.search_selected_shows_index = Some(next_index);
      }
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

/// YouTube Music has no podcast results, so its pane is not drawn.
fn has_podcasts(app: &App) -> bool {
  app.active_source != Source::YouTubeMusic
}

fn handle_down_press_on_hovered_block(app: &mut App) {
  match app.view.search_hovered_block {
    SearchResultBlock::AlbumSearch if !has_podcasts(app) => {
      app.view.search_hovered_block = SearchResultBlock::SongSearch;
    }
    SearchResultBlock::PlaylistSearch if !has_podcasts(app) => {
      app.view.search_hovered_block = SearchResultBlock::ArtistSearch;
    }
    SearchResultBlock::AlbumSearch => {
      app.view.search_hovered_block = SearchResultBlock::ShowSearch;
    }
    SearchResultBlock::SongSearch => {
      app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
    }
    SearchResultBlock::ArtistSearch => {
      app.view.search_hovered_block = SearchResultBlock::PlaylistSearch;
    }
    SearchResultBlock::PlaylistSearch => {
      app.view.search_hovered_block = SearchResultBlock::ShowSearch;
    }
    SearchResultBlock::ShowSearch => {
      app.view.search_hovered_block = SearchResultBlock::SongSearch;
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn handle_up_press_on_selected_block(app: &mut App) {
  // Start selecting within the selected block
  match app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {
      if let Some(result) = &app.search_results().albums {
        let next_index = common_key_events::on_up_press_handler(
          &result.items,
          app.view.search_selected_album_index,
        );
        app.view.search_selected_album_index = Some(next_index);
      }
    }
    SearchResultBlock::SongSearch => {
      if let Some(result) = &app.search_results().tracks {
        let next_index = common_key_events::on_up_press_handler(
          &result.items,
          app.view.search_selected_tracks_index,
        );
        app.view.search_selected_tracks_index = Some(next_index);
      }
    }
    SearchResultBlock::ArtistSearch => {
      if let Some(result) = &app.search_results().artists {
        let next_index = common_key_events::on_up_press_handler(
          &result.items,
          app.view.search_selected_artists_index,
        );
        app.view.search_selected_artists_index = Some(next_index);
      }
    }
    SearchResultBlock::PlaylistSearch => {
      if let Some(result) = &app.search_results().playlists {
        let next_index = common_key_events::on_up_press_handler(
          &result.items,
          app.view.search_selected_playlists_index,
        );
        app.view.search_selected_playlists_index = Some(next_index);
      }
    }
    SearchResultBlock::ShowSearch => {
      if let Some(result) = &app.search_results().shows {
        let next_index = common_key_events::on_up_press_handler(
          &result.items,
          app.view.search_selected_shows_index,
        );
        app.view.search_selected_shows_index = Some(next_index);
      }
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn handle_up_press_on_hovered_block(app: &mut App) {
  match app.view.search_hovered_block {
    SearchResultBlock::AlbumSearch => {
      app.view.search_hovered_block = SearchResultBlock::SongSearch;
    }
    SearchResultBlock::SongSearch if !has_podcasts(app) => {
      app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
    }
    SearchResultBlock::ArtistSearch if !has_podcasts(app) => {
      app.view.search_hovered_block = SearchResultBlock::PlaylistSearch;
    }
    SearchResultBlock::SongSearch => {
      app.view.search_hovered_block = SearchResultBlock::ShowSearch;
    }
    SearchResultBlock::ArtistSearch => {
      app.view.search_hovered_block = SearchResultBlock::ShowSearch;
    }
    SearchResultBlock::PlaylistSearch => {
      app.view.search_hovered_block = SearchResultBlock::ArtistSearch;
    }
    SearchResultBlock::ShowSearch => {
      app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn handle_high_press_on_selected_block(app: &mut App) {
  match app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {
      if let Some(_result) = &app.search_results().albums {
        let next_index = common_key_events::on_high_press_handler();
        app.view.search_selected_album_index = Some(next_index);
      }
    }
    SearchResultBlock::SongSearch => {
      if let Some(_result) = &app.search_results().tracks {
        let next_index = common_key_events::on_high_press_handler();
        app.view.search_selected_tracks_index = Some(next_index);
      }
    }
    SearchResultBlock::ArtistSearch => {
      if let Some(_result) = &app.search_results().artists {
        let next_index = common_key_events::on_high_press_handler();
        app.view.search_selected_artists_index = Some(next_index);
      }
    }
    SearchResultBlock::PlaylistSearch => {
      if let Some(_result) = &app.search_results().playlists {
        let next_index = common_key_events::on_high_press_handler();
        app.view.search_selected_playlists_index = Some(next_index);
      }
    }
    SearchResultBlock::ShowSearch => {
      if let Some(_result) = &app.search_results().shows {
        let next_index = common_key_events::on_high_press_handler();
        app.view.search_selected_shows_index = Some(next_index);
      }
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn handle_low_press_on_selected_block(app: &mut App) {
  match app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {
      if let Some(result) = &app.search_results().albums {
        let next_index = common_key_events::on_low_press_handler(&result.items);
        app.view.search_selected_album_index = Some(next_index);
      }
    }
    SearchResultBlock::SongSearch => {
      if let Some(result) = &app.search_results().tracks {
        let next_index = common_key_events::on_low_press_handler(&result.items);
        app.view.search_selected_tracks_index = Some(next_index);
      }
    }
    SearchResultBlock::ArtistSearch => {
      if let Some(result) = &app.search_results().artists {
        let next_index = common_key_events::on_low_press_handler(&result.items);
        app.view.search_selected_artists_index = Some(next_index);
      }
    }
    SearchResultBlock::PlaylistSearch => {
      if let Some(result) = &app.search_results().playlists {
        let next_index = common_key_events::on_low_press_handler(&result.items);
        app.view.search_selected_playlists_index = Some(next_index);
      }
    }
    SearchResultBlock::ShowSearch => {
      if let Some(result) = &app.search_results().shows {
        let next_index = common_key_events::on_low_press_handler(&result.items);
        app.view.search_selected_shows_index = Some(next_index);
      }
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn handle_add_item_to_queue(app: &mut App) {
  if let Some(track) = selected_search_track_row(app).cloned() {
    app.apply(Action::QueueTrack(track));
  }
}

fn open_add_track_dialog(app: &mut App) {
  let track = selected_search_track_row(app).map(|track| (track.id.clone(), track.name.clone()));
  if let Some((track_id, track_name)) = track {
    app.apply(Action::OpenAddTrackDialogFor {
      track_id,
      track_name,
    });
  }
}

/// The highlighted album's id; `.get()` guards a stale index.
fn selected_search_album_id(app: &App) -> Option<String> {
  let index = app.view.search_selected_album_index?;
  app
    .search_results()
    .albums
    .as_ref()?
    .items
    .get(index)?
    .id
    .clone()
}

/// The highlighted artist's (id, name).
fn selected_search_artist_identity(app: &App) -> Option<(String, String)> {
  let index = app.view.search_selected_artists_index?;
  let artist = app.search_results().artists.as_ref()?.items.get(index)?;
  Some((artist.id.clone()?, artist.name.clone()))
}

/// The song rows of the search results, or the video rows of a YouTube search.
fn search_track_rows(app: &App, videos: bool) -> &[TrackInfo] {
  let results = app.search_results();
  let page = if videos {
    &results.videos
  } else {
    &results.tracks
  };
  page.as_ref().map_or(&[], |page| page.items.as_slice())
}

fn playable_block(videos: bool) -> SearchResultBlock {
  if videos {
    SearchResultBlock::VideoSearch
  } else {
    SearchResultBlock::SongSearch
  }
}

fn playable_cursor(app: &App, videos: bool) -> Option<usize> {
  if videos {
    app.view.search_selected_videos_index
  } else {
    app.view.search_selected_tracks_index
  }
}

/// Play the song or video list from its cursor.
fn play_search_rows(app: &mut App, videos: bool) {
  let rows = search_track_rows(app, videos);
  // No selection: an out-of-range index yields `offset: None`.
  let selected = playable_cursor(app, videos).unwrap_or(rows.len());
  let (uris, offset) =
    common_key_events::uri_playback_request(rows.iter().map(|track| track.uri.clone()), selected);
  app.apply(Action::PlayUris { uris, offset });
}

/// The list of the selected song or video block, and its cursor.
pub(super) fn selected_playable_rows(app: &App) -> Option<(&[TrackInfo], usize)> {
  let videos = match app.view.search_selected_block {
    SearchResultBlock::SongSearch => false,
    SearchResultBlock::VideoSearch => true,
    _ => return None,
  };
  Some((
    search_track_rows(app, videos),
    playable_cursor(app, videos)?,
  ))
}

/// The highlighted song or video row; `None` without a selection.
fn selected_search_track_row(app: &App) -> Option<&TrackInfo> {
  let (rows, index) = selected_playable_rows(app)?;
  rows.get(index)
}

/// The highlighted show row; `None` without a selection.
fn selected_search_show_row(app: &App) -> Option<&ShowInfo> {
  let index = app.view.search_selected_shows_index?;
  app.search_results().shows.as_ref()?.items.get(index)
}

/// The highlighted show's Spotify id, for the save/unsave keys.
fn selected_search_show_id(app: &App) -> Option<String> {
  selected_search_show_row(app)?.id.clone()
}

fn handle_enter_event_on_selected_block(app: &mut App) {
  match &app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {
      if let Some(id) = selected_search_album_id(app) {
        app.apply(Action::Open(OpenTarget::Album {
          id,
          from_search: true,
        }));
      }
    }
    SearchResultBlock::SongSearch => play_search_rows(app, false),
    SearchResultBlock::ArtistSearch => {
      if let Some((id, name)) = selected_search_artist_identity(app) {
        app.apply(Action::Open(OpenTarget::Artist { id, name }));
      }
    }
    SearchResultBlock::PlaylistSearch => {
      // Go to playlist tracks table: navigates immediately with the cleared
      // table as the loading state (see open_playlist_tracks).
      if let Some(id) = app.selected_search_result_playlist_id() {
        app.apply(Action::Open(OpenTarget::Playlist {
          id,
          from_search: true,
        }));
      }
    }
    SearchResultBlock::ShowSearch => {
      // OpenShowEpisodes populates app.library().show_episodes (opening the show
      // by id sets EpisodeTableContext::Full but does NOT populate it, leaving
      // a blank episode list). `show` is already a domain ShowInfo.
      if let Some(show) = selected_search_show_row(app).cloned() {
        app.apply(Action::OpenShowEpisodes(show));
      }
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  };
}

fn handle_enter_event_on_hovered_block(app: &mut App) {
  match app.view.search_hovered_block {
    SearchResultBlock::AlbumSearch => {
      let next_index = app.view.search_selected_album_index.unwrap_or(0);

      app.view.search_selected_album_index = Some(next_index);
      app.view.search_selected_block = SearchResultBlock::AlbumSearch;
    }
    SearchResultBlock::SongSearch => {
      let next_index = app.view.search_selected_tracks_index.unwrap_or(0);

      app.view.search_selected_tracks_index = Some(next_index);
      app.view.search_selected_block = SearchResultBlock::SongSearch;
    }
    SearchResultBlock::ArtistSearch => {
      let next_index = app.view.search_selected_artists_index.unwrap_or(0);

      app.view.search_selected_artists_index = Some(next_index);
      app.view.search_selected_block = SearchResultBlock::ArtistSearch;
    }
    SearchResultBlock::PlaylistSearch => {
      let next_index = app.view.search_selected_playlists_index.unwrap_or(0);

      app.view.search_selected_playlists_index = Some(next_index);
      app.view.search_selected_block = SearchResultBlock::PlaylistSearch;
    }
    SearchResultBlock::ShowSearch => {
      let next_index = app.view.search_selected_shows_index.unwrap_or(0);

      app.view.search_selected_shows_index = Some(next_index);
      app.view.search_selected_block = SearchResultBlock::ShowSearch;
    }
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  };
}

fn handle_recommended_tracks(app: &mut App) {
  match app.view.search_selected_block {
    SearchResultBlock::AlbumSearch => {}
    SearchResultBlock::SongSearch => {
      if let Some(index) = app.view.search_selected_tracks_index {
        let identity = app
          .search_results()
          .tracks
          .as_ref()
          .and_then(|paged| paged.items.get(index))
          .and_then(|track| Some((track.id.clone()?, track.name.clone())));
        if let Some((id, name)) = identity {
          app.apply(Action::RecommendFromTrackId {
            id,
            name,
            play: true,
          });
        }
      };
    }
    SearchResultBlock::ArtistSearch => {
      if let Some((id, name)) = selected_search_artist_identity(app) {
        app.apply(Action::RecommendFromArtist { id, name });
      }
    }
    SearchResultBlock::PlaylistSearch => {}
    SearchResultBlock::ShowSearch => {}
    SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
  }
}

fn selected_radio_station(app: &App) -> Option<TrackInfo> {
  let index = app.view.search_selected_tracks_index?;
  app
    .search_results()
    .tracks
    .as_ref()?
    .items
    .get(index)
    .cloned()
}

pub(super) fn favorite_selected_radio_station(app: &mut App) {
  let Some(station) = selected_radio_station(app) else {
    app.set_status_message(app.strings().status.app.no_radio_selected.to_string(), 4);
    return;
  };
  app.apply(Action::FavoriteRadioStation(station));
}

#[cfg(feature = "internet-radio")]
pub(super) fn favorite_current_radio_station(app: &mut App) -> bool {
  let Some(station) = app
    .radio_playback
    .as_ref()
    .map(|session| session.station.clone())
  else {
    return false;
  };
  app.apply(Action::FavoriteRadioStation(station));
  true
}

#[cfg(not(feature = "internet-radio"))]
pub(super) fn favorite_current_radio_station(_app: &mut App) -> bool {
  false
}

/// Key handling for the internet-radio results view: a single full-area
/// Stations panel (see `draw_radio_station_results`), backed by the
/// `SongSearch` block. Navigation is pinned to that one block so focus can
/// never wander into the four Spotify-only blocks that aren't drawn, and
/// Enter plays the highlighted station directly (no select-the-block first —
/// there is only one block). Spotify-only actions (`w`/`D`/`r`/queue) are
/// inert here.
fn handle_radio_key(key: Key, app: &mut App) {
  // Whatever mouse hovering or stale state did, the only visible block is
  // the station list.
  app.view.search_hovered_block = SearchResultBlock::SongSearch;
  match key {
    Key::Esc => {
      app.view.search_selected_block = SearchResultBlock::Empty;
    }
    k if common_key_events::toward_sidebar_event(k, &app.user_config) => {
      app.view.search_selected_block = SearchResultBlock::Empty;
      common_key_events::focus_sidebar(app);
    }
    k if common_key_events::down_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      handle_down_press_on_selected_block(app);
    }
    k if common_key_events::up_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      handle_up_press_on_selected_block(app);
    }
    k if common_key_events::high_event(k) => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      handle_high_press_on_selected_block(app);
    }
    k if common_key_events::low_event(k) => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      handle_low_press_on_selected_block(app);
    }
    k if k == app.user_config.keys.like_track => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      favorite_selected_radio_station(app);
    }
    Key::Enter => {
      app.view.search_selected_block = SearchResultBlock::SongSearch;
      handle_enter_event_on_selected_block(app);
    }
    _ => {}
  }
}

/// Keys for the two lists of a YouTube search, Songs and Videos.
fn handle_youtube_key(key: Key, app: &mut App) {
  // A hover or a selection left from another source's grid counts as Songs.
  let videos = app.view.search_hovered_block == SearchResultBlock::VideoSearch;
  app.view.search_hovered_block = playable_block(videos);
  if app.view.search_selected_block != playable_block(videos) {
    app.view.search_selected_block = SearchResultBlock::Empty;
  }
  let selected = app.view.search_selected_block != SearchResultBlock::Empty;
  let cursor = playable_cursor(app, videos);
  let move_cursor = |app: &mut App, to: fn(&[TrackInfo], Option<usize>) -> usize| {
    let rows = search_track_rows(app, videos);
    if rows.is_empty() {
      return;
    }
    let next = Some(to(rows, cursor));
    if videos {
      app.view.search_selected_videos_index = next;
    } else {
      app.view.search_selected_tracks_index = next;
    }
  };
  match key {
    Key::Esc => app.view.search_selected_block = SearchResultBlock::Empty,
    k if common_key_events::left_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::Empty;
      if !videos && !common_key_events::sidebar_on_right(&app.user_config) {
        common_key_events::focus_sidebar(app);
      } else {
        app.view.search_hovered_block = playable_block(!videos);
      }
    }
    k if common_key_events::right_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::Empty;
      if videos && common_key_events::sidebar_on_right(&app.user_config) {
        common_key_events::focus_sidebar(app);
      } else {
        app.view.search_hovered_block = playable_block(!videos);
      }
    }
    k if !selected
      && (common_key_events::down_event(k, &app.user_config.keys)
        || common_key_events::up_event(k, &app.user_config.keys)) =>
    {
      app.view.search_hovered_block = playable_block(!videos);
    }
    k if common_key_events::down_event(k, &app.user_config.keys) => {
      move_cursor(app, common_key_events::on_down_press_handler);
    }
    k if common_key_events::up_event(k, &app.user_config.keys) => {
      move_cursor(app, common_key_events::on_up_press_handler);
    }
    k if selected && common_key_events::high_event(k) => move_cursor(app, |_, _| 0),
    k if selected && common_key_events::low_event(k) => {
      move_cursor(app, |rows, _| rows.len().saturating_sub(1));
    }
    Key::Enter if !selected => {
      move_cursor(app, |_, cursor| cursor.unwrap_or(0));
      app.view.search_selected_block = playable_block(videos);
    }
    Key::Enter => play_search_rows(app, videos),
    Key::Char('w') => open_add_track_dialog(app),
    Key::Char('r') => handle_recommended_tracks(app),
    _ if key == app.user_config.keys.add_item_to_queue => handle_add_item_to_queue(app),
    Key::Char('s') => handle_save_track_event(app),
    _ => {}
  }
}

pub fn handler(key: Key, app: &mut App) {
  if app.active_source == Source::Radio {
    handle_radio_key(key, app);
    return;
  }
  if app.active_source == Source::YouTube {
    handle_youtube_key(key, app);
    return;
  }
  // The video list exists only on a YouTube search.
  if app.view.search_hovered_block == SearchResultBlock::VideoSearch
    || (app.view.search_hovered_block == SearchResultBlock::ShowSearch && !has_podcasts(app))
  {
    app.view.search_hovered_block = SearchResultBlock::SongSearch;
    app.view.search_selected_block = SearchResultBlock::Empty;
  }
  match key {
    Key::Esc => {
      app.view.search_selected_block = SearchResultBlock::Empty;
    }
    k if common_key_events::down_event(k, &app.user_config.keys) => {
      if app.view.search_selected_block != SearchResultBlock::Empty {
        handle_down_press_on_selected_block(app);
      } else {
        handle_down_press_on_hovered_block(app);
      }
    }
    k if common_key_events::up_event(k, &app.user_config.keys) => {
      if app.view.search_selected_block != SearchResultBlock::Empty {
        handle_up_press_on_selected_block(app);
      } else {
        handle_up_press_on_hovered_block(app);
      }
    }
    k if common_key_events::left_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::Empty;
      match app.view.search_hovered_block {
        SearchResultBlock::AlbumSearch => {
          if !common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          } else {
            app.view.search_hovered_block = SearchResultBlock::PlaylistSearch;
          }
        }
        SearchResultBlock::SongSearch => {
          if !common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          } else {
            app.view.search_hovered_block = SearchResultBlock::ArtistSearch;
          }
        }
        SearchResultBlock::ArtistSearch => {
          app.view.search_hovered_block = SearchResultBlock::SongSearch;
        }
        SearchResultBlock::PlaylistSearch => {
          app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
        }
        SearchResultBlock::ShowSearch => {
          if !common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          }
        }
        SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
      }
    }
    k if common_key_events::right_event(k, &app.user_config.keys) => {
      app.view.search_selected_block = SearchResultBlock::Empty;
      match app.view.search_hovered_block {
        SearchResultBlock::AlbumSearch => {
          app.view.search_hovered_block = SearchResultBlock::PlaylistSearch;
        }
        SearchResultBlock::SongSearch => {
          app.view.search_hovered_block = SearchResultBlock::ArtistSearch;
        }
        SearchResultBlock::ArtistSearch => {
          if common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          } else {
            app.view.search_hovered_block = SearchResultBlock::SongSearch;
          }
        }
        SearchResultBlock::PlaylistSearch => {
          if common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          } else {
            app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
          }
        }
        SearchResultBlock::ShowSearch => {
          if common_key_events::sidebar_on_right(&app.user_config) {
            common_key_events::focus_sidebar(app);
          }
        }
        SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
      }
    }
    k if common_key_events::high_event(k)
      && app.view.search_selected_block != SearchResultBlock::Empty =>
    {
      handle_high_press_on_selected_block(app);
    }
    k if common_key_events::low_event(k)
      && app.view.search_selected_block != SearchResultBlock::Empty =>
    {
      handle_low_press_on_selected_block(app)
    }
    // Handle pressing enter when block is selected to start playing track
    Key::Enter => match app.view.search_selected_block {
      SearchResultBlock::Empty => handle_enter_event_on_hovered_block(app),
      _ => handle_enter_event_on_selected_block(app),
    },
    Key::Char('w') => match app.view.search_selected_block {
      SearchResultBlock::AlbumSearch => {
        if let Some(id) = selected_search_album_id(app) {
          app.apply(Action::SaveAlbum(id));
        }
      }
      SearchResultBlock::SongSearch => open_add_track_dialog(app),
      SearchResultBlock::ArtistSearch => {
        if let Some((id, _name)) = selected_search_artist_identity(app) {
          app.apply(Action::FollowArtist(id));
        }
      }
      SearchResultBlock::PlaylistSearch => {
        if let Some(id) = app.selected_search_result_playlist_id() {
          app.apply(Action::FollowPlaylist(id));
        }
      }
      SearchResultBlock::ShowSearch => {
        if let Some(id) = selected_search_show_id(app) {
          app.apply(Action::SaveShow(id));
        }
      }
      SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
    },
    Key::Char('D') => match app.view.search_selected_block {
      SearchResultBlock::AlbumSearch => {
        if let Some(id) = selected_search_album_id(app) {
          app.apply(Action::UnsaveAlbum(id));
        }
      }
      SearchResultBlock::SongSearch => {}
      SearchResultBlock::ArtistSearch => {
        if let Some((id, _name)) = selected_search_artist_identity(app) {
          app.apply(Action::UnfollowArtist(id));
        }
      }
      SearchResultBlock::PlaylistSearch => {
        if let (Some(playlists), Some(selected_index)) = (
          &app.search_results().playlists,
          app.view.search_selected_playlists_index,
        ) {
          if let Some(selected_playlist) = playlists.items.get(selected_index) {
            let selected_playlist = selected_playlist.name.clone();
            app.view.dialog = Some(selected_playlist);
            app.view.confirm = false;

            app.push_navigation_stack(
              RouteId::Dialog,
              ActiveBlock::Dialog(DialogContext::PlaylistSearch),
            );
          }
        }
      }
      SearchResultBlock::ShowSearch => {
        if let Some(id) = selected_search_show_id(app) {
          app.apply(Action::UnsaveShow(id));
        }
      }
      SearchResultBlock::VideoSearch | SearchResultBlock::Empty => {}
    },
    Key::Char('r') => handle_recommended_tracks(app),
    _ if key == app.user_config.keys.add_item_to_queue => handle_add_item_to_queue(app),
    Key::Char('s') => handle_save_track_event(app),
    _ => {}
  }
}

fn handle_save_track_event(app: &mut App) {
  if let Some(uri) = selected_search_track_row(app).and_then(|track| track.uri.clone()) {
    app.apply(Action::ToggleSaveTrack(uri));
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::{
    app::{ActiveBlock, RouteId, TrackTableContext},
    pagination::Paged,
    plugin_api::TrackInfo,
    test_helpers::{full_track, playlist_info, user_info},
    user_config::UserConfig,
  };
  use crate::infra::network::IoEvent;
  use std::{sync::mpsc::channel, time::SystemTime};

  fn station(uri: &str, name: &str) -> TrackInfo {
    TrackInfo {
      generated_name: None,
      uri: Some(uri.to_string()),
      name: name.to_string(),
      artists: vec!["ambient".to_string()],
      album: "US \u{2022} MP3 \u{2022} 128 kbps".to_string(),
      duration_ms: 0,
      id: None,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    }
  }

  /// Radio results are a single panel: navigation must stay pinned to the
  /// SongSearch block (the others aren't drawn) and Enter must start the
  /// highlighted station.
  #[test]
  fn radio_results_pin_navigation_and_enter_plays_station() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.active_source = Source::Radio;
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![
          station("radio:https://a.example/one", "One FM"),
          station("radio:https://b.example/two", "Two FM"),
        ],
        total: 2,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.view.search_selected_tracks_index = Some(0);
    app.view.search_hovered_block = SearchResultBlock::SongSearch;
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    // Down/right-style keys must never hover/select another block.
    handler(Key::Down, &mut app);
    assert_eq!(app.view.search_hovered_block, SearchResultBlock::SongSearch);
    assert_eq!(
      app.view.search_selected_block,
      SearchResultBlock::SongSearch
    );
    assert_eq!(app.view.search_selected_tracks_index, Some(1));

    // Enter plays the highlighted station via the shared StartPlayback path.
    handler(Key::Enter, &mut app);
    match rx.try_recv().unwrap() {
      IoEvent::StartPlayback(None, Some(uris), Some(1)) => {
        assert_eq!(uris[1], "radio:https://b.example/two");
      }
      _ => panic!("expected a StartPlayback of the station uris"),
    }
  }

  #[test]
  fn radio_results_favorite_key_saves_selected_station() {
    use crate::core::user_config::UserConfigPaths;

    let dir = tempfile::tempdir().unwrap();
    let mut user_config = UserConfig::new();
    user_config.path_to_config = Some(UserConfigPaths {
      config_file_path: dir.path().join("config.yml"),
    });
    let (tx, _rx) = channel();
    let mut app = App::new(tx, user_config, Some(SystemTime::now()));
    app.state_path = Some(dir.path().join("state.yml"));
    app.active_source = Source::Radio;
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![station(
          "radio:https://ice1.somafm.com/groovesalad-128-mp3",
          "Groove Salad",
        )],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.view.search_selected_tracks_index = Some(0);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    let favorite_key = app.user_config.keys.like_track;
    handler(favorite_key, &mut app);

    assert_eq!(app.runtime_state.radio_stations.len(), 1);
    assert_eq!(
      app.runtime_state.radio_stations[0].url,
      "https://ice1.somafm.com/groovesalad-128-mp3"
    );
    assert_eq!(app.radio_stations().len(), 1);
    assert_eq!(
      app.status_message(),
      Some("Favorited radio station: Groove Salad")
    );
  }

  #[test]
  fn pressing_w_on_search_song_opens_add_to_playlist_picker() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    *app.user_mut() = Some(user_info("spotatui-owner"));
    *app.playlists_mut() = Some(Paged {
      total: 1,
      ..Default::default()
    });
    *app.all_playlists_mut() = vec![playlist_info(
      "37i9dQZF1DXcBWIGoYBM5M",
      "Owned Playlist",
      "spotatui-owner",
      false,
    )];
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![TrackInfo::from(&full_track(
          "0000000000000000000001",
          "Search Track",
        ))],
        offset: 0,
        limit: 1,
        total: 1,
        next: None,
        previous: None,
      }),
      ..Default::default()
    });
    app.view.search_selected_block = SearchResultBlock::SongSearch;
    app.view.search_selected_tracks_index = Some(0);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    handler(Key::Char('w'), &mut app);

    assert_eq!(
      app
        .pending_playlist_track_add
        .as_ref()
        .map(|pending| pending.track_name.as_str()),
      Some("Search Track")
    );
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::Dialog(DialogContext::AddTrackToPlaylistPicker)
    );
  }

  /// Issue #348 regression: `s` on a highlighted search-result track must
  /// toggle its saved/liked state, matching the track-table binding shown in
  /// the help menu ("Save track in list or table").
  #[test]
  fn pressing_s_on_search_song_toggles_saved_track() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![TrackInfo::from(&full_track(
          "0000000000000000000001",
          "Search Track",
        ))],
        offset: 0,
        limit: 1,
        total: 1,
        next: None,
        previous: None,
      }),
      ..Default::default()
    });
    app.view.search_selected_block = SearchResultBlock::SongSearch;
    app.view.search_selected_tracks_index = Some(0);
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    handler(Key::Char('s'), &mut app);

    match rx.try_recv().unwrap() {
      IoEvent::ToggleSaveTrack(uri) => {
        assert_eq!(uri, "spotify:track:0000000000000000000001");
      }
      _ => panic!("expected a ToggleSaveTrack for the selected search track"),
    }
  }

  /// panic-1 regression: a stale `selected_playlists_index` left over from a
  /// longer search page must not panic when a shorter page has since replaced
  /// it (the root-cause clamp lives in `infra/network/search.rs`; this test
  /// guards the handler-side defense in depth: `.get()` instead of `[..]`).
  #[test]
  fn pressing_shift_d_with_stale_index_past_shorter_playlist_page_does_not_panic() {
    let (_tx, _rx) = channel();
    let mut app = App::new(_tx, UserConfig::new(), Some(SystemTime::now()));
    app.set_search_results(crate::core::app::SearchResult {
      playlists: Some(Paged {
        items: vec![playlist_info(
          "37i9dQZF1DXcBWIGoYBM5M",
          "Only Playlist",
          "spotatui-owner",
          false,
        )],
        offset: 0,
        limit: 1,
        total: 1,
        next: None,
        previous: None,
      }),
      ..Default::default()
    });
    // Stale index from a previous, longer page — out of range for the page above.
    app.view.search_selected_playlists_index = Some(20);
    app.view.search_selected_block = SearchResultBlock::PlaylistSearch;
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    // Must not panic.
    handler(Key::Char('D'), &mut app);

    // Out-of-range index: the dialog is not opened (no-op), matching sibling
    // `.get()`-guarded handlers elsewhere in this file.
    assert!(app.view.dialog.is_none());
  }

  #[test]
  fn enter_on_song_search_without_results_starts_nothing() {
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    handler(Key::Enter, &mut app);
    handler(Key::Enter, &mut app);

    assert_eq!(
      app.view.search_selected_block,
      SearchResultBlock::SongSearch
    );
    assert!(rx.try_recv().is_err(), "no results means nothing starts");
  }

  #[test]
  fn enter_on_playlist_search_opens_the_track_table_in_the_search_context() {
    let (tx, _rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), Some(SystemTime::now()));
    // No public setter for search results: seeded directly.
    app.set_search_results(crate::core::app::SearchResult {
      playlists: Some(Paged {
        items: vec![playlist_info(
          "37i9dQZF1DXcBWIGoYBM5M",
          "Search Playlist",
          "spotatui-owner",
          false,
        )],
        offset: 0,
        limit: 1,
        total: 1,
        next: None,
        previous: None,
      }),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    handler(Key::Right, &mut app);
    handler(Key::Down, &mut app);
    handler(Key::Enter, &mut app);
    handler(Key::Enter, &mut app);

    assert_eq!(
      app.track_table.context,
      Some(TrackTableContext::PlaylistSearch)
    );
    assert_eq!(app.get_current_route().id, RouteId::TrackTable);
    assert_eq!(
      app.pending_playlist_open.as_deref(),
      Some("37i9dQZF1DXcBWIGoYBM5M")
    );
  }
}

#[cfg(all(test, feature = "youtube-video"))]
mod youtube_tests {
  use super::*;
  use crate::core::pagination::Paged;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use std::sync::mpsc::{channel, Receiver};

  fn youtube_row(id: &str) -> TrackInfo {
    TrackInfo {
      uri: Some(format!("youtube:{id}")),
      id: Some(id.to_string()),
      name: id.to_string(),
      generated_name: None,
      artists: vec![],
      album: String::new(),
      duration_ms: 0,
      album_id: None,
      artist_refs: vec![],
      is_playable: true,
      is_local: false,
      track_number: 0,
      explicit: false,
      image_url: None,
      release_date: None,
    }
  }

  fn youtube_app(source: Source) -> (App, Receiver<IoEvent>, tempfile::TempDir) {
    let page = |ids: &[&str]| {
      Some(Paged {
        items: ids.iter().map(|id| youtube_row(id)).collect(),
        total: ids.len() as u32,
        ..Default::default()
      })
    };
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(tx, UserConfig::new(), None);
    app.set_test_state_path(dir.path().join("state.yml"));
    app.set_active_source(source);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: page(&["song1", "song2", "song3"]),
      videos: page(&["clip1", "clip2"]),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);
    (app, rx, dir)
  }

  #[test]
  fn the_keys_of_the_search_results_reach_youtube_music_and_skip_the_podcast_pane() {
    use crate::core::plugin_api::{AlbumInfo, ArtistInfo};
    use crate::core::test_helpers::{
      app_on_youtube_music, youtube_music_events, youtube_music_track,
    };
    let (mut app, rx) = app_on_youtube_music(true);
    app.set_search_results(crate::core::app::SearchResult {
      tracks: Some(Paged {
        items: vec![youtube_music_track("song1", "Song One")],
        total: 1,
        ..Default::default()
      }),
      albums: Some(Paged {
        items: vec![AlbumInfo {
          id: Some("ytmusic:album:MPREb_1".to_string()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      artists: Some(Paged {
        items: vec![ArtistInfo {
          id: Some("ytmusic:artist:UC1".to_string()),
          ..Default::default()
        }],
        total: 1,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.push_navigation_stack(RouteId::Search, ActiveBlock::SearchResultBlock);

    // The pane is left from a Spotify search.
    app.view.search_hovered_block = SearchResultBlock::ShowSearch;
    for (key, block) in [
      (Key::Down, SearchResultBlock::AlbumSearch),
      (Key::Down, SearchResultBlock::SongSearch),
      (Key::Up, SearchResultBlock::AlbumSearch),
      (Key::Right, SearchResultBlock::PlaylistSearch),
      (Key::Down, SearchResultBlock::ArtistSearch),
      (Key::Up, SearchResultBlock::PlaylistSearch),
    ] {
      handler(key, &mut app);
      assert_eq!(app.view.search_hovered_block, block, "{key:?}");
    }

    for (block, keys) in [
      (SearchResultBlock::SongSearch, "sr"),
      (SearchResultBlock::AlbumSearch, "\nwD"),
      (SearchResultBlock::ArtistSearch, "\nwDr"),
    ] {
      app.view.search_hovered_block = block;
      app.view.search_selected_block = SearchResultBlock::Empty;
      handler(Key::Enter, &mut app);
      assert!(youtube_music_events(&rx).is_empty());
      for key in keys.chars() {
        let key = if key == '\n' {
          Key::Enter
        } else {
          Key::Char(key)
        };
        handler(key, &mut app);
        let block = &app.view.search_selected_block;
        assert_eq!(youtube_music_events(&rx).len(), 1, "{block:?} {key:?}");
      }
    }
  }

  fn uris(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| format!("youtube:{id}")).collect()
  }

  #[test]
  fn youtube_results_move_between_songs_and_videos_and_enter_plays_the_focused_list() {
    let (mut app, rx, _dir) = youtube_app(Source::YouTube);
    // A hover left from the Spotify grid counts as Songs.
    app.view.search_hovered_block = SearchResultBlock::AlbumSearch;
    app.view.search_selected_block = SearchResultBlock::AlbumSearch;
    app.view.search_selected_tracks_index = Some(2);

    handler(Key::Right, &mut app);
    assert_eq!(
      app.view.search_hovered_block,
      SearchResultBlock::VideoSearch
    );
    assert_eq!(app.view.search_selected_block, SearchResultBlock::Empty);

    handler(Key::Enter, &mut app);
    assert_eq!(
      app.view.search_selected_block,
      SearchResultBlock::VideoSearch
    );
    assert_eq!(app.view.search_selected_videos_index, Some(0));
    handler(Key::Down, &mut app);
    assert_eq!(app.view.search_selected_videos_index, Some(1));
    assert_eq!(app.view.search_selected_tracks_index, Some(2));

    handler(Key::Enter, &mut app);
    assert_eq!(
      App::take_started_playback_uris(&rx),
      Some((uris(&["clip1", "clip2"]), Some(1)))
    );

    handler(Key::Left, &mut app);
    assert_eq!(app.view.search_hovered_block, SearchResultBlock::SongSearch);
    assert_eq!(app.view.search_selected_block, SearchResultBlock::Empty);
    handler(Key::Enter, &mut app);
    handler(Key::Enter, &mut app);
    assert_eq!(
      App::take_started_playback_uris(&rx),
      Some((uris(&["song1", "song2", "song3"]), Some(2)))
    );
  }

  #[test]
  fn youtube_up_and_down_move_the_hover_until_a_list_is_selected() {
    let (mut app, _rx, _dir) = youtube_app(Source::YouTube);
    app.view.search_hovered_block = SearchResultBlock::SongSearch;

    handler(Key::Down, &mut app);
    assert_eq!(
      app.view.search_hovered_block,
      SearchResultBlock::VideoSearch
    );
    handler(Key::Up, &mut app);
    assert_eq!(app.view.search_hovered_block, SearchResultBlock::SongSearch);
  }

  #[test]
  fn the_selected_row_of_the_video_list_is_a_video() {
    let (mut app, _rx, _dir) = youtube_app(Source::YouTube);
    app.view.search_selected_block = SearchResultBlock::VideoSearch;
    app.view.search_selected_videos_index = Some(1);
    app.view.search_selected_tracks_index = Some(0);

    let row = selected_playable_rows(&app).and_then(|(rows, index)| rows.get(index));
    assert_eq!(
      row.and_then(|row| row.uri.as_deref()),
      Some("youtube:clip2")
    );
  }

  #[test]
  fn a_video_hover_counts_as_songs_on_another_source() {
    let (mut app, _rx, _dir) = youtube_app(Source::Spotify);
    app.view.search_hovered_block = SearchResultBlock::VideoSearch;
    app.view.search_selected_block = SearchResultBlock::VideoSearch;

    handler(Key::Down, &mut app);
    assert_eq!(
      app.view.search_hovered_block,
      SearchResultBlock::AlbumSearch
    );
    assert_eq!(app.view.search_selected_block, SearchResultBlock::Empty);
  }
}
