### The DJ: lanes, guards, and the avoid-library filter

The tool surface is defined once - `src/infra/dj/tools.rs::TOOLS` (18 tools). MCP
publishes it verbatim; the in-TUI brain renders only the rows with `dj: true`
(`dj_tools`, `parse_dj_call`): the library, playlist and device tools are
MCP-only, because an agent there acts on the user's request. Their writes go
through `app.apply(Action::…)`, so the pump and the auth gate handle them; a
write without a session answers an error instead of a silent no-op. Batches
are capped at `WRITE_BATCH`, and `remove_from_playlist` is the one
`destructive` tool (MCP `destructiveHint`, so the client confirms it).

- **Lanes**: `AskDj` / `DjTopUp` run on the service lane (a brain call can take
  minutes; they touch only `App` and use `dispatch_without_spinner` - plain
  `dispatch` would pin the global spinner for the whole call). `DjToolCall` /
  `DjIndexLibrary` usually run on the ordered Spotify lane beside the pump, so
  `queue_tracks(exclude_owned)` finds the index a crawl ahead of it built. When
  the pump has no Spotify session, a `search_tracks` runs on the service
  lane with the caller's original deadline, including time before it launches
  yt-dlp. `DjToolCall` bypasses the
  auth gate so an unauthenticated MCP caller gets a diagnosable error instead of
  a dropped oneshot; `DjIndexLibrary` does not.
- **Calls without catalogue work**:
  `DjToolCall::needs_network` reads the URIs, so a `play_now` or `queue_tracks`
  of other sources' URIs is answered in the executor on a `Network` with no
  client, with no session needed. `exclude_owned` only checks the tracks of
  Spotify and of a signed-in YouTube Music.
  Without a session, `needs_spotify_session` still lets through what YouTube
  Music or yt-dlp can answer: `search_tracks` (yt-dlp results with
  Spotify library ownership marked unknown) and named `queue_tracks` items.
  A call whose caller already timed out (`responder.is_closed()`) runs nothing.
- **Two account providers**: `provider_of(id)` picks one, and a `ytmusic:` item
  never takes the Spotify lane. A name goes to Spotify, then to YouTube Music
  while `App::tools_search_youtube_music` allows it, then to yt-dlp. One write
  never mixes the tracks of two providers. Each provider has its own playlist
  index (`DjState::index_mut`); the YouTube Music crawl is
  `YtMusic(DjIndexLibrary)` and runs in its own task, because its client sends
  12 calls at once and then three per second, and a tool call can time out before
  the crawl ends.
  A `queue_tracks(exclude_owned)` that finds this crawl running waits for it.
  `like_tracks` runs as `YtMusic(DjToolCall)` between the other changes of the
  account and sets the asked state (`ytmusic::set_like`): a toggle would take an
  older like that still waits back. `list_playlists` reads the playlists first
  when that source was not on screen yet, and tells when it cannot.
- **Turn guards**: `DjTurn::is_current` requires `thinking` and a matching
  generation and turn sequence. Refills also require auto-queue on and neither
  external Spotify Connect nor Apple Music owning playback. Only the matching
  `turn_seq` may clear `dj.thinking`. Without it, an abandoned turn clears its
  replacement's flag and the top-up fires a duplicate refill.
- **The filter is two gates, both needed**: `resolve_suggestions` rejects on the
  *name the model gave* before paying for a search; `reject_owned_tracks` rejects
  on the *resolved track ID* afterwards (the only gate that sees `uri` entries).
  Rejections go in `ResolveReport::in_library` - never `duplicates` (wrong words
  for the user), never `unresolved` (tells the model a real track doesn't exist).
- **The filter is OFF by default everywhere** (`behavior.dj_avoid_library:
  false`). The in-TUI difference is *ownership*: once the listener toggles it on
  (Ctrl+O), `agent::apply_policy` forces `exclude_owned` onto every
  `queue_tracks` whether or not the model asked. Over MCP the agent decides per
  call; `search_tracks` only *marks* results `owned`; `play_now` is never filtered.
- **Where the crawl runs is a latency decision**: `search_tracks` never crawls
  inline - it answers from Liked Songs, dispatches `IoEvent::DjIndexLibrary`, and
  reports `ownership_complete: false` (seconds of pagination inside a tool call
  would hold every tool call behind it on the lane). A 429 fails the crawl
  instead of caching a short index, because a cached index is never crawled
  again. `queue_tracks(exclude_owned)` is the
  one caller that crawls inline via `dj_library_index`, and refuses the call
  outright if the crawl fails: it was asked for a guarantee.
- The taste brief is aggregates and names only - no timestamps, IDs, or identity.
  That is a privacy property, not a token optimization.
