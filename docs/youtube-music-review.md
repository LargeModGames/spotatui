# YouTube Music and Spotify in spotatui

This review compares the Spotify and YouTube Music paths on `feat/youtube-music` at `ce3835ac` and covers the standalone `ytmusic` crate at `07f7451d`. The [user guide](youtube-music.md) covers setup. The separate `youtube` source continues to use yt-dlp and local playlists.

## Findings and fixes

1. **A channel change could mix account data.** The open playlist lived outside the parked library. A finished listen picked its recipient only when the background task ran. Switching channels now clears the old table and its pending requests, invalidates sidebar previews and drops a report if its original recipient changed.
2. **A fresh checkout required a sibling directory.** All three Cargo dependency declarations pointed at a local copy. The app, desktop shell and mobile core now lock the published version. The standalone changes need a local override until released.
3. **A late playlist page could clear the wrong loading marker.** Page offsets are shared across lists. The request now checks the playlist ID and generation before fetching and before touching the marker. Rejected page tokens force a fresh read. Repeated tokens cannot authorize edits on a partial list.
4. **Long playlists repeated work.** Browsing, reopening and starting playback fetched overlapping pages. The table also rebuilt all visible rows on each page. The shared cache and table measurements below cover these separately.
5. **Working service features were missing from the app.** Search dropped podcasts, Up next relied on Spotify's queue and party sync assumed Spotify. The table below describes the resulting behavior and remaining differences.

## Coverage by feature

