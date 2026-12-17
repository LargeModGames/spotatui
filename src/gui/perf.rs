//! Offline workloads shared by the desktop and mobile bridges.
use super::{covers::CoverLinks, protocol};
use crate::core::{
  app::{App, TrackTableContext},
  pagination::Paged,
  test_helpers::{measure, perf_tracks},
};

fn populate_liked(app: &mut App) {
  let rows = perf_tracks(20_000);
  for (page, chunk) in rows.chunks(50).enumerate() {
    app.saved_tracks_mut().upsert_page_by_offset(Paged {
      items: chunk.to_vec(),
      offset: page as u32 * 50,
      limit: 50,
      total: rows.len() as u32,
      next: (page < 399).then(|| "next".into()),
      previous: None,
    });
  }
  app
    .liked_song_ids_set_mut()
    .extend(rows.iter().filter_map(|row| row.id.clone()));
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_growing_table() {
  let rows = perf_tracks(5_000);
  measure("saved_growth_5k", 1, || {
    let mut app = App::default();
    app.reset_saved_tracks_view();
    for (index, items) in rows.chunks(50).enumerate() {
      app.store_saved_tracks_page(Paged {
        items: items.to_vec(),
        offset: index as u32 * 50,
        limit: 50,
        total: rows.len() as u32,
        next: (index < 99).then(|| "next".into()),
        previous: None,
      });
      app.refresh_saved_tracks_table();
      app.note_display_changes();
    }
    assert_eq!(&app.track_table.tracks[..], &rows);
  });
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_liked_snapshot() {
  let mut app = App::default();
  let sent = app.display_revisions();
  populate_liked(&mut app);
  app.set_saved_tracks_to_table_continuous();
  app.note_display_changes();
  measure_snapshot("liked_snapshot_20k", &app, &sent);
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_playlist_snapshot() {
  let mut app = App::default();
  let sent = app.display_revisions();
  app.set_track_table(perf_tracks(20_000), TrackTableContext::SubsonicPlaylist);
  app.note_display_changes();
  measure_snapshot("playlist_snapshot_20k", &app, &sent);
}

fn measure_snapshot(name: &str, app: &App, sent: &crate::core::app::DisplayRevisions) {
  let covers = CoverLinks::default();
  let snapshot = || {
    protocol::diff(sent, app, app.language())
      .iter()
      .map(|message| protocol::encode(message, &covers).len())
      .sum::<usize>()
  };
  println!("{name} bytes={}", snapshot());
  measure(name, 1, snapshot);
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_large_library() {
  let mut app = App::default();
  populate_liked(&mut app);
  measure("background_page_20k", 100, || {
    app.refresh_saved_tracks_table()
  });
  assert_eq!(app.library().saved_tracks.index, 399);
  app.set_saved_tracks_to_table_continuous();
  app.note_display_changes();
  assert_eq!(app.liked_marks_view().len(), 20_000);
  measure("refresh_20k", 1000, || app.note_display_changes());
  measure("search_20k", 1, || {
    assert!(app.try_search_saved_tracks_from_cached_pages("artist song 1999"));
    assert_eq!(app.track_table.tracks.len(), 12);
  });
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_bridge() {
  let mut app = App::default();
  let covers = CoverLinks::default();
  let sent = app.display_revisions();
  app.set_track_table(perf_tracks(2_000), TrackTableContext::SubsonicPlaylist);
  app.note_display_changes();
  let messages = protocol::diff(&sent, &app, app.language());
  let table = messages
    .iter()
    .find(|m| matches!(m, protocol::ServerMessage::TrackTable { .. }))
    .unwrap();
  assert!(protocol::encode(table, &covers).contains("Song 1999"));
  measure("table_json_2k", 1, || protocol::encode(table, &covers));
  let screen = protocol::visualizer_screen(&[0.4; 150], &[0.2; 2205]);
  measure("screen_json", 100, || protocol::encode(&screen, &covers));
  measure("tick_json", 1000, || {
    protocol::encode(&protocol::tick(&app), &covers)
  });
}

#[test]
#[ignore = "offline performance benchmark"]
fn perf_loaded_views() {
  use crate::core::app::{
    BrowseItem, BrowsePage, BrowseShelf, DiscoverPlaylist, DiscoverShelf, QueueState, SearchResult,
  };
  use crate::core::plugin_api::PlayableInfo;
  use crate::core::test_helpers::playing_with_art;

  let mut app = App::default();
  app.current_playback_context = Some(playing_with_art(
    "0000000000000000000001",
    "https://i.scdn.co/image/cover",
  ));
  app.note_display_changes();
  measure("refresh_playing", 100, || app.note_display_changes());
  let browse = BrowsePage {
    uri: "spotify:page:abc".into(),
    title: "Test page".into(),
    color: None,
    shelves: (0..20)
      .map(|s| BrowseShelf {
        title: format!("Shelf {s}"),
        items: (0..24)
          .map(|i| BrowseItem {
            uri: format!("spotify:playlist:{s:011}{i:011}"),
            name: format!("Playlist {s}-{i}"),
            subtitle: Some(format!("Description of playlist {s}-{i}")),
            image_url: Some(format!("https://i.scdn.co/image/{s:020}{i:020}")),
          })
          .collect(),
      })
      .collect(),
  };
  let discover = (0..10)
    .map(|s| DiscoverShelf {
      title: format!("Shelf {s}"),
      playlists: (0..12)
        .map(|i| DiscoverPlaylist {
          uri: format!("spotify:playlist:{s:011}{i:011}"),
          name: format!("Playlist {s}-{i}"),
          description: Some(format!("Description {s}-{i}")),
          image_url: Some(format!("https://i.scdn.co/image/{s:020}{i:020}")),
        })
        .collect(),
    })
    .collect();
  app.end_discover_fetch(Some(discover));
  assert!(app.end_browse_page_fetch(0, Some(browse)));
  app.note_display_changes();
  measure("refresh_shelves", 100, || app.note_display_changes());
  let tracks = perf_tracks(2000);
  app
    .liked_song_ids_set_mut()
    .extend(tracks.iter().step_by(2).filter_map(|t| t.id.clone()));
  for n in [50, 2000] {
    app.set_search_results(SearchResult {
      tracks: Some(Paged {
        items: tracks[..n].to_vec(),
        total: n as u32,
        ..Default::default()
      }),
      ..Default::default()
    });
    app.note_display_changes();
    measure(&format!("refresh_search_{n}"), 20, || {
      app.note_display_changes()
    });
  }
  app.set_search_results(SearchResult::default());
  for n in [20, 2000] {
    app.set_spotify_queue(Some(QueueState {
      currently_playing: None,
      queue: tracks[..n]
        .iter()
        .cloned()
        .map(PlayableInfo::Track)
        .collect(),
    }));
    app.note_display_changes();
    measure(&format!("refresh_remote_queue_{n}"), 20, || {
      app.note_display_changes()
    });
  }
}
