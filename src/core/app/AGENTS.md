### The `core/app/` module folder

The `App` struct stays **flat** - all fields declared once in
`src/core/app/mod.rs`, plus the presentation fields grouped in `App.view` - and its
methods are split across sibling modules by concern, each with its own `impl App`
block. The boundaries are organizational, not architectural.

Rules when working in here:

- **Child modules open with `use super::*;`** and declare no other top-level
  imports; all external imports live in `mod.rs`. When a type is only importable
  under a feature that does not gate the function, use a **function-local** `use`
  instead of adding a top-level import.
- **A private helper called from a sibling module needs `pub(super)`**; one reached
  from `tui/` or `infra/` needs `pub(crate)`. Private *fields* need nothing - they
  are declared in `mod.rs` and visible to all descendants.
- New `impl App` methods go to the concern module that owns that state, not `mod.rs`.
- **Feature-gate the method body, not the call site**, when a predicate must exist
  in every build: `#[cfg(any(...))] { … } #[cfg(not(any(...)))] { false }` inside
  one ungated `fn` (see `queue_owns_playback`), so callers never need their own `#[cfg]`.
- **Presentation state lives in `App.view: ViewState`** (`core/app/view.rs`): cursor
  and selection indices (the track table, search, Recently Played and sidebar
  cursors included), scroll offsets, edit buffers, focus, popup flags, the help
  pager, the terminal viewport. Handlers and draw functions write `app.view.<field>`
  freely and the handler-write ratchet skips those chains. A producer outside `tui/`
  and `core/app/` (a network or source handler, a script effect, the CLI) that
  resets or clamps a cursor is counted by `view_writes_outside_tui`, which may only
  fall: a producer that replaces a list resets its cursor through an `App` method
  (`set_track_table`, `set_search_results`), never by writing `view` itself. A
  new field goes in `view` only if it is presentation state; a pending operation,
  or anything a second frontend would also need, stays on `App`.

Tests are colocated (`#[cfg(test)] mod tests`) in most - not all - modules. Shared
fixtures are `pub(super) fn`s in `test_support.rs`, imported as
`use crate::core::app::test_support::*;`.

### Two account libraries (`provider.rs`)

- The library fields of `App` (playlists, liked songs, albums, artists, Recently
  Played, Discover) hold one provider at a time, `App::library_source`. The other
  one waits in `ParkedLibrary`, and a change of the browse source swaps them.
- A background task takes `lock_library(Source::…)`, never a plain `app.lock()`,
  before it reads or writes these fields: the other provider can be live. With
  the lock held, use `App::with_library`. A task that uses none of these fields,
  or only `App::user_of`, takes the plain lock: a library lock swaps every field
  twice.
- Never call `App::apply` or `note_display_changes` while a task holds the
  library of the other provider: they publish what the live fields hold.
- A new field that belongs to one account, or the cursor of such a list in
  `App.view`, goes into the `account_library!` list. Without that, the two
  accounts share it.

### Playback ownership

- A decoded start (Local/Subsonic/Qobuz/Radio/YouTube/YouTube Music) **parks** librespot when
  spotatui owned the sink (the active Connect device, a Spotify queue slot, a
  failed backend) and only **pauses** it otherwise (an idle device under a
  phone, a decoded queue slot over a Spotify context). A paused librespot keeps
  the native flag true, so driving it directly resumes the wrong player.
- A park (`App::release_native_for_decoded`, then `App::park_native_backend`)
  shuts librespot down, removes it from `App` and sets the private
  `native_parked` marker; the Spotify context and the recovery snapshot stay.
  A shut-down player never resumes. An explicit Spotify start (unless another
  device plays the cached playback), a queued Spotify item, Enter on the
  parked device row, or a bare resume while the parked device held the
  playback (`App::native_parked_here`) sends a reacquire request
  (`App::reacquire_parked_backend`), and the recovery loop rebuilds the
  backend and replays. Without the marker, a start after a park reaches the
  Web API and the saved-device retry, which can start the phone. The rebuild
  install refuses a new player while parked under a decoded owner
  (`App::accept_rebuilt_native_backend`). Any other transport on the parked
  device answers "Press play to resume Spotify", or "Reconnecting native
  streaming…" once its rebuild is pending.
- A decoded start claims the sink (`App::claim_decoded_sink`) before it pauses
  librespot, and `active_decoded_source()` reads the claim. Local file and
  radio starts keep the current decoded owner while they prepare the new
  decoder. Once set, the claim survives a lost output device until the
  source's queue runs out (the driver's teardown, the queue's exhausted-context
  resume) or an explicit Spotify start reaches `Network::start_playback`.
  A bare resume leaves the claim in place.
- Every hand-over of the sink away from librespot goes through
  `App::pause_native_playback` (the park calls it too), never a bare
  `player.pause()`: it clears the native play intent with the pause, so a
  backend rebuild under the new owner comes back idle instead of restoring
  Spotify over it. A path that loads librespot again afterwards re-arms the
  intent (`play_queued_spotify`, `resume_native_shuffle_session`), or the stall
  watchdog disarms on the false intent and a stalled load never rebuilds.
- The decoded *queue* path claims the sink as well (`release_librespot`).
  `resume_or_finish` releases that claim only where no decoded context resumes
  (nothing suspended, a Spotify context, a lost device). A resumed decoded
  context keeps it: only `start_*_queue` (`publish` of the progressive
  session) sets the claim, `play_index` does not.
- A native entry point asks one of two predicates before it drives librespot.
  `App::native_should_drive()` is false under an Apple Music or decoded owner
  and true under a Spotify queue slot, whose track librespot plays.
  `App::native_context_should_drive()` is also false under any queue slot; it
  guards the paths that restore or continue the *cached* context (the restore,
  the end-of-track continuation, the shuffle-session handlers). The recovery
  rebuild itself is never refused: every sender removes the player before it
  sends, so a refusal there loses the backend for the process.
- While the native queue slot owns the sink, `current_playback_context` names the
  *suspended* context's track. Inside `core/app/`, resolve the playing *track*
  through `App::playing_item()` (`core/app/playback_routing.rs`): it answers
  with the slot's `TrackInfo` (`uri`, `album_id`, `artist_refs`; a slot has
  no play context) and refuses a decoded owner. Outside `core/app/` read the
  `PlaybackSnapshot` (`infra/media_metadata.rs`), never the field:
  `direct_playback_context_reads` counts every other reader and may only fall.
- Radio is in `active_decoded_source` but deliberately out of
  `active_queueable_decoded_source` (repeat/shuffle) and
  `active_source_position_ms` (seek).

### Errors

- Nothing else clears `api_error`. `update_on_tick` retires it once the
  lifetime passes, handing the text to the status bar only when the error frame
  is the current screen, so a frontend with no dismissal gesture does not latch
  the first failure forever. The CLI never ticks, so its latch is intact.
- Demote a site to `set_error_status_message` only when all three hold: it
  fires from the tick or a self-refreshing retry loop (so every retry restamps
  the lifetime and the backstop can never win), it is provably unreachable as a
  CLI exit signal, and the failed operation is bookkeeping rather than the thing
  the user asked for. Two sites qualify today: `flush_state_save`, which
  latches its report to once per failure run, and the GUI's `visualizer.yml`
  check (`apply_visualizer_look`), whose `LookFile` reports a read only when
  its text or error changed. Repeating either report at the retry
  rate would hold `status_message_is_error` and silently drop every ordinary
  status message for the rest of the session.