| Area | What works | Evidence and limits |
| --- | --- | --- |
| Sign-in and library | YouTube Music guests can search, browse Discover, play, use radio and join a party. Signing in adds playlists, likes, albums, artists, podcasts and history. | [Provider state](../src/core/app/provider.rs) parks each library separately. Changing channel drops the old playlist, show and search results. [History](../src/infra/ytmusic/report.rs) checks the account at the start and end of a listen. |
| Search and links | Songs, artists, albums, playlists and shows share the same panes. A show opens its episode list. A podcast episode link can play directly. | [Catalog](../src/infra/ytmusic/catalog.rs) publishes the first answers before filling individual panes. [Mapping](../src/infra/ytmusic/map.rs) keeps full typed IDs, including when a queue lookup lacks the episode kind. A generic watch link may identify only a video. |
| Podcasts | Find and follow a show, browse more episodes and play a selected episode in context. The mobile app uses its existing tap-to-play behavior. | [Podcast handling](../src/infra/ytmusic/podcasts.rs) uses a browse ID for episodes and a playlist ID for saving. Missing release dates, descriptions and cloud resume points stay empty. Song likes, lyrics and automatic song radio exclude episodes. |
| Playlists | Create a private list, save or remove a list, add or remove a specific occurrence, search, sort, pin and sync. | [Edits](../src/infra/ytmusic/edits.rs) use server row IDs for duplicates. [Sync](../src/infra/playlist_sync/ytmusic.rs) reads the server before computing changes. Sorting the displayed rows does not rewrite the server order. |
| Playback | Pause, seek, skip, shuffle, repeat, queue, stop after this track, advance within a list and continue with radio. | [Progressive playback](../src/infra/progressive_playback/mod.rs) uses local audio output. [Up next](../src/core/app/queue.rs) shows up to 20 known rows after the personal queue. The list grows as more pages arrive. |
| Listening Party | Host or follow a room and share control. Each user selects the same provider before connecting. | [Room state](../src/core/app/party.rs) keeps its source across browsing changes. [Sync](../src/infra/network/mod.rs) validates the URI and avoids taking over a different player or a personal queue. The relay carries playback state. Each listener fetches their own audio. |
| Interfaces | The terminal, desktop and browser use the same Rust actions. Mobile uses the shared library, search and queue data. Lua, CLI, MCP and AI DJ accept YouTube Music IDs where supported. | [CLI](cli.md#spotify-and-youtube-music) playback uses the running player for YouTube Music. With a Spotify login the generic `playback` command still targets Spotify Connect. The mobile app has no party controls. |
| Provider-specific features | The active audio player keeps control when browsing switches. | Spotify Connect device transfer, Spotify folders and Spotify-specific catalog groupings have no equivalent in this integration. The app streams guest-playable AAC audio. Uploaded, member-only, region-blocked and live items are outside that playback path. |

## Standalone crate

The [ytmusic crate](https://github.com/LargeModGames/ytmusic) owns wire formats, account sessions and stream selection. spotatui owns the active source, row identity, page cache, playback state and controls.

- In `src/api/watch.rs`, queue responses that skip or reorder IDs could shift the metadata of every later track. Lookups now match the requested ID sequence, preserve duplicate requests and leave unknown IDs out. The normal ordered response takes a direct path.
- In `src/api/search.rs`, a mixed shelf could put a known video or episode into a song search. Each filter now excludes known mismatches. An absent type remains eligible because the service can omit it.
- Episode parsing in `src/parse/item.rs` keeps the unavailable flag. History in `src/api/history.rs` keeps the episode and its removal token. The link parser accepts episode browse links.
- Playlist response fields are scoped to `playlist` and `playlist_next`. They do not change unrelated browse calls, edit bodies or audio requests. Public playlist and podcast continuations can be exercised with the crate's ignored guest tests.

## Why a long playlist could feel slow

A fresh YouTube Music response carries the token for the following page. Guessing offsets or issuing all requests at once would lose rows. The previous table and player each walked the list, reopening started another walk, and the full responses repeated menu data for every song.

- The standalone crate requests fewer response fields on playlist reads. It keeps thumbnail, availability, rating, edit, feedback and continuation data.
- [Recent pages](../src/infra/ytmusic/pages.rs) share one in-flight request per retained page. A cancelled or failed request leaves the page retryable. The least recently used of four lists is evicted first. Each list caches up to 12 pages and expires 60 seconds after creation. Account lists and dynamic mixes bypass this cache.
- A 200 ms pause on a signed-in sidebar row can start the first page. There is one speculative read at a time. [Opening the table](../src/infra/ytmusic/library.rs) restores the contiguous prefix without a round trip and resumes at its first gap. The player can consume those pages without a delay between cached pages.
- Local changes invalidate affected pages. Channel changes and sign-out detach old requests from the new cache. A change made elsewhere can take up to a minute to appear on reopen. A sync can populate a cold cache from a complete read. Cached rows never authorize a removal.

## Local table cost

Each newly loaded page used to copy all previous tracks into the table and again into its display snapshot. The table now reuses the unchanged prefix, including all metadata. A changed row, shorter list or gap still replaces the affected rows. Display updates also avoid copying the position list on idle ticks.

The following Windows release measurements are medians of seven runs with 100 synthetic rows per page. They time the cumulative work of inserting the pages and updating the table snapshot after each insertion. Page construction, HTTP, JSON, rendering, audio and active account lookups are outside the timer. All runs already included the page cache and the earlier change to clone only the last active page.

| Rows | Before prefix reuse | After, during other build checks | After, other checks stopped |
| ---: | ---: | ---: | ---: |
| 500 | 2.30 ms | 1.22 ms | 0.68 ms |
| 1,400 | 12.64 ms | 5.25 ms | 2.40 ms |
| 5,000 | 118.26 ms | 30.54 ms | 18.01 ms |

The last column repeats the same optimized executable with the other review builds stopped. These timings depend on machine load.

To repeat the local measurement in PowerShell, use the same release profile overrides for each revision.

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = "false"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
$env:CARGO_PROFILE_RELEASE_OPT_LEVEL = "3"
cargo test --locked --release --no-default-features --features telemetry,tui,youtube-music --config 'paths=["../ytmusic"]' --lib measure_youtube_music_playlist_table -- --ignored --nocapture --test-threads=1
```

## Verification

Run the following from the spotatui root with the standalone crate checked out beside it.

```sh
cargo test --locked --no-default-features --features telemetry,tui,youtube-music --lib infra::ytmusic
cargo test --locked --features youtube-music,gui,ai-dj,mcp-server --config 'paths=["../ytmusic"]'
cargo test --locked --manifest-path ../ytmusic/Cargo.toml --features browser-login
```

The normal lockfiles resolve the published package. The `paths` override exercises local crate changes before their release. After a release, update the root, desktop and mobile core lockfiles together.

The loopback tests check request counts, row order, missing and duplicate entries, account changes, rejected tokens and retry behavior. A 1,400-row test uses 14 pages on first open, restores 1,200 rows synchronously and makes two requests to finish reopening. A concurrent table and player read uses one request per retained page.

For live comparisons, warm the sign-in and sidebar first. Measure from opening the playlist to the first 100 rows in app state, then to the final row. Check each provider against its own row count and compare repeated runs. Report uncached opens, first-page previews and complete reopens separately. A preview moves network work before the click. These measurements exclude startup, terminal paint, GUI serialization and audio startup. Network results vary with the service and connection.

Two tests that use Unix file URIs fail on Windows even on the unchanged branch, `infra::local::tests::uri_round_trip` and `infra::network::dj::tests::play_now_requests_an_off_screen_track_without_claiming_it_started`. The all-sources Windows run excluded those two tests. The YouTube Music run above needs no exclusions. A headless build with MCP and neither frontend also has unused listener code under strict Clippy, including when built without YouTube Music.

The desktop scenarios use a simulated bridge. The room tests use relay messages and a player without an audio device. They do not measure two real clients staying in sync. A mobile type check or cross-build does not exercise sign-in or playback on a phone.
