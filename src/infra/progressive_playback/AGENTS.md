### The progressive session (Qobuz and YouTube Music)

- One session, `App::progressive_playback`, plays the tracks of every source
  whose files play while they download. `Provider` holds what differs: how a
  track is opened, its quality setting, its errors. A new source of this kind is
  a new `Provider` variant, never a second session.
- The session is published at once with `advancing` set, and the fetch runs off
  the pump behind a `fetch_id` guard. A superseded stream is dropped, which
  cancels its download.
- Move the index through `begin_index`, under the lock that chose the row: a
  list can grow at any time, and a row number from an earlier lock can be wrong.
- `ahead.rs` opens the next track 30 seconds before the end and puts it behind
  the playing one in the sink. `take_started` makes it the current track when it
  plays, so each code path that reads or moves `index` calls it first. Every
  change of what comes next (shuffle, repeat, an item in the native queue) takes
  the waiting track back.
- `list.rs` (YouTube Music) starts a session from the URI of a playlist, an
  album or an artist. The clicked track plays at once, and the list loads behind
  it page by page. `list` numbers the start: a page of an older start is dropped.
  With `behavior.streaming_autoplay`, a radio goes on after the last track.
- A track that its source calls unavailable is stepped over, five in a row at
  most. Any other failure ends the session.
