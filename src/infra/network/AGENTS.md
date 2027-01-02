### The IoEvent pump: account provider, source routing, three lanes, an auth gate

`runtime/pump.rs::start_tokio` drains IoEvents serially. The structural gates, all
worth knowing before adding an event:

- **Account provider**: `App::dispatch` wraps an account or catalog event for
  YouTube Music as `IoEvent::YtMusic`, which leaves the pump before every gate
  below (`ytmusic::dispatch::route`). `IoEvent::is_for_youtube_music` decides it
  by the `ytmusic:` prefix of the id, or, for an event with no id, by the library
  that the app holds. It ends in `_ => false`: an event with no entry goes to
  Spotify, and the compiler does not tell you. An event with an entry also needs
  an arm in `run` of `infra/ytmusic/dispatch.rs`, and one in `is_change` there
  when its order against other changes matters. The DJ sends `DjIndexLibrary`
  and `DjToolCall` wrapped by hand.
- **Source routing**: non-Spotify playback is routed by URI scheme *before* the
  Spotify handler, in this order: the Apple Music router (`applemusic:`; while
  Music owns playback it also takes the transports) → `route_queue_event` → `route_local_event`
  (`file:`) → `route_subsonic_event` (`subsonic:`) →
  `route_qobuz_event` (its lists, search and login) →
  `progressive_playback::route_event` (playback of `qobuz:` and `ytmusic:`) →
  `route_radio_event` (`radio:`) → `route_youtube_event` (`youtube:`) →
  `Network::handle_network_event`.
  This is what keeps `infra/network/` Spotify-only.
  With a decoded player or Spotify queue slot active, explicit local file and
  radio starts go directly to their destination after Apple Music. The
  destination retires the old sessions and queue slot once its replacement is
  ready. `CommitDecodedRestore` publishes a prepared local startup player on
  the pump if its generation is current. A radio startup restore delivers a
  prepared stream through the pump's join set and checks its request count
  before taking the output and publishing the session.
- **Claim gate**: before the routers, `start_playback_has_taker` drops a
  `StartPlayback` whose URI scheme (`core::queue::queue_item_source`) names no
  compiled-in source and that no Spotify session can take. The routers'
  foreign-start teardown arms therefore only run for a real source-to-source
  handoff.
- **Service lane**: `Network::runs_on_service_lane` lists events that run on a
  detached task so slow, source-agnostic work cannot head-of-line-block the serial
  pump. The service lane's `Network` is built with **no Spotify login**
  (`Network::new(None, ..)`) and must not touch `Network` state. A service-lane
  handler that needs Spotify (the Spotify lyrics) calls only the free funnel
  `requests::spotify_api_request_json_for`, which applies the shared rate window
  and the deadline, and falls back when that call fails.
  The pump also uses the service lane for a read-only `search_tracks` that
  resolves through YouTube Music or yt-dlp because its current Spotify session
  is absent. A new `GetLyrics` or `FetchCoverArt` aborts the previous one.
- **Detached playlist reads**: `GetLocalTracks` and `GetSubsonicTracks` run in a
  task of their own, so a slow folder does not hold up playback commands. They
  have no order against other events: a new read aborts the previous one, and
  the table epoch drops a stale result.
- **Spotify lane**: `IoEvent::runs_on_spotify_lane` lists slow Spotify work (the
  DJ crawl, the DJ tool calls, the sidebar and browse reads) that runs in order
  on one worker beside the pump, without the spinner (`App::dispatch` skips it),
  with a `Network` from `spotify_lane_network` (the pump's client, limits,
  fallback cache and rate gate, taken per event). In a rate-limit window the
  pump holds a gated lane event (`DjIndexLibrary`) back before the hand-off, so
  one flusher keeps the order; `DjToolCall` bypasses the gate and fails at once
  with the wait, inside its caller's 45 s timeout. Never a transport event, never one that writes `Network` state the pump
  reads (the login, the search limits). `IoEvent::runs_unordered_on_spotify_lane`
  marks the lane events with no order (the Home shelf reads): each runs in a
  task of its own. A detached task (the playlist sort and
  search walks) is the other way off the pump; it needs a staleness check of its
  own before it writes `App`.
- **Auth gate**: `Network::event_bypasses_spotify_auth` lists events whose handlers
  never need a Spotify session.
- **Replay**: `Network::event_is_transport` lists events that drive whoever owns
  the sink. One held back by a rate-limit window is stamped with the
  `PlaybackOwner` at deferral time, dropped at the flush when the owner changed,
  and otherwise re-sent on the pump's channel so the routers see it.
  A new IoEvent must be classified against all four lists and
  `is_for_youtube_music`. One exception skips the hold: while the
  Soloist engine is the target, the transports it serves over its loopback WebSocket (`soloist_ws_transport`) go through at once.

### Listening Party / sync

`src/infra/network/sync.rs` is pure WebSocket transport (`SyncMessage`,
`PartyConnection`); lifecycle logic lives in `src/infra/network/mod.rs`. Handlers
dispatch `StartParty` / `JoinParty` / `SetPartyControlMode` / `LeaveParty`;
`SyncPlayback` is fired by `App::on_tick` every 2s while hosting, not by a handler.

### Paginated results

Page caches are `ScrollableResultPages<Paged<T>>` (domain types from
`core/pagination.rs` - no rspotify `Page<T>` in `App` state; conversion lives in
`infra/network/mapping.rs`):

- Insert with `upsert_page_by_offset` - never `add_pages`, which repoints the
  visible index to the tail. Key and dedupe by `page.offset`.
- Caches may be sparse: next/previous targets adjacent *offsets*, not index ±1.
- Background prefetch carries a generation snapshot, re-checks it (plus table
  identity) after every await, and writes via `set_*_to_table_continuous()` -
  never by appending into `track_table.tracks`.
- When a page is already cached, render it synchronously from app state instead
  of routing through another async event.
- For playlist track tables, `playlist_track_table_id` is the table identity;
  `active_playlist_index` is sidebar selection state only.
