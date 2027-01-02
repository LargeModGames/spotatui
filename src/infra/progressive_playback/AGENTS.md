### The progressive session (Qobuz and YouTube Music)

- One session, `App::progressive_playback`, plays the tracks of every source
  whose files play while they download. `Provider` holds what differs: how a
  track is opened, its quality setting, its errors. A new source of this kind is
  a new `Provider` variant, never a second session. The cargo feature
  `progressive-playback` comes with `qobuz` or `youtube-music`; never enable it by
  hand.
- The session is published at once with `advancing` set, and the fetch runs off
  the pump behind a `fetch_id` guard. A superseded stream is dropped, which
  cancels its download.
- Move the index through `begin_index`, under the lock that chose the row: a
  list can grow at any time, and a row number from an earlier lock can be wrong.
  The resume after the native queue holds one lock from the take of
  `queue_suspended` to `begin_index`. End the session with
  `App::end_progressive_session`.
- Start rows that are already known with `start_tracks`, never through the track
  table: the session restore has thousands of them.
- `tracks` is a `SharedTracks`, so a snapshot for the session file takes no copy.
  The file is written again at once for a change of the rows, the track or the
  pause, for a backward seek and for a clean exit, but only each 30 seconds for
  plain progress (`core/persisted_playback.rs`).
- `ahead.rs` opens the next track 30 seconds before the end and puts it behind
  the playing one in the sink. `take_started` makes it the current track when it
  plays, so each code path that reads or moves `index` calls it first. Every
  change of what comes next (shuffle, repeat, an item in the native queue) takes
  the waiting track back.
- `list.rs` (YouTube Music) starts a session from the URI of a playlist, an
  album or an artist. The clicked track plays at once, and the list loads behind
  it page by page. `list` numbers the start: a page of an older start is dropped.
  With `behavior.streaming_autoplay`, a radio goes on after the last track.
- Change the rows of a live session only through `list::change_rows`. It also
  moves the row that the session resumes after the native queue.
- A track that its source calls unavailable is stepped over, five in a row at
  most, and backward after Previous (`backward`). At that limit or at the first
  row, the way turns back to the row that played. When no next row is there yet,
  the session waits for one (`wants_row`), from the list or from the radio. After
  any other failure (`has_failed`) the session keeps its list and waits: silent,
  paused where the track starts, and with `advancing` set, so nothing goes on by
  itself. Play opens the track again, and Next and Previous leave it.
- A session with no `fetch` and no `tempfile` counts as failed, unless it waits
  for a row or the native queue has the sink. Only a failed open clears `fetch`
  alone: any other code sets `tempfile`, `wants_row`, `suspended` or the next
  `fetch` under the same lock.
- During a load the sink still has the track before. Read the pause and the
  position through `is_paused` and `restore_point`, never from `player`, and
  change them through `set_paused` and `seek`.
- A list that still grows does not repeat: take the next row from `next_row`. After the native queue, `row_after_queue` can give the row behind
  the last one: `begin_index` then waits for it.
- A list start loads before it takes the sink. `requested_start_is_current` says
  if the user asked for something else since; the end of a track is not such a
  request.
