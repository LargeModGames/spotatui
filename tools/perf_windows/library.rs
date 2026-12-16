// Included only in disposable benchmark copies after prepare_frontend.
{
  use crate::core::{pagination::Paged, plugin_api::TrackInfo};

  let state = app.clone();
  tokio::spawn(async move {
    for (command, size) in [("populate", 20_000usize), ("replace", 50), ("release", 0)] {
      while !std::path::Path::new(command).exists() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
      }
      let mut app = state.lock().await;
      app.spotify_connected = true;
      // Enable the library view without scheduling polls against a missing session.
      app.is_fetching_current_playback = true;
      app.saved_tracks_mut().clear();
      app.liked_song_ids_set_mut().clear();
      for offset in (0..size).step_by(50) {
        let items: Vec<TrackInfo> = (offset..offset + 50)
          .map(|i| {
            serde_json::from_value(serde_json::json!({
              "uri": format!("spotify:track:{i:022}"),
              "name": format!("Song {i}"),
              "artists": ["Artist"],
              "artist_refs": [{"name": "Artist", "id": "art1"}],
              "album": format!("Album {}", i / 13),
              "album_id": format!("{:022}", i / 13),
              "duration_ms": 180000, "id": format!("{i:022}"),
              "is_playable": true, "is_local": false, "track_number": 1,
              "explicit": false, "image_url": null, "release_date": "2020-03-24"
            })).unwrap()
          })
          .collect();
        app.liked_song_ids_set_mut().extend(items.iter().filter_map(|row| row.id.clone()));
        app.saved_tracks_mut().upsert_page_by_offset(Paged {
          items,
          offset: offset as u32,
          limit: 50,
          total: size as u32,
          next: (offset + 50 < size).then(|| "next".into()),
          previous: None,
        });
      }
      app.set_saved_tracks_to_table_continuous();
      #[cfg(feature = "tui")]
      if command == "populate" {
        use crate::core::app::{ActiveBlock, RouteId};
        app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
      }
      app.note_display_changes();
      std::fs::write(format!("{command}.done"), "").unwrap();
    }
  });
}
