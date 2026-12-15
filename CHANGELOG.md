# Changelog

## [Unreleased]

## [v0.50.0] 2026-12-12

### Added

- **Arrow keys and one Tab stop on the Stats period tabs**: the period tabs on the GUI's Stats page now follow the WAI-ARIA tabs pattern. Left and Right arrows on a focused tab step through the periods, wrapping at both ends like `[` and `]`, and focus follows the selection. Only the selected tab is a Tab stop, so the tab list takes one Tab instead of five. `[` and `]` still cycle the period, and if a period tab has focus, focus now moves to the newly selected tab with them. Row navigation and clicks are unchanged ([#1030](https://github.com/LargeModGames/spotatui/issues/1030)).
- **Clear the queue in the GUI**: A Clear button next to “Next in queue” empties the queue while the current song keeps playing ([#1055](https://github.com/LargeModGames/spotatui/issues/1055)).
- **Copy a playlist link in the GUI**: Spotify playlist pages get the same Copy link button as album pages. It copies the playlist's open.spotify.com link ([#1056](https://github.com/LargeModGames/spotatui/issues/1056)).
- **Kanagawa theme**: `preset: "Kanagawa"` under `theme:` in `config.yml` (or the Theme row in Settings) switches every colour to the Wave palette of [Kanagawa](https://github.com/rebelot/kanagawa.nvim), ink blues on a dark sumi background, next to the existing presets ([#3](https://github.com/LargeModGames/spotatui/issues/3)).
- **Streaming audio cache limit**: cap the native streaming audio cache with `behavior.streaming_audio_cache_limit` (`1G` or `512M`; empty or `0` for unlimited) ([#957](https://github.com/LargeModGames/spotatui/issues/957)).
- **A play button on each song in the GUI search results**: when you point at a song row on the search page, a play button shows over its cover. One click plays the song, for every source. Before, only a double-click on the row played it.
- **MilkDrop presets on the visualizer screen**: builds with the `milkdrop` cargo feature press `m` to play MilkDrop presets through the tidewarp engine, with shader presets on the GPU, drawn as real pixels in terminals with Kitty or Sixel graphics. `[` and `]` change the preset, and every `.milk` and `.milk2` file in `~/.config/spotatui/milkdrop` plays next to the six built-in presets. JPEG, PNG and TGA images in that folder go to the shader presets that sample them by file name.
- **Reconnect native streaming with `F8`**: press `F8` (rebindable as `reconnect_native_streaming`) to rebuild the native Connect device after a start or a recovery gave up, or to restart Soloist when it is the engine. Presses are ignored while a rebuild is already in flight, and the startup failure message now names the key instead of telling you to restart spotatui.

### Changed

- Add a test that every theme preset keeps its name through a config save and load ([#1022](https://github.com/LargeModGames/spotatui/issues/1022)).
- **Announcement feed filtering is tested**: the rules that decide which announcements show are now a pure function with tests. No behavior change ([#1026](https://github.com/LargeModGames/spotatui/issues/1026)).
- **GUI tooltips on the player bar and history buttons**: the player bar's icon buttons and the Back/Forward arrows show their name on hover; the lyrics, queue, mini player and full screen tooltips also name their key ([#1060](https://github.com/LargeModGames/spotatui/issues/1060)).
- **New logo and app icon**: the mark is now an amber 45 rpm record adapter, in the accent colour of the desktop app. The desktop app, the mobile app and the README use it, and the old green logo is gone.
- **The minimum Rust version is 1.95**: the librespot fork 0.8.10 needs it. A build from source with an older Rust stops with a version error; the release binaries are not affected.
- **YouTube search finds songs through YouTube Music**: search results, playlist sync and the AI DJ now get songs from YouTube Music's own search, with the real artists, album and exact duration, and without the start of a `yt-dlp` process. Only songs are shown, not music videos or other uploads. When YouTube Music cannot answer, spotatui searches with `yt-dlp` as before. When YouTube Music rate limits spotatui, the search stops and says so. A song that you add to a saved YouTube playlist keeps every artist, its album and its cover. Rows saved earlier with a video title such as "Artist - Song" show the song title and its artists.
- **YouTube search and playback now skip automatic yt-dlp config loading**. This prevents download settings from skipping a video or changing its audio output. If your yt-dlp config sets `--cookies-from-browser` or `--proxy`, pass each option and its value in `SPOTATUI_YTDLP_ARGS`. A missing or empty audio file now reports a download error even if yt-dlp exits successfully.
- **Unused GUI strings removed**: removed 11 unused GUI strings left from the old Discover range picker ([#1051](https://github.com/LargeModGames/spotatui/issues/1051)).

### Removed

- **The `M` list jump**: `M` selected the middle of the rows that were loaded, which in a paged list is the middle of one page. `H` and `L` still jump to the top and the bottom. Mirroring a playlist moves from `m` to `M`.

### Fixed

- **Native playback on Windows follows a change of the default output device**: switching to other headphones moves the sound to them ([#1014](https://github.com/LargeModGames/spotatui/issues/1014)).
- **Text Emphasis off now covers plugin screens and popups**: with bold/italic text styling turned off, a Lua plugin screen's title, its selected list row and plugin lines that ask for bold or italic were still drawn bold or italic. They now follow the setting, and their colors are unchanged ([#1018](https://github.com/LargeModGames/spotatui/issues/1018)).
- **`H` and `L` move the cursor on Discover**: the help menu lists them as the keys that jump to the first and last row of a list, but the Discover (Made For You) page ignored them. They now select the first and last playlist across all shelves, and do nothing on an empty page ([#1019](https://github.com/LargeModGames/spotatui/issues/1019)).
- **GUI Search reads out "No results found"**: screen readers now announce when a search finds nothing, the same way they announce "Searching…" ([#1029](https://github.com/LargeModGames/spotatui/issues/1029)).
- **Stop After Current Track is hidden without a Spotify session**: the setting only works with native Spotify streaming, so the row no longer shows when you have no Spotify login ([#1032](https://github.com/LargeModGames/spotatui/issues/1032)).
- **Turn off remote announcements in the GUI**: the GUI's Settings page now has the Remote Announcements switch under Integrations that the terminal UI already had ([#1034](https://github.com/LargeModGames/spotatui/issues/1034)).
- **The back key now clears a confirmation dialog's state when it closes it**: closing a dialog with `q` only removed it from the screen, so on macOS the keep-shortcut prompt came back every time `,` was pressed. `q` now does what Esc does ([#1036](https://github.com/LargeModGames/spotatui/issues/1036)).
- **Recap and announcement popups take their own keys**: `d` on the monthly recap popup now turns the popup off instead of opening Devices, `o` opens the recap instead of jumping to the playing context, and Space dismisses the announcement popup instead of toggling playback ([#1040](https://github.com/LargeModGames/spotatui/issues/1040)).
- **Listening Party key without Spotify**: the key opened a popup that could not host or join. Without a Spotify session it now says that a session is needed. A party that is already running still opens ([#1041](https://github.com/LargeModGames/spotatui/issues/1041)).
- **Copying a song or album link says so**: `c` and `C` now show the copied link in the status bar, or "Clipboard not available" when spotatui has no clipboard, instead of doing nothing visible ([#1042](https://github.com/LargeModGames/spotatui/issues/1042)).
- **GUI tooltips for cut-off names**: hover a cut-off song, album, card or page title to read the full name ([#1061](https://github.com/LargeModGames/spotatui/issues/1061)).
- **The detach button no longer covers "Next style" on the GUI visualizer screen** ([#1076](https://github.com/LargeModGames/spotatui/issues/1076)).
- **Late background search results no longer overwrite the new source**: Responses and errors from superseded Spotify, Subsonic, Qobuz, YouTube, and Radio searches (and search-triggered logins) are dropped instead of replacing results or status after switching sources ([#1077](https://github.com/LargeModGames/spotatui/issues/1077)).
- **GUI search no longer shows the results of the previous source**: a change of the browse source now clears the search results ([#1077](https://github.com/LargeModGames/spotatui/issues/1077)).
- **GUI Stats names are no longer cut off in a narrow pane**: the lists stack by the width of the pane, not of the window ([#1078](https://github.com/LargeModGames/spotatui/issues/1078)).
- **The Rack EQ visualizer fits a narrow pane**: the bands stop at the edge of their channel, and the model plate hides below 72 columns ([#1080](https://github.com/LargeModGames/spotatui/issues/1080)).
- **Qobuz playlist sync no longer fails with an "IN() condition" error**: a chunk that Qobuz filters down to nothing is skipped, and the next chunk is sent ([#1085](https://github.com/LargeModGames/spotatui/issues/1085)).
- **The Queue cursor reaches the Spotify queue rows of an external device**: with Soloist or another Connect device, j and k now move onto the rows the screen shows ([#1108](https://github.com/LargeModGames/spotatui/issues/1108)).
- **The DJ and MCP queue named tracks without a Spotify login**: names resolve through YouTube instead of a "catalogue unavailable" error ([#1109](https://github.com/LargeModGames/spotatui/issues/1109)).
- **The DJ and MCP can search without a Spotify login**: in a build with YouTube, `search_tracks` returns YouTube results instead of a "catalogue unavailable" error ([#1109](https://github.com/LargeModGames/spotatui/issues/1109)).
- **A second Spotify Connect device no longer shows up after a fast start**: when recovery published a player before startup finished, startup replaced it and left a ghost device. Startup now shuts down its own player instead ([#1159](https://github.com/LargeModGames/spotatui/issues/1159)).
- **AI DJ token limit and truncation diagnostics**: Raised the default HTTP backend `max_tokens` from 2048 to 8192, added `behavior.dj_max_tokens` (256–131072), and surfaced token-limit truncation errors when reasoning models exhaust the budget before producing a JSON reply ([#1164](https://github.com/LargeModGames/spotatui/issues/1164)).
- Keep the current decoded audio playing if a new local file or internet radio station fails to start ([#1166](https://github.com/LargeModGames/spotatui/issues/1166)).
- **A 502 error mentioning "429" is no longer treated as a Spotify rate limit**: errors are now classified by their HTTP status, so a failed speaker named e.g. "Studio 429" no longer triggers the rate-limit path ([#1184](https://github.com/LargeModGames/spotatui/issues/1184)).
- **Spotify gateway timeouts now report 504**: when Spotify answered `504 Gateway Timeout`, the error said `503 Service Unavailable`. It now says `504 Gateway Timeout` ([#1185](https://github.com/LargeModGames/spotatui/issues/1185)).
- **Older MCP clients can ping after connecting**: a `2025-06-18` or earlier handshake now gets an empty result for `ping` instead of "Method not found" ([#1186](https://github.com/LargeModGames/spotatui/issues/1186)).
- **The AI DJ's avoid-library filter treats an artist name with a comma as one name**: a song by `Tyler, The Creator` in your playlists no longer hides a same-titled song by `Tyler` ([#1187](https://github.com/LargeModGames/spotatui/issues/1187)).
- **The AI DJ no longer counts podcast episodes in your playlists toward its track limit**: only songs take a place in the list it uses to skip music you already have ([#1188](https://github.com/LargeModGames/spotatui/issues/1188)).
- **The AI DJ's index summary says when a playlist could not be read**: it no longer claims it stopped at the 20,000-track limit when it only skipped an unreadable playlist ([#1189](https://github.com/LargeModGames/spotatui/issues/1189)).
- **Similarly named Lua plugins save their data separately**: plugins whose names sanitize to the same identifier (such as `mix.notes.lua` and `mix_notes.lua`) now write to distinct storage namespaces instead of sharing `plugin-data/<plugin_id>.json` ([#1190](https://github.com/LargeModGames/spotatui/issues/1190)).
- **Native playback snapshots no longer borrow stale context covers**: when native track art is missing, context art is used only if the context item matches the current track or episode ([#1191](https://github.com/LargeModGames/spotatui/issues/1191)).
- **Local, YouTube, and Qobuz playlist load errors clear the GUI loading state**: failures during playlist loading now set the error status flag so the GUI shows the failure instead of staying on "Loading playlist…" ([#1204](https://github.com/LargeModGames/spotatui/issues/1204)).
- **Listening history no longer grows at a frozen position**: the history collector now credits only bounded forward movement of the playback position, the rule the play counter already uses, so a stale "playing" state whose position does not move no longer keeps adding listening time to one record ([#1235](https://github.com/LargeModGames/spotatui/issues/1235)).
- **Soloist 2.0 playback from Liked Songs, Search, Recently Played, Artist top tracks, and CLI `play`**: Soloist 2.0 ignored `play` commands whose inline `pages` context had an empty URI, leaving playback silent. Requests targeting Soloist now resolve the selected track into a single-track context so playback starts reliably ([#1262](https://github.com/LargeModGames/spotatui/issues/1262)).
- **A song selected with shuffle on no longer pauses or starts over**: with native streaming, a playlist song that you selected could stop after half a second when the player was paused before, or start again from the beginning when it was playing. The second load of the play order now waits until the player confirms the start ([#1287](https://github.com/LargeModGames/spotatui/issues/1287)).
- **Auto-update delays that overflow the conversion to seconds return a config error**.
- **CLI playback, listings, and plugin updates.** Playback rejects malformed Spotify IDs and stops a toggle if it cannot read the current state. Playlist and device listings honor `--limit`, playback status only checks likes when the format includes `%f`, and updating a named plugin whose files are missing returns an error with reinstall instructions.
- **Launch creates missing parent directories for `XDG_CONFIG_HOME`**. If the app config directory cannot be created, the error includes its path.
- **The Connect device comes back after sleep/wake with slow DNS**: after a laptop wake, DNS can still fail while spotatui rebuilds the native Connect device. The rebuild was tried once and then given up on, so spotatui stayed absent from Spotify's device list until a restart, even after the network recovered. Transient build failures now retry with backoff (5 s up to 60 s) while spotatui still wants native playback, and stop when the network is up and the device re-registers, or immediately for a missing login or credentials Spotify rejected. When every Spotify access point answers "try another access point", the login reads as retryable rather than rejected, so the retries continue until one answers.
- **Seeking backward in a YouTube or Subsonic track or a local file ended the track**: Previous after the first 3 seconds, a seek to the start and most backward seeks skipped to the next track or were ignored. The decoder now opens files as seekable, so backward seeks work.
- Resume a suspended station as the queue drains without replacing the tracks in the browse view. Release the audio sink when a station ends, and keep the old station visible during a retune.
- Recover complete AI DJ replies from progress text with stray quotation marks, unfinished braces, or backticks in a JSON string.
- **First-run source setup survives an interrupted launch**. CLI subcommands leave source setup pending. Existing installations with a state file, a state backup, or `client.yml` keep their completed setup. On first run, `--reconfigure-auth` chooses Spotify before login, even when an older config names a different source.
- **The global song counter saves answers in empty or null `behavior:` sections**. A commented-out answer still prompts. If the saved-answer check cannot parse a config the app can load, it does not ask again: it keeps the saved answer, or leaves the counter off when the file has none.
- **Apple Music errors follow the interface language.** Simplified and Traditional Chinese cover Automation permission, helper startup, Music launch and readiness, pause confirmation, and library reload errors.
- **Legacy streaming settings migrate into an empty or null `behavior:` section**. Settings already specified in `config.yml` take priority. The saved Connect device is copied to `state.yml` when the state has no device.
- **Local Files** keeps albums visible when a deeper link points to the same folder, opens playlists from music paths with `..` after a symlink, and shows every separately tagged artist.
- Replay the MCP handshake only after a matching successful initialization. Reject unknown tool arguments, including keys in individual queued-track entries.
- **The Nix flake builds the release features**: it built only the default set, so Nix users had no album art and none of the other sources, the MCP server or the AI DJ. It now builds the same features as the release binaries.
- **A queued track no longer expires while spotatui waits for the network**: a pending play request is only good for a limited time, but the wait for spotatui to rebuild its native Connect device counted against that time. While spotatui retried a failed rebuild for up to a minute, a request that had been waiting could run out of time and be reported as expired instead of playing. The time a rebuild spent retrying no longer counts against the pending request.
- **A play pressed during an outage no longer starts minutes later**: a playback request that waited for spotatui to reconnect could be kept alive indefinitely, because the retry chain has no time limit and every second it spent waiting was credited back to the request. With the network down for 40 minutes, a play pressed in the second minute still started out loud when the connection returned. A request is now dropped once it is more than two minutes old, however long the retry chain ran, and the status bar says it expired instead.
- **Playlist sync keeps manual mirror tracks safe after failed adds**, ignores repeat registrations of the same mirror, and gives exact link IDs priority over playlist names. Name filters handle accented capitals. Track matching recognizes equivalent Unicode text and strips title suffixes such as `- Mono` and `(Bonus Track)`, while keeping recording labels with the whole words `live`, `acoustic`, `demo`, `instrumental`, `remix` or `mix`. Playlist sync still strips collaborator credits when an artist name includes one of those words. A track removed from the master playlist before upgrading from version 1 of `playlist_sync.yml` stays on the mirror playlist after the first sync because that run drops the migrated pair, so remove the track from the mirror by hand.
- **Plugin reinstall hints hide URL queries and fragments.** If a saved repository URL contains a query or fragment, the hint shows `<repo-url>`.
- Retry Qobuz audio segments whose decoded sizes do not match the advertised seek offsets.
- **Radio displays more ICY titles**. When an ICY block contains invalid UTF-8, radio tries the station's declared charset or a conservative Windows-1252 fallback if no charset is declared. If recovery cannot find a complete title, the previous title stays visible. Control characters are stripped before display.
- **Slow radio stations and simple playlist URLs tune in more reliably**. Format detection starts as bytes arrive, playback waits for an audio cushion, and one PLS or M3U playlist can be resolved within the tune-in deadline. Unsupported playlists and legacy ICY status lines get a direct-stream hint.
- **A login Spotify no longer accepts is cleared instead of staying cached**: Spotify's login5 rejects a stored credential that has gone bad with `INVALID_CREDENTIALS` or `UNKNOWN_IDENTIFIER`, and spotatui only cleared the cache for the kinds librespot reports as `Unauthenticated` or a plain `PermissionDenied`, so a refused login stayed on disk and every later rebuild or launch failed the same way. A rejected login now clears the cached streaming credentials too, so the next launch asks you to log in again instead of the new retry loop reusing a credential Spotify will not take, while a transient failure keeps the cached login.
- **Soloist updates keep the running build available.** Downloading an update leaves the current binary in place for restarts. Once a selected and saved download completes its local WebSocket handshake, spotatui cleans up older downloads with an ownership marker. Unmarked builds stay available.
- **Soloist startup shows the cause of an early exit**: spotatui reads the final log lines before deciding whether to retry or report an expired build, a busy data folder, or a rejected key. Pairing and expiry notices can appear before the connection is ready.
- **Spotify handles empty playback and paginated responses.** The player clears the previous remote track when Spotify reports no active playback. Liked Songs, saved albums, saved shows, podcast episodes, album tracks, and artist albums can continue past windows of unavailable items. Liked Songs also refreshes a prefetched page if a like or unlike completes while it is loading.
- Concurrent runtime state saves preserve updates to separate fields, and unrelated saves retain terminal pane layouts from newer releases. Playback session saves use separate temporary files and update symlink targets while keeping the links intact.
- Slow Subsonic and other source playlist loads now leave newer track lists in place.
- **A superseded recovery no longer resumes playback for a player nobody drives**: recovery replayed its saved intent (resume the track, replay a parked request) after the lock that installed the rebuilt player was released, so a handoff to another device, a forced recovery, a Soloist switch or a newer request that took the slot in that gap did not stop the stale replay, and playback continued on a player spotatui no longer drives. A delayed recovery request could also arrive after a newer recovery finished and replay the old session's intent over the new player the same way. Both replay paths now check under their own lock that the request still owns the recovery identity and the player is still the published one, and skip the replay when they do not.
- **The terminal UI no longer crashes when the window gets narrower during a draw**: a resize between the size check and the draw laid the frame out for the old width, and the playbar progress bar wrote past the edge (`index outside of buffer`). The layout now always uses the size of the frame that is drawn.
- **A YouTube search held up playback controls and every other request**: pause, seek, volume, Next and Spotify browsing waited the 3 to 45 seconds of the search, then ran all at once. The search now runs beside them, and a new search stops the one before it.
- **Next, Previous and the end of a YouTube track held up every other control**: pause, seek and volume waited for the download of the next video, and three quick presses downloaded all three videos in turn. The next video now downloads beside them, a newer press stops the older download, and a pause during the download stays.

### Documentation

- **Proxy and startup timeout documented**: `docs/native-streaming.md` now explains `SPOTATUI_STREAMING_PROXY`, the standard proxy variables and `SPOTATUI_STREAMING_INIT_TIMEOUT_SECS` ([#1028](https://github.com/LargeModGames/spotatui/issues/1028)).
- **Soloist guide explains the API key**: `docs/soloist.md` has a new section on the Soloist API key: where to get one, that the account needs Spotify Premium, and that every user makes their own key.

### Internal

- **Format template tests**: tests for format templates with non-ASCII text and spaced placeholder keys ([#1024](https://github.com/LargeModGames/spotatui/issues/1024)).
- **Browse categories for frontends**: the core gets the tiles of Spotify's Browse page and the shelves of the page behind a tile, and the GUI protocol sends them on a new `browse` channel.
- **Tests for the Spotify router's error statuses**: a test now pins the HTTP status each librespot error kind maps to, and which errors a read retries ([#1025](https://github.com/LargeModGames/spotatui/issues/1025)).
- **Tests now pin the recap period keys and the 7-day and 30-day window edges**: a listen exactly 7 or 30 days old still counts, and each `RecapPeriod::key` is checked to round-trip through `parse_recap_period` ([#1023](https://github.com/LargeModGames/spotatui/issues/1023)).

## [v0.49.0] 2026-11-25

### Added

- **MCP `get_now_playing` returns the track URI**: the response now includes a `uri` field (`null` when nothing is playing), so an agent can like or queue the current track without searching for it by name ([#1033](https://github.com/LargeModGames/spotatui/issues/1033)).
- **Open the now playing panel at startup**: set `behavior.now_playing_panel_on_startup: true` in `config.yml` and the terminal app starts with the now playing panel (cover, details and up next) open, as if you had pressed `Enter` on the playbar. It is off by default, and `Enter` on the playbar still closes it.
- **Pin playlists in your library**: press `t` on a Spotify sidebar playlist, or choose Pin to top in the GUI's Your Library menu. Pins are saved on this computer and stay below the community playlist, in pin order, ahead of folders and the chosen sidebar sort. A complete refresh removes missing pins only for the account that created them. The new default key reserves `t` from plugin commands; rebind `pin_playlist` to keep an existing plugin on `t` ([#863](https://github.com/LargeModGames/spotatui/issues/863)).
- **A recap of the year in December**: from 1 December the terminal app offers the recap of the whole year once, in the popup that offers the monthly recap. The year popup also counts as that month's, and `enable_monthly_recap_prompt: false` turns both off. `spotatui history recap --period year` makes the same recap on any day.
- **The recap popup in the desktop app and the browser GUI**: when the monthly recap or the December recap of the year is ready, the GUI now shows it in a dialog with Open, Later and Don't show this again. Before, only the terminal app showed the popup.
- **The recap share card shows where you listened**: a Sources line names the three services with the most plays and their share, such as "Spotify 78% · Qobuz 21% · YouTube <1%", from the history spotatui already keeps. The card of the year recap shows the year in its badge, and the card footer names `spotatui.com`.
- **Sort the playlists sidebar**: order the Spotify playlists by Spotify's own order, by what you played last in spotatui, or by name. Press `,` in the playlists sidebar or choose the order in Your Library in the GUI. The choice is saved in `state.yml`; folders keep their positions and the community playlist stays pinned first ([#657](https://github.com/LargeModGames/spotatui/issues/657)).
- **Scroll to change the volume in the GUI**: the mouse wheel over the volume bar in the desktop app and the browser GUI steps the volume up or down by the same step as the arrow keys. A trackpad swipe adds up its small scroll events instead of stepping on each one, and the seek bar still ignores the wheel ([#1059](https://github.com/LargeModGames/spotatui/issues/1059)).
- **Eliminated vendored CA certificate roots**: all dependencies on `webpki-roots` have been replaced with alternatives that load system CA certificates to improve security. This means that we now require certificate roots to be installed on the system, and `SSL_CERT_FILE` and `SSL_CERT_DIR` are respected for the system CA bundle. Android builds are an exception: they continue using bundled webpki roots, so system certificate roots are not required there and `SSL_CERT_FILE` and `SSL_CERT_DIR` configuration through the system store does not apply.

### Changed

- **Local Files**: removed the unused `Streamer` scaffold and its direct `symphonia` dependency. Playback is unchanged ([#1027](https://github.com/LargeModGames/spotatui/issues/1027)).
- **Log files are named after the run**: instead of `spotatuilog<pid>`, each run writes `spotatui_<UTC timestamp>.log` in the temp directory, for example `spotatui_2026-11-20_18-42-07Z.log`. The name is picked once at startup and stays the same for the whole run. `spotatui` still prints the resolved path when it starts and exits. The [Logging docs](https://github.com/LargeModGames/spotatui/blob/main/docs/configuration.md#logging) and the bug-report instructions now show the new name.

### Fixed

- **A blank `discord_rpc_client_id` falls back to the built-in Discord app**: `discord_rpc_client_id: ""` (or only spaces) in `config.yml` was kept as an empty id, so Rich Presence connected with no app id and showed nothing, with no error. A blank value now counts as unset, and spaces around an id are trimmed ([#1015](https://github.com/LargeModGames/spotatui/issues/1015)).
- **Lua plugins get the cover of the playing song**: `spotatui.playback().track.image_url` was always `nil`; it now carries the cover URL when the source provides one ([#1017](https://github.com/LargeModGames/spotatui/issues/1017)).
- **The Settings title counts only the rows it shows**: without a Spotify session, the Behavior and Icons titles and the filter's total no longer count the hidden Spotify rows ([#1035](https://github.com/LargeModGames/spotatui/issues/1035)).
- **A failed `plugin add --force` keeps the installed plugin**: the reinstall deleted the plugin folder before cloning, so a mistyped URL or a network error lost a plugin that worked. The new copy is now cloned next to the old one and swapped in only when the clone works ([#1049](https://github.com/LargeModGames/spotatui/issues/1049)).
- **Simplified Chinese playlist sort titles match the sidebar**: the playlist sort popup in the TUI and GUI said 歌单排序 and the help menu called the playlists sidebar Spotify 歌单侧栏, while the sidebar itself says 播放列表. All three now use 播放列表 ([#1052](https://github.com/LargeModGames/spotatui/issues/1052)).
- **Playbar badge is omitted when it does not fit**: in narrow terminal panes where available space before the first control is smaller than the badge width, the badge is now hidden rather than drawn partially ([#1079](https://github.com/LargeModGames/spotatui/issues/1079)).
- **Cassette visualizer overlapping meters and header in small panes**: omit the cassette shell in panes too short to fit above the meters, draw the reels and window when the shell height is at least 8, and abbreviate header labels in narrow panes to avoid overlapping the tape counter ([#1081](https://github.com/LargeModGames/spotatui/issues/1081)).
- **`list --limit` and `search --limit` refuse a bad value before they start**: `spotatui list --limit abc` or `--limit 0`, and `spotatui search --limit 11`, booted and logged in before failing. They now stop at once with "limit must be a whole number, 1 or more" or "limit must be between 1 and 10" ([#1138](https://github.com/LargeModGames/spotatui/issues/1138)).
- **`play --uri` refuses a Spotify URI with no id before it starts**: `spotatui play --uri spotify:track:` (or any other kind with nothing after the last colon) booted, logged in and only then failed on the play call. It now stops at once with the "expected a spotify:track: ..." message, naming the kind that has no id ([#1139](https://github.com/LargeModGames/spotatui/issues/1139)).
- **Starting another source leaves Spotify playing on another device**: with the Soloist engine, spotatui only pauses the local device when it is active and playing or buffering. Queued pauses and deactivation are discarded after a device handoff ([#994](https://github.com/LargeModGames/spotatui/issues/994)).
- **DJ auto-queue backs off after a failed refill.** Retries wait 5, 10, 20, then 30 seconds. Auto-queue turns off after five consecutive failures and shows the cause, including failures to look up Spotify track URIs. Adding tracks or sending a playback request resets the streak. Refills pause during Apple Music or external Spotify Connect playback and while Spotify is rate-limiting requests. DJ queue results count only tracks added locally or sent to the active Spotify device.
- **Large Subsonic lists keep their covers in the GUI** when the queue or search results change.
- **Lua callbacks read current playback and devices**. Timers and screen callbacks get fresh snapshots without event handlers. Running a plugin command leaves pending events available for the next tick.
- **The playbar cover fills the playbar at size 200**: the cover slot assumed every terminal cell is 1.9 times as tall as it is wide, so with taller cells (Ghostty's 6x15 px, ratio 2.5) the cover was fitted to the slot's width and stayed at about 76% of the playbar height, with gaps above and below. The slot now uses the cell size the terminal reports at startup and keeps 1.9 for halfblocks or when no size was measured.
- **Large status message durations use overflow-safe scaling.** Normal and error status messages are capped at the in-app Spotify login timeout (currently five minutes) after applying the configured duration percentage.
- **Slow Subsonic downloads get more time**. Audio transfers now have up to one minute to finish, with a 30-second read stall limit. Other Subsonic requests still have a 30-second total deadline.
- **YouTube view counts just below the next unit round up to that unit**: a count such as 999,999 views showed as `1000.0K views` and 999,999,999 as `1000.0M views`, because the unit was chosen before the value was rounded to one decimal. They now show as `1.0M views` and `1.0B views`; other counts look the same as before ([#1016](https://github.com/LargeModGames/spotatui/issues/1016)).
- **Unplugging the audio output no longer freezes playback on Windows**: the streaming player's rodio sink spun forever when the output device was unplugged mid-playback — rodio's error callback printed into the TUI, writing waited on a queue a dead device never drains, and stopping blocked on a track that could never finish. Windows builds now open their own sink (rodio 0.22) that notices the device is gone, reports the error to the streaming player's sink recovery instead of hanging, and bounds every wait, allowing playback to resume on the new output device when you press play. Setting `SPOTATUI_STREAMING_AUDIO_BACKEND` keeps the built-in backend.
- **English UI text uses one ellipsis style**: loading and progress strings ended with either the single ellipsis character `…` or three dots `...`, and one screen could show both at once. Every English UI string now uses `…`, including the party status line, and a test keeps it that way. The console-only onboarding strings keep three dots for older Windows consoles ([#1054](https://github.com/LargeModGames/spotatui/issues/1054)).
- Playlist pin changes keep the selected playlist in the terminal sidebar. Failed additions can be retried, pin write errors use the normal error screen, and refreshes keep pins for followed playlists omitted from the rootlist.
- **`playback --help` names every option**: the list of options that can be used together now includes `--dislike` and `--seek`, says that `--like` and `--dislike` exclude each other, says that `--next` and `--previous` work with `--seek`, and says that `--share-track` and `--share-album` ignore `--seek` ([#1045](https://github.com/LargeModGames/spotatui/issues/1045)).
- **`spotatui plugin update` exits non-zero when an update fails**: a plugin whose git fetch or reset failed was reported on stdout and the command still exited 0, also when updating one plugin by name. Each failure now goes to stderr, the lockfile still records the plugins that did update, and the command ends with "N plugin(s) failed to update" and a non-zero exit ([#1047](https://github.com/LargeModGames/spotatui/issues/1047)).
- **Status messages read consistently**: three English status messages now start with a capital letter, and four say "ID" instead of "id" ([#1053](https://github.com/LargeModGames/spotatui/issues/1053)).
- **CLI volume validation**: `spotatui playback --volume` rejects invalid values during argument parsing, before running any other playback actions in the same command. Values from 0 to 100 remain supported ([#1043](https://github.com/LargeModGames/spotatui/issues/1043)).
- **Text Emphasis off no longer bolds the selected row**: with `behavior.enable_text_emphasis: false`, the highlighted row in every list and table keeps its reversed colors but is no longer drawn bold ([#822](https://github.com/LargeModGames/spotatui/issues/822)).
- **The recap share card shows the cover again**: the recap page asked Apple's iTunes search for the cover of your top track from the browser, and the browser blocked the answer, so the card and the downloaded picture always showed the placeholder. spotatui now does the lookup when it makes the recap, with the same title and artist, and keeps the placeholder when the lookup fails or you are offline.
- **--share-album with nothing playing no longer talks about a song**: both share flags now say that nothing is playing ([#1050](https://github.com/LargeModGames/spotatui/issues/1050)).
- **A misspelled default sort direction warns instead of sorting ascending**: a `default_sort_*` setting with a direction other than `asc` or `desc`, such as `name:dsc` or `name:DESC`, sorted the screen by name from A to Z and logged nothing. It now warns at config load and falls back to the default order, like a misspelled field ([#1021](https://github.com/LargeModGames/spotatui/issues/1021)).
- **The player bar visualizer key is documented**: `docs/configuration.md` now lists `behavior.player_bar_visualizer` (`off`, `spectrum` or `waveform`) ([#1064](https://github.com/LargeModGames/spotatui/issues/1064)).
- **Keybindings docs**: the submit key row now says it seeks to the selected lyric line in the lyrics view instead of "not wired yet" ([#1066](https://github.com/LargeModGames/spotatui/issues/1066)).
- **Quitting with Soloist leaves playback on another device running**: after handing playback to a phone or another Spotify device, quitting spotatui no longer sends pause or deactivate commands through the inactive Soloist device. Quitting while Soloist plays locally keeps the same behavior ([#994](https://github.com/LargeModGames/spotatui/issues/994)).
- Subsonic list covers in the browser GUI and desktop app now load through the token-checked loopback cover route. Search results, queues, track lists and artist pages no longer send authenticated Subsonic cover URLs to the page. Only Subsonic rows can restore cover references, and queued cover requests get a separate, bounded wait before their download deadline starts ([#989](https://github.com/LargeModGames/spotatui/issues/989)).
- **MCP `play_now` no longer claims playback it cannot confirm**: the tool answered "Sent … to the player" (or "Playing …") before anything had started. A source that is missing or not set up, a malformed URI or a missing login now comes back as an error and nothing is sent; an accepted request says playback was requested and points to `get_now_playing`. The in-app AI DJ gets the same replies ([#716](https://github.com/LargeModGames/spotatui/issues/716)).
- **A free Qobuz account gets a clear message instead of a parse error**: playing a track with a free account showed the raw error `missing field url_template`, because Qobuz answers `file/url` without a stream for an account that may not play the full track. spotatui now says that streaming needs a paid Qobuz subscription, and it no longer opens a second stream session to retry. A Qobuz track played from the queue gets the same message ([#984](https://github.com/LargeModGames/spotatui/issues/984)).
- **Pausing from playerctl, media keys or a desktop widget updates spotatui at once**: an MPRIS Pause, Play, PlayPause or Stop drove the native player directly and waited for librespot's event to update the playbar and the MPRIS status. When that event did not come, spotatui kept showing Playing after a pause, and a second PlayPause paused again instead of resuming. These commands now take the same path as the TUI's play/pause, so the state changes as soon as the command is sent. The media keys, Now Playing on macOS and the Windows media controls take that path too, so the playbar follows at once ([#985](https://github.com/LargeModGames/spotatui/issues/985)).
- **A slow DNS resolver no longer fails the Spotify login**: the session connect had 15 s, and behind a dead first nameserver every lookup waits the resolver's 5 s timeout, so the login failed while the network worked. It now has 35 s, and a connect that still runs out says that it timed out and points at the network and DNS settings instead of a generic "Could not connect to Spotify" ([#977](https://github.com/LargeModGames/spotatui/issues/977)).
- **Saved Albums open in the default sort**: the list always opened in Spotify's order, newest saved first, whatever `default_sort_saved_albums` said, until you picked a sort by hand. Each fetched page now follows the configured sort ([#1020](https://github.com/LargeModGames/spotatui/issues/1020)).
- **Remove single-file plugins from the CLI**: `spotatui plugin remove flat.lua` now removes a loose Lua plugin using the exact filename shown by `plugin list`, while preserving other loose files ([#1048](https://github.com/LargeModGames/spotatui/issues/1048)).
- **Plugin updates stay in their own checkout**: refuse directories without their own repository and ignore inherited Git repository overrides while preserving transport and authentication settings, including environment-injected Git config. Plugin clones resolve relative global config paths from the caller's directory.
- **Clearing an icon in Settings no longer saves an empty icon**: Active Source Icon and List Highlight Icon keep their current value when cleared, and padded icons are trimmed like `config.yml` does ([#1062](https://github.com/LargeModGames/spotatui/issues/1062)).
- **Typing q no longer closes the Create Playlist form**: Previously, pressing q while creating a playlist would close the form while preserving the entered value. Now, only Esc closes the form, clearing the entered value ([#1037](https://github.com/LargeModGames/spotatui/issues/1037)).
- **CLI `--seek` with a huge or invalid value**: clap now refuses a value that is not whole seconds before spotatui starts, and a huge value no longer overflows into a seek near the start of the track ([#1044](https://github.com/LargeModGames/spotatui/issues/1044)).
- **Typing q no longer closes the Friends search or the add-friend box**: the back key reached the runner before the Friends screen could read it, so a typed `q` left the screen with the half-typed search or open dialog kept for the next visit. `q` now types a `q` while a Friends text box is up, and still goes back on the idle list ([#1039](https://github.com/LargeModGames/spotatui/issues/1039)).
- **Cover art fills its area on a Retina display in iTerm2**: the cover showed at half the width and half the height in the playbar, the full-screen view and the Now Playing panel, because iTerm2 reports the cell size in points but draws images in device pixels. spotatui now asks iTerm2 for the scale at startup. Inside tmux nothing changes ([#999](https://github.com/LargeModGames/spotatui/pull/999)).
- **The visualizer labels in the GUI are translated to Chinese**: three visualizer strings still showed in English in Simplified and Traditional Chinese ([#1009](https://github.com/LargeModGames/spotatui/pull/1009)).
- **Settings shows the value that was saved**: a number that was clamped, or an icon that was refused, stayed on screen as typed. For example, Volume Increment showed `500` when the saved value was `100` ([#1063](https://github.com/LargeModGames/spotatui/issues/1063)).
- **Playlist folder names display correctly**: folder names now show properly when they contain spaces, colons or other special characters. Names like `Road+Trip` appear as "Road Trip", instead of showing the raw encoding ([#1094](https://github.com/LargeModGames/spotatui/pull/1094)).

### Documentation

- **Document `SPOTATUI_PAUSE_ON_PANIC`**: explain how setting `SPOTATUI_PAUSE_ON_PANIC` keeps the Windows console window open after a panic to read the crash message and log path ([#1065](https://github.com/LargeModGames/spotatui/issues/1065)).

### Internal

- **`cargo test` leaves the developer's own spotatui files alone**: tests that saved state without a path of their own wrote the real `state.yml`, so the next launch could open in whatever source the last test picked. Under `cfg(test)` the state, config, cache and log paths now resolve inside a private temporary directory, and the file-path environment overrides are ignored.
- Unix test roots use a separate private parent for each effective user ID, so another user's test run cannot block initialization in a shared temporary directory.

## [v0.48.0] 2026-11-07

### Added

- **Detach a screen into a pane**: open the lyrics (`B`), the visualizer (`v`), cover art (`G`), the queue (`Q`) or the mini player (`T`) and press `Alt+d`. The view leaves full screen and stays on screen in a pane beside the library, so you can see the lyrics and the visualizer at the same time in one terminal. `Alt+d` in a focused pane puts it back to full screen. `Alt+h/j/k/l` (or `Alt` with an arrow key) moves the focus between panes, `Alt+H/J/K/L` (or `Alt+Shift` with an arrow key) swaps the focused pane with its neighbor, `Alt+r` turns its split, `Alt+=` and `Alt+-` resize it, `Alt+x` closes it, `Alt+0` closes every pane and `Alt+x` on the main layout hides it, with the search box, help, settings and the playbar still on screen. With mouse input on, a click focuses a pane, `[x]` closes it and a drag on the line between two panes resizes them. The layout is saved in `state.yml` and comes back at the next launch. Every key can be rebound in `config.yml`.
- **A now playing panel beside the main content**: press `Enter` on the playbar to open a panel on the right with the cover (in builds with cover art), the title, the artists, the album, the year, the track number, the length, the device, the liked and explicit marks, and the next items in the queue. `Enter` again closes it. The panel steps aside while you search, so the results get the full width, and comes back when you leave the search. On a terminal too narrow for it, opening it shows a status message instead ([#972](https://github.com/LargeModGames/spotatui/issues/972)).
- **Panes in the desktop app and the browser GUI**: the lyrics, the visualizer, the cover art, the Now Playing panel and the queue are panes you drag by their header. While you drag, a box shows where the pane will dock: along an edge of the window or of another pane, or in place of another pane. Release away from those places and the pane floats over the page. A button in the top bar hides the main view and gives its room to the panes. The line between two panes resizes them and snaps to thirds, quarters and halves. The top bar and the player bar move to any edge of the window: on the left or the right they become columns. The layout is saved as `gui_pane_layout` in `state.yml`, apart from the terminal's, and `Alt+0` resets it.
- **Search the add-to-playlist picker**: press `/` (the `search` key) in the picker that `w` and `W` open and type part of a playlist name. The list narrows to the matching playlists you can add to, including the ones inside folders. `Enter` keeps the search and a second `Enter` adds the track, `Esc` clears the search, and a second `Esc` closes the picker ([#924](https://github.com/LargeModGames/spotatui/issues/924)).
- **List a playlist's tracks from the CLI**: `spotatui list --playlist-tracks <URI>` prints every track of a playlist, given its `spotify:playlist:` URI or an `open.spotify.com/playlist/` link, in the `--format` you choose (`%t - %a (%u)` by default). `--limit N` stops after N tracks and asks Spotify only for those. Playlists the Web API refuses are read through the native session, and a playlist that cannot be read exits non-zero instead of printing nothing ([#908](https://github.com/LargeModGames/spotatui/issues/908)).
- **A Visualizer page in the desktop app and the browser GUI**: key `7` or the new top bar button opens a page with the nine terminal visualizer styles: Cava, Bar Graph, Head Unit, Analog VU, Winamp, Phosphor Scope, Outrun, Rack EQ and Cassette Deck. A dropdown, the Next style button or `V` picks the style, and the page remembers its own choice apart from the terminal's `behavior.visualizer_style`. Like the player bar visualizer, it shows sound only while spotatui plays on this computer, on Windows and Linux.
- **Jump to a lyric line in the terminal**: browse the synced lyrics and press `Enter` (the `submit` key) on a line to seek there. The lyrics then follow playback again from that position. When the lyrics are not synced, `Enter` does nothing.

### Changed

- **The Chinese translation is complete**: the GUI navigation, playback and onboarding, the search and library actions, the statistics and social views, the Soloist rows and the remaining key rows and help lines are translated in Simplified and Traditional Chinese. Only product names stay in English ([#726](https://github.com/LargeModGames/spotatui/issues/726)).

### Security

- **Your Subsonic login no longer reaches third parties in a cover URL**: every Subsonic request URL carries the account name and a reusable token, and the cover URL went to Discord Rich Presence, MPRIS, macOS Now Playing, the desktop app's media controls and the cloud now-playing feed. Those now get no cover for Subsonic tracks, Subsonic errors no longer write request URLs to the log, and the terminal and the GUI still show the cover. The browser GUI still loads the covers in its Subsonic lists (search, queue, tracks) by their URL, so a browser extension that can read the page can see the login there. If you used Subsonic with one of those integrations, change your Subsonic password.
- **The AI DJ restricts agent CLIs**: track titles reach the DJ's prompt, and anyone can write a title. `claude` now runs with its tools off and its MCP tools denied (`--tools "" --disallowedTools "mcp__*"`) and a command that starts with `codex exec` in a read-only sandbox (`--sandbox read-only`, which still lets it read files), unless your `dj_agent_command` names its own tool or sandbox flag. The listening history reaches the model as fenced data on single, capped lines, tool results are fenced too, and the agent's scratch folder moved from the config folder to the state folder.
- **The browser GUI cannot set a program to run**: the page can no longer change the yt-dlp or Soloist path (change them in `config.yml` or in the terminal Settings), or any setting it does not show. On macOS the launch code no longer appears in the process list.
- **Safer local channels**: the MCP relay checks that the listener holds the token before it sends it, the listening party host enforces host-only control itself, a guest cannot take the host's name, the party relay limits room creation and joins per IP, and the Qobuz login no longer waits behind an idle connection.
- **Self-update installs the archive it checked**: the update is verified against `checksums.txt` on the same download it installs. The Soloist download has a size limit, and plugin installs refuse `ext::` git transports.
- **Smaller fixes**: a Lua plugin call stops after one second instead of freezing the TUI, the cloud history sync no longer uploads the paths of local files, CLI output drops control characters from names, a build without `telemetry` never contacts the song counter, a log folder that another user created no longer stops startup, and h2, rustls-webpki and the webpki roots are updated for their advisories.

### Fixed

- **The visualizer opens the one you picked last**: while a Spotify track played, the visualizer screen and its pane always opened on the Spotify pitch view, also after `V` had picked another style. They now open the visualizer you picked last, and the choice stays after a restart.
- **The Linux visualizer works without PipeWire**: the Linux release captured audio for the visualizer only through PipeWire, so on plain PulseAudio or ALSA systems, and in a proot Linux on Android, it had no audio. When no PipeWire server answers, it now falls back to an ALSA capture device named as a monitor or loopback. On PulseAudio without PipeWire, define the sink monitor as an ALSA PCM (`type pulse` with `device "<sink>.monitor"` and a description that contains "monitor") so the fallback finds it. The PipeWire library (`libpipewire-0.3.so.0`) must still be installed for spotatui to start, and the fallback never records from the default input, which can be a microphone.
- **Soloist download errors include their underlying cause**: failed downloads now include the error chain in the warning, making connection resets and timeouts easier to tell apart ([#950](https://github.com/LargeModGames/spotatui/issues/950)).
- **Smoother scrolling in terminal Settings**: Fixed an issue where navigating the Settings list caused the screen to jump erratically. The view now stays stable, scrolling only when your cursor reaches the top or bottom of the box.
- **The AI DJ prompt's caret follows the cursor**: after Left, Home or a Backspace in the middle of the text, the caret stayed painted at the end of the prompt. It now sits where the next character goes ([#945](https://github.com/LargeModGames/spotatui/issues/945)).
- **The log's startup line lists every compiled feature**: `features:` left out `soloist`, `gui`, `apple-music`, `spotify-session`, the playback backends and the shared decode features, so a release build with Soloist looked like it had none. A test now fails when a feature in `Cargo.toml` is missing from the list ([#949](https://github.com/LargeModGames/spotatui/issues/949)).
- **Long names and queries stay inside the Create Playlist inputs**: typing a playlist name or an Add Tracks search longer than the box ran the text past the right border and carried the cursor out of it. The text now scrolls and the cursor stays at the right edge ([#829](https://github.com/LargeModGames/spotatui/issues/829)).
- **Recently Played no longer lists a track two or three times**: the listening history wrote a stub listen of about a second after each real one, on a Soloist track change and when a new track still reported the old track's position for a moment. The stubs are gone, and Recently Played lists only listens of 30 seconds or more, which also hides the stubs already saved ([#981](https://github.com/LargeModGames/spotatui/issues/981)).
- **Cover art shows in iTerm2**: iTerm2 answers the Kitty graphics query but cannot draw Kitty images, so the cover stayed blank. spotatui now picks the iTerm2 protocol there, also inside tmux ([#978](https://github.com/LargeModGames/spotatui/issues/978)).
- **Native queue playback no longer stops after 10 to 20 minutes**: the librespot fork is at 0.8.7, where a cluster update with an empty active device id no longer counts as a handoff to another device ([#676](https://github.com/LargeModGames/spotatui/issues/676)).
- **Ten open bug reports repaired**:
  - The macOS release binary links portaudio statically, so the `install.sh`, binstall and self-update builds start without Homebrew portaudio ([#890](https://github.com/LargeModGames/spotatui/issues/890)).
  - A screen-saver service that stops answering no longer freezes the UI: the keep-awake inhibitor runs on its own thread, and a failed inhibitor is tried once per play instead of on every tick ([#944](https://github.com/LargeModGames/spotatui/issues/944)).
  - A pause right after a native skip stays a pause: it cancels the delayed play the skip sends 300 ms later ([#448](https://github.com/LargeModGames/spotatui/issues/448)).
  - After three unavailable tracks in a row the native player stops instead of pausing, so Spotify Connect no longer advances through the whole queue over silence, and a failed preload does not count toward the three ([#537](https://github.com/LargeModGames/spotatui/issues/537)).
  - Without a Spotify login, the Playlists panel names the key that logs in ([#803](https://github.com/LargeModGames/spotatui/issues/803)).
  - Qobuz replays a track from its downloaded file only when the download finished; a partial file is fetched again ([#490](https://github.com/LargeModGames/spotatui/issues/490)).
  - In the GUI, a show or radio page whose load failed asks again when you open it again, and the Library pages through the followed artists ([#793](https://github.com/LargeModGames/spotatui/issues/793), [#792](https://github.com/LargeModGames/spotatui/issues/792)).
  - The song counter question reads the same in the terminal and the GUI, with Yes as the main button ([#764](https://github.com/LargeModGames/spotatui/issues/764)).
  - A guest with shared control in a listening party plays, pauses and skips for the room, from the keys, the GUI and the OS media keys ([#442](https://github.com/LargeModGames/spotatui/issues/442)).

## [v0.47.0] 2026-10-25

### Added

- **Play through Spotify Soloist**: set Settings > Playback Engine (`behavior.playback_engine: soloist`) and spotatui's own Connect device plays through Spotify's official Soloist binary instead of librespot. Soloist plays for accounts where librespot fails with `error audio key 0 1` ([#932](https://github.com/LargeModGames/spotatui/issues/932)), and streams lossless where the account allows it; the playbar shows the quality it streams. Settings has a Download from Spotify button for the binary (`o` in the terminal) and a hidden Soloist API Key row. spotatui does not ship the binary. See [the Soloist guide](https://github.com/LargeModGames/spotatui/blob/main/docs/soloist.md).

- **Filter your playlists in the desktop app**: a filter box under the Your Library chips narrows the playlists of the active source, including the ones inside closed folders.
- **Seven new visualizer styles**: `V` on the visualizer screen now also cycles through **Head Unit** (an early-2000s car-stereo display: a floor of spectrum strips in perspective under a wall of panels, drawn in Braille dots), **Analog VU** (two needle meters, left and right, with a peak lamp), **Winamp** (scanlined bars with falling peak caps and an oscilloscope strip), **Phosphor Scope** (a green CRT trace with fading phosphor trails and a measured Vpp and frequency), **Outrun** (a striped synthwave sun that pulses with the bass behind a spectrum skyline and a scrolling grid), **Rack EQ** (left and right LED ladders per band with falling peak LEDs) and **Cassette Deck** (turning reels that wind the tape across as the song plays, LED level bars and a tape counter). The choice is saved as `visualizer_style` in `config.yml`. The analyzer now also hands the terminal the last 50 ms of the waveform with each spectrum frame, which the scope styles draw.

- **Gruvbox Cove theme preset**: Gruvbox dark on the standard bg0 background, with green as the main accent, aqua as the second colour, blue hints and yellow kept for warnings only. Pick it with `Alt-,` or set `preset: "Gruvbox Cove"` in `config.yml`.

- **The player bar visualizer takes its colours from the cover**: in the desktop app and the browser GUI on Linux and Windows, the spectrum and the waveform now run through a gradient of the colours on the playing song's cover, darkest at the bass, and fade to the next cover's colours when the album changes. It works for Spotify, YouTube, Qobuz, Subsonic and local files with embedded art; radio and Apple Music keep the accent. A new `visualizer.yml` next to `config.yml` sets every part of the look: the colour source (`cover`, `accent` or your own list, hex accepted), how many cover colours and in what order, if black and grey count, the brightness limits, the blend (`srgb`, `linear` or `oklab`), the fade, and each size, alpha and speed of the bars, caps, glow, pulse and wave lines. spotatui never writes the file, and edits show within a second; a mistyped value keeps its default, a number out of range is clamped, and both show in the status line. See [the themes guide](https://github.com/LargeModGames/spotatui/blob/main/docs/themes.md#player-bar-visualizer-desktop-app-and-browser-gui).

- **The GUI follows your OS reduce-motion setting**: with reduced motion on, the lyrics page and the Room's lyrics column jump to each new line instead of gliding, and switches, folder chevrons and hover slides change without sliding. Turning the setting off brings the motion back, with no reload.

- **spotatui announcements in the desktop app and browser GUI**: the announcement the terminal shows as a popup now opens as a dialog in the middle of the window, one at a time with a "1 of 2" counter, with Open when it has a link and Got it (or Escape) to dismiss it. Warnings and critical notices get their own color and icon. Dismissed announcements stay readable on the Welcome page while they are still in the feed. A dismiss in either interface marks it seen for both, and `behavior.enable_announcements` turns them off too.

- **A Welcome page in place of Home in the desktop app and the browser GUI**: the spotatui banner (animated when `behavior.banner_gradient` is on and the system does not ask for reduced motion), your listening streak, the global song counter, the Discord link, the announcements you already dismissed (with their level, full text and link) and the changelog of the version you run, newest three releases first with Show older for the rest. It works with every source and without a Spotify login; the Spotify shelves are gone from it, and Made For You and Recently played keep their own pages.

- **A visualizer behind the player bar** of the desktop app and the browser GUI: while this computer plays, the bar shows a 75-band spectrum (bars that drop with gravity, peak caps and a bass glow) or a waveform, in colours from the accent. A click on empty space in the bar moves through Spectrum, Waveform and Off, and the Interface settings have it as Player Bar Visualizer (`behavior.player_bar_visualizer`: `spectrum` by default, `waveform` or `off`). Down to about a third of spotatui's volume, the bars do not shrink with it. Windows and Linux only: on Linux it captures through PipeWire, so the deb and rpm packages now depend on the PipeWire library.

- **Search settings in the desktop app and browser GUI**: filter by section, setting name or description, and press Escape to clear the search ([#840](https://github.com/LargeModGames/spotatui/issues/840)).

- **The Shuffle button on Liked Songs and playlist pages works**: in the desktop app and the browser GUI, it plays the songs the page shows in a random order, only the matching ones when you filter.

- **Sort a playlist by release date**: the sort menu on a playlist now offers Release Date (`y`), like Saved Albums, ordered by each track's album release date; tracks without a date come first in ascending order. `default_sort_playlist_tracks` accepts `release_date` and `release_date:desc` ([#854](https://github.com/LargeModGames/spotatui/issues/854)).

- **Click a synced lyric line to jump there** in the desktop app, on the Lyrics page and in full screen. Lines that are only estimates stay plain text, and Tab reaches the line being sung.

- **An E badge on explicit songs** in the track lists: a song the server marks explicit shows a small E at the start of its artist line, in playlists, Liked Songs, albums, an artist's Popular songs, song radio and Recently played ([#838](https://github.com/LargeModGames/spotatui/issues/838)).

- **Simplified and Traditional Chinese**: `behavior.language` selects `auto`, `en`, `zh-Hans`, or `zh-Hant`. The terminal, the desktop app and the browser GUI share one set of strings, detect the system language, and switch language live. Screens, settings, dialogs, onboarding and status messages are translated. CLI output and logs stay English.

### Changed

- **Theme-aware folder icons in the terminal**: playlist folders in the sidebar and the playlist picker dialog now use a text glyph (`▸`) that inherits the active theme's text and highlight colors instead of a fixed-color folder emoji ([#882](https://github.com/LargeModGames/spotatui/issues/882)).

### Fixed

- **Escape and the back key close more screens in the terminal**: `Esc` now closes the audio analysis screen ([#815](https://github.com/LargeModGames/spotatui/issues/815)) and clears an active playlist or Liked Songs filter, like `q`. The back key now closes the sort menu and a plugin popup instead of leaving them on screen over the previous route ([#831](https://github.com/LargeModGames/spotatui/issues/831)).

- **Lists in the terminal no longer jump when you move up**: the search and library lists kept no scroll position between frames, so the view jumped with each step up. They now scroll only when the cursor reaches the top or bottom edge.

- **A sparse listening history still returns the DJ vibe and what is playing**: with fewer than five qualifying plays, `get_listening_history` keeps the vibe from `set_dj_vibe`, the current track, and the same structured keys as a full history (`period`, `total_plays`, `top_artists`, `top_tracks`, `top_albums`, `recent`, `now_playing`, `vibe`). The reply still leads with the line that asks what the listener feels like ([#830](https://github.com/LargeModGames/spotatui/issues/830)).

- **`play --uri` refuses a `--queue` or `--random` its URI cannot honor**: `--queue` with an album, artist, playlist or show URI replaced the playback instead of queueing, and `--random` with anything but a playlist URI was ignored. Both now exit with an error before playback changes ([#827](https://github.com/LargeModGames/spotatui/issues/827)).

- **Saved Albums goes back to newest saved first on Default**: picking Default in the sort menu after another sort left the list in that order until the next refetch, because Default had no case in the sort. It now orders each page by when the album was saved, newest first, whatever the previous order was ([#817](https://github.com/LargeModGames/spotatui/issues/817)).

- **Jump and Listening Party keys can be rebound in Settings**: the Keybindings tab now includes Jump to Start, Jump to End and Listening Party ([#828](https://github.com/LargeModGames/spotatui/issues/828)).

- **`playback --repeat` now advances repeat modes** from Off to Context to Track instead of sending the current mode ([#816](https://github.com/LargeModGames/spotatui/issues/816)).

- **Apple Music playlists show their real song counts** in the desktop app and the browser GUI: every playlist in Your Library, "All songs" included, said `0 songs`, because the count was never read from Music. It now is, one playlist at a time, which adds about 8 ms per playlist to loading the sidebar; a playlist whose count Music cannot read shows no number rather than a wrong 0 ([#891](https://github.com/LargeModGames/spotatui/issues/891)).

- **Local Files folders and track names sort case-insensitively**: both sorts compared names by raw byte order, so every capital letter sorted before every lowercase one and mixed-case libraries looked unsorted. The folder list and the name fallback for untagged tracks now compare lowercased names, with byte order as a stable tiebreak ([#824](https://github.com/LargeModGames/spotatui/issues/824)).

- **Radio falls back to station information for blank titles**: empty or dash-only ICY titles no longer blank the playbar subtitle or the artist sent to media integrations ([#820](https://github.com/LargeModGames/spotatui/issues/820)).

- **No more random audio dropouts on macOS USB outputs** while local files, Subsonic or YouTube tracks play: the once-a-second check for a changed default output device rebuilt two CoreAudio units each time, which made USB devices glitch. It now reads the device's stable id instead ([#928](https://github.com/LargeModGames/spotatui/issues/928)).

- **The page no longer scrolls past the player bar when a list has explicit songs** in the desktop app and the browser GUI: the hidden screen-reader text next to each E badge had no anchor, so it stretched the document below the window and the whole page could scroll into empty space. The text is now anchored and clipped, so only the panels inside the page scroll ([#878](https://github.com/LargeModGames/spotatui/issues/878)).

- **Escape dismisses the announcement popup** in the terminal: the popup said `[Press ENTER or ESC to dismiss]`, but Esc did nothing because the global escape handler swallowed it before the popup's own handler ran; Esc now dismisses the current announcement and shows the next one, like Enter ([#871](https://github.com/LargeModGames/spotatui/issues/871)).

- **The playbar and synced lyrics no longer jump back while a song plays**: in the desktop app, the browser GUI and the Android app, the time could go 0:38, 0:37, 0:38 and the lyric line could flick back, because native streaming sent librespot's once-a-second position four times a second. The position now runs with real time between librespot's reports, a pause, resume, seek or new song no longer steps it back, and the terminal playbar moves smoothly instead of in one-second steps.

- **Saving or unsaving an album, or saving a show, no longer leaves the saved list wrong**: saving or unsaving an album, and saving a show, refetched the first page of saved albums (or shows) but kept the cached later pages, so an album pushed off or pulled into the first page went missing or showed twice, and unsaving the last one left it in the list. The first-page refetch now drops the stale later pages and stores an empty first page too ([#791](https://github.com/LargeModGames/spotatui/issues/791)).

- **A clear hint when ALSA has no default device**: with PipeWire but no ALSA bridge, pressing play used to show a cut-off "Connection Refused" error. The status line now says ALSA has no default device and suggests installing `pipewire-alsa`, and the native streaming docs have a No sound section ([#848](https://github.com/LargeModGames/spotatui/issues/848)).

- **Subsonic usernames with special characters can log in**: a username with `+`, `&`, `#`, `%`, `=` or a space is now percent-encoded in every request, so the server no longer answers with error 40 ([#814](https://github.com/LargeModGames/spotatui/issues/814)).

- **Plugin playbar text stays while another source plays**: text a plugin sets with `spotatui.set_playbar` now stays in the playbar title for Local Files, Subsonic, Qobuz, internet radio, YouTube, the queue, and Apple Music, after any status message, as it already did for Spotify ([#823](https://github.com/LargeModGames/spotatui/issues/823)).

## [v0.46.0] 2026-10-14

### Added

- **Play on Cast and Spotify Connect speakers on your network**: the device list now shows Google Cast speakers, Spotify Connect speakers and Sonos rooms on your local network, also the ones the Spotify app has never used. Pick one and spotatui logs it in to your account and moves playback to it, as the Spotify app does; the audio goes from Spotify to the speaker directly. Cast groups, DIAL TVs and speakers that want an encrypted login are not supported yet ([#251](https://github.com/LargeModGames/spotatui/issues/251)).

- **Search Liked Songs**: `Ctrl+F` in Liked Songs filters the songs spotatui has loaded, with no request to Spotify, as it already did in a playlist. An empty search, `q` or the back key brings back the full list. While Liked Songs is still loading, the search waits and says so.

- **A setting to turn lyrics off**: `behavior.enable_lyrics` (Settings > Lyrics, in the terminal and the desktop app, on by default). Off, spotatui no longer sends the title, artist and length of each track to LRCLIB, or to Spotify for Spotify tracks, and the lyrics view says no lyrics were found.

- **The desktop app catches up with the terminal app**: in Your Library you can create a playlist, delete one of yours or remove another from your library (right-click a playlist), open your playlist folders as a tree, sort your saved albums and artists, and open your podcasts and the full Recently played list. A playlist or Liked Songs has a filter field and a Sort by choice, and a song row in a playlist you own has Remove from this playlist. Podcasts have their own search tab and a show page with the episodes, a Follow button and copy links; the queue shows episodes too. An album page can remove the album from your library and copy its link, a song row's menu has Go to song radio and Copy album link, and the Settings page has the three default sorts. `T` or the new player bar button opens a mini player: in the desktop app the window shrinks and stays on top until you go back.

- **The desktop app and the browser GUI play the other sources**: local files, Subsonic, internet radio, YouTube and Qobuz, plus Apple Music on macOS, as in the terminal app. YouTube needs [yt-dlp](https://github.com/yt-dlp/yt-dlp) installed (ffmpeg recommended).

- **Set up a source after the first launch**: Settings, in the terminal and the desktop app, has rows for the Subsonic server, user name and password, the Local Files music folder and the yt-dlp path, so you can set up or change a source at any time. The password shows masked and is saved in `config.yml` as before; `SPOTATUI_SUBSONIC_PASSWORD` still overrides it.

### Changed

- **A cleaner release page**: every download, terminal and desktop, is a link in the release notes, and one `checksums.txt` lists the SHA-256 of every file. The desktop installers and `.deb` packages no longer get a `.sha256` file of their own. A release goes public only when all its files are on it. The terminal app's self-update checks its download against `checksums.txt` and installs exactly the release it checked; before, it could install a newer pre-release that it never checked.

- **Discover shows Spotify's Made For You playlists**: the Discover page in the terminal and the desktop app now lists the shelves of Spotify's own Made For You page, such as daylist, On Repeat, your Daily Mixes, Release Radar, Discover Weekly and your genre and mood mixes, also the ones you do not follow. In the terminal, Enter opens a playlist, `e` plays it and `w` saves it to your library. The desktop Home page has a Made For You shelf in place of Your top tracks and Artists mix. Top Tracks, its time range and the Top Artists Mix are gone; the Stats screen still ranks your top tracks and artists from your listening history.

- **`behavior.disable_auto_update` stops the desktop app's update check too**: before, the desktop app still asked GitHub for a new release at launch and every 6 hours and only skipped the download. Now those timed checks stop and Check for updates on the Settings page looks on demand, as the terminal app already skipped its check at start. Turning auto-update back on checks at once.

- **Your saved artists are one list**: the Artists screen in the terminal showed one page at a time and swapped pages. It now scrolls through every artist you follow and loads the next page when you reach the bottom, as Liked Songs does; the page keys move half a screen ([#802](https://github.com/LargeModGames/spotatui/issues/802)).

- **Faster artist pages and search**: an artist page loads the discography in pages of 50, fetched at the same time, so a cold artist load takes a fraction of the time it did. A search asks Spotify for each result type on its own, which returns about a tenth of the data.

### Security

- **rustls 0.23.46 and rand 0.9.5**: both updates close open advisories ([GHSA-2mjx-qc3c-rqvc](https://github.com/advisories/GHSA-2mjx-qc3c-rqvc), [GHSA-cq8v-f236-94qc](https://github.com/advisories/GHSA-cq8v-f236-94qc)), in the terminal app and the desktop app.

- **No more rustls 0.22 in native streaming**: the librespot fork 0.8.6 does the TLS of a proxied connection with its own connector, so the old rustls 0.22 and rustls-webpki 0.102 that the proxy crate brought in, with four open advisories, are gone. A proxy set through `SPOTATUI_STREAMING_PROXY` or `http_proxy` works as before.

### Fixed

- **Media keys pause the device that plays**: while another Spotify device played (your phone or a speaker), play, pause and stop from MPRIS clients (`playerctl`, a panel widget, a headset) and from the macOS media keys went to spotatui's own idle player and did nothing. They now reach the device that plays, and so do MPRIS seek, shuffle and repeat ([#797](https://github.com/LargeModGames/spotatui/issues/797)).

- **Keyboard focus in the desktop app**: Down in the top search field moves into the results, Space after you go Home toggles playback instead of opening Liked Songs, and closing a song menu, the queue panel or the Room gives the keyboard back to the page. On a first visit to Liked Songs, a playlist, an album or an artist, `j` and `k` work as soon as the list loads. A saved album opened from the Albums page shows a filled heart and can be removed ([#764](https://github.com/LargeModGames/spotatui/issues/764)).

- **Synced lyrics with several timestamps on one line**: an LRC line such as `[00:12.00][00:45.30]Chorus` showed once at the first time and printed `[00:45.30]` in the text. It now shows at each timestamp, and synced lyrics are sorted by time ([#826](https://github.com/LargeModGames/spotatui/issues/826)).

- **Absolute seeking from MPRIS clients**: spotatui's MPRIS metadata had no `mpris:trackid`, so `playerctl position 60` and other clients that seek to an absolute position refused to send the call ("Could not get track id"); relative seeks worked. Each track now publishes an id, and a seek aimed at a track that has already changed is ignored instead of landing in the next song. Clients that send no id of their own keep working.

- **The desktop app can log in to Spotify again after a failed first login**: when the first login failed or timed out, the next launch opened with an empty library and no way to log in, because the source picker shows only when a build has more than one source and the hint named the terminal app's `d` key. Your Library now shows a Log in to Spotify button while Spotify has no session. A second click during a login shows the pairing code again instead of replacing it ([#787](https://github.com/LargeModGames/spotatui/issues/787)).

- **Playlist edits show at once**: a playlist you remove from your library leaves the playlist list right away instead of at the next refresh, and a song you remove from the open playlist leaves the list, which loads again with the right positions, so a second remove in a row takes the right song.

- **A podcast opened from a link shows its own episodes**: opening a show by its link or id showed the episodes of the show opened before it. It now loads its own episodes, and a show page and an album page say whether the show or album is in your library.

- **Playbar navigation follows its configured position**: when the playbar was set to `top`, you still had to press Down to access it, even though the layout placed it at the top. Navigating to and from the playbar now follows its actual position.

- **Clearing a playlist search keeps your edits**: a remove marked the playlist's loaded pages out of date but never refreshed the visible table, so clearing a search rebuilt it from those pages and the removed track came back with the rows from before the search. When the loaded pages are out of date, clearing the filter now reloads the playlist from its first page instead ([#785](https://github.com/LargeModGames/spotatui/issues/785)).

- **Counts of one read in the singular**: the Stats screen and the Local Files browser said "1 plays", "1 track hits" and "1 tracks" for a count of one. They now say "1 play", "1 track hit" and "1 track"; other counts keep the plural. The recap and share card pick up the same wording ([#821](https://github.com/LargeModGames/spotatui/issues/821)).

## [v0.45.0] 2026-10-12

### Added

- **Spotify's own lyrics for Spotify tracks**: a Spotify track now gets its lyrics from Spotify, line-synced where Spotify has the timing. Before, every track got its lyrics from LRCLIB through a title, artist and duration lookup, which missed many tracks. When Spotify has no lyrics for a track, spotatui asks LRCLIB as before. Local Files, Subsonic, Internet Radio, YouTube, Qobuz and Apple Music tracks still use LRCLIB only.

- **The spotify-tui pitch visualizer is back**: while a Spotify track plays, `v` opens the Spotify Pitch view, drawn from Spotify's own audio analysis: the strength of the twelve pitch classes (C to B) in the part of the song playing now, drawn as Cava bars that rise with the loudness of the music and fall with gravity, and the tempo, key and time signature of the current section with their confidence. It needs no audio capture, so it also works when Spotify plays on your phone or another device. `V` cycles Cava, Bar Graph and Spotify Pitch; for every other source the visualizer opens on your saved style, as before. Compared with the old spotify-tui view, the bars now show the part of the song that plays now instead of the next one, they move like Cava instead of jumping, the last section of a song no longer blanks the screen, and an undetected key shows "?" instead of C.

- **A desktop app (preview)**: spotatui now also comes as a desktop app for Windows, macOS and Linux: the same player in its own window, with the same login, settings and history as the terminal app. The release page carries a Windows installer (`spotatui-desktop_<version>_x64-setup.exe`), macOS disk images for Apple Silicon and Intel (`spotatui_<version>_aarch64.dmg`, `_x64.dmg`), and Linux `.deb`, `.rpm` and `.AppImage` packages for amd64 and arm64. The preview plays Spotify only (Premium). The installers are not signed, so Windows SmartScreen and macOS Gatekeeper warn on the first start; the README and the release notes give the steps past them. Closing the window quits the app after saving the session, and only one spotatui, terminal or desktop, runs at a time. On Linux it needs glibc 2.39 and WebKitGTK 4.1 (Ubuntu 24.04 or newer, Debian 13, Fedora 40 or newer, Arch). To drive it from a coding agent over MCP, install the terminal `spotatui` too: `spotatui mcp` is only in the terminal binary.

- **A Spotify-style layout for the desktop app**: Your Library sits on the left (Liked Songs, your playlists and Library health), the playing track and the next one in the queue on the right, and the player bar with the device picker at the bottom. Home shows shelves of recently played albums, your playlists, your saved albums, your top tracks and an artists mix. An album page shows the artists, the year and the length, with Play and Save to library; an artist page has the popular tracks, the discography and a Follow button. Every Spotify song row has a heart that saves the song to Liked Songs or removes it, and a menu with Add to playlist, Add to queue, Go to artist, Go to album and Share > Copy song link. The lyrics page shows the lyrics of the playing track and, when they are synced, keeps the current line in the middle while it plays.

- **A Settings page in the desktop app**: the Behavior settings that apply to the GUI, saved to `config.yml` at once, as in the terminal app's Settings.

- **The desktop app updates itself**: installed from the Windows installer, the macOS app or the AppImage, it finds, downloads and installs signed updates from the latest stable release; `behavior.disable_auto_update` and `behavior.auto_update_delay` control it, and a `.deb` or `.rpm` install updates through a new download.

- **Autoplay for native streaming**: when a list ends, spotatui now plays related songs, as the Spotify app does. Spotify keeps its Autoplay switch per device, so spotatui could not read it from your account and always stopped; the new `behavior.streaming_autoplay` setting (Settings > Autoplay, on by default) decides it. It applies on restart.

### Fixed

- **Playback no longer stops after the first song of a session**: when spotatui started and took over your last session, and that session had been started from a list of songs (for example with shuffle on), the song played but nothing followed it, and a song started after a paused launch made the next one load paused. The librespot fork 0.8.5 finishes such a takeover with the songs of your session and keeps the playing state in step with the player.

- **No backend rebuild when a list ends**: when the native player stopped at the end of its list, spotatui took the stop for a stall, replaced the streaming backend after five seconds and reloaded the last song paused. A stop at the end of a list now ends playback cleanly.

- **A settings save keeps the settings of features the build lacks**: a save from a build without a feature (for example the desktop app, which has no AI DJ and no terminal cover art) removed that feature's keys from `config.yml`, so the terminal app lost its DJ keys and its cover art settings. A save now keeps every `behavior`, `keybindings` and `theme` key the build does not know.

- **A Qobuz, Subsonic or YouTube track started by URI shows its title**: when the AI DJ or an MCP client's `play_now` started a track that was not in the track table or the search results, the playbar, the window title and the OS media controls showed its URI (`qobuz:track:51628161`) for the whole track, with no artist and no duration. spotatui now looks the track up once it starts: Qobuz in its catalogue, Subsonic with the server's `getSong`, and YouTube from the video page yt-dlp already reads for the download, so YouTube costs no extra request. The URI stays on screen until the answer arrives, and a lookup that fails leaves it there without stopping playback ([#716](https://github.com/LargeModGames/spotatui/issues/716)).

- **Search and sort in a playlist see your own edits**: search and sort read the playlist pages that opening it had already loaded, and those pages were not refreshed after you removed or added a track in spotatui (also from another screen, MCP, the DJ or a Lua plugin), so a removed track came back and an added one was missing on a playlist longer than one page. An add or a remove now marks the loaded pages out of date, so the next search or sort fetches the playlist from Spotify again ([#750](https://github.com/LargeModGames/spotatui/issues/750)).

## [v0.44.0] 2026-10-12

### Added

- **Spotify without a developer app or a client ID**: spotatui now talks to Spotify the way the official app does, over its own Spotify session. Logging in is one step: spotatui shows a code and opens Spotify's pairing page, you confirm the code, and the login is cached. Search, your library, playlists (also Spotify's own), playback control on any device, the queue and recommendations all work this way, so the per-app rate limits and the endpoints Spotify removed for Development Mode apps no longer apply. Spotify in spotatui requires a Premium account; the login refuses a free account. `spotatui --reconfigure-auth` forgets the login and logs in again. Related artists on an artist page are empty for now.

- **MCP tools for your Spotify library**: an agent connected over MCP can now list your playlists, read an album or an artist, list your Connect devices and move playback to one, create a playlist, add tracks to it or remove one, like or unlike tracks, and follow artists. The writes take at most 20 tracks per call, a removal names the track and its position and is marked destructive so the client asks you first, and the in-app DJ does not get these tools.

- **A Year column for song tables**: the song tables (playlists, Liked Songs, search results, an album's tracks and Recently Played) can show the release year of each track's album. The column is off by default, so no layout changes; add `- { id: year }` to `songs`, `album_tracks` or `recently_played` under `tables:` in `config.yml`. Spotify and Subsonic tracks carry the year, and local files do when their tags have a date; for Qobuz, YouTube, Internet Radio and Apple Music tracks, and for a track whose date Spotify does not know, the cell stays empty. Lua plugins see the date as `release_date` on tracks in lists such as search results and saved tracks ([#698](https://github.com/LargeModGames/spotatui/issues/698)).

- **Spotify's own playlists show up in the sidebar**: Release Radar, daylist, the Mixes, Your Top Songs and the "This Is" and other editorial playlists you saved were missing. spotatui now reads the playlist list from your Spotify library, so they sit where they are in your library order and folders, and they open and play like any other playlist. Discover Weekly and the Daily Mixes appear once you save them in your library.

- **Apple Music as a source on macOS** (macOS only: in the macOS release builds, and the `apple-music` feature when building from source): spotatui drives the Music app, so the songs play through Music with your own Apple Music login and library. Press `d` and pick Apple Music: the sidebar lists "All songs" and your playlists (including Apple Music playlists you added to the library), opening one fills the track table, and search looks through your library. Play/pause, next, previous, seek, volume, the media keys and the playbar follow Music while it plays; next and previous step through the playlist or search results the song was started from and follow Music's shuffle setting. Only one player is audible when you switch inside spotatui: starting a Music song from spotatui pauses Spotify and the other sources, and starting one of those pauses Music first. Pressing play in the Music app itself while another source is playing is not detected. Music is launched in the background and never brought to the front; macOS asks once for permission to let your terminal control Music. The queue, shuffle/repeat toggles, likes and playlist edits are not available for Apple Music songs and say so ([#586](https://github.com/LargeModGames/spotatui/issues/586)).

- **`--debug` for bug reports**: `spotatui --debug` (or `SPOTATUI_LOG=debug`; `off`, `error`, `warn`, `info` and `trace` also work) makes the log record every Spotify request with its method, path, status and duration, and names the request that failed. Only spotatui and its native-streaming crates get the higher level. Other libraries stay at the normal level, and librespot's per-packet playback logging only comes in at `trace`. Tokens, request headers and known secret fields are never logged, and search terms are blanked. A debug log can still hold your Spotify user id and playlist ids, and a `trace` log adds full response bodies, so read it before you post it. Every log now starts with the version, OS and compiled features. spotatui prints the log path when it quits, also after a failure, and the error screen names it. A crash log (`spotatui_panic.log`) includes the last 200 log lines. See "Reporting a Bug" in the README ([#566](https://github.com/LargeModGames/spotatui/issues/566)).

- **Album years on the artist page, and a Release Date sort for Saved Albums**: an artist's album list now reads `Name - Artists (single, 2024)`; an album without a usable date (none, or Spotify's `0000`) keeps the old `(single)` text. Saved Albums can sort by release date: press `y` in the sort menu (press it again for newest first), or set `default_sort_saved_albums: release_date` (or `release_date:desc`) in `config.yml` or in Settings. Albums without a date go first in ascending order and last in descending order ([#698](https://github.com/LargeModGames/spotatui/issues/698)).

- **Setup guide for Local Files, Subsonic and YouTube**: `docs/configuration.md` now has a section for each of these sources. Local Files covers `local_music_path`: it defaults to the OS music folder, an empty value turns that default off, and `~` is not expanded. It also explains that each folder with audio files becomes a playlist, that the scan goes up to eight levels deep, and that it reads MP3, FLAC, OGG, M4A, AAC and WAV. Subsonic covers the server URL and login, and `SPOTATUI_SUBSONIC_PASSWORD`, which overrides `subsonic_password` and keeps the password out of `config.yml`. YouTube covers `ytdlp_path` and `SPOTATUI_YOUTUBE_PLAYLISTS_PATH`. The guide also names the cargo feature each source needs; all three are in the release binaries ([#668](https://github.com/LargeModGames/spotatui/issues/668)).

### Changed

- **`spotatui search` shows up to 10 results of each type**: without `--limit` it showed 4. It now asks for 10. `--limit` still picks a smaller number.

- **The native-streaming settings moved to `config.yml`**: `enable_streaming`, `streaming_device_name`, `streaming_bitrate` and `streaming_audio_cache` are now `behavior` settings, also in Settings, and the saved Spotify device is runtime state. spotatui copies them once from the `client.yml` of an older release, which stays on disk and is not read for the login any more.

- **Builds without native streaming have no Spotify**: Spotify support comes with the `streaming` feature (or `spotify-session` alone). The slim and headless builds play the other sources only.

- **Spotify steps aside while another source plays**: when Local Files, Subsonic, Internet Radio, YouTube or Qobuz takes over from Spotify playing on spotatui, spotatui now shuts its Spotify player down instead of only pausing it, so the spotatui device leaves the device list of your other Spotify apps until you play Spotify in spotatui again. That start rebuilds the player in about a second ("Reconnecting native streaming…") and then plays, and a Spotify track queued behind another source plays the same way. When the other source ends, Space or a media key resumes the Spotify track you left; previous, seek, volume, shuffle, repeat and next with nothing queued answer "Press play to resume Spotify" until then, and the device picker still lists spotatui (Enter on it reconnects). A track from another source queued in the middle of a Spotify playlist still only pauses Spotify, so the playlist continues without a reconnect, and when Spotify plays on another device nothing changes. Quitting now also shuts the spotatui device down, so your other Spotify apps show it as inactive.

- **One spotatui window at a time**: starting `spotatui` while another spotatui window runs now stops at once with "spotatui is already running (pid N)" instead of starting a second player beside the first. This includes `--reconfigure-auth` and `--play-file`: quit the running window first. CLI subcommands such as `spotatui playback` and `spotatui sync` still run beside it. Building from source now needs Rust 1.90 or newer.

- **Media controls stop showing the paused Spotify track while another source starts**: while Local Files, Subsonic, Internet Radio, YouTube or Qobuz fetches or probes its first track, the media panels (MPRIS, Windows, macOS), Discord, the window title, the lyrics and cover-art panes and the spotatui.com now-playing card show nothing instead of the Spotify track it replaced.

- **`docs/keybindings.md` lists every keybinding name**: the Default Keybindings table now has a Config key column with one row for each action you can rebind in `config.yml`. That includes rows that were missing before: `next_page`, `previous_page`, `jump_to_start`, `jump_to_end`, `force_previous_track`, `cover_art_view`, `remove_from_queue`, `save_settings` and the four move keys. The Key Format section lists every key name spotatui accepts (`space`, `pageup`, `home`, `ins`, `f0` to `f12`, `ctrl--` and more). It warns that `delete` means Backspace and `del` means Delete. It also says what happens to a value spotatui cannot read and to a name it does not know. A short note lists the help-menu keys that cannot be rebound, and `docs/configuration.md` now links to the table ([#608](https://github.com/LargeModGames/spotatui/issues/608)).

- **The installation guide matches the current releases and updates**: `docs/installation.md` now lists the Linux ARM64 archive and the Debian/Ubuntu `.deb` packages for amd64 and arm64. Its Updating section described a startup popup that no longer exists. It now explains that the terminal UI checks for a newer release at start, verifies the download against its checksum, installs it and restarts, while subcommands never update. It also says how to delay that with `auto_update_delay`, turn it off with `disable_auto_update` (recommended when a package manager owns the install), or skip one run with `--no-update` or `SPOTATUI_SKIP_UPDATE` ([#667](https://github.com/LargeModGames/spotatui/issues/667)).

- **Search and sort in a loaded playlist answer at once**: once every page of a playlist has loaded, the Ctrl+f search inside it and sorting its columns now use the songs spotatui already has instead of downloading the playlist from Spotify again. The search matches each word you type against the title, the album and the artists, ignoring case. A playlist that is still loading searches and sorts the way it did before ([#742](https://github.com/LargeModGames/spotatui/pull/742)).

### Fixed

- **Dragging on the playbar progress bar scrubs**: pressing the left mouse button on the progress bar and dragging only seeked on the first click, because the terminal input thread dropped every mouse drag before it reached the playbar. Drags with the left mouse button now get through, so the position follows the pointer as you drag ([#659](https://github.com/LargeModGames/spotatui/issues/659)).

- **A playlist opened while Liked Songs loads keeps its songs**: opening Liked Songs downloads all of its pages in the background. If you opened a playlist, an album or a list from another source before that download finished, the next page that arrived put Liked Songs back in the song table. A Lua plugin that asked for your saved tracks did the same. The download now fills only the Liked Songs cache while another list is open.
- **Empty Lua plugin fields are `nil`**: missing values in playback, track, device and other snapshots now match the documented `nil` behavior, so guards such as `if track.release_date then` correctly skip absent values. JSON decoding and plugin storage keep their existing null sentinel ([#736](https://github.com/LargeModGames/spotatui/issues/736)).
- **Clicking a row in a scrolled Settings list selects that row**: once the Behavior or Keybindings list had scrolled, a click counted rows from the top of the box without the scroll offset, so it selected a row scrolled out of view and the list jumped back to the top; a second click then edited that row. The click now adds the offset the list was drawn with, the way the other lists already do ([#661](https://github.com/LargeModGames/spotatui/issues/661)).

- **Focus keys follow the sidebar position**: with `sidebar_position: right`, the right key still moved focus into the content and the left key did nothing, because the keys assumed a sidebar on the left even though it was drawn on the right. Left and right now move towards and away from the sidebar as it appears on screen. Going back to the sidebar also returns to the panel you left (Library or Playlists) instead of always Library ([#738](https://github.com/LargeModGames/spotatui/issues/738)).

- **Sort menu shortcut letters sort again**: the sort menu lists a letter next to each field, but with the default keys `n` skipped to the next track, `d` opened the device picker and `a` jumped to the playing album instead of sorting, and the menu stayed open. The same happened to `A`, `T` and `R` in uppercase. The global keybinding match ran before the menu could see the key; the menu now gets every key while it is open, like the Party popup and the Create Playlist form, so each listed letter sorts and the menu closes ([#660](https://github.com/LargeModGames/spotatui/issues/660)).

- **CLI commands ask Spotify only for what they need**: every `spotatui playback`, `play`, `list` and `search` run used to fetch the Spotify device list and the current playback first, so `spotatui search` and `spotatui list --playlists` or `--liked` spent two Spotify requests they never read, and a rate limit on the device list made them fail. They now fetch neither. `playback` reads the current playback before it acts only for `--toggle`, `--like`, `--dislike`, `--shuffle`, `--repeat`, `--seek` and the share flags, and the status line after a command no longer downloads your Liked Songs. `spotatui play --uri` now stops at once with a non-zero exit for a URI it cannot start, instead of spending five Spotify requests, playing nothing and printing the Spotify status line: a `qobuz:` or `file:` URI gets a message that names its scheme, and any other, such as `spotify:episode:`, gets the list of Spotify URIs it accepts.

- **Esc on the Unsaved Settings prompt keeps the edit**: the prompt's hint says `Esc: Cancel`, but Esc closed Settings and dropped the staged change, doing what N does. Esc now hides the prompt and returns to the Settings list with the edit intact, and the Controls line names the configured back key (`Esc/x: Exit` after `back: x`) instead of a hard-coded q ([#664](https://github.com/LargeModGames/spotatui/issues/664)).

- **The reserved-key error names the key the way `config.yml` spells it**: trying to bind a reserved key in Settings said `The key Char('H') is reserved and cannot be remapped` (Rust's debug name) instead of `The key H is reserved...`, and the same text was logged when a `plugin_commands` entry was skipped. The message now uses the config spelling (`H`, `left`, `enter`, ...), and `docs/keybindings.md` and `docs/scripting.md` list the reserved keys ([#665](https://github.com/LargeModGames/spotatui/issues/665)).

- **Synced lyrics no longer stick on a header tag**: an LRC header such as `[ar:Queen]`, `[ti:Song]` or `[offset:+500]` used to become a blank lyric line. `[offset:+500]` landed at 8:20, so the state message said the lyrics were synced while the highlight stayed on that blank line for most of the song, and a body that was only tags never fell back to the plain lyrics. Those tags are now dropped. A one-digit fraction such as `[00:12.5]` is read as 12.5 seconds, and a longer fraction keeps its first three digits as milliseconds ([#673](https://github.com/LargeModGames/spotatui/issues/673)).

- **An unknown `--device` name stops the command**: `spotatui playback --device` and `spotatui play --device` used to ignore a name that matched no Connect device and continue on the saved device. They now stop with `no device with name '…'` and a non-zero exit, the same message `--transfer` already printed. Two devices with the same name use the first one ([#669](https://github.com/LargeModGames/spotatui/issues/669)).

- **Playback on another device is polled at the configured interval**: while a phone or another Connect device played, spotatui checked the playback state every second. It now uses `playback_poll_seconds` there too, with one extra check just after the current track should end and one a second after a playback command (play, pause, skip, seek, volume, transfer), so the next track and your own changes still show up right away.

- **Playback stays on your phone or car after you move it there**: with native streaming, moving playback from spotatui to a phone or CarPlay lasted about ten seconds before it jumped back to spotatui. While the other device takes over, Spotify briefly reports that nothing plays; the playback poll took that as an idle spotatui and moved playback back to it, and every rebuild of the idle Connect device after the handoff allowed it again. After a handoff spotatui now stays in the device list without taking playback until you pick it yourself, in the device list or from another Spotify app. Play in spotatui while no other device holds the playback picks up the last playback and plays it, with a status message; while your phone holds it paused, Play resumes it there, like Enter. Once Spotify no longer reports the phone (app closed), Play starts it here ([#693](https://github.com/LargeModGames/spotatui/issues/693)).

- **Slow Spotify work no longer holds up playback**: the AI DJ's playlist crawl, its catalogue lookups and the Ctrl+f search inside a playlist used to run in the one queue that also carries skips, seeks and track changes, so a Qobuz, YouTube or Local skip could wait seconds or minutes behind them. They now run beside that queue. The Ctrl+f search reads at most 10,000 tracks and says so when it stops there, a newer search replaces an older one that is still running, and late pages of the playlist no longer overwrite the search results. A Spotify request now gives up after 40 seconds instead of retrying for up to two and a half minutes. An AI DJ or MCP request to play or queue only Local, Subsonic, YouTube or Qobuz tracks now works without a Spotify login, and a request whose caller already gave up is no longer run late. A rate limit during the AI DJ's playlist crawl no longer leaves the library filter incomplete for the rest of the session.

- **The listening recap keeps a dash in the track title**: `Bohemian Rhapsody - Remastered 2011` used to show as `Bohemian Rhapsody` by `Remastered 2011` on the recap share card, and the Top Tracks list showed the whole line in bold with no artist under it. The recap split each entry on the first ` - `, so a title containing one lost half of itself to the artist slot. It now splits on the last ` - `, where the artist was appended, so the card and the lists show the full title with the real artist, and album names containing a dash stay whole ([#671](https://github.com/LargeModGames/spotatui/issues/671)).

- **Playlist sorting ignores letter case**: sorting a playlist by Name, Artist or Album put every capitalised title before every lowercase one, so `Banana` came before `apple`. The track table and the Ctrl+f search results inside a playlist now both sort without regard to case, so `apple, Banana, cherry` stay in that order ([#600](https://github.com/LargeModGames/spotatui/issues/600), [#672](https://github.com/LargeModGames/spotatui/issues/672)).

- **Artist pages open again**: in v0.43.0 Spotify answered spotatui's request for an artist's albums with `400 Invalid limit`, so opening any artist showed an error page. Artist pages now load every album through the same connection as the rest of Spotify, ten at a time, so an artist with a very large catalog takes longer to open ([#589](https://github.com/LargeModGames/spotatui/issues/589)).

- **Stats "Last 10 Days" uses your local date**: the panel on the Stats screen and the day list in the HTML listening recap labelled each play with its UTC date, while the streak strip and the hour chart already used local time. Outside UTC, plays near midnight landed on the wrong day: in UTC-5 a track played after 19:00 showed up under tomorrow, and in UTC+10 everything before 10:00 counted as yesterday. Days now follow your local date ([#602](https://github.com/LargeModGames/spotatui/issues/602)).

- **Stats "This Month" and "This Year" use your local calendar**: the Stats screen, `spotatui history recap --period month`/`--period year` and the AI DJ taste brief decided which month or year a play belonged to by its UTC date. Outside UTC, plays near a month or year boundary landed in the wrong period: in UTC+2 at 01:00 on 1 October, This Month still showed September ([#670](https://github.com/LargeModGames/spotatui/issues/670)).

- **`--completions powershell` works**: the README lists powershell among the supported shells, but only `power-shell` parsed, so `--completions powershell` failed with an invalid-value error. `powershell` is now the listed value, and `power-shell` still works ([#606](https://github.com/LargeModGames/spotatui/issues/606)).

- **Albums, Podcasts and Recently Played show their pane while loading**: the first time you opened one of them from the Library sidebar, the content pane stayed blank (no border, title or header) until the first page arrived, and stayed blank if that fetch failed. They now draw an empty titled table while they wait, like Artists does ([#610](https://github.com/LargeModGames/spotatui/issues/610)).

- **The Help menu and the episode list follow your paging keys**: the Help menu paged only with Ctrl+d and Ctrl+u, and a show's episode list jumped only with Ctrl+a and Ctrl+e, even after you rebound `next_page`, `previous_page`, `jump_to_start` or `jump_to_end`. Both now use your bindings, like track tables do, so a rebound key replaces the default there too. Jumping to the end of an empty episode page no longer crashes ([#598](https://github.com/LargeModGames/spotatui/issues/598)).

- **Screen hints name the key you actually rebound**: the empty Local, Subsonic and Qobuz sidebars and the device picker's "Reopen this screen" line always said `d`, the empty Queue always said `z`, and the visualizer title always said `q`, even after you rebound `manage_devices`, `add_item_to_queue` or `back` in Settings or `config.yml`. All five now print your configured key ([#609](https://github.com/LargeModGames/spotatui/issues/609)).

- **`spotatui play` no longer panics on an empty result**: `play -n` with a name that matched nothing crashed with "index out of bounds" for tracks, albums, artists, shows and playlists, and `play -u <empty playlist> -r` crashed with "cannot sample empty range". Both now fail with an error such as `no tracks with name '...'` or `playlist has no tracks`, and `spotatui search` with no hits prints that same message instead of a blank line ([#603](https://github.com/LargeModGames/spotatui/issues/603)).

- **Settings refuses a Playing Icon wider than one cell**: `playing_icon` must be one terminal cell wide, but Settings saved any value, so `>>` widened the playing row for the session, went into `config.yml` and was then dropped with only a log warning on the next launch. Settings now checks it like the gauge and sort icons: a wider or empty value keeps the current icon and shows "must be exactly one terminal cell wide" ([#597](https://github.com/LargeModGames/spotatui/issues/597)).

- **A very narrow track table no longer crashes spotatui**: widening the sidebar with `}` until a table pane was under 3 columns wide panicked with "attempt to subtract with overflow" in debug builds and silently wrapped to a huge column width in release builds. The columns now shrink to zero width instead ([#540](https://github.com/LargeModGames/spotatui/issues/540)).

- **Settings names every key, and catches conflicts on F-keys and Home/End**: the Keybindings tab showed `[unknown]` for keys bound to F0 to F12, Home, End, Tab or Ins, and `[ ]` for Space. Because the conflict check reads the row text back as a key, a key shown as `unknown` was skipped, so two actions could end up on the same F-key. Rows now use the same names `config.yml` does (`f5`, `home`, `space`), and a key that is already taken is refused with "already assigned" as for any other key ([#596](https://github.com/LargeModGames/spotatui/issues/596)).

- **An out-of-range number in Settings no longer wraps around**: saving Like Animation Frames as 256 wrote `like_animation_frames: 0` to `config.yml`, and the next launch refused to start until you edited the file by hand; a Seek Duration of -1 saved as 4294967295. Settings now clamps Seek Duration, Like Animation Frames, Table Scroll Padding and the two small-terminal sizes to the range their field can hold, so 256 frames saves as 255 and -1 ms as 0 ([#594](https://github.com/LargeModGames/spotatui/issues/594)).

- **Top Artists keeps band names with "&", "and" or a comma whole**: Stats split every artist name on " & ", " and " and ",", so a Spotify track by Mumford & Sons, Tyler, The Creator or Of Monsters and Men showed up as two made-up artists, each with the full play count, in Top Artists, the recap page, the share card and the AI DJ taste brief; a podcast show with "&" in its name was split too. Spotify already credits one artist per entry, so those names now stay whole. Local files, radio and plays without a Spotify link are still split, because their artists arrive as one joined string ([#601](https://github.com/LargeModGames/spotatui/issues/601)).

- **Shift + a non-ASCII letter triggers its uppercase binding**: on terminals that send Shift+letter as the lowercase letter with Shift held (kitty keyboard protocol), a binding such as `next_track: Ö` never fired and a binding on plain `ö` fired instead. Shift now turns any lowercase letter into its uppercase letter, as it already did for `a`–`z`. A letter whose uppercase is two letters, such as `ß`, stays as it is ([#553](https://github.com/LargeModGames/spotatui/issues/553)).

- **Settings > Icons edits the two repeat icons**: `repeat_track_icon` and `repeat_context_icon` loaded from and saved to `config.yml`, and the docs say every icon can be edited in Settings, but the Icons tab had no rows for them. It has now, next to Shuffle Icon. Like the shuffle icon they take any width, since the default glyphs are two cells wide ([#543](https://github.com/LargeModGames/spotatui/issues/543)).

- **An unknown theme color is an error, not black**: a color spotatui didn't recognise, such as `blue`, `#1e1e2e` or `255, 0`, was logged and turned into black. Typing one in Settings switched the theme to Custom and saved `Black`, a Custom theme in `config.yml` got black text, and the Lua `spotatui.popup` and `spotatui.set_theme` drew black instead of raising an error. Settings now refuses the value with "Invalid color" and keeps the current theme, `config.yml` keeps the default color for that field and still loads, and Lua raises. RGB values need exactly three numbers, so `1, 2, 3, 4` is refused too. Color names stay case-sensitive, like `LightBlue` ([#595](https://github.com/LargeModGames/spotatui/issues/595)).

- **H, M and L work in the Queue and Stats**: the help menu offers `H`, `M` and `L` to jump to the top, middle and bottom of a list, but the Queue popup and the Stats "Top Tracks" list ignored them. Both jump now; in the Queue, `H` goes to the "Now playing" row ([#542](https://github.com/LargeModGames/spotatui/issues/542)).

- **`ctrl--` and `alt--` keybindings work**: a binding with `-` as the key after a modifier was rejected with "Shortcut can only have 2 keys", so config.yml skipped it with a warning and Settings showed `alt--` while the old binding stayed active. Both now bind Ctrl+- and Alt+- ([#554](https://github.com/LargeModGames/spotatui/issues/554)).

- **The help menu no longer lists `Ctrl+p` for moving up**: the "Move selection up" and "Scroll lyrics" rows offered `<Ctrl+p>`, but with the default config `Ctrl+p` opens the Listening Party, which is checked first. Both rows now list only the keys that work there ([#599](https://github.com/LargeModGames/spotatui/issues/599)).

- **The help menu lists the Library unfollow and show follow keys**: `D` to unfollow an artist (in Library -> Artists, on an artist page's Related artists and in search results), `D` to remove a saved show in Library -> Podcasts, and `s` / `D` to follow and unfollow a show from its episode list all worked but never appeared under `?`. They are listed now, and the `w` row says it also saves an album from its track list and from an artist page's Albums ([#546](https://github.com/LargeModGames/spotatui/issues/546)).

- **Subsonic tracks show their track number**: the Subsonic client read the album track number from a `trackNumber` key that no real server sends, so every Subsonic track showed up as track 0 in spotatui. The OpenSubsonic schema names the field `track`, and spotatui reads it from there now ([#674](https://github.com/LargeModGames/spotatui/issues/674)).

- **Skipping a queued Subsonic, Qobuz or YouTube track stops its download**: when you skipped a queued track from one of these sources, or the queue moved on or was cleared while it was still downloading, the download kept running to the end and filled its temporary file. Only then was the result thrown away, so fast skips left downloads running in the background. The download is now cancelled as soon as its track leaves the queue slot, and for Qobuz the stream is closed too ([#491](https://github.com/LargeModGames/spotatui/issues/491)).

- **An out-of-range theme color no longer stops spotatui from starting**: a color in `config.yml` such as `text: "300, 0, 0"`, or a bad `cover_art_dither_color`, made spotatui quit at startup with `number too large to fit in target type` and no hint about which field was wrong. spotatui now logs a warning that names the field, keeps the default color for it (the dither color falls back to `auto`) and starts normally, as it already did for a malformed keybinding ([#547](https://github.com/LargeModGames/spotatui/issues/547)).

- **Spotify works behind an HTTP proxy**: the Spotify session opens its own connection to Spotify and ignored the proxy settings the rest of the app follows. On a network whose only way out is a corporate proxy, the login timed out, spotatui never showed up as a Connect device, and the log gave no reason. That connection now goes through `SPOTATUI_STREAMING_PROXY`, or else the usual `https_proxy` / `http_proxy` variables. Only `http://` proxy URLs work. A user name and password in the URL are dropped with a warning, because spotatui cannot log in to the proxy, so a proxy that requires a login answers 407. `no_proxy` is not read ([#570](https://github.com/LargeModGames/spotatui/pull/570)).

- **Caps Lock + Shift types lowercase on Windows**: with Caps Lock on, Shift + a letter gave the uppercase letter in spotatui, while other Windows apps give the lowercase one. The search box and playlist names got the wrong case, and the binding for the uppercase letter fired instead of the one for the lowercase letter. On Windows spotatui now keeps the letter the console already resolved, so Caps Lock and Shift cancel out as usual. Other platforms keep uppercasing Shift + a lowercase letter ([#590](https://github.com/LargeModGames/spotatui/issues/590)).

- **An invalid `--tick-rate` stops spotatui instead of being ignored**: a value that is not a whole number, such as `-t fast`, `--tick-rate 250ms`, `--tick-rate 1.5` or `--tick-rate=-5`, was silently dropped, so spotatui started with the tick rate from `config.yml` and the flag seemed to work. It now stops with an error that names the flag and the value. A number outside 1 to 999 still gets the existing range error ([#605](https://github.com/LargeModGames/spotatui/issues/605)).

- **CLI output keeps names with a `%` and shows podcast publishers**: `spotatui search --shows` printed `None` in place of every show's publisher. A playlist or track whose name contained a placeholder was also garbled, so a playlist named `100%hits` printed as `100Noneits`. The `--format` string is now filled in one pass: names are printed as they are, and a lone `%` (such as the one after the volume in the default `%v% %d`) stays. A show's publisher fills `%a` again, and prints `None` when Spotify sends no publisher. `%r` with no value now prints `None` like the other placeholders ([#604](https://github.com/LargeModGames/spotatui/issues/604)).

- **The theme docs explain `preset:` and list Tokyo Night**: spotatui writes `preset:` into `config.yml` on every save, and the colors under `theme:` only apply when `preset` is `Custom` or there is no `preset:` line. `docs/themes.md` did not say so, so custom colors copied from its example were ignored once a named preset had been saved. The example now starts with `preset: "Custom"`, the page says that preset names must match the table exactly (any other value is treated as `Custom`), and it adds Tokyo Night to the preset table and the `Ctrl-,` shortcut for macOS ([#544](https://github.com/LargeModGames/spotatui/issues/544)).

- **The AI DJ docs list the `copilot` and `opencode` presets**: the preset table in `docs/ai-dj.md` and the `dj_agent_command` row in `docs/configuration.md` named only four agent presets (`claude`, `codex`, `agy` and the legacy `gemini`), although `copilot` and `opencode` already worked as bare names. Both are listed now, with the command spotatui runs for each, without and with a model ([#607](https://github.com/LargeModGames/spotatui/issues/607)).

- **`spotatui play --random` starts a playlist again**: `spotatui play` on a playlist with `--random` stopped with "Error: missing field `items`" before anything played. The same command without `--random` worked. The random start only needs the playlist's track count, and spotatui now reads just that. If Spotify does not send a playlist's track count, the command stops with an error saying the count is unavailable, instead of treating the playlist as empty ([#650](https://github.com/LargeModGames/spotatui/issues/650)).

- **The example config can be uncommented safely**: in `examples/config.example.yml`, the commented `# theme:` block sat in the middle of the `behavior:` section, so uncommenting it moved the playbar control labels under `theme:`, where spotatui silently ignored them. The block now sits after the playbar labels, and its RGB override line stays commented, so uncommenting no longer creates a duplicate key. The example also lists `repeat_track_icon`, `repeat_context_icon` and the `stats` startup route. The header and `docs/configuration.md` no longer claim that a typo never stops startup: a few out-of-range numbers do ([#666](https://github.com/LargeModGames/spotatui/issues/666)).

- **A listening party stays open while the host plays something guests cannot follow**: when the host played Local Files, Subsonic, Internet Radio, YouTube, Qobuz or Apple Music, had native playback parked, or played nothing at all, spotatui sent the party relay no message. The relay closes a room after five minutes without one, so the party ended for everyone. The host now sends a keep-alive every two seconds instead, and the room stays open until the host goes back to Spotify ([#684](https://github.com/LargeModGames/spotatui/pull/684)).

- **The visualizer says when it cannot capture audio**: when PipeWire could not be reached on Linux, opening the visualizer printed libpipewire's `can't load config client.conf` error over the terminal UI, and the visualizer then showed nothing as if it were capturing. libpipewire's own logging is now quiet (set `PIPEWIRE_DEBUG` to see it again). On every platform, a capture that fails to open now shows "Visualizer can't capture system audio - see the log for details." in the status bar instead of being retried silently on every frame. The capture opens in the background, so opening the visualizer no longer stalls the UI. A failed capture is tried once each time you open the visualizer, so close and reopen it to retry, for example after plugging in a device (part of [#697](https://github.com/LargeModGames/spotatui/issues/697)).

- **The search cursor stays in the search box with every layout**: with `playbar_position: top` or `sidebar_position: right`, pressing `/` put the blinking cursor near the top-left corner of the terminal, inside the playbar or the content pane, while the search box was drawn somewhere else. The narrow full-width search row had the same problem with the playbar on top. The cursor is now placed from the search box as drawn, right after the text you type, and it stays hidden when no search box is on screen ([#662](https://github.com/LargeModGames/spotatui/issues/662)).

- **Startup Behavior "Pause" no longer opens an error page**: with Startup Behavior set to Pause and no Spotify device active, spotatui started on a full-screen `404 ... NO_ACTIVE_DEVICE` error page. With no active device nothing is playing, so the pause now counts as done and the app starts normally. The same holds for any pause sent while no device is active ([#704](https://github.com/LargeModGames/spotatui/issues/704)).

- **Focus keys work on Local Files, Stats and Playlist Sync**: Right from the sidebar did nothing on Local Files, so there was no keyboard way back to the folder list. Also, after Esc on Stats, Playlist Sync or Local Files, Left (`h`) and Down (`j`) did not move the hover to the Library sidebar or the playbar. These screens now behave like Liked Songs, Albums and the other Library screens ([#663](https://github.com/LargeModGames/spotatui/issues/663)).

- **Moving playback back to spotatui during a queued track plays it**: with native streaming, if you moved playback to your phone while a track from spotatui's own queue (`z`) played and then picked spotatui again in the Spotify app, the track loaded on spotatui paused and nothing was audible. Space played it for a moment before it paused again, and only a restart fixed it. A handoff now ends spotatui's queue episode, so playback you hand back to spotatui plays ([#708](https://github.com/LargeModGames/spotatui/issues/708)).

- **The AI DJ and MCP `play_now` start Qobuz, YouTube and Subsonic tracks that are not on screen**: a track the DJ or an MCP client asked for was dropped when it was not in the current track table or search results. The tool said it had sent the track, the status bar flashed "No Qobuz tracks to play" (or Subsonic) and nothing changed. When only part of a list was off screen, playback could also start on the wrong track. These tracks now play in the requested order. A YouTube track with an unknown length is no longer refused as a livestream. Until the source fetches the real title, the playbar shows the track's URI ([#716](https://github.com/LargeModGames/spotatui/issues/716)).

- **A stalled Qobuz track retries after 10 seconds and says why it failed**: when Qobuz stopped answering segment requests, each attempt waited the full 30-second request timeout. A track showed loading for about 90 seconds, then failed with `The format of the data has not been recognized`, which hid the real cause. A segment request that receives no data for 10 seconds is now dropped and retried on a new connection, so a brief stall recovers in seconds. A slow download that keeps receiving data is not cut off. When all three attempts fail, the track fails after about 30 seconds and the error names the segment failure instead of a decoder error, also when a Qobuz track is prepared for the queue. Each failed attempt is now written to the log ([#730](https://github.com/LargeModGames/spotatui/pull/730)).

## [v0.43.0] 2026-09-23

### Added

- **Playlist sync across sources**: link one playlist as the master and mirror it onto Spotify, Qobuz, Subsonic or YouTube. Press `m` on a sidebar playlist and pick the mirror source: a playlist with the master's name is adopted there when you have one, or created. Every start syncs the changes, `s` on the new Playlist sync screen runs it now, and `spotatui sync [--link NAME] [--dry-run]` does the same from a shell. Tracks are matched by ISRC first, then by title, artist and duration; a YouTube mirror is filled through `yt-dlp` searches, so its first run takes minutes. The master wins: additions land on every mirror in master order, removals follow, and anything on a mirror that matches nothing in the master is never touched. Links and their match caches live in `playlist_sync.yml` in the state directory. See `docs/playlist-sync.md`.

- **Optional theme-aware cover-art dithering** (`cover-art` builds): Enable it in Settings or with `behavior.cover_art_dither: true` to render two-color art in the playbar, full-screen view, and plugin widgets. Stucki is the default algorithm; Bayer 8×8 and Atkinson are also available, with a pixel scale from 1 to 3. The accent follows the current theme by default, or can be set independently with `theme.cover_art_dither_color`. Terminal cover-art requirements still apply.

### Fixed

- **The global song counter counts your songs again, from every source**: since v0.40.3 a song played on the spotatui device itself (native streaming) sent no count, so the counter only grew from songs on another device, app launches and users on older versions. The counter now watches what is playing instead of the Spotify playback poll: a song counts once it has played for 30 seconds (half its length for a shorter one), a song on repeat counts again each time through, and Local Files, Subsonic, Qobuz and YouTube count as well. Internet radio counts one song for every 2.5 minutes of listening.

- **Next page and previous page move through track tables again**: since playlists and Liked Songs load as one continuous list, `next_page` (`Ctrl+d`) did nothing in a track table and `previous_page` (`Ctrl+u`) jumped to the top. Both now move the cursor half a screen, and `next_page` loads the next page when the cursor passes the loaded rows ([#281](https://github.com/LargeModGames/spotatui/issues/281)).

- **Saved Albums no longer looks cut off after one page**: the list shows one page of albums at a time, sized by the terminal height, and only `next_page` (`Ctrl+d`) loaded the rest, so a library of hundreds of albums looked like it stopped at the first 47. Pressing Down on the last album now loads the next page, the way Liked Songs does, and `next_page` on the final page no longer fetches an empty page past the end ([#296](https://github.com/LargeModGames/spotatui/issues/296)).

- **Spotify can no longer take over during a source's start, or after its output device is gone**: a Local Files, Subsonic, Internet Radio, YouTube or Qobuz start pauses Spotify first and publishes its session only when the download, the stream probe or the decode succeeds, which is seconds to minutes. In that window, and after the source lost its output device, spotatui believed nothing owned the output: a media key or Space resumed the paused Spotify track on top of the incoming one, and a rate-limited Spotify command that had waited out its window ran against whoever played by then. A source now claims the output before it pauses Spotify, keeps the claim through a failed start or a lost device, and releases it when its queue runs out or when you start a Spotify track or context yourself; until then media keys, Space and the Spotify transport do nothing to Spotify. Commands held back by a rate limit remember who was playing and are dropped when that changed, a queued seek is dropped when its player is gone instead of hitting the next one, a volume change made under another source no longer replays at Spotify later, a seek under a queued Spotify track measures against that track, the media Stop key pauses Spotify instead of unloading it, and the token refresh timer stays quiet while another source plays and backs off for 15 s after a failure instead of retrying every tick and pinning an error page over the playback.

- **Spotify stays silent while another source plays**: a paused Spotify session could still act while Local Files, Subsonic, Internet Radio, YouTube or Qobuz played. A reconnect of the native player restored the old Spotify track on top of the source, the stalled-load watchdog rebuilt the player and showed "Native streaming disconnected", a late end-of-track event from Spotify skipped the track you heard, and the background steps of a shuffled Spotify context moved its position or reloaded it at the other source's position. Every source start, and every queued track from another source, now also marks Spotify as paused on purpose, so no recovery resumes it, and each of these native paths first checks who owns the output. A queued track from another source claims the output for its download, so Space and the media keys no longer resume the Spotify track it replaced. Moving playback to a Spotify Connect device is refused with "Another source owns playback" while another source plays; before, a transfer to an external device started a second player. When the output device of the queue is gone for good, the queue stops instead of restarting the suspended Spotify context on the new default device. A Spotify track that follows a track from another source in the queue is no longer preloaded, so it starts a moment later.

- **Terminal window title no longer says the old `spt` name**: with `behavior.set_window_title` on (the default), the title read `spt - spotatui` while nothing played and was put back on exit; it now reads `spotatui` ([#557](https://github.com/LargeModGames/spotatui/issues/557)).

- **Media keys on macOS control spotatui again**: since v0.42.0 the play/pause, next and previous keys went to Apple Music instead of spotatui, because the app no longer ran on the main thread there. macOS runs it on the main thread again; Windows keeps its larger-stack thread ([#527](https://github.com/LargeModGames/spotatui/issues/527)).

- **Other people's playlists open on your own Spotify app**: an app in Spotify's Development Mode gets `403 Forbidden` for the tracks of a playlist you neither own nor collaborate on, and spotatui showed that as a full-screen error. Such a playlist now loads its tracks through the native streaming session instead, and says so in the status bar when that fails too. Errors on your own and collaborative playlists still show as before ([#530](https://github.com/LargeModGames/spotatui/issues/530)).

- **An artist page opens when Spotify refuses its related artists**: a `403` or `404` from the related-artists endpoint replaced the whole artist screen with an error page. It now counts as no related artists, and the empty column is dropped so tracks and albums share the width.

- **Keybindings accept non-ASCII characters**: a single `ö`, `é` or `ß` (also with a modifier, such as `ctrl-ö`) in `config.yml` was rejected as more than one character; it now binds like any other key ([#541](https://github.com/LargeModGames/spotatui/issues/541)).

- **A new track under native shuffle starts at its beginning**: picking a track while client-side shuffle was on could start it at the position of the track that played before.

- **`--help` text cleaned up**: the help no longer calls the binary `spt`, lists the `%u` and `%r` placeholders of `--format`, fixes typos and capitalisation, and gives the `--volume` range as 0 to 100.

## [v0.42.0] 2026-09-08

### Changed

- **Your own Spotify app now comes first**: Spotify rate limits are per app, and the shared ncspot client ID that the quick setup uses is counted against every ncspot and spotatui user at once, so playlists stopped loading and the log filled with `429 Too Many Requests` no matter what spotatui itself did. Option 2 of the setup wizard (`spotatui --reconfigure-auth`) now writes your own app as the primary `client_id` and keeps the shared id only as the fallback for a failed login; before, it was the other way round and your own app was never used while the shared one still answered. A `client.yml` from an older version is read the new way round, but your app still needs one login: the first launch after the upgrade runs on the shared id and says so until you run `spotatui --reconfigure-auth` once. When a session runs on the shared id, the rate-limit status message and the log say so and name `spotatui --reconfigure-auth` as the way out, the wizard's text says which option shares its limit, the wizard asks for the port before it prints the Redirect URI to register, and the login's wait for the browser callback gives up after three minutes instead of holding startup forever. A rate limit on the plan check at startup no longer switches native streaming off for the session: the check waits for the window and asks again.

- **Status messages and errors share the bar more predictably**: every status message the network layer shows now lasts as long as `status_message_ttl_percent` says, the way the in-app ones already did, and none of them overwrites an error that is still on screen; the error stays until its own time is up. A normal message shown right after an error is no longer drawn in the error colour.

- **GitHub releases list every download as a link**: the release page now carries direct download links for each binary instead of bare file names, adds the Debian/Ubuntu `.deb` packages (amd64 and arm64) to the list, and takes its notes from the merged pull requests instead of an excerpt of this file.

### Added

- **Qobuz source** (`--features qobuz`, included in the Linux, macOS, and Windows release binaries): spotatui can now play your Qobuz library. Pick Qobuz in the first-run picker or the `d` menu and log in through the browser; the token is saved in `qobuz_credentials.yml` (owner-only on Unix), and `SPOTATUI_QOBUZ_TOKEN` overrides it. The sidebar lists your favorite tracks, playlists, and favorite albums, search finds tracks, and every playback feature the other sources have works: next/previous, seek, repeat and shuffle, the cross-source queue, `last_session.yml` resume, cover art, lyrics, and OS media controls. Playback uses the same encrypted stream the Qobuz web player uses: each track is decrypted and rebuilt as a FLAC temporary file while it plays through spotatui's own engine (playback starts after the first segments arrive, and a seek past the downloaded part continues the download from there), all off the event pump so the UI stays responsive. `behavior.qobuz_quality` picks the stream (5 MP3 320, 6 FLAC 16/44.1, 7 FLAC 24/96, 27 FLAC 24/192; default 6). The constants the API needs are read from the Qobuz web player at runtime and cached by bundle version, never embedded; `SPOTATUI_QOBUZ_APP_ID`, `SPOTATUI_QOBUZ_APP_SECRET`, and `SPOTATUI_QOBUZ_OAUTH_KEY` override them when Qobuz changes its web player.

- **Fuzzy filter for the Settings screen**: Press the search key (`/` by default) in Settings to filter the rows instead of scrolling for one. The query is a fuzzy subsequence, so its characters only have to appear in order: `volinc` finds **Volume Increment** and `skms` finds **Seek Duration (ms)**. Rows match on their name and on their `config.yml` key, and are ranked best-first with the matched characters highlighted, so every row the filter leaves shows why it is there. `Enter` applies the filter, `Esc` clears it before it means "leave Settings", and the filter survives `←`/`→` so one query can be walked across tabs. It reuses the Help menu's filter input, so the editing keys (`Ctrl+W`, `Ctrl+U`, `Backspace`) are the same on both screens ([#469](https://github.com/LargeModGames/spotatui/issues/469)).

- **Tokyo Night theme**: `preset: "Tokyo Night"` under `theme:` in `config.yml` (or the Theme row in Settings) switches every colour to the [Tokyo Night](https://github.com/folke/tokyonight.nvim) palette, next to the existing presets.

- **Adaptive theme from the cover art**: with `behavior.cover_art_theme: true` (the **Adaptive Theme** row in Settings; off by default), the accent colours follow the album that plays. The two dominant colours of the cover become the active border, banner, hover and selection colours, the playbar progress, the highlighted lyric line and the visualizer bars, fading in over under a second at every track change and fading back to your preset when you switch it off. Text, background, hints and error colours stay as the preset sets them so nothing becomes unreadable on a washed-out cover. The cover is fetched for its colours even when the art pane is hidden. Only in builds with the `cover-art` feature, which every release binary has.

- **cava visualizer**: the analysis screen's default visualizer is now a port of [cava](https://github.com/karlstav/cava)'s engine, running inside spotatui with no cava install needed. Bars are drawn in eighth-blocks as a mirrored stereo layout with the bass meeting in the middle, and the bar count follows the terminal width. `V` on the analysis screen cycles between it and the Braille bar graph; in `config.yml` the styles are `Cava` and `BarGraph`, and a file that still says `Equalizer` or `Classic` loads as `Cava`.

### Fixed

- **Your own Spotify app works again for search, follow, and playlists**: since March 2026 Spotify runs Development Mode apps (every app you create yourself; the shared ncspot client ID is exempt) against a smaller API. The search endpoint caps `limit` at 10, while spotatui sized every search request by the terminal height, up to 50, so with your own client ID every search on the search screen and in the add-to-playlist picker ended in `Spotify API 400 Bad Request ... "Invalid limit"`. Search requests are now capped at 10 results per category; the library pages keep their 50, and `spotatui search --limit` and the DJ's `search_tracks` tool accept 1 to 10. The artist follow check that runs after every search, follow and unfollow of an artist, creating a playlist, removing a track from a playlist, and the DJ's Liked Songs check, playlist crawl and queue-by-URI lookup still used endpoints Spotify removed for those apps (`me/following`, `users/{id}/playlists`, `playlists/{id}/tracks`, `me/tracks/contains`, `tracks?ids=`), which answered `403 Forbidden`; each now uses its replacement (`me/library`, `me/playlists`, `playlists/{id}/items`, one `tracks/{id}` per track), and a failed follow check is logged instead of taking over the screen. The artist screen's top tracks and related artists, Discover, and Recommendations have no replacement for Development Mode apps yet.

- **A Listening Party can no longer start Spotify on top of another source**: with Local Files, Subsonic, Internet Radio, YouTube or Qobuz playing, native Spotify streaming is only paused, and the party relay (a guest following the host's state, a host running a guest's command) still picked the Spotify player from its device identity. It transferred and activated the Connect device and loaded the host's track into it, or paused, skipped and seeked the paused player, so Spotify audio started on top of the track you were hearing. Every Spotify playback call now checks who owns the output first and does nothing while another source plays (switching Spotify to the spotatui device says so; switching it to another device still works), and the party ignores messages until Spotify plays again. The host publishes only a Spotify track it plays itself: while it plays another source or the cross-source queue it sends nothing instead of the suspended Spotify track, and a guest ignores a state it cannot play instead of pausing or resuming its own music to match. Party commands now run through the same path as a keypress.

- **The jump and add-to-playlist keys follow the track that plays**: with a Spotify track playing from the cross-source queue, jump to album (`a`), jump to artist (`A`) and add the playing track to a playlist (`w`/`W`) acted on the track of the *suspended* Spotify context, so they opened the album, the artist and the picker for a song you were not hearing; they now use the queued track itself, and jump to context (`o`) says the queue slot has no play context. Under Local Files, Subsonic, Internet Radio, YouTube or Qobuz those five keys (`a`, `A`, `o`, `w`, `W`) say they need a Spotify track playing instead of acting on the suspended one, and with nothing playing the three jump keys say so instead of doing nothing. Like (`F`) already followed the queued track and keeps doing so; it now shares the same resolution.

- **Spotify's rate limit no longer crashes spotatui at startup**: with a cached login, startup verifies the token with one `/me` request, and that request went straight through rspotify with none of the pacing and `Retry-After` retries every other Spotify call gets. A 429 there ended the process with `Error: http error: status code 429 Too Many Requests` before the UI existed, and relaunching only added more unpaced hits on a rate limit that is shared by everyone using the same client ID. The check now goes through the same paced, retrying request path as the rest of the app, and when Spotify still answers with anything other than a rejected token (a rate limit that outlasts the retries, an outage, no network) spotatui keeps the cached token and starts instead of quitting; the native-streaming account check asks again with its own retries ([#504](https://github.com/LargeModGames/spotatui/issues/504)).

- **Logging in to Spotify no longer fails with "Unable to connect" when the browser was not already running**: both login flows (the startup wizard and `d` then Spotify in the app) opened the browser first and only then started listening for the OAuth redirect on `127.0.0.1:8989`. On Linux desktops where `xdg-open` runs the browser in the foreground (Hyprland and other sessions it does not recognise), a browser that was not already open kept that launch call from returning until the browser was closed, so the listener never started and the redirect landed on a closed port; inside the app, the network layer was stuck for the same time. The listener is now bound before the browser opens, and every browser launch (Spotify login, Qobuz login, the listening recap) is detached so a launcher that waits can never stall spotatui.

- **The sidebar, the help menu and Settings only offer what your source can do**: without a Spotify session the Library panel used to be hidden under every other source, which also hid Friends and Stats even though neither needs Spotify, while under the Spotify scope it kept offering Liked Songs, Albums, Artists, Podcasts, Discover and Recently Played, each ending in the "Spotify not connected" message. The panel is now drawn under every source with the rows that work: Friends and Stats always, Local Files and AI DJ when built in, and the six Spotify rows only with a Spotify session; a mouse click on the panel lands on the row you see. The help menu (`?`) applies the same rule: a rebindable key that needs Spotify or another source stays listed with a `(needs Spotify)` / `(not for Local Files)` / `(Internet Radio only)` suffix, and a fixed key of a screen your source cannot reach is left out. Settings hides the Spotify-only behavior rows (the playback poll, the liked and episode icons, the saved-library sort orders, the community pin) without a session, marks the Spotify-only key rows the same way, offers only `home` and `stats` as startup routes without a session instead of five screens that would open empty, and names the `d` row "Switch Music Source" to match the help menu. The copy-song-URL and copy-album-URL keys now follow the track that plays, not the browse scope: a Spotify track playing under another source still copies, and with nothing playing both keys say so instead of doing nothing. The search key without a Spotify session says so too, instead of opening an input that cannot search.

- **Disconnecting headphones no longer freezes spotatui**: with a decoded source playing (Local Files, Subsonic, Internet Radio, YouTube, Qobuz), unplugging the output device — Bluetooth headphones disconnecting, a USB DAC pulled — left the audio engine waiting on an audio callback that would never run again. Because that wait happens on the same serial queue every other request goes through, the whole app stopped responding: playback was silent *and* searches, browsing, and playback controls stopped working until restart. The engine now notices the device is gone - both when it is unplugged and when the system simply moves its default output elsewhere, which nothing reports - and refuses those calls instead of waiting, then rebuilds the output on the new default device and puts the track back where it was. Unplugging pauses it there, the same thing macOS does when AirPods come out; plugging something in keeps it playing, now through the device you just connected. Radio stops instead (a live stream has no position to return to), and a track playing from the queue resumes at the next queued item ([#496](https://github.com/LargeModGames/spotatui/issues/496)).

- **A radio station spotatui cannot decode no longer freezes the app**: picking certain stations played nothing, showed no error, and left the app unusable — the music already playing kept going, but search and the playback controls stopped responding until restart. Starting a station ends with working out its audio format, and that search reads the stream until it recognises something; a live stream never ends, so a station in a format the decoder does not know left it reading forever, blocking everything else. Tune-in is now bounded like the connection and header steps already were: it gives up, stops the download, and says the format was not recognised. Common on Italian and other European stations, which often broadcast a variety of AAC the bundled decoder does not identify — those still will not play, but they now fail in a second or two and leave the app working ([#497](https://github.com/LargeModGames/spotatui/issues/497)).

- **The extra music sources now play on macOS**: Local Files, Subsonic, Internet Radio, YouTube, and Qobuz all decode through one shared audio engine, and that engine refused to open an output device on macOS, so picking any of those sources answered "No audio output for local playback" instead of playing. The refusal was inherited from crashes in librespot's own older audio backend ([#9](https://github.com/LargeModGames/spotatui/issues/9)/[#20](https://github.com/LargeModGames/spotatui/issues/20)) and never applied to this engine, which is a different, newer output path; measured on CoreAudio, it plays. All five sources now work on macOS and are included in the macOS release binaries. Native Spotify streaming is unaffected: it keeps its own portaudio backend. The macOS media keys and Now Playing now work for these sources without a Spotify login.

- **Local files: nested music folders are now browsable**: the local-files library only listed the immediate subfolders of `behavior.local_music_path` and only counted the audio sitting *directly* inside them, so a library organised one level deeper — `Artist/Album/…`, or a downloader's `Jamendo/Playlist - Fresh & New/…` — showed those container folders with a `0` track count and an empty track table when selected. The scan now walks the tree up to eight levels deep: every folder that actually holds audio becomes a playlist, named by its path relative to the music root (`Jamendo/Playlist - Fresh & New`), while folders that only contain other folders are no longer listed at all. Linked folders are walked once, hidden entries are skipped in both the folder count and the track table, and a folder that cannot be read is skipped instead of failing the scan, so neither a link loop nor one permission-denied folder can hide the rest of the library.

- **Self-update now works on Linux ARM64**: the checksum verifier only knew four platforms, so `spotatui update` aborted with "unsupported platform" on aarch64 Linux (Raspberry Pi, ARM servers, Asahi) even though every release publishes `spotatui-linux-aarch64.tar.gz`. The platform table now covers all five published targets, with a test pinning it against the release workflow ([#440](https://github.com/LargeModGames/spotatui/issues/440)).

- **A malformed keybinding no longer crashes spotatui at startup**: a binding like `ctrl-`, a bare `ctrl`, or a multi-key suffix like `ctrl-ab` in `config.yml` panicked (or was silently mis-read) during config load, before the UI existed. It is now a logged config warning naming the offending shortcut, that binding keeps its default, and the app starts normally, like every other invalid config value ([#441](https://github.com/LargeModGames/spotatui/issues/441)).

- **The Stats screen can be chosen as the startup screen from Settings**: `startup_route: "stats"` always worked when typed into `config.yml`, but the in-app Settings cycle never offered it. The cycle now matches the full startup-route list, and a test keeps the two from drifting again ([#443](https://github.com/LargeModGames/spotatui/issues/443)).

- **Plugin keybindings can no longer silently shadow remove-from-queue**: the collision check that rejects plugin commands bound to named action keys was missing `remove_from_queue` (default `x`), so a plugin bound to `x` loaded without a warning and fought the queue view for the key. It is now rejected with the same collision warning as every other named action ([#445](https://github.com/LargeModGames/spotatui/issues/445)).

- **Native streaming no longer steals playback back after a Spotify Connect handoff**: session teardowns are now classified by librespot's disconnect reason instead of inferred from connection state. When playback moves from spotatui to a phone, car, or another device, the rebuilt Connect backend stays idle: the published queue slot and any parked playback request are cleared instead of replayed, the dead queue slot no longer owns the playbar and transport controls, recovery re-registration no longer transfers playback off a device that took over, and the "Playback moved to another Spotify device." message is no longer overwritten by a bogus "recovered" notice. Unexpected shutdowns still restore playback, including a queue playing over an idle app, and local shutdowns stay stopped ([#437](https://github.com/LargeModGames/spotatui/issues/437)).

- **Spamming Previous on the first track no longer bricks native streaming**: under native streaming, pressing Previous within the first 3 seconds of the first track of a context (or after skipping back through every earlier track) told librespot to go to a track that does not exist, and librespot answered by *stopping* playback: audio went silent, the progress bar froze, and Play, Pause, and Seek could not bring it back until a track was started by hand or playback was transferred from another device. That is upstream librespot behaviour, so the fix lives in our maintained fork (0.8.2): Previous with nothing before it now restarts the current track, the way Spotify's own clients do, and a seek made on the player also updates the position librespot uses for its 3-second rule, so a second press right after a restart goes to the previous track instead of restarting again ([#366](https://github.com/LargeModGames/spotatui/issues/366)).

- **`nix build` and `nix run` download crates again**: since 2026-08-27 every crate fetch in the flake build failed with HTTP 403, on released tags too. crates.io now refuses the deprecated `api/v1/crates/<name>/<version>/download` endpoint to the fetcher nixpkgs uses, and the nixpkgs revision pinned in `flake.lock` (March 2026) downloaded every crate through it. The pin moves to current `nixos-unstable`, whose `importCargoLock` fetches from `static.crates.io` instead, and the Nix toolchain goes from Rust 1.93 to 1.97 with it. That nixpkgs (26.11) also dropped x86_64-darwin, so the flake no longer declares that system; Intel Mac users keep the release tarball, which is still built ([#493](https://github.com/LargeModGames/spotatui/issues/493)).


- **spotatui starts and plays without a Spotify login**: a launch used to open the browser for a Spotify login whenever no token was cached, even for someone who had picked Local Files, Subsonic, Internet Radio, YouTube or Qobuz and never wanted one, and a cancelled login was written to `state.yml` so the next launch asked again. The browser now opens only right after the setup wizard or `--reconfigure-auth`; a plain launch loads the cached token silently and starts without one, and `d` then Spotify logs in from inside the app. A CLI subcommand without a token stops with "Spotify is not connected. Start `spotatui`, press `d` and pick Spotify to log in." instead of opening a browser. Without a session, the transport keys say "Nothing is playing" instead of sending commands to a Spotify that is not there, starting a track from a source the binary was built without says which feature is missing instead of tearing down what plays, and starting or joining a Listening Party says Spotify is not connected instead of hanging the app. On Windows, the media keys and the system media overlay now work for the decoded sources without a Spotify login.

- **A Spotify rate limit no longer stalls the other sources**: a `429 Too Many Requests` used to be retried in place, sleeping on the same serial queue every other request goes through, so a saturated shared client ID delayed a Qobuz or Local Files track change or skip by up to half a minute and put the error page up. Spotify's `Retry-After` is now remembered, requests that would hit Spotify inside that window are queued in order and released when it ends, and the bar says "Spotify rate limit: waiting 30s" once. The playback poll also stops while another source owns the sink, so it no longer spends the rate limit for nothing.

- **The error screen no longer latches for the rest of the session**: an error, once shown, stayed recorded forever; leaving the screen by pressing the search key rewrote the error frame into the search input, after which no later error could render at all. Errors now expire after a minute (an expired error still on screen hands its text to the status bar), Esc and the back key dismiss the frame and the message together, and the search key on the error screen dismisses it first. A failed `state.yml` save is a status-bar message instead of the error page, reported once per failure run rather than twice a second.

- **`cargo install spotatui` gets the maintained librespot fork**: the fork was pulled in through a `[patch]` section that cargo drops when a crate is published, so a crates.io install silently built against upstream librespot 0.8.0 and missed every fork fix (the CDN 530 fallback, dealer reconnects, the hardened OAuth listener). The fork is now published as the `spotatui-librespot-*` crates and pinned directly, so every install method builds the same player.

- **A symlinked `config.yml` keeps its link, and a read-only one no longer aborts startup**: config files managed by home-manager, stow or chezmoi are symlinks into a store that may be read-only, and every write replaced the link with a plain file or, for a read-only target, crashed at boot. Writes now follow the link and swap the file at its target, a dangling link gets its target created, and a write into a read-only store fails with an error and leaves the link alone. The global song counter prompt, the first-run source picker and the Subsonic setup warn that the answer could not be saved and carry on (the prompt names `enable_global_song_count` as the key to set by hand); the settings editor still shows the error and applies the change for the session ([#512](https://github.com/LargeModGames/spotatui/issues/512)).

- **A queued Spotify track no longer goes silent at its end**: under native streaming, when a track playing from the cross-source queue ended, librespot looked for the next track of a context it had never loaded, found none and stopped the player, so the next queued item never played; the playback poll also redrew a paused playbar over queued playback it could not see. The fork (0.8.3) now tells the queue's loads apart from its own context, and the poll no longer marks queued playback paused.

- **The CLI works again when no Spotify device is active**: `spotatui playback --play`, `--pause`, `--next`, `--previous`, `--seek`, `--shuffle`, `--repeat`, `--volume` and `spotatui play` all failed with `404 NO_ACTIVE_DEVICE` as soon as the TUI had exited, which is the CLI's normal state. On that answer, each command now retries once on the device saved by `spotatui set-device`, which also activates it; a failed retry shows the original error. `play --queue` cannot be retried this way, since queueing cannot activate a device ([#464](https://github.com/LargeModGames/spotatui/issues/464)).

- **Plugins and agents respect who owns playback**: a Lua plugin's `set_repeat` reached the real Spotify device while the cross-source queue or a radio station owned the sink, changing the repeat mode of a player that was not on screen; it now gets "Repeat does not apply to this source" like the key does ([#376](https://github.com/LargeModGames/spotatui/issues/376)). The MCP and AI DJ `skip_track` tool went straight to Spotify as well, skipping the wrong player while the queue or a decoded source played; it now takes the same path as the next-track key.

- **YouTube downloads retry through the embedded player**: YouTube's PO-token enforcement makes most label uploads fail with a 403 on the default player clients, so those videos would not play. A failed download is retried once through the `web_embedded` and `tv_embedded` clients, which still serve embeddable videos without a token; a video that is both token-gated and not embeddable still fails, with the original error.

- **AI DJ no longer crashes when the config directory cannot be written**: the DJ's agent CLI ran in a scratch directory under the config dir and failed outright when that could not be created, as in a Nix sandbox or a read-only home. It now falls back to a fresh, owner-only directory under the system temp dir, and a failed launch of the agent command names the directory and the OS error instead of implying the binary is missing ([#478](https://github.com/LargeModGames/spotatui/issues/478)).

## [v0.41.0] 2026-08-10

### Added

- **MCP server: drive spotatui from your coding agent, with no API key** (`--features mcp-server`): spotatui can expose your player and listening history as [Model Context Protocol](https://modelcontextprotocol.io) tools, so Claude Code, Codex, Gemini CLI, or any MCP client can act as your DJ — reading what you have been listening to, searching the catalogue, and queueing tracks. It rides the agent subscription you already have, so there is no key to configure and no LLM client compiled into spotatui. Setup is one line handed to your agent: point it at [`docs/mcp-setup.md`](docs/mcp-setup.md), which is written as instructions for an agent to follow, and `spotatui mcp status` gives it a safe, machine-checkable probe of each step (never run `spotatui mcp` to test — that command *is* the server and blocks on stdin). Off by default: set `behavior.mcp_enabled: true`, and the socket binds loopback-only behind a token in `~/.config/spotatui/mcp.json`. Written against protocol revision `2026-07-28` — which removed the `initialize` handshake and made MCP stateless — and **dual-era**, so it also answers `initialize` for the clients shipping today, which would otherwise fail outright against a modern-only server. Ask an agent for "songs like X" and a good recommender names tracks you already own, so `search_tracks` marks every result `[owned]` or `[new]` — Liked Songs plus playlists you own or collaborate on — which reaches the agent exactly when it is choosing, with no extra round trip. `queue_tracks` also takes `exclude_owned: true` for an agent that wants the guarantee rather than the hint; it reports what it skipped and substitutes nothing. Neither is on by default: an agent told to queue one specific track you happen to own should get that track, not an explanation.

- **Agent plugin: connect your agent to the MCP server, with a DJ skill, in one install**: `agent-plugin/` packages the MCP server registration together with a `spotatui-dj` skill that teaches the agent how to DJ — read the listening history first, search before queueing by name, queue rather than interrupt. It ships in both the vendor-neutral [Agent Plugins 1.0](https://agent-plugins.org) format and Claude Code's plugin format from the same directory, and installs from this repo's marketplace (`/plugin marketplace add LargeModGames/spotatui`, then `/plugin install spotatui@spotatui`). It replaces the client-registration step of [`docs/mcp-setup.md`](docs/mcp-setup.md) only; the binary still needs `--features mcp-server` and `behavior.mcp_enabled: true`. These are *agent* plugins for AI clients, unrelated to spotatui's in-app Lua plugins.

- **AI DJ inside spotatui** (`--features ai-dj`): a DJ screen (Ctrl + J) with a chat prompt, continuous auto-queue (Ctrl + T), an "only tracks I don't already have" filter (Ctrl + O), and a vibe shift (Ctrl + Y) that drops the DJ's own queued tracks so a change of direction is audible now rather than six tracks from now. It **holds a conversation and drives the same tools an MCP client does**: a turn is up to four steps, and each step the model can search the catalogue, read your queue, queue tracks, or simply reply — so it can ask what you actually want before it plays anything, and answer a question without queueing at all. The tool list is the MCP server's own table rather than a copy, so the two front doors can never drift apart in what they can do. Every tool call is shown in the transcript as it runs, and the `…thinking (2/4)` row keeps a slow turn distinguishable from a hang, which matters because each step of an agent-CLI turn is a fresh subprocess. The auto-queue refill and the vibe shift deliberately get two steps and may not stop to ask anything: nobody is watching the screen for either. The brain is pluggable: a **locally installed agent CLI** (`claude`, `codex`, `agy` for Antigravity, `copilot` for GitHub Copilot, `opencode`, or anything headless, with no API key), the Anthropic Messages API, or any OpenAI-compatible endpoint including **local models** via Ollama and LM Studio. The first time you open it, the DJ asks which of your installed agents to use and which of that agent's models, because the default backend spends the coding subscription you already pay for and the heaviest model exhausts a Claude Pro plan in a handful of turns; the answer reaches an agent CLI as that CLI's own flag (`claude --model haiku`, `agy --model gemini-3.6-flash-low`) and the API backends as a model id priced per token, and Ctrl + G reopens the picker at any time. Only aggregate names from your local listening history ever reach a model (no identifiers, no timestamps), and suggestions the catalogue cannot confidently match are dropped rather than approximated, so an invented track never becomes a near-miss in your queue. This is spotatui's own DJ rather than Spotify's, which cannot be started through the public API ([#196](https://github.com/LargeModGames/spotatui/issues/196)); it also sidesteps Spotify's restriction of `/recommendations` to apps registered before 2024-11-27 by having the model do the recommending. See [`docs/ai-dj.md`](docs/ai-dj.md).

- **Help search highlights its matches**: While filtering the Help menu (search key, `/` by default), every occurrence of your search terms is now highlighted in the visible rows, so you can see at a glance which part of a row matched. Highlighting follows the same smart-case rule as the filter itself ([#408](https://github.com/LargeModGames/spotatui/issues/408)).

- **Generated app state now uses XDG state/cache directories**: `config.yml` stays in the app config directory for user-authored settings, while runtime-managed state (`state.yml`), listening history, last playback session, and Spotify token caches move to the app state directory. Native streaming credentials and audio cache move to the app cache directory. Existing config-dir runtime fields, radio favorites, listening history, playback-session files, Spotify token caches, and legacy native streaming credentials and audio cache are migrated on first use when the new target path does not already exist, preserving free-source startup, existing in-app radio favorites, Spotify login sessions, and native streaming setup during upgrade. If a new state/cache target already exists, the legacy file or directory is left in place instead of being merged or overwritten.
- **Community playlist pinned in the sidebar**: A shared, Discord-curated Spotify playlist now sits pinned at the top of your Spotify playlists, so you can open it in one keystroke without following it first. It is toggleable from Settings → Behavior (`behavior.pin_community_playlist`, default on), and a one-time prompt on first launch explains that you add songs to it with the `/queue` command in the spotatui Discord and lets you hide the pin. The pin disappears automatically once you follow the playlist yourself, so it never shows twice. The `+ Add Playlist` button also moved to the top of the sidebar and is now clickable with the mouse.

### Changed

- The `Logging to: …` startup notice now goes to **stderr** instead of stdout, so piping a subcommand's output (`spotatui history recap > file`) no longer captures it. stdout is program output; this matters most for `spotatui mcp`, where the MCP spec requires that nothing but protocol messages reach stdout.

### Fixed

- **Lyrics fall back to a fuzzy search when the exact lookup misses**: spotatui asked LRCLIB only through `/api/get`, which is an exact signature match: title, artist, and duration (in whole seconds) all have to agree with LRCLIB's record. A small metadata difference, a duration off by a second or a slightly different title spelling, returned a 404, and the track showed "No lyrics for this track" even when LRCLIB clearly had it. A miss now falls back to the fuzzy `/api/search` endpoint, and among its hits spotatui prefers timestamped lyrics over plain ones, then the result whose duration is closest to the playing track so the synced timestamps line up ([#410](https://github.com/LargeModGames/spotatui/issues/410)).
- **Lyrics now load for collaborations**: A track credited to more than one artist (e.g. "Take Me Back" by Kygo and Max McNown) showed "No lyrics for this track" even when LRCLIB clearly had it. LRCLIB indexes each track under a single artist string, almost always the primary one, but spotatui sent the full joined credit ("Kygo, Max McNown") to both the exact `/api/get` and the fuzzy `/api/search` endpoint, so every collaboration missed. The playback snapshot now carries the artist names as a structured list instead of one pre-joined string (which also makes MPRIS `xesam:artist` a real array), and the LRCLIB lookup falls back to the primary artist alone when the full credit finds nothing ([#410](https://github.com/LargeModGames/spotatui/issues/410)).
- **Pausing a natively queued Spotify track actually pauses it**: With spotatui as the playback device, pressing play/pause on a track played through the native queue (or from a raw track list like Liked Songs) flipped the playbar to paused while the audio kept playing, and resume was broken the same way. Those tracks are loaded directly into the player rather than through a Spotify Connect context, and the pause/resume commands were routed only to the Connect layer, which silently ignores them for tracks it did not start itself. Play and pause now also drive the player directly, so they always act on whatever is audibly playing. This same routing gap made several internal safeguards silent no-ops (the guard that stops stray Spotify audio from playing over a queued track, and the preemptive pause during queue handoff at end of track), so ghost audio and occasional stuck auto-advances around the native queue should be resolved as well.
- **Transient native 403 "Restriction violated" no longer throws the full-screen error**: With spotatui as the playback device, an intermittent Spotify `403 "Player command failed: Restriction violated"` could take over the screen during ordinary playback while the native Connect session was still settling, most visibly when the shuffle command that follows a successful play was rejected even though the music had already started. A rejected post-start shuffle toggle is now a status message instead of the Error screen (and shuffle state is no longer recorded as applied when the toggle was refused), and a transient restriction violation on other player commands de-escalates to a status message while native activation or recovery is pending. A genuine, steady-state restriction still surfaces ([#424](https://github.com/LargeModGames/spotatui/issues/424)).
- **Streaming login survives a browser's stray connection**: The native-streaming consent hands callback port 8989 to librespot, whose callback server accepted exactly one connection and gave up if it was not the redirect. Some browsers, LibreWolf in particular, open a connection without writing to it (or send a bare CRLF) before the real callback arrives. librespot consumed that, failed to parse it, and dropped the listener, so the redirect carrying the login code hit a closed port: the browser showed "unable to connect", and because the flow errored before credentials were saved, it repeated on every launch, which is the "streaming cookie does not get cached" several reporters described. spotatui's own Web API callback server never had this problem, which is why Web API login worked on the same machine where streaming login did not. Fixed in the pinned librespot fork: the accept loop keeps listening across unrelated connections under an overall deadline, and a captured code is no longer discarded when the success page fails to write. The port probe that precedes the login is now advisory rather than fatal as well: it works by binding and releasing, so the port is unowned between its release and librespot's own bind and the probe can never be authoritative. A busy port is logged and the login goes ahead, leaving librespot's bind as the real answer, instead of refusing an attempt that would probably have succeeded ([#414](https://github.com/LargeModGames/spotatui/issues/414); the same root cause behind [#234](https://github.com/LargeModGames/spotatui/issues/234) and [#364](https://github.com/LargeModGames/spotatui/issues/364), and upstream [librespot#1705](https://github.com/librespot-org/librespot/issues/1705)).
- **Startup no longer deadlocks when an update installs during login**: The auto-update check ran concurrently with authentication and re-executed the new binary the moment an install succeeded. That re-exec blocks its own task, so the authentication future it was joined with stopped being polled while still holding the OAuth callback port, and the child process, which repeats startup from scratch, could not bind that port. The parent waited on the child, the child waited on a port the parent would never release, and both fought over the same terminal. The update check still overlaps authentication, since that is a network round trip worth overlapping; only the restart moved, to after both have finished. Authentication persists its token before returning, so the child reuses it instead of opening a second browser login, and the restart still runs ahead of a propagated auth error so a broken auth state can restart into the newer build that may fix it.
- **Log files land somewhere you can open on Windows**: The log path was hard-coded to `/tmp/spotatui_logs/`, and the help screen and docs repeated that literal string. On Windows that is a drive-relative path the user's own shell cannot resolve, printed directly above the line inviting them to report a bug, so anyone asked for a log file had to guess where it went. The path now resolves through `std::env::temp_dir()`, so Windows lands in `%TEMP%` and POSIX platforms keep `TMPDIR` or `/tmp`, with a single helper owning it so the location shown is always the location written. Logs stay in the temp directory rather than moving to the state directory, because a file is written per process id and temp is the one place the platform clears on its own; the directory is now created with `0700` permissions instead of the default mode, since it sits in a shared location under a predictable name where any other local user could read it.

## [v0.40.3] 2026-07-27

### Added

- **Lua scripting API v6: cover art and composable layouts in plugin screens**: Custom plugin screens are no longer limited to a vertical stack of paragraphs, lists, and gauges. A new `{ type = "cover_art" }` widget draws the current track's artwork from the image spotatui has *already* downloaded and decoded, so a plugin never re-downloads it and never writes terminal graphics escapes itself; the app keeps ownership of the protocol, resizing, placement, and cleanup, and the widget works for every source that provides art. New `row` and `column` containers nest to build grids, and every widget accepts a per-axis size hint (`height`/`width` in cells, or `height_percent`/`width_percent`), so "cover art beside synchronized lyrics" is now a handful of lines — see the new `examples/plugins/now-playing.lua`. Paragraphs gained `scroll = false` so a fixed header stays put while `PageUp`/`PageDown` scroll the rest. All v5 widget tables keep working unchanged ([#396](https://github.com/LargeModGames/spotatui/issues/396)).

- **Searchable Help menu**: Press the configured search key (`/` by default) while viewing Help to filter keybinding rows across descriptions, keys, and contexts. Multiple terms are matched together using smart-case matching; press `Enter` to apply the filter and `Esc` to clear it.

- **Lyrics view: smooth scrolling, browsing, and a timing nudge**: The lyrics view now glides between lines with a short eased animation instead of snapping. Scroll with `↑`/`↓` (or the mouse wheel) to read ahead or behind: auto-follow pauses while you browse (the browsed line is highlighted and a hint row appears) and resumes with `f`, `Esc`, or automatically after 8 seconds without input. `Ctrl+d`/`Ctrl+u` page five lines at a time and `Ctrl+a`/`Ctrl+e` jump to the first/last line. For LRC files whose timestamps do not line up with your audio, `→`/`←` nudge the lyric timing half a second earlier/later per press; the current offset is shown in the block title and resets on track change. The title also notes "(timing estimated)" when LRCLIB only had plain lyrics, so synthesized line timings are no longer presented as real ones.

- **Banner Gradient toggle**: A new setting (Settings → Theme → Banner Gradient, or `behavior.banner_gradient` in `config.yml`) turns off the home banner's animated RGB gradient and draws it in the theme's banner color instead. The Terminal (ANSI) preset defaults the gradient off so the banner follows the terminal palette out of the box — tools like pywal recolor it live along with the rest of the UI; an explicit `banner_gradient:` in the config overrides the preset default either way ([#336](https://github.com/LargeModGames/spotatui/issues/336)).

- **Shuffle and repeat for Local Files, Subsonic, and YouTube**: The shuffle (`Ctrl+s`) and repeat (`Ctrl+r`) keys now work when one of the decoded sources owns playback, not just on Spotify. Repeat cycles Off → All → Track exactly as it does for Spotify: **All** wraps the context from the last track back to the first, **Track** replays the current song. Shuffle reorders in place and keeps the currently playing song playing (it becomes the new first track), so toggling it never interrupts audio; turning it back off restores the original order and keeps your place in it. Both modes, plus the shuffle order itself, survive a restart along with the rest of the playback session in `last_session.yml`. The modes are also routed through MPRIS, so `playerctl shuffle`/`loop` and desktop media controls drive them. Internet radio and native queue slots have no track queue of their own, so their playbar and MPRIS snapshot drop the shuffle/repeat controls entirely rather than showing inert ones — which is why the default `format.playbar_status_source` template gained self-contained `{shuffle}`/`{repeat}` segments (see `docs/configuration.md`).

- **Spotify-style shuffle for native streaming**: When shuffle is on and you start a playlist, album, or Liked Songs with spotatui as the playback device, the app now owns the shuffled play order itself instead of leaving it to Spotify. It shuffles the tracklist once (the song you picked plays first and everything else follows exactly once per pass), and on a queue suspend/resume it reloads that same order rather than reshuffling, so interrupting playback with the native queue no longer repeats songs you already heard. The full playlist or Liked Songs context loads in the background (capped at 3000 tracks) so playback starts instantly, turning shuffle off restores the original order and keeps your place, and each repeat-all lap reshuffles for a fresh order like the Spotify client does.

- **Global Song Counter toggle**: The anonymous global song counter can now be turned on and off at any time from Settings → Behavior, and the worldwide count refreshes live when you enable it. The first-run opt-in prompt also moved ahead of the source picker so the choice applies to whichever source you pick, and it now keys off the absence of `client.yml` (the picker's own first-run signal) rather than the contents of `config.yml`, so a fresh login asks again instead of silently inheriting a stale setting.

### Changed

- **Plugin screens: a `gauge` now honors its `height`**: `docs/scripting.md` has always documented that a widget's `height` takes exactly that many rows, but gauges silently ignored it and were pinned to 3 rows. They now take the height they ask for, keeping 3 rows as the default when none is given. A plugin that already set `height` on a gauge will see that gauge change size.

### Fixed

- **Cover art no longer sticks on the previous album with native streaming**: With spotatui as the playback device, the cover pane kept showing the last album for seconds after a skip, and for a track started from the native queue it showed the wrong art for the entire song. The art was read from the polled Spotify context, which lags behind a skip and never reports a natively queued track at all - those play through a direct `player.load` that Spirc does not surface - so the pane stayed pinned to whatever the context still held. librespot already hands over the album art in the very `TrackChanged` event that starts the song, so that art now wins. Each URL it carries is already the same resolved `i.scdn.co` form the Web API returns, so the cover-art cache key stays stable when the polled context later catches up and takes over. The context item is still used when librespot supplies no covers at all, which is the normal case for local files, whose art is embedded in the file ([#402](https://github.com/LargeModGames/spotatui/issues/402)).

- **Plugins: `spotatui.get_lyrics` no longer returns the previous track's lyrics**: Calling it from a `track_change` handler - the obvious place to call it - delivered the outgoing track's lyrics and spent the one-shot callback, so a plugin's lyrics never updated on skip. The runner ticks the script engine before its shared track-change detector, so at that moment `lyrics_status` was still `Found` for the old track and the request resolved synchronously against it. The immediate-delivery path now also checks that the stored lyrics belong to the item playing right now, falling back to waiting for the in-flight fetch when they do not.

- **No more "Access token missing" error screen between songs**: With playback on an external Spotify Connect device, a track transition could throw up the full-screen error route with a 401 `Access token missing` from `me/player`, even though the music never stopped and the very next poll succeeded with the same token. Spotify's player service intermittently rejects a valid token, and spotatui amplified it: every 401 forced a full token refresh (which rotates the PKCE refresh token, so a whole new token family was minted every few seconds), the single retry fired immediately and landed back inside the same failure window, and the playback poll then treated the result as fatal. Forced refreshes are now rate limited to one per 30 seconds and a 401 inside that window is retried with the token already in hand, the post-401 retry backs off first so it clears the transition, and the playback poll tolerates a short run of 401s before surfacing anything. Every non-2xx Spotify response is now logged with its endpoint, status, body, and the age of the token that was attached (never the token itself), so the remaining server-side behaviour is diagnosable from a log. Startup now also says which Spotify app the session actually signed in as: the setup wizard makes the shared ncspot client ID the primary for *both* of its options and keeps your own app as the fallback, so "I set up my own app" has never meant "I am using my own app" — and nothing said so ([#395](https://github.com/LargeModGames/spotatui/issues/395)).
- **Native shuffle: the queue resumes at the right track**: With shuffle on and spotatui as the playback device, finishing a queued track jumped playback back to an already-played song, or replayed the current one from the beginning, instead of advancing. The client-side shuffle session's position was never updated: librespot 0.8 reports full `spotify:track:<id>` URIs while the index sync compared bare track ids, so the session index stayed frozen at its starting value and every queue resume targeted the second shuffled track. Track ids are now normalized once at the player-event boundary, which also stops the self-advance guard needlessly reloading every queued track, stops the global song count double-counting, and removes redundant playback polls. A playlist whose background tracklist fetch fails no longer strands the session on a single track: the fetch is retried, the failure is surfaced, and a queue drain falls back to resuming the Spotify context instead of dead-ending in "Queue finished". Disconnect recovery likewise converts a pending shuffled resume to the context route (using the context captured at suspension time) instead of silently dropping the queued tracks, and playback restored at startup (which has no server-side context) resumes from the recovery snapshot after a queued song instead of stopping at "No active playback" ([#385](https://github.com/LargeModGames/spotatui/issues/385)).
- **Native playback starts no longer freeze behind a stalled Spotify API call**: Starting a playlist or album on the native device went through a `me/player/play` Web API round trip on the serial event pump, so one stalled call (30 s timeout, retried) froze every queued playback command for 25 s or more on a degraded connection. Context starts now use the direct librespot load first (context resolution happens inside the player, off the pump), with the Web API route kept as a watchdog-covered fallback for loads the player rejects or that fail silently, so a bad session recovers in seconds instead of freezing the app. Liked-state lookups (the heart icons) no longer run on that pump either: opening a large playlist used to queue 8-15 sequential `me/library/contains` calls that delayed a skip-to-queued-track by ~20 seconds; a single detached worker now resolves them in the background, coalescing rapid navigation into one deduped sweep and never clobbering a like you toggled while it was reading ([#386](https://github.com/LargeModGames/spotatui/issues/386)).
- **Startup login no longer hangs**: On a fresh install or with a stale token, the auth wizard's "Waiting for authorization callback" step ran a blocking callback server on the async runtime, which could park a worker thread and hang startup before the browser redirect was ever served. The wizard now uses the same async callback server as the in-TUI login ([#364](https://github.com/LargeModGames/spotatui/issues/364)).
- **First-run double login completes without a restart**: On a fresh first run, both OAuth consents (the Web API login and the native-streaming "Spotify for Desktop" login) use callback port 8989 back-to-back, and the second could fail because the first server hadn't fully released the port — forcing a quit-and-relaunch to finish the streaming login. The streaming flow now waits for the port to be free before opening its consent, so both logins succeed in one run.
- **Playback keys pressed during streaming recovery are no longer lost**: If native streaming is mid-recovery when you hit play, the request is stashed and replayed once the session is back (with a 30s recency gate), instead of being silently swallowed. Transfer/activate errors are surfaced, and pressing play with no usable backend shows a status message instead of the Error screen.
- **Home banner animates again**: The banner gradient's animation tick was gated on the Home block having keyboard focus, which was almost never the case; it now runs whenever the Home screen is displayed.
- **Playlist sidebar robustness**: Refreshing playlists no longer clobbers the folder you have open or your selection, and a playlist list that fails to paginate fully keeps the previous complete list instead of silently publishing a truncated one. Playlist folders also reconcile correctly after deferred streaming startup.
- **Stale cover art and lyrics races**: Cover-art and lyrics results are now dropped unless they match the currently playing track, so a slow fetch can no longer overwrite the display with data for a previous song.
- **Native streaming survives a dropped connection**: Losing the network - a Wi-Fi blip, a laptop suspend, an access point handing the session off - killed the librespot session, and playback stayed dead until you restarted spotatui. The bundled librespot fork now carries the in-place dealer reconnect from [librespot-org/librespot#1692](https://github.com/librespot-org/librespot/pull/1692) and exits its spirc task promptly on a session TCP loss, and spotatui reacts to that exit rather than sitting on a dead session: it rebuilds immediately when idle, and defers until the buffered audio actually stalls when a song is playing, so a brief blip never interrupts the music. A published queue slot survives the reconnect window instead of being skipped past, a pause you made before the drop is honoured through it, and the stall watchdog no longer rebuilds the backend when a URI list simply runs out with repeat off ([#388](https://github.com/LargeModGames/spotatui/pull/388)).
- **Per-song cloud sync silently stopped firing**: With `behavior.sync_token` set, listening history was meant to upload each song as it finished; instead nothing was sent until you quit, which made quitting slow while the whole session went up in one batch. The history collector read the sync token once through a `try_lock`, and startup pre-work added later (the recap check and the listens-file load) pushed that read into the live render loop, where tokio's fair mutex hands a freed permit straight to a queued waiter - so the `try_lock` intermittently lost and pinned the token to `None` for the rest of the process. The collector now takes the lock properly and re-reads the token every tick, so pasting or clearing it in Settings takes effect mid-session, and startup logs whether cloud sync is enabled. The listens-file parse moved off the runtime worker, and the exit path restores the terminal before its network calls and bounds each one separately, keeping the now-playing clear strictly last so an upsert cannot undo it ([#393](https://github.com/LargeModGames/spotatui/pull/393)).
- **A failing audio backend no longer takes playback down**: If the output device could not be opened or a write failed - a misconfigured ALSA setup, a device that disappears mid-session - the sink error propagated into librespot's player thread and killed native playback with nothing on screen to explain it. The sink now absorbs start and write failures and keeps consuming packets so the player thread stays alive, and the error is handed to the TUI, which pauses native playback and shows `Audio backend failed: …` instead of leaving the app looping on a dead device ([#384](https://github.com/LargeModGames/spotatui/issues/384)).
- **Play/Pause works on a queued Spotify track**: With the native queue playing a queued Spotify track, the playbar showed that track but Play/Pause would not pause it. The toggle fell past every per-source arm to the streaming branch, found no item on the polled Spotify context, and dispatched a bare resume that no queue router consumed - so it reached the Web API as a plain resume, and Spotify either errored with no active device or resumed the previous context on top of the queued song. The queue slot now consumes its own transport controls, pausing and resuming the queued track while leaving the suspended Spotify context intact, and internet radio's controls likewise no longer fall through into streaming resume logic ([#374](https://github.com/LargeModGames/spotatui/issues/374)).
- **Liking no longer saves the wrong track**: Liking always acted on the polled Spotify context's item, but starting a local, Subsonic, or YouTube file only pauses librespot and never clears that context - so it still held whatever Spotify track played earlier in the session, and liking quietly saved that instead, with nothing on screen to say so. The same happened while the native queue owned playback, where the context holds the suspended track rather than the queued one you are hearing. Liking now acts on the queued Spotify track when the queue owns playback, and shows "The current playback source cannot be liked" when the active source has nothing to save ([#375](https://github.com/LargeModGames/spotatui/issues/375)).
- **Plugin repeat no longer leaks to Spotify during internet radio**: A plugin changing the repeat mode while a station was playing changed repeat on your real Spotify device instead of being ignored. The decoded routers report "not handled" for radio, which has no queue to repeat, and the runtime then forwarded the event to the Spotify handler. Radio now consumes repeat as a no-op alongside seek and next/previous, matching what the keyboard and MPRIS paths already do. This covers the internet-radio path only, so [#376](https://github.com/LargeModGames/spotatui/issues/376) stays open for the rest.
- **`nix develop` opens a dev shell again**: `devShells` and `apps` were nested under `packages` in `flake.nix`, which evaluates fine but leaves them invisible to Nix - so `nix run` had no target and `nix develop` silently fell back to building the package derivation, the case since v0.37.0. Both move to the proper top-level per-system attributes, the dev shell shares the package's native build inputs and sets `LIBCLANG_PATH` for bindgen-backed dependencies, and `cargoLock.outputHashes` now covers the patched librespot git dependencies so `nix build` vendors them reproducibly ([#401](https://github.com/LargeModGames/spotatui/pull/401)).

### Performance

- **Instant startup**: The TUI now appears immediately; the update check, token validation, and librespot session init run as background tasks, startup reuses one `/me` response instead of three round trips, and the first page of playlists is shown right away with the rest (and rootlist folders) fetched in the background.
- **Concurrent event pump**: Non-Spotify work (lyrics, cover art, Subsonic/radio/local sources, telemetry) runs on a concurrent service lane, so a slow Spotify API call no longer head-of-line-blocks everything behind it. Playlists open on `Enter` immediately with a loading state.
- **Track tables render only visible rows**: Tables format just the rows that fit on screen instead of the entire backing collection every frame (10k-track frame draw: 58ms → 2.5ms in debug builds), and the track table keeps its scroll position anchored while the cursor moves within the visible rows.
- **Home screen frame cost**: The changelog pane and banner gradient are cached instead of being rebuilt (and deep-cloned) every frame, changelog lines are pre-wrapped, and scrolling no longer re-composes every line above the offset — frame cost no longer grows with scroll depth.
- **Less redundant work per input**: A keypress no longer triggers a second full redraw, API pacing allows bursts of 5 so fan-outs (search, artist pages) start immediately, config saves from volume/resize/shuffle keys are debounced instead of hitting disk per key repeat, and album/artist metadata is cached with HTTP clients reused across requests.

### Internal

- **Dependency maintenance**: Bumped `rand` to 0.10 (call sites migrated to the new API), `tokio-tungstenite` to 0.30, `open` to 5.4, and `tempfile` to 3.27.
- **Nix CI leg**: A new workflow runs `nix flake check --all-systems`, `nix develop --command cargo --version`, and `nix build .#default`. Between them they catch outputs declared under the wrong attribute path (the class of bug behind the `nix develop` fix above) and drift between the `librespot-*` entries in `cargoLock.outputHashes` and the fork rev in `Cargo.toml`'s `[patch]` block, which breaks `nix build` for every Nix user and is only realized by an actual build. Neither is reachable from the Rust test matrix ([#405](https://github.com/LargeModGames/spotatui/pull/405)).

## [v0.40.2] 2026-07-10

### Fixed

- **Liked icons now show reliably everywhere**: Album tracklists, artist pages, Recently Played, Discover lists, and recommendations now fetch the liked state of their tracks when opened, so the liked marker no longer appears only for songs played or searched this session. Artist pages also fetch saved-album and followed-artist state for their heart markers. In addition, liked-state lookups are now batched at Spotify's documented 40-URI limit instead of 50, fixing a `400 Bad Request "Too many uris"` error that silently blanked the icons for any playlist or album longer than 40 tracks ([#118](https://github.com/LargeModGames/spotatui/issues/118)).
- **Native idle recovery no longer repeats forever**: When Spotify reports no active playback after a stale native session, spotatui still tries to restore the local device automatically. It now stops after two recovery attempts for the same idle session instead of sending `transfer(None)` and `activate()` every few seconds ([#311](https://github.com/LargeModGames/spotatui/issues/311)).
- **Album tracklists no longer cut off at 50 songs**: Opening an album now pages through the full Spotify tracklist instead of stopping at the API's 50-track page limit, whether the album is opened from search results, an artist's discography, a track's context, or the saved-albums library ([#324](https://github.com/LargeModGames/spotatui/issues/324)).
- **`cargo install spotatui` builds again**: A fresh dependency resolve pulled in `vergen 9.1.0`, which breaks librespot's build script (two incompatible `vergen-lib` versions in the graph, error E0277). A constraint-only pin keeps `vergen` below 9.1 until librespot ships a fix; the README now also recommends `cargo install --locked` ([#350](https://github.com/LargeModGames/spotatui/issues/350)).
- **`s` saves tracks in search results**: Pressing `s` on a highlighted track in the Songs search block now toggles its saved/liked state, matching the track-table binding shown in the help menu. Search results also fetch the liked state of listed tracks, so already-liked songs show the liked marker and toggle correctly ([#348](https://github.com/LargeModGames/spotatui/issues/348)).
- **MPRIS controls survive native-player recovery**: Linux MPRIS events now look up the active native streaming player when they arrive, rather than retaining the instance created at startup. Media controls therefore continue to work after spotatui recreates its native player during streaming recovery ([#356](https://github.com/LargeModGames/spotatui/pull/356)).
- **Unmapped high function keys no longer crash the TUI**: `F13` through `F24` now safely map to the unknown-key fallback instead of panicking, which protects spotatui from extended function keys emitted by global hotkeys ([#332](https://github.com/LargeModGames/spotatui/issues/332)).

### Added

- **Lua scripting API v5**: A major expansion of the plugin API. Plugins can now read library data asynchronously (`get_playlists`, `get_queue`, `get_search_results`, `get_saved_tracks`/`albums`/`shows`, `get_recently_played`, `get_devices`, `get_lyrics`, all with the `(data, err)` callback convention), drive far more of the app (`set_repeat`/`cycle_repeat`, `transfer_playback`, `play_uri`/`play_context`, `add_to_queue`, playlist create/edit, save/follow actions), schedule work with `set_timeout`/`set_interval`/`cancel_timer`, persist state in a per-plugin JSON store (`storage_get`/`set`/`remove`/`keys`), navigate (`navigate`/`back`/`current_route`), read the user config (`config()`), react to new events (`shuffle_change`, `repeat_change`, `device_change`, `search_results`, `route_change`), and register full custom screens with paragraph/list/gauge widgets and per-key callbacks (`register_screen`, `set_screen`, `show_screen`, `close_screen`). See `docs/scripting.md` and the new `examples/plugins/queue-browser.lua`.
- **In-app listening stats and recap flow**: The Library now includes a Stats screen with selectable 7-day, 30-day, monthly, yearly, and all-time views of total plays/listening time, top tracks/artists/albums, recent daily activity, plus current and longest listening streaks. Press the configurable recap key (`R` by default) to generate a shareable HTML card for the active period; the app can also offer a monthly recap on first launch of a new month (disable it with `behavior.enable_monthly_recap_prompt`). Listening history now syncs individual completed songs to spotatui.com when `behavior.sync_token` is configured, while retaining unsynced records locally for later retry.
- **Playlist folders in the add-to-playlist picker**: The `w` "Add Track To Playlist" dialog now shows your Spotify playlist folders and navigates them like the sidebar: `Enter` on a 📁 row opens the folder, the `←` row goes back, and `Enter` on a playlist adds the track. Only editable (owned or collaborative) playlists are offered, and the "Playlist Folders First" setting orders the dialog too. If folder data is unavailable (librespot rootlist fetch fails, or a build without native streaming), the dialog falls back to the previous flat list.
- **Global customization**: Nearly every part of the UI is now configurable via `config.yml` and the Settings screen. Pick the screen that opens at launch (`startup_route`: home, recently played, podcasts, discover, artists, or saved albums — fetched on startup so it arrives populated) and a default sort order per screen (`default_sort_playlist_tracks` / `_saved_albums` / `_saved_artists` / `_recently_played`, as `field` or `field:desc`). Rearrange the layout with `sidebar_position: left|right|hidden` (hidden auto-reveals while the sidebar has focus) and `playbar_position: bottom|top`, and tune the responsive breakpoints (`small_terminal_width`/`_height`). New icon fields (progress-gauge fill, sort arrows, episode-played marker, active-source dot, list cursor) join the existing ones in a new **Icons** Settings tab, with one-column width validation where table alignment depends on it. The playbar buttons can be relabeled (`behavior.playbar_control_labels`, hitboxes resize automatically), the playbar status line and window title are format templates (`format:` section with `{state}`, `{device}`, `{volume}`, … placeholders), and every table's columns can be reordered, removed, renamed, and resized (`tables:` section). Timing constants are exposed too: status-message duration (`status_message_ttl_percent`), playback poll interval, table scroll padding, and like-animation length. Invalid values never brick the app — structural config errors log a warning and fall back to the built-in default. Documented in `docs/configuration.md` with a full commented example at `examples/config.example.yml`.
- **Native cross-source play queue**: Press `z` on any track to add it to a native queue that plays across sources (Spotify, Local Files, Subsonic, and YouTube in one FIFO; internet radio is excluded since a live stream is not a finite track). Queued tracks play before the underlying playlist/album context, then that context resumes where it left off. Open the queue with `Shift+Q`: remove the selected item with `x` (rebindable via `remove_from_queue`, default `x`), reorder it with `J`/`K`, or press `Enter` to skip ahead and play it now. The Queue screen also previews what resumes from the underlying context once the queue drains. The queue survives restarts (persisted in `last_session.yml`). Spotify tracks queue through native (librespot) streaming; when you are controlling an external Spotify Connect device instead, `z` keeps the previous Web-API "add to Spotify's queue" behavior ([#206](https://github.com/LargeModGames/spotatui/issues/206)).
- **Terminal (ANSI) theme preset**: A new theme preset built entirely from the terminal's own ANSI palette colors instead of hardcoded RGB, so terminal-theming tools like pywal recolor spotatui live, without a restart ([#336](https://github.com/LargeModGames/spotatui/issues/336)).
- **Playlist Folders First setting**: A new `behavior.group_folders_first` toggle (Settings → "Playlist Folders First") lists your Spotify playlist folders at the top of the Playlists tab, above playlists, keeping each group's existing order. Off by default. Handy because folders keep their creation date and otherwise sink to the bottom of the recency-sorted list.
- **GitHub profile now-playing widget**: With a spotatui.com account you can now embed a live "now playing" card in your GitHub profile README (`![Now playing](https://spotatui.com/widget/<username>.svg)`), enabled from the spotatui.com dashboard by picking a public username and turning the widget on. To power it, the now-playing cloud sync (requires `behavior.sync_token`) now includes the album, cover-art URL, track duration and progress, play/pause state, and a LIVE flag for internet radio; it also pushes immediately on pause/resume and seeks, keeps heartbeating while paused so the card shows "paused" instead of going offline, and clears your status as soon as playback stops rather than only on exit.

### Changed

- **Documentation refresh**: Reworked the README around spotatui as a multi-source terminal music player, with a shorter quickstart, source overview, feature summary, and updated `cargo install --locked` guidance. The configuration and scripting documentation now cover the expanded customization and Lua APIs.

### Internal

- **Dependency maintenance**: Updated the Rust dependency set, including `rodio` 0.22, `symphonia` 0.6, `lofty` 0.24, `mlua` 0.12, `md-5` 0.11, and the `clap_complete`/`open`/`tempfile` rollup.
- **CI maintenance**: Documentation table-of-contents updates now open a pull request instead of attempting to push directly to protected `main`.

## [v0.40.1] 2026-07-04

### Changed

- **Spotify is now optional at first-time setup**: On a fresh install spotatui shows an interactive multi-select picker of the sources compiled into your build (Spotify, YouTube, Subsonic/Navidrome, Internet Radio, and Local Files). Use the arrow keys or `j`/`k` to move, `space` to toggle, `enter` to confirm, or `esc` to skip; you can enable several sources at once. Choosing a free source skips the Spotify login entirely and drops you straight into the TUI; Subsonic collects and verifies your server credentials inline, and YouTube checks for `yt-dlp` on your `PATH`. Picking Spotify (alone or alongside others) runs the existing auth wizard unchanged. Non-TTY/piped runs fall back to the original numbered single-select prompt, and slim/macOS builds keep the Spotify-only behavior.

### Added

- **Add Spotify without restarting**: If you started with a free source, press `d` and select **Spotify** to log in via your browser in-place. This enables Spotify's Web API (browsing, playlists, controlling external devices) immediately; native (librespot) streaming still requires a restart since it initializes at startup.
- **`all-sources` build feature**: convenience alias that enables `local-files`, `subsonic`, `internet-radio`, and `youtube` together (e.g. `cargo run --features all-sources`). Not part of `default`.

## [v0.40.0] 2026-07-04

### Fixed

- **Native streaming silent playback (HTTP 530)**: Native audio no longer fails silently when Spotify's CDN returns HTTP 530 for the first of the candidate URLs it hands out. spotatui now builds librespot from a maintained fork ([spotatui-librespot](https://github.com/LargeModGames/spotatui-librespot)) that backports upstream [PR #1722](https://github.com/librespot-org/librespot/pull/1722) ([#1725](https://github.com/librespot-org/librespot/issues/1725)), falling back to the next CDN URL on any non-206 response. Repeated unavailable tracks now also halt playback instead of stampeding the queue and risking a rate-limit.
- **Native streaming startup device recovery**: Startup now trusts the local `spotatui` Connect device id, preserves saved external devices, activates the native device when Spotify reports no active playback, and renders an actionable idle playbar so paused native sessions restore without manually opening the device selector ([#301](https://github.com/LargeModGames/spotatui/issues/301)).
- **Windows feature/build compatibility**: The Windows audio feature set and Cargo feature wiring were corrected so native audio and the new scripting support build together cleanly on Windows instead of failing behind mismatched feature gates.
- **Transport controls drive the active source**: Next/Previous, volume, seek, and Play/Pause now act on whichever non-Spotify source (Local Files, Subsonic, Internet Radio, YouTube) currently owns playback instead of the paused Spotify streaming session underneath it. Internet radio can now be paused/resumed, volume and skip keys affect the audible source, and seek moves within the source track (radio, being live, correctly ignores seek). Media keys and the on-screen playbar buttons route the same way.
- **Now Playing follows the active source**: The window title, Discord Rich Presence, and MPRIS / macOS Now Playing widgets now show the currently playing local/Subsonic/radio/YouTube track instead of a stale paused Spotify track.
- **Network stalls no longer freeze the app**: The Spotify, Subsonic, and internet-radio HTTP clients now have connect/read timeouts, and radio directory mirrors are bounded per-request, so a hung server, dead mirror, or captive portal times out instead of wedging every transport control. The internet-radio audio stream is exempted from the request timeout so playback isn't cut off mid-song.
- **No UI freeze on track change** (`cover-art`): Album-art downloads now run off the UI lock with an explicit timeout, so the interface no longer freezes for the CDN round-trip on every track change.
- **Local playback robustness**: Skipping into an undecodable file no longer leaves the previous track playing or desyncs the track index, and file types the decoder can't play (`aiff`, `wv`, `ape`, `opus`, …) are no longer offered by the library browser.
- **Dead radio streams recover**: When a live stream drops or ends, the session now tears down cleanly (with a status message) instead of leaving a frozen "LIVE" playbar and a pinned audio thread.
- **Crash fix**: Pressing `D` (unfollow) on a playlist search result after a newer, shorter search no longer panics; selected indices are clamped when result pages are replaced.
- **Subsonic memory use**: Track downloads now stream to disk chunk-by-chunk instead of buffering the whole file in RAM (large lossless files/audiobooks no longer spike memory per track change).
- **Config file permissions**: The config file (which can hold the Subsonic password and party sync token) is now written with `0600` permissions via an atomic temp-file-and-rename, and the config directory is restricted to `0700`, on Unix.
- **MPRIS volume control**: `playerctl volume` (and other MPRIS clients) can now actually set spotatui's volume — previously only reads worked, since no `connect_set_volume` handler was ever registered. Volume changes made via the native streaming fast path (keyboard, Lua) now also sync back to the MPRIS `Volume` property immediately, so relative adjustments like `playerctl volume 0.05+` no longer compute from a stale cached value ([#327](https://github.com/LargeModGames/spotatui/issues/327)).

### Added

- **Multi-source: Local Files** (opt-in `local-files` feature; included in the Linux/Windows release builds): Browse a configured music directory (`behavior.local_music_path`, defaulting to the OS music folder) and play local audio (FLAC, MP3, OGG, WAV, …) through spotatui's own audio engine — with the visualizer, volume control, folder queues with next/previous/auto-advance, and MPRIS/media-key support. Switch sources with the `d` picker; the active source persists across restarts. Not yet on macOS (audio output path gated off).
- **Multi-source: Subsonic/OpenSubsonic** (opt-in `subsonic` feature; included in the Linux/Windows release builds): Connect to any Subsonic-compatible server (Navidrome, Gonic, Airsonic, Funkwhale, LMS, …) via `behavior.subsonic_url`/`subsonic_username`/`subsonic_password` (or the `SPOTATUI_SUBSONIC_PASSWORD` env var, preferred). Browse server playlists, search the catalog, and stream tracks with queue advance.
- **Multi-source: Internet Radio** (opt-in `internet-radio` feature; included in the Linux/Windows release builds): Play icecast/shoutcast streams from a `behavior.radio_stations` config list or by searching the radio-browser.info community directory (30k+ stations) in-app. The playbar shows a `LIVE` badge with the stream's ICY now-playing title updating live.
- **Radio station favorites management**: Internet radio stations found in the browser can now be saved into `behavior.radio_stations` directly from the UI and removed later, so the in-app browser can also maintain the persistent station list instead of requiring manual config edits.
- **Multi-source: YouTube** (opt-in `youtube` feature; included in the Linux/Windows release builds): Search YouTube and play audio through an external [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) binary (`behavior.ytdlp_path` overrides the `PATH` lookup; ffmpeg recommended) — anonymous, no Google account or API key. When YouTube changes and extraction breaks, updating yt-dlp is the fix; no spotatui release needed.
- **Local YouTube playlists**: Build playlists of YouTube tracks stored in a plain human-editable file (`~/.config/spotatui/youtube_playlists.yml`) — create from the sidebar (`+ New Playlist`), add search results with `w` (the same picker dialog as Spotify playlists), remove tracks with `x`, delete playlists with `D`, and play a playlist as a queue with auto-advance. Together with the other new sources, spotatui is now fully usable without any paid account.
- **Playback session persistence across sources**: `Continue` and startup restore now resume the last non-Spotify playback session too, including Local Files, Subsonic, Internet Radio, and YouTube, instead of only reviving Spotify state.
- **Cover art and lyrics for all playback sources**: The track detail surfaces now request artwork and lyrics for Local Files, Subsonic, Internet Radio, and YouTube where metadata is available, rather than limiting those enrichments to Spotify playback.
- **Setting to disable OS media key controls**: A new config/settings toggle lets users opt out of global media-key capture entirely when they do not want spotatui responding to hardware Play/Pause, Next, and Previous buttons ([#309](https://github.com/LargeModGames/spotatui/issues/309)).
- **Configurable movement keybindings**: `h`/`j`/`k`/`l` keys (traditionally left/down/up/right) are now configurable via `move_left`, `move_down`, `move_up`, and `move_right` under `keybindings` in `config.yml` and via the Settings screen. Defaults match the previous hard-coded bindings, and the arrow key(s) fallbacks still work.

## [v0.39.1] 2026-06-12

### Fixed

- **Self-update silently failing since v0.38.5**: Release-asset downloads during update checksum verification now send a `User-Agent` header (GitHub rejects requests without one with `403 Forbidden`) and `Accept: application/octet-stream` (without it the asset API URL returns JSON metadata instead of the file), so auto-update and `spotatui update --install` work again. Auto-update failures are now logged instead of silently discarded, and `spotatui update` runs on a blocking thread so it can no longer panic the async runtime. Clients on v0.38.5 through v0.39.0 carry the broken verification in their own binaries and need one manual update to reach this release ([#303](https://github.com/LargeModGames/spotatui/pull/303)).

## [v0.39.0] 2026-06-12

### Added

- **Lua plugin scripting**: Added an embedded Lua engine behind the `scripting` feature that loads `~/.config/spotatui/init.lua` and `~/.config/spotatui/plugins/*.lua` at startup. Plugins register callbacks via `spotatui.on(event, fn)` for `start`, `quit`, `track_change`, `playback_state_change`, `seek`, `volume_change`, and `queue_change`, read playback/track/device snapshots, and drive playback through a curated action API (`play`, `pause`, `next`, `previous`, `seek`, `set_volume`, `shuffle`, `search`, `notify`). A broken plugin is disabled with a status message instead of crashing the app. See `docs/scripting.md`.
- **Lua plugin commands and keybindings**: Plugins can now register named commands via `spotatui.register_command(name, fn)` and users can bind those commands to keys in `config.yml` under a new `plugin_commands` map. An erroring command reports a status message but stays bound. See `docs/scripting.md`.
- **Lua plugin UI extension (api_version 2)**: Plugins can now push a persistent segment into the playbar title via `spotatui.set_playbar(text)` (pass `nil` to clear), open a scrollable modal popup via `spotatui.popup(title, lines)` (lines support per-line fg/bold/italic styling; `j`/`k` scroll, `Esc`/`q` close), and apply runtime theme color overrides via `spotatui.set_theme(tbl)` (runtime-only, not persisted to config). See `docs/scripting.md`.
- **Lua plugin HTTP and JSON (api_version 3)**: Plugins can make async HTTP requests with `spotatui.http_get(url, cb)` and `spotatui.http_post(url, body, headers, cb)` (callbacks run on a later UI tick), and convert payloads with `spotatui.json_encode`/`spotatui.json_decode`. See `docs/scripting.md`.
- **Lua plugin installer and ecosystem**: Added a `spotatui plugin` command (`add`/`list`/`remove`/`update`) that installs plugins from git repositories into `~/.config/spotatui/plugins/<name>/` and tracks them in a `plugins.lock` file. The loader now also loads directory plugins (`plugins/<name>/main.lua`, falling back to `init.lua`) with the plugin's own folder on `package.path` so it can `require` sibling modules. Ships runnable example plugins under `examples/plugins/` and a `PLUGINS.md` index. See `docs/scripting.md`.
- **Lua plugin API-version guard and scaffold (api_version 4)**: Plugins can declare their minimum required API version with `spotatui.require_api(n)`; if the build is too old the plugin fails to load with a clear "requires spotatui scripting API vN" message instead of a cryptic nil-call error. Added `spotatui plugin new <name>` to scaffold a working directory plugin (`main.lua` + `README.md`) to start from. See `docs/scripting.md`.
- **SMTC Integration**: System Media Transport Controls is now integrated with the app for Windows users. Users can now control playback state using media keys and check playback state in media flyouts ([#229](https://github.com/LargeModGames/spotatui/issues/229)).
- **Click and drag to seek on the playbar**: The progress bar is now interactive. Click anywhere on the gauge to jump to that position, or click and drag to scrub. Control buttons keep priority, the time label stays non-clickable, and seeks reuse the existing native and throttled-API paths ([#157](https://github.com/LargeModGames/spotatui/issues/157)).

### Fixed

- **Ghost `spotatui` Connect devices**: The native streaming device id is now generated once and persisted in the streaming cache, and the old librespot session is shut down whenever the player is replaced, so app restarts and streaming recoveries no longer leave a trail of dead `spotatui` entries in Spotify's device list ([#297](https://github.com/LargeModGames/spotatui/issues/297)).
- **Native device selection and playback startup**: Made the local `spotatui` Connect device selectable when Spotify's devices API omits it, recovered stale native streaming sessions after long idle, fixed `Esc`/`Enter` handling in the device selector, and avoided `NO_ACTIVE_DEVICE` playback failures when native streaming is connected but no Spotify playback context is active ([#292](https://github.com/LargeModGames/spotatui/issues/292)).
- **Native streaming keeps playback local and surfaces failures**: With native streaming active, playback now stays on the local `spotatui` device instead of silently leaking to the official Spotify client, and streaming errors are reported instead of failing quietly ([#282](https://github.com/LargeModGames/spotatui/issues/282)).
- **Search box no longer traps focus on submit**: Pressing `Enter` to run a search now always moves focus to the results list, including when re-searching while already on the Search screen (previously focus stayed stuck in the input box) ([#191](https://github.com/LargeModGames/spotatui/issues/191)).
- **Cover-art load failures are non-fatal**: A failed album-image fetch is now logged and ignored instead of surfacing a blocking error and aborting the now-playing update, so playback metadata keeps updating when artwork can't be loaded ([#142](https://github.com/LargeModGames/spotatui/issues/142)).
- **Settings list scrolls to follow the selection**: The Settings screen now renders its item list statefully, so the viewport scrolls to keep the highlighted setting in view instead of clipping items below the fold on shorter terminals (previously only fully visible when the terminal was tall enough to show every item). The selected row is now also marked with a `▶` indicator, matching the other list screens.

### Changed

- **Dependency maintenance**: Bumped the grouped Rust minor dependency set (`ratatui`, `chrono`, `log`, `ratatui-image`, `serde_json`), `sha2`, and `tar` ([#283](https://github.com/LargeModGames/spotatui/pull/283), [#284](https://github.com/LargeModGames/spotatui/pull/284), [#286](https://github.com/LargeModGames/spotatui/pull/286), [#289](https://github.com/LargeModGames/spotatui/pull/289)).

## [v0.38.6] 2026-05-28

### Fixed

- **Playback API false errors**: Fixed Spotify playback mutation requests so starting playback no longer surfaces bogus API errors like `411 Length Required` or JSON parse failures when Spotify accepts the action but returns an empty or non-JSON success response.

## [v0.38.5] 2026-05-27

### Added

- **Miniplayer view**: Added a new full-screen miniplayer mode that centers the playbar, accessible via a configurable keybinding (`M` by default), with full keyboard and mouse playbar control and proper navigation stack integration ([#278](https://github.com/LargeModGames/spotatui/pull/278)).
- **Friends screen**: Added a new Library entry and full Friends screen backed by spotatui.com, including friend-code display, online filtering, inline name search, and live now-playing status for followed users.
- **Friend management flows**: Added add-friend support by friend code or username search, plus unfollow actions and periodic background refresh while the Friends screen is open.
- **Wayland clipboard support**: Enabled Linux `arboard` Wayland data-control support so clipboard operations like copying the friend code work reliably on Wayland sessions.

### Security

- **Token cache file permissions**: OAuth token cache is now written with mode `0600` (owner read/write only) on Unix, preventing other local users from reading the Spotify refresh token.
- **Self-update checksum verification**: The auto-update and `spotatui update --install` flows now download and verify the SHA-256 sidecar published alongside each release asset before replacing the binary, so a compromised release asset is rejected before installation.

### Fixed

- **Friends key handling**: Friends-specific keys and inline input now take precedence over conflicting global shortcuts, so add/search/copy/filter actions stay local to the Friends UI.
- **Playlist track search**: Added playlist-internal track search from playlist track tables with `<Ctrl+f>`, client-side matching across track title, artists, and album, loading feedback while large playlists are scanned, and `q`/the configured back key to clear the active playlist filter and restore the cached playlist view ([#198](https://github.com/LargeModGames/spotatui/issues/198)).
- **Spotify auth retry path**: Centralized authenticated Spotify API requests behind a shared refresh-and-retry flow so expired access tokens are handled consistently across playback, library, search, recommendation, metadata, and user calls.

## [v0.38.4] 2026-05-26

### Added

- **Optional self-update feature**: Added a default-on `self-update` Cargo feature so package builds can omit update checks and installer code with `--no-default-features --features telemetry` ([#270](https://github.com/LargeModGames/spotatui/issues/270)).
- **Listening history export & recap**: Added local listening history collection to `~/.config/spotatui/history/listens.jsonl` and a new CLI command `spotatui history recap` to generate a shareable HTML recap. Recaps exclude short/skipped plays and power future sync and analytics features.
- **Generate Recap keybinding**: Added a configurable `R` keybinding to generate and open a 30-day listening recap HTML card directly from the app.
- **Listening history sync token**: Added optional `behavior.sync_token` setting for syncing listening history with spotatui.com
  ([#275](https://github.com/LargeModGames/spotatui/pull/275)).
- **Native playback origin tracking**: Added `NativePlaybackOrigin` enum to distinguish between context-backed playback (safe for Spotify API handoff) and raw URI-list playback (stays on native route for stability).
- **Track kind detection**: Extended native track info to capture whether a track is a regular `Track` or an `Episode`, enabling proper URI construction and future episode-specific UI handling.

### Fixed

- **Native streaming device handoff**: Kept native streaming recovery from stealing playback back after the user transfers listening from spotatui to another Spotify Connect device ([#254](https://github.com/LargeModGames/spotatui/issues/254)).
- **Context-backed native playback**: Native playback started from a Spotify context (e.g., album, playlist, queue) now prefers Spotify-visible playback starts when safe, while raw URI-list playback remains on the stable direct native path to avoid regression.

## [v0.38.3] - 2026-05-23

### Added

- **Current track terminal title**: Updated the `Set Window Title` setting to show the currently playing track as `Track — Artist`, falling back to the default spotatui title when nothing is playing ([#262](https://github.com/LargeModGames/spotatui/issues/262)).

### Fixed

- **Adaptive tick rates**: Split normal UI refreshes from animation-heavy refreshes so regular screens default to a lower CPU cadence while audio visualization stays smooth, and migrate legacy saved tick-rate defaults automatically ([#252](https://github.com/LargeModGames/spotatui/issues/252)).
- **Playbar cover art sizing**: Added configurable playbar cover art sizing and improved layout handling so the image, controls, and progress bar scale cleanly in the playbar ([#253](https://github.com/LargeModGames/spotatui/issues/253)).
- **Mouse song selection**: Changed song-table left clicks so the first click highlights a row and a second click on the highlighted row selects/plays it, matching arrow-key plus Enter behavior ([#258](https://github.com/LargeModGames/spotatui/issues/258)).
- **Playlist and Liked Songs infinite scroll**: Made playlist track tables and Liked Songs scroll continuously across cached pages, prefetch additional pages in the background, and wrap `Down` from the end back to the first row and `Up` from the first row back to the last loaded row.
- **Startup playback hijacking**: Made the default `Continue` startup behavior passive so launching spotatui discovers devices without transferring playback to the native Spotatui Connect device ([#254](https://github.com/LargeModGames/spotatui/issues/254)).
- **Native startup playbar metadata**: Kept native startup playback metadata authoritative while Spotify's playback API catches up, preventing the playbar from switching to an unrelated stale API track while the native player keeps playing the started song.

## [v0.38.2] - 2026-05-10

### Added

- **Keep System Awake during playback**: Added a `behavior.keepawake_enabled` setting, enabled by default, that prevents idle sleep, system sleep, and display suspend while music is playing ([#242](https://github.com/LargeModGames/spotatui/pull/242)).
- **Theme customization from Settings**: Added full theme color editing in Settings, a `Custom` theme preset, live preset previews, and config persistence for custom theme values ([#232](https://github.com/LargeModGames/spotatui/pull/232)).

### Fixed

- **Native streaming metadata freshness**: Kept native player track metadata authoritative while Spotify's playback API is still catching up, preventing stale API responses from overwriting the current native track and suppressing duplicate song-count, lyrics, and saved-track checks for stale items.
- **Recommendation search UI freeze**: Reduced recommendation result loading latency by fetching full track details concurrently and avoiding holding the app lock during network calls ([#239](https://github.com/LargeModGames/spotatui/pull/239)).
- **Theme preset persistence and upgrades**: Fixed theme preset display, saving/loading of edited theme values, and backwards compatibility for existing configs with individual theme colors ([#232](https://github.com/LargeModGames/spotatui/pull/232)).
- **Nix flake macOS build**: Fixed the flake build on `aarch64-darwin` by separating Linux-only dependencies and adding macOS-specific SDK/PortAudio inputs ([#233](https://github.com/LargeModGames/spotatui/pull/233)).

### Internal

- **Runtime module split**: Moved authentication, runtime startup, TUI runner, native player event handling, and shared playback metadata extraction out of the monolithic `main.rs` into focused `core`, `infra`, and `tui` modules.
- **Playback integration metadata sharing**: Centralized playback snapshot construction for Discord RPC, MPRIS, and macOS media integrations so native streaming and Spotify API metadata are resolved consistently.
- **Module path cleanup**: Updated imports to use the current `core`, `infra`, and `tui` module paths after the runtime split.
- **Dependency maintenance**: Bumped `mpris-server` and the grouped Rust minor dependency set ([#226](https://github.com/LargeModGames/spotatui/pull/226), [#227](https://github.com/LargeModGames/spotatui/pull/227), [#236](https://github.com/LargeModGames/spotatui/pull/236)).


## [v0.38.1] - 2026-04-24

### Added

- **Create Playlist flow**: Added an in-app create-playlist screen with name entry, track search, selected-track management, and playlist creation through the Spotify API ([#193](https://github.com/LargeModGames/spotatui/pull/193)).
- **Global like/unlike hotkey**: Added a configurable global keybinding (`F` by default) to like or unlike the currently playing track from any screen, complementing the existing context-specific `s` key.
- **Mouse input disable mode**: Added `behavior.disable_mouse_inputs` support for users who want to run spotatui without mouse interactions enabled ([#200](https://github.com/LargeModGames/spotatui/pull/200)).

### Changed

- **Fullscreen playbar resizing**: `LyricsView` and `CoverArtView` now honor the existing playbar height setting, so the lower player can be resized or fully hidden with the same keybindings used on the main screen (fixes [#208](https://github.com/LargeModGames/spotatui/issues/208)).
- **Settings UI simplification**: Simplified settings screen block handling as part of the mouse-input disable work ([#200](https://github.com/LargeModGames/spotatui/pull/200)).

### Fixed

- **PKCE refresh-token persistence**: Fixed refreshed auth tokens being written without preserving an existing refresh token, which could cause spotatui to require re-login after every reboot ([#217](https://github.com/LargeModGames/spotatui/pull/217)).
- **Startup auth cache recovery**: Fixed startup behavior around failed token-cache loading and prevented in-memory `refresh_token = None` states from replacing a valid cached refresh token.
- **Followed Artists list appears empty**: Fixed Artists view in Library to correctly display followed artists ([#220](https://github.com/LargeModGames/spotatui/pull/220); fixes [#219](https://github.com/LargeModGames/spotatui/issues/219)).
- **Hidden fullscreen cover-art centering**: Fixed the fullscreen cover art image rendering slightly off-center when the playbar was completely hidden.
- **Create Playlist results controls**: Improved keyboard focus and tab controls in the create-playlist search results and selected-track panes.
- **Volume display glitch on rapid changes**: Fixed the volume percentage briefly reverting to an old value after the user changed it, especially noticeable when spamming volume up/down. The UI now always shows the user's intended volume until Spotify's API confirms it matches.

### Internal

- **Dependency maintenance**: Bumped `tui-bar-graph`, `self_update`, grouped Rust minor dependencies, `rustls-webpki`, and `openssl` ([#197](https://github.com/LargeModGames/spotatui/pull/197), [#204](https://github.com/LargeModGames/spotatui/pull/204), [#205](https://github.com/LargeModGames/spotatui/pull/205), [#213](https://github.com/LargeModGames/spotatui/pull/213), [#224](https://github.com/LargeModGames/spotatui/pull/224), [#225](https://github.com/LargeModGames/spotatui/pull/225)).
- **CI maintenance**: Bumped `softprops/action-gh-release` from `2` to `3` in the Actions dependency group ([#212](https://github.com/LargeModGames/spotatui/pull/212)).
- **Lint/format cleanup**: Fixed clippy errors and rustfmt issues after the post-`v0.38.0` changes ([#222](https://github.com/LargeModGames/spotatui/pull/222)).


## [v0.38.0] - 2026-03-23

### Added

- **Expanded add-to-playlist flows**: Added `w` add-to-playlist support from search song results, artist top tracks, and recently played, limited the picker to editable playlists, and refresh the open playlist table after a successful add ([#168](https://github.com/LargeModGames/spotatui/pull/168)).
- **Fullscreen Cover Art View**: Added a dedicated `CoverArtView` with its own route, handler, UI, help entry, and configurable keybinding when the `cover-art` feature is enabled ([#186](https://github.com/LargeModGames/spotatui/pull/186)).
- **MPRIS on Linux without native streaming**: Added MPRIS availability and full playback/metadata state sync for Linux builds even when spotatui is controlling an external Spotify device instead of the native streaming backend ([#172](https://github.com/LargeModGames/spotatui/pull/172)).

### Changed

- **Basic View renamed to Lyrics View**: Renamed the former fullscreen `BasicView` to `LyricsView`, kept `basic_view` as a config alias for backward compatibility, and split full-screen artwork into the new Cover Art view ([#186](https://github.com/LargeModGames/spotatui/pull/186)).
- **Nix flake packaging/version handling**: Refreshed `flake.nix` and simplified release-version handling for Nix packaging ([#149](https://github.com/LargeModGames/spotatui/pull/149), [#161](https://github.com/LargeModGames/spotatui/pull/161)).

### Fixed

- **Liked Songs playback/paging drift**: Fixed saved-track playback starting the wrong song, prevented rows from reordering while pages load, stabilized background prefetch around the current page, and made liked hearts render immediately when opening Liked Songs ([#163](https://github.com/LargeModGames/spotatui/pull/163); fixes [#139](https://github.com/LargeModGames/spotatui/issues/139)).
- **Playlist paging/cache stability**: Fixed playlist tracks duplicating or shuffling while additional pages load, made next/previous navigation target adjacent page offsets instead of sparse cache indexes, and ensured playlist sort/fetch actions target the open playlist table instead of stale sidebar selection state ([#163](https://github.com/LargeModGames/spotatui/pull/163)).
- **Recommendations playback targeting**: Fixed recommendation results so Enter and queue actions use the currently visible selected track list instead of stale cached recommendation state ([#151](https://github.com/LargeModGames/spotatui/issues/151)).
- **OAuth callback/auth retry handling**: Fixed malformed callback requests and browser preflight noise triggering repeated auth prompts at startup, and tightened streaming OAuth retry behavior so only auth failures force a fresh credential retry ([#176](https://github.com/LargeModGames/spotatui/pull/176); fixes [#170](https://github.com/LargeModGames/spotatui/issues/170)).
- **Spotify 5xx playback polling**: Temporary Spotify `502`/`503`/`504` errors during playback polling now show a retry status message and recover automatically instead of surfacing as a hard failure ([#178](https://github.com/LargeModGames/spotatui/pull/178)).
- **External-device/native playback recovery**: Fixed playlist playback on external devices always starting from track 1, and added recovery for native streaming sessions that could stop after the connection dropped or went stale ([#177](https://github.com/LargeModGames/spotatui/pull/177); fixes [#162](https://github.com/LargeModGames/spotatui/issues/162) and [#156](https://github.com/LargeModGames/spotatui/issues/156)).
- **Audio backend panic reporting**: Expanded the panic hook to recognize recoverable PortAudio and Rodio backend failures and show clearer error messaging ([#184](https://github.com/LargeModGames/spotatui/pull/184)).
- **Playlist page-boundary scrolling**: Fixed playlist and track-table scrolling that could briefly render only a single visible row when crossing a page boundary ([#185](https://github.com/LargeModGames/spotatui/pull/185)).

### Internal

- **Dependency maintenance**: Bumped `self_update`, `tokio`, `tokio-tungstenite` (twice), `quinn-proto`, `rustls-webpki`, `tar`, and `worker-relay`'s `undici`/`wrangler` dependencies ([#153](https://github.com/LargeModGames/spotatui/pull/153), [#154](https://github.com/LargeModGames/spotatui/pull/154), [#155](https://github.com/LargeModGames/spotatui/pull/155), [#158](https://github.com/LargeModGames/spotatui/pull/158), [#175](https://github.com/LargeModGames/spotatui/pull/175), [#182](https://github.com/LargeModGames/spotatui/pull/182), [#183](https://github.com/LargeModGames/spotatui/pull/183), [#188](https://github.com/LargeModGames/spotatui/pull/188)).
- **Rust minor dependency rollup**: Updated the grouped Rust minor dependency set, including `clap`, `clap_complete`, `image`, `openssl`, and `openssl-sys` ([#164](https://github.com/LargeModGames/spotatui/pull/164)).
- **rspotify 0.16 migration**: Upgraded `rspotify` from `0.14.0` to `0.16.0` and applied the follow-on compatibility updates across CLI, network, metadata, playback, and UI code ([#187](https://github.com/LargeModGames/spotatui/pull/187)).

### Docs

- **Void Linux installation guide**: Added README installation steps for Void Linux via the `Blackhole-vl` repository ([#171](https://github.com/LargeModGames/spotatui/pull/171)).


## [0.37.3] - 2026-03-06


### Added

- **Startup Playback Behavior Setting**: Added `behavior.startup_behavior` with `Continue`, `Play`, and `Pause` options, plus a new Settings UI cycle control so startup playback state can be configured without editing YAML ([#146](https://github.com/LargeModGames/spotatui/pull/146)).
- **Mouse Playbar Controls**: Added clickable playbar controls for previous, play/pause, next, shuffle, repeat, like, and volume in both the main layout and Basic View, including hitbox handling for resized playbars ([#147](https://github.com/LargeModGames/spotatui/pull/147)).
- **Force Previous Track Action**: Added a dedicated force-previous command and configurable keybinding (`P` by default) that always skips to the previous track instead of restarting the current one first ([#141](https://github.com/LargeModGames/spotatui/pull/141)).
- **Auto-Update Controls**: Added startup auto-update controls via `behavior.disable_auto_update`, `behavior.auto_update_delay`, and the `--no-update` CLI flag. Delayed installs now persist pending state and announce when an update will be applied.

### Changed

- **Settings Editing Model**: Settings now support fixed-option cycle values directly in the list UI, enabling one-step editing for items like startup playback behavior.
- **Update Flow Messaging**: Automatic update checks now distinguish between immediate installs, delayed pending installs, and skipped startup checks instead of always updating right away.

### Fixed

- **Linux Release Features**: Updated the Linux CD build to include the `mpris` feature again so release binaries keep desktop media-control integration working (fixes [#150](https://github.com/LargeModGames/spotatui/issues/150)).
- **Shift Keybinding Normalization**: Normalized kitty-protocol `Shift+letter` input so uppercase bindings like the new default `P` action are recognized reliably across terminals.

## [0.37.2] - 2026-03-04

### Changed

- **Silent Auto-Update on Launch**: Replaced the in-app update prompt with a silent, automatic update mechanism ([#140](https://github.com/LargeModGames/spotatui/pull/140)). The app now checks for, downloads, and installs updates automatically at startup and restarts itself if an update is applied. The update check can be skipped by setting the `SPOTATUI_SKIP_UPDATE` environment variable.

### Removed

- **In-App Update Prompt**: Removed all UI, navigation, and logic related to the previous interactive update prompt (`UpdatePrompt` state, handlers, and popup) ([#140](https://github.com/LargeModGames/spotatui/pull/140)).

### Fixed

- **macOS Build Feature Missing**: Fixed missing `macos-media` feature flag in CD workflow for macOS runners, preventing native media controls from working correctly.

## [0.37.1] - 2026-03-03

### Added

- **Resizable Sidebar and Playbar**: Added user-configurable layout dimensions with runtime keyboard shortcuts ([#138](https://github.com/LargeModGames/spotatui/pull/138)).
  - New config options: `behavior.sidebar_width_percent`, `behavior.playbar_height_rows`, `behavior.library_height_percent`.
  - Keyboard shortcuts to resize at runtime: `{`/`}` (sidebar width), `(`/`)` (playbar height), `|` (library/playlists split).
  - New `src/core/layout.rs` module with layout constraint utilities and tests.
  - Help menu updated to document all new layout adjustment shortcuts.
- **Listening Party Mode (Host/Join)**: Added an in-app listening party flow with a relay-backed session model, including host/join states, party status in the playbar, and a dedicated party popup (`Ctrl+p` by default).
- **Party Guest Name and Room Code UX**: Added required guest name input and 6-character code entry for joining parties, plus host-side guest list and control-mode display.
- **Queue View Route**: Added a dedicated queue screen with selectable entries and a configurable keybinding to open it (`Q` by default).
- **Relay Subproject for Party Sync**: Added `worker-relay/` Cloudflare Worker + Durable Object implementation for room creation, join routing, websocket relaying, and basic rate limiting.
- **Config and Keybinding Extensions**: Added `behavior.relay_server_url`, `behavior.stop_after_current_track`, `keys.show_queue`, and `keys.listening_party` configuration support.

### Changed

- **Token Refresh State Handling**: Authentication refresh now updates in-memory expiry tracking after successful token refresh to avoid repeated refresh dispatch loops.
- **Main Loop Network Polling**: Tokio network loop now interleaves IO event handling with periodic party-message processing.

### Fixed

- **macOS Now Playing Album Artwork**: macOS Control Center / Now Playing now correctly shows album and episode cover art ([#136](https://github.com/LargeModGames/spotatui/pull/136)).
- **Stop-After-Current-Track Behavior**: Native streaming playback now correctly pauses after a natural track transition when `stop_after_current_track` is enabled, instead of auto-continuing.
- **PortAudio Device-Switch Recovery (macOS/AirPods)**: Added recovery for recoverable PortAudio backend panics when the output device changes (for example, AirPods connect/switch events), reducing playback interruptions and preventing app crashes.
- **Mac Tahoe 26.2 Build Failure (macOS Media Activation Policy)**: Fixed a macOS Tahoe 26.2 build break by correcting Objective-C FFI types for `NSApplication setActivationPolicy:` (`BOOL` return and `NSInteger` argument).
- **Settings Shortcut Reliability on macOS Terminals**: Added terminal keyboard-capability detection and runtime fallback handling for `Ctrl+,` when terminal/tmux stacks drop punctuation modifiers; spotatui now applies a session fallback to `Alt+,`, prompts before persisting to `config.yml`, and displays effective shortcuts in Help/Settings UI.

### Internal

- **Dependency Maintenance**: Bumped Rust minor dependency updates ([#130](https://github.com/LargeModGames/spotatui/pull/130)) and CI Actions bumps ([#129](https://github.com/LargeModGames/spotatui/pull/129)).

## [0.37.0] - 2026-02-27

### Added

- **Mouse Support Across the TUI**: Added click/scroll interactions throughout the interface for navigation and settings adjustments.
- **Unsaved Settings Confirmation Prompt**: Added a confirmation flow when leaving settings with unsaved edits.
- **Exit Confirmation Dialog**: Added a quit prompt to prevent accidental exits.
- **Pookie Pink Theme Preset**: Added a new built-in `Pookie Pink` theme preset and improved selection highlight visibility.
- **Animated Home Banner Gradient**: Added animation to the home banner gradient.
- **Remote Announcements and Free-Account Messaging**: Added remote announcement support and in-app messaging for free-account playback limitations.
- **New Logging System**: Added a centralized runtime logging pipeline and session log files in `/tmp/spotatui_logs/spotatuilog{PID}` for diagnostics ([#102](https://github.com/LargeModGames/spotatui/pull/102)).
- **Playbar Cover Art Rendering (Optional)**: Added optional cover art rendering next to the currently playing song/episode title via the `cover-art` feature flag and `ratatui-image` integration ([#111](https://github.com/LargeModGames/spotatui/pull/111)).
- **Cover Art Settings Controls**: Added behavior toggles to enable/disable artwork rendering and force rendering on terminals without full image support (`behavior.draw_cover_art`, `behavior.draw_cover_art_forced`) ([#111](https://github.com/LargeModGames/spotatui/pull/111)).
- **Nix Flake Support**: Added `flake.nix` for flake-based NixOS/Nix installs, including `nix run`/`nix develop` workflow documentation ([#117](https://github.com/LargeModGames/spotatui/pull/117)).

### Changed

- **Architecture Refactor**: Reorganized the codebase into `core`, `infra`, and `tui` modules, including network layer extraction for maintainability.
- **Announcement Fetching Controls**: Refactored announcement fetching to support environment-variable overrides and improved error handling.
- **Documentation Updates**: Updated README content, including playback limitations for free Spotify accounts and Homebrew installation instructions for macOS.


### Fixed

- **Playback Device Auto-Selection**: Fixed auto-select behavior for the `spotatui` playback device.
- **Rapid Skip Playbar Desync**: Fixed playbar state not updating correctly when skipping tracks rapidly.
- **Like Action 400 Errors**: Fixed `400 Bad Request` failures when liking songs.
- **macOS Media Integration Regressions**: Fixed macOS media support regressions in TUI handlers.
- **Global Song Counter Reliability**: Fixed issues affecting global song counter updates.
- **macOS Media Keys and Now Playing Reliability**: Fixed media-key handling and Control Center integration by wiring required macOS app/run-loop behavior and publishing now-playing metadata so spotatui responds to play/pause/next/previous correctly ([#120](https://github.com/LargeModGames/spotatui/pull/120)).

### Internal

- **Dependency Maintenance**: Bumped Rust minor dependency updates ([#104](https://github.com/LargeModGames/spotatui/pull/104)) and refreshed `Cargo.lock`.
- **Code Quality/Formatting**: Fixed clippy warnings and applied rustfmt cleanups ([#106](https://github.com/LargeModGames/spotatui/pull/106)).
- **Nix Release Automation**: Updated release workflow to sync `flake.nix` package version from `Cargo.toml` during releases ([#117](https://github.com/LargeModGames/spotatui/pull/117)).
- **Dependency Maintenance (Follow-up)**: Bumped `clap` to `4.5.60` and `anyhow` to `1.0.102` ([#115](https://github.com/LargeModGames/spotatui/pull/115)).

## [0.36.2] - 2026-02-15

### Added

- **Vesper Theme Preset**: Added a new built-in `Vesper` theme preset ([#98](https://github.com/LargeModGames/spotatui/pull/98)).
- **Playlist Track Management Actions**: Added flows to add tracks to playlists from track-table contexts and quick-add the currently playing track from anywhere (`W`) ([#99](https://github.com/LargeModGames/spotatui/pull/99)).
- **Playlist Track Removal Dialog**: Added remove-from-playlist action (`x` in playlist track tables) with a confirmation dialog and vim-style `h`/`l` confirmation navigation ([#99](https://github.com/LargeModGames/spotatui/pull/99)).

### Fixed

- **Deterministic Duplicate Removal in Playlists**: Removing a track now targets only the selected occurrence by position instead of broadly deleting matching duplicates; when mutation payload safety cannot be guaranteed (for local/unavailable rows), spotatui now reports a clear status error instead of mutating the wrong rows ([#99](https://github.com/LargeModGames/spotatui/pull/99)).
- **Recurring Spirc Startup Failures with Cached Streaming Credentials**: If Spirc initialization fails or times out while using cached streaming credentials, spotatui now clears stale `streaming_cache/credentials.json`, requests fresh streaming OAuth credentials, and retries initialization once before falling back.


## [0.36.1] - 2026-02-14

### Fixed

- **Expired Token Startup Loop**: Startup now validates cached auth tokens and forces a clean re-auth only when the cache is stale/invalid, preventing repeated `status code 400 Bad Request` failures on launch.
- **Recurring 401 Error Modal**: Direct Spotify API calls now refresh the access token on `401 Unauthorized` and retry, preventing the error screen from immediately reappearing after dismissal when a token expires mid-session.
- **Windows Compilation Regression**: Fixed the Windows build break introduced in `0.36.0` ([#97](https://github.com/LargeModGames/spotatui/pull/97)).

## [0.36.0] - 2026-02-13

### Added

- **First-Run Auth Mode Selection**: New users now choose between two setup paths during `client.yml` creation: (1) use the shared ncspot client ID, or (2) use ncspot with a user-provided fallback client ID.
- **Automatic OAuth Client Fallback**: If authentication or profile verification fails with the primary client ID, spotatui now retries automatically with `fallback_client_id` when configured.
- **Client-Specific Token Caches**: OAuth tokens are now stored per client ID to avoid collisions when switching between primary and fallback credentials.
- **Spotify API Compatibility Layer**: Added a raw request/normalization path for Spotify's February 2026 payload changes so responses can still map into existing models.
- **Auth Reconfiguration Command**: Added `--reconfigure-auth` to rerun client authentication setup without deleting config files.
- **One-Time Auth Migration Prompt**: Existing users are prompted once to update authentication setup after config format changes.

### Changed

- **Authentication Flow Migrated to PKCE**: spotatui now authenticates with `AuthCodePkceSpotify` for better compatibility with current Spotify client-ID-based flows.
- **Setup Prompt Order**: On first launch, global song counter opt-in is now prompted after client-ID setup (option 1/2), matching the onboarding sequence.
- **ncspot Redirect URI Handling**: The shared ncspot client path now uses its expected redirect URI and callback port (`http://127.0.0.1:8989/login`).
- **Help Text and Migration Copy**: Updated `--help` and startup migration wording to reflect the new authentication/configuration flow.

### Fixed

- **Spotify Feb 2026 Breaking API Changes**: Resolved multiple regressions for newly created/restricted apps, including missing-field deserialization failures (`tracks`, `track`, `followers`, `external_ids`, `available_markets`, and related shape changes).
- **Discover Reliability**: Reworked Discover top tracks/artists mix loading to avoid removed endpoints and to degrade gracefully when recommendation endpoints are unavailable.
- **Library/Follow Endpoint Migration**: Updated save/follow checks and mutations to use the new `/me/library` and `/me/library/contains` style flows for tracks, albums, shows, artists, and playlists.
- **Startup/Discover 429 Handling**: Added Spotify rate-limit retries with `Retry-After` support, global API pacing, and non-fatal UI handling for transient 429 responses.
- **Excess Startup API Pressure**: Reduced repeated liked-state checks on playback polling so idle startup no longer spams containment checks.
- **Random Playback Poll Network Failures**: Transient request-send/network errors during playback polling now auto-retry with status messaging instead of forcing the blocking error modal.

## [0.35.7] - 2026-02-10

### Added

- **Playlist Folder Navigation**: Playlist folders from your Spotify library are now displayed as a navigable hierarchy in the UI, with optimized background fetching and immediate folder structure rendering ([#92](https://github.com/LargeModGames/spotatui/pull/92))

### Fixed

- **Seek Was Completely Unusable**: Rapid seeking (`<`/`>` keys) would freeze the player, corrupt audio, cause looping glitches, and require Ctrl+C to kill. Fixed by throttling native seeks to 50ms and API seeks to 200ms, queueing pending seeks, and ignoring stale position events after seeking (thanks @El-Mundos - [#86](https://github.com/LargeModGames/spotatui/pull/86))
- **MPRIS Position Tracking and Seeking**: Fixed relative seek calculation (was treating offset as absolute position), added `SetPosition` support for widgets using absolute positioning, and emit `Seeked` signals so external clients update their displays (thanks @El-Mundos - [#85](https://github.com/LargeModGames/spotatui/pull/85))
- **MPRIS Shuffle and Loop Support**: MPRIS now advertises shuffle and loop status capabilities so desktop media controls and `playerctl` can toggle shuffle and repeat modes bidirectionally (thanks @El-Mundos - [#86](https://github.com/LargeModGames/spotatui/pull/86))
- **Progress Reset on Resume**: Resuming playback on external devices no longer briefly flashes 0:00 before the API returns the real position (thanks @El-Mundos - [#86](https://github.com/LargeModGames/spotatui/pull/86))
- **Seek Timing Bug**: Fixed a timing issue where queued API seeks didn't start the position-ignore window, causing the UI to jump back to stale positions during rapid seeks (thanks @El-Mundos - [#86](https://github.com/LargeModGames/spotatui/pull/86))
- **Help Menu Closing App**: Dismissing the help menu no longer closes the entire application; it is now handled as a proper route (thanks @dpnova - [#89](https://github.com/LargeModGames/spotatui/pull/89))
- **Playlist Folder Refresh Races**: Guarded against background refresh races and unified playlist resolution logic to prevent inconsistent folder state ([#92](https://github.com/LargeModGames/spotatui/pull/92))

### Changed

- **Dependency Updates**: Updated `clap` to 4.5.57 and `anyhow` to 1.0.101 ([#90](https://github.com/LargeModGames/spotatui/pull/90))

## [0.35.6] - 2026-02-07

### Added

- **MPRIS Album Art Metadata (Linux)**: MPRIS metadata now includes artwork URLs so desktop media controls can show album covers.
- **Automated Homebrew Publishing**: Added a `publish-homebrew` release job to update the Homebrew tap formula on tagged releases.
- **Config Directory .gitignore**: Automatically creates a `.gitignore` in `~/.config/spotatui/` to protect sensitive files (`client.yml`, `streaming_cache/credentials.json`) from being accidentally committed when users sync their dotfiles.

### Fixed

- **Slim Build Compilation**: Fixed feature gating and conditional imports so builds without `streaming` compile cleanly.
- **Update Check Arc Cloning**: Corrected `Arc` cloning in the async update check task.
- **AUR PKGBUILD Checksum Updates**: Reworked checksum replacement using `awk` and added validation checks to prevent malformed PKGBUILD updates in release workflows.
- **macOS Streaming Audio Backend**: Defaulted `librespot-playback` to `portaudio-backend` on macOS to avoid pipe-sink fallback issues.
- **Reqwest Dependency Resolution**: Made `reqwest` mandatory to prevent missing-dependency build failures (fixes #73).

### Changed

- **Dependency Updates**: Updated `discord-rich-presence` to 1.1.0, `clap` to 4.5.56, `time` to 0.3.47, and `bytes` to 1.11.1.
- **Project Metadata and Docs**: Updated installation docs (Homebrew and Winget), funding metadata, and contributor acknowledgements.

## [0.35.5] - 2026-01-26

### Added

- **Settings Keybindings**: Add customizable keybindings for settings actions.

### Fixed

- **Playback Controls Responsiveness**: Improve responsiveness of playback controls while streaming.

## [0.35.4] - 2026-01-24

### Added

- **Discord Rich Presence**: Show track info, album art, and a GitHub callout in Discord; enabled by default with a built-in application ID and optional overrides via config/env.
- **AUR Binary Package**: `spotatui-bin` is now automatically published alongside releases for faster installation on Arch Linux.

## [0.35.3] - 2026-01-24

### Added

- **Playbar Status Messages**: Added transient status messages in the playbar, used to notify when the saved playback device is unavailable and spotatui falls back to native streaming.

### Fixed

- **Startup Playback Device Selection**: Restored automatic selection of the last used playback device on startup, with graceful fallback to the native device when it is missing.
- **Native Device Activation Latency**: Made Spotify Connect activation non-blocking and reduced delays during device selection/playback.

### Changed

- **Home Screen Rendering**: Cached the home banner gradient and changelog parsing to reduce per-frame work.
- **Changelog Styling**: Changelog section headers now use theme colors for a softer, theme-consistent look.
- **Native Track Metadata**: Store a preformatted artist display string for faster playbar updates.
- **UI Render Loop**: Cache terminal size per tick to avoid repeated backend queries.

## [0.35.1] - 2026-01-07

### Fixed

- **CLI Playback Crash**: Fixed crash when using `spotatui playback --like` or `--dislike` CLI commands ([#50](https://github.com/LargeModGames/spotatui/issues/50))
  - Root cause: Incorrect type access on clap `ArgGroup` caused type mismatch panic
  - Other `playback` flags (`--shuffle`, `--repeat`) were also affected

## [0.35.0] - 2026-01-03

### Added

- **Audio Visualization**: Real-time audio visualization with multiple display styles (requires `audio-viz` or `audio-viz-cpal` feature)
  - **Equalizer Mode**: Uses `tui-equalizer` with half-block bars and brightness effect
  - **Bar Graph Mode**: Uses `tui-bar-graph` with full-height vertical bars
  - Visualizer style can be configured in `config.yml` under `behavior.visualizer_style`
  - Supports custom color gradients via `colorgrad` integration
  - Dynamic frequency analysis displays while audio is playing
- **tui-equalizer Integration**: Added Josh McKinney's `tui-equalizer` widget for modern audio visualization
- **tui-bar-graph Integration**: Added Josh McKinney's `tui-bar-graph` widget for alternative visualization style
- **Dynamic Theme Gradients**: The home banner now features a dynamic, animated gradient that adapts to your current theme's colors
- **Heart Burst Animation**: Added a "heart burst" animation when liking a track for better visual feedback

### Changed

- **Upgraded to Ratatui 0.30**: Major framework upgrade from Ratatui 0.26 to 0.30
  - Replaced deprecated `Frame::size()` with `Frame::area()` across all UI components
  - Updated `App` size field to use `ratatui::layout::Size`
  - Refactored terminal initialization and main event loop for new Frame API
- **Upgraded to Crossterm 0.29**: Updated from Crossterm 0.27 to 0.29 for improved terminal handling
- **Modernized UI Aesthetics**: Refactored UI rendering for cleaner, more modern appearance
- **Audio Capture Lifecycle**: Refactored lazy audio capture initialization for better resource management
- **Unified Border Styles**: Standardized all UI borders (Home, Search, Playbar, Lists) to use `Rounded` corners for a more modern and consistent look

### Internal

- Added comprehensive `docs/RATATUI_0.30_CONVERSION.md` documenting the upgrade process
- Updated audio-viz feature flags to include new visualization dependencies
- Improved audio analysis widget architecture for better extensibility

## [0.34.6] - 2025-12-26

### Added

- **Sorting for Playlists, Albums, and Artists**: Press `,` to open a sort menu with multiple options
  - **Playlist Tracks**: Sort by Name, Date Added, Artist, Album, or Duration
  - **Saved Albums**: Sort by Name, Date Added, or Artist
  - **Saved Artists**: Sort by Name
  - Quick keyboard shortcuts: lowercase letter for ascending (e.g., `n` for Name), uppercase for descending (`N`)
  - Full playlist sorting fetches all tracks for proper cross-page sorting

### Fixed

- **Track Repeat Mode**: Fixed track repeat not working with native streaming player
  - Previously, selecting "Track" repeat mode only updated the UI but continued playing the next song
  - Now properly sends repeat commands to the librespot Spirc player
  - Correctly cycles through Off --> Context --> Track --> Off repeat modes

## [0.34.5] - 2025-12-19

### Added

- **Discover: Top Tracks**: View your 50 most-listened songs with time range selection
  - Uses `[` / `]` keys to cycle time range: **4 weeks**, **6 months**, **All time**
  - Full track table with playback, queue, and navigation support
- **Discover: Top Artists Mix**: A shuffled playlist from your top 5 artists
  - Fetches top tracks from each of your favorite artists
  - Creates a unique mix every time you load it
- **Loading Indicators**: Shows "Loading..." while fetching Discover playlists
- **Track Counts**: Displays number of tracks loaded in the Discover menu
- **Gruvbox Light Theme**: Added a new warm light theme preset for better readability in bright environments

### Fixed

- **Made for You API Error**: Silenced JSON parsing error caused by Spotify's November 2024 API changes that restrict access to algorithmic playlists for apps without extended mode access
  - Previously showed cryptic `json parse error: invalid type: null, expected struct SimplifiedPlaylist` error
  - Now gracefully handles the API restriction without showing an error
- **Theme Background Colors**: Added full support for theme background colors
  - Fixed issue where light themes appeared dark due to terminal background fallback
  - UI widgets now strictly respect the theme's background set in `config.yml`

### Changed

- **Renamed "Made For You" to "Discover"**: The Library's first option is now called "Discover" with a new UI for personalized music features

## [0.34.4] - 2025-12-17

### Added

- **Crash Log on Panic**: When spotatui panics, it now writes a crash log to `~/.config/spotatui/spotatui_panic.log` to help debug hard-to-reproduce issues (set `SPOTATUI_PAUSE_ON_PANIC=1` on Windows to keep the terminal open after a panic).
- **macOS Now Playing Integration**: Native media key support on macOS via Apple's `MPRemoteCommandCenter` API (requires native streaming).
- **Streaming Debug Overrides**: Added `SPOTATUI_STREAMING_AUDIO_BACKEND` and `SPOTATUI_STREAMING_AUDIO_DEVICE` environment variables to help debug native streaming audio output issues.

### Fixed

- **Playlist Track Selection with Shuffle**: Fixed selecting a specific track in a playlist sometimes starting playback from the first track and desyncing the shuffle indicator/state.
- **Spirc Initialization Hangs/Crashes**: Added a startup timeout for native streaming (Spirc) initialization so spotatui can fall back to API-based playback instead of hanging indefinitely (configurable via `SPOTATUI_STREAMING_INIT_TIMEOUT_SECS`).

## [0.34.3] - 2025-12-16

### Added

- **Catppuccin Mocha Theme Preset**: Added the popular Catppuccin Mocha Lavender color scheme as a new built-in theme preset (thanks @MysteriousWolf - PR #19)
- **Nix Support**: Added Nix derivation and build instructions for Nix users (thanks @copeison - PR #16)
  - Basic Nix derivation for building spotatui
  - Documentation for Nix-based installation

### Fixed

- **ALSA Warnings and Lock Contention**: Fixed ALSA warnings and lock contention issues that could cause freezing when viewing liked songs (thanks @rawcode1337 - PR #18, fixes #17)
- **External Device Playback Controls**: Fixed play/pause, skip, and volume controls not working when using the native Spotify app as the active playback device (fixes #14)
- **Silent Crash During Streaming Init**: Panics during Spotify Connect (Spirc) initialization no longer exit silently in release builds, and are handled by falling back to API-based playback control (fixes #15, untested).

## [0.34.2] - 2025-12-13

### Added

- **Persistent Playback Device**: Saves the last used playback device (for example, `spotatui` or `spotifyd`) and re-selects it automatically on the next startup so playback resumes on the same device.

### Fixed

- **macOS SIGSEGV Crash on Startup**: Fixed segmentation fault when launching spotatui on macOS with Bluetooth audio devices connected
  - Switched from rodio to portaudio audio backend for macOS builds
  - Portaudio provides better compatibility with macOS CoreAudio and Bluetooth devices (AirPods, etc.)
  - Pre-built macOS binaries now use portaudio backend by default
  - Fixes crash during "Initializing Spirc" on macOS Sequoia and later

## [0.34.0] - 2025-12-10

### Added

- **MPRIS D-Bus Integration (Linux)**: Desktop media control support for Linux users
  - Control spotatui via media keys (play/pause, next, previous)
  - Compatible with `playerctl` command-line tool
  - Desktop environment integration (GNOME, KDE media widgets)
  - Track metadata exposed (title, artist, album, duration)
  - Playback status and volume synced to D-Bus
  - Requires native streaming feature (enabled by default on Linux)

- **Multi-Page Playback Support**: Enhanced playback functionality for large playlists and saved tracks
  - Play seamlessly across all loaded pages, not just the current page
  - Automatically calculates correct track offset across multiple pages
  - Supports both saved tracks (Liked Songs) and playlists

- **Background Prefetching**: Intelligent prefetching system for improved performance
  - Automatically loads additional tracks in the background when viewing playlists or saved tracks
  - Prefetches up to 500 tracks (~10 pages) for seamless playback
  - Non-blocking implementation - prefetching runs in separate async tasks
  - Prefetched tracks are immediately available for playback without delay

### Fixed

- **First Song Playback Delay**: Fixed 5-10 second delay when playing the first song after startup
  - Root cause: Prefetch operations were blocking the network thread, preventing playback events from being processed
  - Fix: Converted prefetch operations to spawn as independent async tasks using `tokio::spawn()`
  - Result: Playback starts instantly while prefetching happens in the background

- **Track Skip Metadata Sync**: Implemented retry mechanism for track skip operations
  - Ensures Spotify API returns updated track metadata after skipping
  - Prevents showing stale track information in the UI
  - Improves reliability of track transitions


## [0.33.8] - 2025-12-09

### Changed

- **Smaller Binary Size**: Added Ratatui-recommended release optimizations, reducing binary size by ~62% (26MB → 9.9MB)
  - Enabled Link-Time Optimization (LTO)
  - Single codegen unit for better optimization
  - Strip debug symbols
  - Optimized for size (`opt-level = "s"`)
  - Thanks to zamazan4ik for the suggestion in Issue #5!

### Fixed

- **Next Track Skip Shows Stale Progress**: Fixed bug where skipping to the next track with native streaming would show stale progress from the previous song and appear paused
  - Root cause: `get_current_playback()` was preserving the old track's `is_playing` state (often `false` during transition), which overwrote the new track's correct state from the Spotify API
  - Fix: Only preserve volume, shuffle, and repeat states when native streaming is active - `is_playing` now comes from the API response or player events
  - Result: Playbar correctly shows "Playing" and reset progress when skipping tracks

- **Shuffle Not Actually Enabling with Native Streaming**: Shuffle preference is now sent to librespot on startup and when toggling, with device activation to ensure it applies; UI and saved config stay in sync so shuffle really plays shuffled.

- **Playbar Shows Old Track After Skip**: Fixed delay where playbar would briefly show the previous song's name/artist after skipping
  - Root cause: `native_track_info` (instant track info from native player) was unconditionally cleared when API response arrived, even if API returned stale data for the old track
  - Fix: Only clear `native_track_info` when API track name matches the native player's track
  - Result: Playbar immediately shows the new track's name from native player, only switching to API data when it catches up

## [0.33.7] - 2025-12-09

### Fixed

- **Artist View from Search**: Fixed issue where selecting an artist from search results would show a 404 error instead of loading the artist view
  - Root cause: The deprecated `related-artists` Spotify API endpoint was returning 404, blocking the entire artist view from loading
  - Fix: Made related artists fetch optional - artist view now loads successfully with albums and top tracks even if related artists endpoint fails
  - Related artists section will be empty when the endpoint is unavailable, but core artist information displays correctly

## [0.33.6] - 2025-12-09

### Added

- **Persistent Volume**: Volume changes are saved immediately to `config.yml` and restored on startup so your level sticks between sessions
- **Persistent Shuffle**: Shuffle state is now saved and reapplied on launch, including when using native streaming, so you restart right where you left off
- (thanks u/Ratox for the ideas)

## [0.33.5] - 2025-12-09

### Fixed

- **Program Hanging on Exit**: Fixed issue where pressing "q" to exit the TUI would close the interface but leave the program running in the background
  - Root cause: Network thread continued running because the IO channel sender was never dropped, keeping the channel open indefinitely
  - Fix: Added `close_io_channel()` method that explicitly drops the sender when exiting, allowing the network thread to terminate gracefully
  - Result: Program now exits cleanly without requiring an additional Ctrl+C

- **Butter-Smooth Playbar Updates**: Completely rewrote playbar progress calculation for silky-smooth updates
  - **Previously**: Progress jumped every 5 seconds when the Spotify API was polled, causing visible stuttering
  - **Now**: Smooth incremental updates every tick (16ms by default, configurable via `tick_rate_milliseconds`)
  - **How it works**:
    - On each tick, progress increments by the tick rate when playing
    - Resyncs with Spotify API every 5 seconds to prevent drift
    - Responds to API updates within 300ms for instant feedback on play/pause/seek
  - **Result**: Progress bar now flows smoothly like a native music player, not in 5-second jumps
  - Optimized code paths to reduce CPU usage and unnecessary calculations

- **First Song Pause Bug**: Fixed issue where pausing the first song after startup required pressing pause twice
  - Root cause: `is_playing` state wasn't immediately updated to `true` when starting playback, staying `false` until API poll completed
  - Fix: Now immediately sets `is_playing = true` when `StartPlayback` succeeds, matching the behavior of resume playback
  - Result: Pause button works correctly on first press, even immediately after selecting a song

## [0.33.4] - 2025-12-08

### Fixed

- **Instant Track Skip with Native Streaming**: When using native streaming, skipping tracks (n/p keys) now updates the playbar instantly
  - Previously, the UI waited for the Spotify API response before updating, causing a noticeable delay where you'd hear the new song while the playbar still showed the old song
  - Now uses the native player's `next()`/`prev()` methods via the Spirc controller for immediate skip
  - Added `NativeTrackInfo` - extracts track name, artists, and duration from librespot's `TrackChanged` event for instant playbar display
  - The playbar now shows native player info immediately, then seamlessly transitions to full API data when it arrives

- **Real-Time Playbar Progress**: The progress bar now updates every second instead of every 5 seconds when using native streaming
  - Enabled `position_update_interval` in librespot's PlayerConfig to receive periodic `PositionChanged` events
  - Added `is_streaming_active` flag to disable API-based progress calculation when native streaming is active
  - Progress bar time now shows accurate, real-time playback position (0:01, 0:02, 0:03...) instead of jumping in 5-second increments

## [0.33.3] - 2025-12-08

### Fixed

- **Critical: UI Freeze on Rapid Pause/Play**: Fixed terminal freeze that occurred when rapidly pressing pause/play
  - Root cause: `handle_player_events` used blocking `lock().await` for every player event, creating a lock convoy with the main UI loop
  - Fix: Changed to non-blocking `try_lock()` - if lock is busy, skip the update (UI catches up on next tick)
- **Playbar Not Updating**: Fixed playbar only updating every 5 seconds instead of in real-time
  - Root cause: `get_current_playback()` incorrectly overwrote API's `is_playing` state with stale local state
  - Fix: `is_playing` is no longer preserved locally - it now comes from API responses and player events

## [0.33.2] - 2025-12-08

### Fixed

- **Audio Visualization Now Works on `cargo install`**: Added `audio-viz-cpal` to default features so audio visualization works out of the box when installing via `cargo install spotatui`
  - Previously, only pre-built binaries had audio visualization enabled
  - Uses cross-platform `cpal` library for Windows, macOS, and Linux support

### Added

- **Volume Persistence**: Volume setting now persists across application restarts (thanks to Reddit user u/Ratox for the suggestion!)
  - Saved in `config.yml` under `behavior.volume_percent`
  - Applied automatically when native streaming starts

### Changed

- Updated README with detailed audio visualization platform support table:
  - **Windows**: Works out of the box (WASAPI loopback)
  - **Linux**: Works out of the box (PipeWire/PulseAudio monitor)
  - **macOS**: Requires virtual audio device (BlackHole or Loopback)

## [0.33.0] - 2025-12-08

### Added

- **In-App Settings Screen**: Press `Alt-,` to open a new settings UI for customizing spotatui without editing config files
  - **Behavior Settings**: Adjust seek duration, volume increment, tick rate, icons, and toggle options
  - **Keybindings**: View current keybindings (editing coming in future release)
  - **Theme Presets**: Choose from 7 built-in themes with instant preview
- **Theme Presets**: Added 6 new color schemes in addition to the default:
  - **Spotify** - Official Spotify green (#1DB954) theme
  - **Dracula** - Popular dark purple/pink theme
  - **Nord** - Arctic, bluish color palette
  - **Solarized Dark** - Classic dark theme
  - **Monokai** - Vibrant colors on dark background
  - **Gruvbox** - Warm retro groove colors
- **Configuration Persistence**: Settings changes are saved immediately to `config.yml` - no restart required

### Changed

- Updated README with In-App Settings documentation and theme preset table
- Updated bug report template with terminal-specific fields (OS, Terminal, Version) instead of browser/smartphone fields
- **Native Streaming Optimizations**: When using native streaming, seek/pause/volume changes now happen instantly without API round-trips
- **Reduced API Delays**: Lowered playback control delays (seek: 1000ms → 200ms, next/prev: 250ms → 100ms) for snappier response
- Added Settings keybinding (`Alt-,`) to the help menu

### Fixed

- **Cross-Terminal Color Compatibility**: Use explicit RGB values instead of named ANSI colors throughout the UI for consistent rendering across terminals (fixes display issues on Kitty, Alacritty, etc.)
  - Audio visualization bar colors
  - Lyrics display (active/inactive lines)
  - Changelog section headers (Added/Fixed/Changed/etc.)
- **Streaming Player Events**: Improved player event handling to avoid deadlocks by releasing mutex locks before dispatching IO events
- **Settings Route Handling**: Added missing `RouteId::Settings` case in navigation handler to prevent unexpected behavior

## [0.32.0] - 2025-12-07

### Added

- **Native Spotify Streaming (Experimental)**: spotatui can now play audio directly! No more need for spotifyd or an external Spotify client
  - "spotatui" appears as a Spotify Connect device in your device list
  - Control playback from the TUI, phone, or any other Spotify client
  - Powered by [librespot](https://github.com/librespot-org/librespot) for native audio
  - New `streaming` feature flag (enabled by default)
  - Requires separate OAuth flow with redirect URI `http://127.0.0.1:8989/login`

### Changed

- Updated README with Native Streaming documentation and setup instructions
- Added second redirect URI requirement for Spotify app configuration

## [0.31.0] - 2025-12-07

### Added

- **Lyrics in Basic View**: Introduced lyrics support in the basic view mode (press `B` to toggle)

### Changed

- **Network Layer**: Implement network layer for Spotify API interactions and I/O event handling
- **Improved Playlist Scrolling**: Increased playlist fetch batch size to 50 for smoother scrolling performance

### Fixed

- **UI Lag on Skip**: Fixed issue where UI showed the old song for a few seconds after skipping by adding a small delay for state propagation

## [0.30.1] - 2025-12-07

### Fixed

- Fix audio visualization UI rendering on Windows (replaced emoji icons with ASCII alternatives)
- Remove debug output that was bleeding into TUI display on Windows

## [0.30.0] - 2025-12-07

### Added

- **Unskippable Update Prompt**: When a new version is available, users are shown a mandatory modal that must be acknowledged before using the app
  - Displays current and latest version with update instructions
  - Press Enter, Esc, q, or Space to dismiss
  - Replaces the old auto-dismissing notification banner

### Changed

- **Audio Visualization Improvements**:
  - Added noise gate to filter out background noise when no audio is playing
  - Boosted high frequency bands (Air, Ultra) for better visibility
  - Added gradient colors to spectrum bars based on bar height (green → yellow → orange → red)

## [0.29.0] - 2025-12-07

### Added

- **Real-time Audio Visualization**: Press `v` to see a live spectrum analyzer visualization
  - Native PipeWire integration on Linux for seamless audio capture without playback interference
  - FFT-based frequency analysis with 12 frequency bands (Sub to Ultra)
  - Smooth 60 FPS animation with pleasing visual aesthetics
  - Automatic sink monitor detection on Linux via PipeWire
  - No longer depends on Spotify's deprecated Audio Analysis API
- Added `audio-viz` feature flag (enabled by default on Linux)
- Added `pipewire` and `realfft` dependencies for audio processing

### Changed

- Default tick rate changed from 250ms to 16ms (~60 FPS) for smoother UI
- Audio visualization UI shows cleaner status with just "🎵 Capturing audio" and peak level

### Linux Requirements

- **PipeWire** development libraries required for audio visualization:
  - Debian/Ubuntu: `libpipewire-0.3-dev libspa-0.2-dev`
  - Arch Linux: `pipewire`
  - Fedora: `pipewire-devel`

## [0.28.0] - 2025-12-06

### Added

- **Global Song Counter**: Anonymous telemetry feature tracking total songs played by all users worldwide
  - Completely anonymous - no personal information, song names, or listening history collected
  - Opt-in by default with clear privacy notice and easy opt-out via config
  - Real-time counter displayed in README badge
  - Powered by Cloudflare Workers for free, globally-distributed edge computing
  - Rate-limited to prevent abuse (60-second cooldown per IP)
  - Can be disabled by setting `enable_global_song_count: false` in config.yml
  - Startup prompt for existing users to opt-in or opt-out

### Changed

- Added `reqwest` dependency with `rustls-tls` for telemetry HTTP requests
- Added `telemetry` feature flag (enabled by default)
- Updated README with privacy notice and global counter badge

## [0.27.15] - 2025-12-05

### Changed

- Improved changelog display in home screen with styled markdown rendering (colored headers, bullet points, section-specific colors)

## [0.27.1] - 2025-12-05

### Fixed

- Fix duplicate key events on Windows by filtering for `KeyEventKind::Press` only

## [0.26.0] - 2025-12-05

### Changed

- **Rebranded**: Project renamed from `spotify-tui` to `spotatui`
- **Config Directory**: Changed config path from `~/.config/spt/` to `~/.config/spotatui/`
- Construct Spotify config immutably in auth flow
- Update window title handling

### Fixed

- Simplify Option handling and unify key-event flows across handlers
- Small correctness, arithmetic and parsing improvements in CLI, app, and banner
- Use typed `id()` keys for HashSet operations and simplify collections
- Minor rendering and text updates, default ColumnId and ID checks in UI

### Added

- Add `spotatui update` command for self-updating from GitHub releases
- Add automatic update check on startup with notification banner (auto-dismisses after 15 seconds)
- Add comprehensive Copilot instructions documentation (`.github/copilot-instructions.md`)
- Updated GitHub Actions workflow for automated cross-platform releases

### Security

- Upgrade `clap` from 2.33.3 to 4.5 to remove unmaintained `atty` dependency (GHSA-g98v-hv3f-hcfr)
- Add `clap_complete` 4.5 for shell completion generation

## [0.25.1] - 2025-12-01

### Fixed

- Enhance track navigation: load previous tracks when at the start and clamp selected index after loading new tracks

## [0.25.0] - 2025-11-13

### Changed

- **Handlers Migration Complete**: All handlers now use typed IDs (`PlaylistId`, `PlayableId`, `PlayContextId`)
- Refactor track_table to use typed PlaylistId/PlayContextId and simplify logic
- Update artist handler to use PlayableId for playback/queue and recommendations
- Convert album_tracks handler to typed PlayContextId/PlayableId

### Fixed

- Fix input key event pattern matches to account for new `KeyEvent` fields in crossterm
- Fix shuffle behavior: temporarily disable shuffle when playing a specific track to preserve selection
- Fix search handling: avoid passing market parameter incorrectly and handle null playlists
- Fix playback: play selected track directly within context and reorder URIs for correct first-track playback
- Fix track table: load next page of playlist tracks when navigating past last item
- Clone market when calling spotify.search to preserve ownership
- Minor compile-time fixes (app/event/main/redirect/config imports)

### Added

- Add manual token cache with load/save helpers for authentication persistence
- Document deprecated Spotify endpoints and silence deprecation warnings

### Removed

- Remove unused `futures` dependency
- Remove Debug derive from `IoEvent` in network module

## [0.25.0-beta.2] - 2025-11-12

### Changed

- **Network Layer Migration**: Complete migration to typed IDs for all network API calls
- Network: adapt search API signature and map search results to typed IDs
- Network: migrate manual pagination for playlists, albums, saved tracks
- Network: migrate saved-shows and show/episode endpoints
- Network: rename follow/unfollow playlist/artist APIs to new method names
- Network: update recommendations/seed handling and PlayableId mapping
- Migrate playlist and recently_played handlers to typed IDs

### Fixed

- Fix device volume handling: safely handle optional `volume_percent` field
- Fix clipboard helpers: use typed IDs and bail gracefully when data is missing
- Fix user country retrieval with defensive error handling
- Fix mutable borrow issues for current route handling
- App: migrate playback progress/duration to rspotify 0.12 Duration fields

### Added

- Add `chrono` dependency for time handling
- App: use typed TrackId when requesting audio analysis
- App: convert recommendation seed id handling to typed IDs
- App: switch follow/unfollow and saved-album flows to typed IDs (into_static)

## [0.25.0-beta.1] - 2025-11-11

### Changed

- **Forked**: Project forked and maintained by LargeModGames
- **Major Dependency Update**:
  - Migrated from `tui` to `ratatui` (v0.26) for UI rendering
  - Upgraded `rspotify` to v0.13 with new authentication API (`AuthCodeSpotify`)
  - Updated all dependencies to latest compatible versions
- **Typed ID System**: Begin migration to rspotify's typed ID system (`TrackId`, `PlaylistId`, `PlayableId`, `PlayContextId`)
- **Duration Handling**: Switch from legacy duration fields to rspotify 0.12+ `Duration` / `TimeDelta` types
- **UI Frame API**: Update all ratatui draw helpers to use `Frame<'_>` parameter style
- Migrate Spotify authentication and network layer to new rspotify API (AuthCodeSpotify)
- App: switch to rspotify idtypes and convert app dispatches to typed IDs
- CLI: normalize to typed IDs, remove lifetime param, handle optional device IDs and duration conversions
- Network: adopt rspotify idtypes for IoEvent payloads
- Handlers/track_table: use typed IDs/PlayableId and context IDs for playback/queue

### Added

- Add futures dependency for network stream handling & device API

## [Upstream 0.25.0] - 2021-08-24

### Fixed

- Fixed rate limiting issue [#852](https://github.com/Rigellute/spotify-tui/pull/852)
- Fix double navigation to same route [#826](https://github.com/Rigellute/spotify-tui/pull/826)

## [0.24.0] - 2021-04-26

### Fixed

- Handle invalid Client ID/Secret [#668](https://github.com/Rigellute/spotify-tui/pull/668)
- Fix default liked, shuffle, etc. icons to be more recognizable symbols [#702](https://github.com/Rigellute/spotify-tui/pull/702)
- Replace black and white default colors with reset [#742](https://github.com/Rigellute/spotify-tui/pull/742)

### Added

- Add ability to seek from the CLI [#692](https://github.com/Rigellute/spotify-tui/pull/692)
- Replace `clipboard` with `arboard` [#691](https://github.com/Rigellute/spotify-tui/pull/691)
- Implement some episode table functions [#698](https://github.com/Rigellute/spotify-tui/pull/698)
- Change `--like` that toggled the liked-state to explicit `--like` and `--dislike` flags [#717](https://github.com/Rigellute/spotify-tui/pull/717)
- Add to config: `enforce_wide_search_bar` to make search bar bigger [#738](https://github.com/Rigellute/spotify-tui/pull/738)
- Add Daily Drive to Made For You lists search [#743](https://github.com/Rigellute/spotify-tui/pull/743)

## [0.23.0] - 2021-01-06

### Fixed

- Fix app crash when pressing Enter before a screen has loaded [#599](https://github.com/Rigellute/spotify-tui/pull/599)
- Make layout more responsive to large/small screens [#502](https://github.com/Rigellute/spotify-tui/pull/502)
- Fix use of incorrect playlist index when playing from an associated track table [#632](https://github.com/Rigellute/spotify-tui/pull/632)
- Fix flickering help menu in small screens [#638](https://github.com/Rigellute/spotify-tui/pull/638)
- Optimize seek [#640](https://github.com/Rigellute/spotify-tui/pull/640)
- Fix centering of basic_view [#664](https://github.com/Rigellute/spotify-tui/pull/664)

### Added

- Implement next/previous page behavior for the Artists table [#604](https://github.com/Rigellute/spotify-tui/pull/604)
- Show saved albums when getting an artist [#612](https://github.com/Rigellute/spotify-tui/pull/612)
- Transfer playback when changing device [#408](https://github.com/Rigellute/spotify-tui/pull/408)
- Search using Spotify share URLs and URIs like the desktop client [#623](https://github.com/Rigellute/spotify-tui/pull/623)
- Make the liked icon configurable [#659](https://github.com/Rigellute/spotify-tui/pull/659)
- Add CLI for controlling Spotify [#645](https://github.com/Rigellute/spotify-tui/pull/645)
- Implement Podcasts Library page [#650](https://github.com/Rigellute/spotify-tui/pull/650)

## [0.22.0] - 2020-10-05

### Fixed

- Show ♥ next to album name in saved list [#540](https://github.com/Rigellute/spotify-tui/pull/540)
- Fix to be able to follow an artist in search result view [#565](https://github.com/Rigellute/spotify-tui/pull/565)
- Don't add analysis view to stack if already in it [#580](https://github.com/Rigellute/spotify-tui/pull/580)

### Added

- Add additional line of help to show that 'w' can be used to save/like an album [#548](https://github.com/Rigellute/spotify-tui/pull/548)
- Add handling Home and End buttons in user input [#550](https://github.com/Rigellute/spotify-tui/pull/550)
- Add `playbar_progress_text` to user config and upgrade tui lib [#564](https://github.com/Rigellute/spotify-tui/pull/564)
- Add basic playbar support for podcasts [#563](https://github.com/Rigellute/spotify-tui/pull/563)
- Add 'enable_text_emphasis' behavior config option [#573](https://github.com/Rigellute/spotify-tui/pull/573)
- Add next/prev page, jump to start/end to user config [#566](https://github.com/Rigellute/spotify-tui/pull/566)
- Add possibility to queue a song [#567](https://github.com/Rigellute/spotify-tui/pull/567)
- Add user-configurable header styling [#583](https://github.com/Rigellute/spotify-tui/pull/583)
- Show active keybindings in Help [#585](https://github.com/Rigellute/spotify-tui/pull/585)
- Full Podcast support [#581](https://github.com/Rigellute/spotify-tui/pull/581)

## [0.21.0] - 2020-07-24

### Fixed

- Fix typo in help menu [#485](https://github.com/Rigellute/spotify-tui/pull/485)

### Added

- Add save album on album view [#506](https://github.com/Rigellute/spotify-tui/pull/506)
- Add feature to like a song from basic view [#507](https://github.com/Rigellute/spotify-tui/pull/507)
- Enable Unix and Linux shortcut keys in the input [#511](https://github.com/Rigellute/spotify-tui/pull/511)
- Add album artist field to full album view [#519](https://github.com/Rigellute/spotify-tui/pull/519)
- Handle track saving in non-album contexts (eg. playlist/Made for you). [#525](https://github.com/Rigellute/spotify-tui/pull/525)

## [0.20.0] - 2020-05-28

### Fixed

- Move pagination instructions to top of help menu [#442](https://github.com/Rigellute/spotify-tui/pull/442)

### Added

- Add user configuration toggle for the loading indicator [#447](https://github.com/Rigellute/spotify-tui/pull/447)
- Add support for saving an album and following an artist in artist view [#445](https://github.com/Rigellute/spotify-tui/pull/445)
- Use the `▶` glyph to indicate the currently playing song [#472](https://github.com/Rigellute/spotify-tui/pull/472)
- Jump to play context (if available) - default binding is `o` [#474](https://github.com/Rigellute/spotify-tui/pull/474)

## [0.19.0] - 2020-05-04

### Fixed

- Fix re-authentication [#415](https://github.com/Rigellute/spotify-tui/pull/415)
- Fix audio analysis feature [#435](https://github.com/Rigellute/spotify-tui/pull/435)

### Added

- Add more readline shortcuts to the search input [#425](https://github.com/Rigellute/spotify-tui/pull/425)

## [0.18.0] - 2020-04-21

### Fixed

- Fix crash when opening playlist [#398](https://github.com/Rigellute/spotify-tui/pull/398)
- Fix crash when there are no artists avaliable [#388](https://github.com/Rigellute/spotify-tui/pull/388)
- Correctly handle playlist unfollowing [#399](https://github.com/Rigellute/spotify-tui/pull/399)

### Added

- Allow specifying alternative config file path [#391](https://github.com/Rigellute/spotify-tui/pull/391)
- List artists names in the album view [#393](https://github.com/Rigellute/spotify-tui/pull/393)
- Add confirmation modal for delete playlist action [#402](https://github.com/Rigellute/spotify-tui/pull/402)

## [0.17.1] - 2020-03-30

### Fixed

- Artist name in songs block [#365](https://github.com/Rigellute/spotify-tui/pull/365) (fixes regression)
- Add basic view key binding to help menu

## [0.17.0] - 2020-03-20

### Added

- Show if search results are liked/followed [#342](https://github.com/Rigellute/spotify-tui/pull/342)
- Show currently playing track in song search menu and play through the searched tracks [#343](https://github.com/Rigellute/spotify-tui/pull/343)
- Add a "basic view" that only shows the playbar. Press `B` to get there [#344](https://github.com/Rigellute/spotify-tui/pull/344)
- Show currently playing top track [#347](https://github.com/Rigellute/spotify-tui/pull/347)
- Press shift-s (`S`) to pick a random song on track-lists [#339](https://github.com/Rigellute/spotify-tui/pull/339)

### Fixed

- Prevent search when there is no input [#351](https://github.com/Rigellute/spotify-tui/pull/351)

## [0.16.0] - 2020-03-12

### Fixed

- Fix empty UI when pressing escape in the device and analysis views [#315](https://github.com/Rigellute/spotify-tui/pull/315)
- Fix slow and frozen UI by implementing an asynchronous runtime for network events [#322](https://github.com/Rigellute/spotify-tui/pull/322). This fixes issues #24, #92, #207 and #218. Read more [here](https://keliris.dev/improving-spotify-tui/).

## [0.15.0] - 2020-02-24

- Add experimental audio visualizer (press `v` to navigate to it). The feature uses the audio analysis data from Spotify and animates the pitch information.
- Display Artist layout when searching an artist url [#298](https://github.com/Rigellute/spotify-tui/pull/298)
- Add pagination to the help menu [#302](https://github.com/Rigellute/spotify-tui/pull/302)

## [0.14.0] - 2020-02-11

### Added

- Add high-middle-low navigation (`H`, `M`, `L` respectively) for jumping around lists [#234](https://github.com/Rigellute/spotify-tui/pull/234).
- Play every known song with `e` [#228](https://github.com/Rigellute/spotify-tui/pull/228)
- Search album by url: paste a spotify album link into the search input to go to that album [#281](https://github.com/Rigellute/spotify-tui/pull/281)
- Implement 'Made For You' section of Library [#278](https://github.com/Rigellute/spotify-tui/pull/278)
- Add user theme configuration [#284](https://github.com/Rigellute/spotify-tui/pull/284)
- Allow user to define the volume increment [#288](https://github.com/Rigellute/spotify-tui/pull/288)

### Fixed

- Fix crash on small terminals [#231](https://github.com/Rigellute/spotify-tui/pull/231)

## [0.13.0] - 2020-01-26

### Fixed

- Don't error if failed to open clipboard [#217](https://github.com/Rigellute/spotify-tui/pull/217)
- Fix scrolling beyond the end of pagination. [#216](https://github.com/Rigellute/spotify-tui/pull/216)
- Add copy album url functionality [#226](https://github.com/Rigellute/spotify-tui/pull/226)

### Added

- Allow user to configure the port for the Spotify auth Redirect URI [#204](https://github.com/Rigellute/spotify-tui/pull/204)
- Add play recommendations for song/artist on pressing 'r' [#200](https://github.com/Rigellute/spotify-tui/pull/200)
- Added continuous deployment for Windows [#222](https://github.com/Rigellute/spotify-tui/pull/222)

### Changed

- Change behavior of previous button (`p`) to mimic behavior in official Spotify client. When the track is more than three seconds in, pressing previous will restart the track. When less than three seconds it will jump to previous. [#219](https://github.com/Rigellute/spotify-tui/pull/219)

## [0.12.0] - 2020-01-23

### Added

- Add Windows support [#99](https://github.com/Rigellute/spotify-tui/pull/99)
- Add support for Related artists and top tacks [#191](https://github.com/Rigellute/spotify-tui/pull/191)

## [0.11.0] - 2019-12-23

### Added

- Add support for adding an album and following a playlist. NOTE: that this will require the user to grant more permissions [#172](https://github.com/Rigellute/spotify-tui/pull/172)
- Add shortcuts to jump to the start or the end of a playlist [#167](https://github.com/Rigellute/spotify-tui/pull/167)
- Make seeking amount configurable [#168](https://github.com/Rigellute/spotify-tui/pull/168)

### Fixed

- Fix playlist index after search [#177](https://github.com/Rigellute/spotify-tui/pull/177)
- Fix cursor offset in search input [#183](https://github.com/Rigellute/spotify-tui/pull/183)

### Changed

- Remove focus on input when jumping back [#184](https://github.com/Rigellute/spotify-tui/pull/184)
- Pad strings in status bar to prevent reformatting [#188](https://github.com/Rigellute/spotify-tui/pull/188)

## [0.10.0] - 2019-11-30

### Added

- Added pagination to user playlists [#150](https://github.com/Rigellute/spotify-tui/pull/150)
- Add ability to delete a saved album (hover over the album you wish to delete and press `D`) [#152](https://github.com/Rigellute/spotify-tui/pull/152)
- Add support for following/unfollowing artists [#155](https://github.com/Rigellute/spotify-tui/pull/155)
- Add hotkey to copy url of currently playing track (default binding is `c`)[#156](https://github.com/Rigellute/spotify-tui/pull/156)

### Fixed

- Refine Spotify result limits, which should fit your current terminal size. Most notably this will increase the number of results from a search [#154](https://github.com/Rigellute/spotify-tui/pull/154)
- Navigation from "Liked Songs" [#151](https://github.com/Rigellute/spotify-tui/pull/151)
- App hang upon trying to authenticate with Spotify on FreeBSD [#148](https://github.com/Rigellute/spotify-tui/pull/148)
- Showing "Release Date" in saved albums table [#162](https://github.com/Rigellute/spotify-tui/pull/162)
- Showing "Length" in library -> recently played table [#164](https://github.com/Rigellute/spotify-tui/pull/164)
- Typo: "AlbumTracks" -> "Albums" [#165](https://github.com/Rigellute/spotify-tui/pull/165)
- Janky volume control [#166](https://github.com/Rigellute/spotify-tui/pull/166)
- Volume bug that would prevent volumes of 0 and 100 [#170](https://github.com/Rigellute/spotify-tui/pull/170)
- Playing a wrong track in playlist [#173](https://github.com/Rigellute/spotify-tui/pull/173)

## [0.9.0] - 2019-11-13

### Added

- Add custom keybindings feature. Check the README for an example configuration [#112](https://github.com/Rigellute/spotify-tui/pull/112)

### Fixed

- Fix panic when seeking beyond track boundaries [#124](https://github.com/Rigellute/spotify-tui/pull/124)
- Add scrolling to library album list. Can now use `ctrl+d/u` to scroll between result pages [#128](https://github.com/Rigellute/spotify-tui/pull/128)
- Fix showing wrong album in library album view - [#130](https://github.com/Rigellute/spotify-tui/pull/130)
- Fix scrolling in table views [#135](https://github.com/Rigellute/spotify-tui/pull/135)
- Use space more efficiently in small terminals [#143](https://github.com/Rigellute/spotify-tui/pull/143)

## [0.8.0] - 2019-10-29

### Added

- Improve onboarding: auto fill the redirect url [#98](https://github.com/Rigellute/spotify-tui/pull/98)
- Indicate if a track is "liked" in Recently Played, Album tracks and song list views using "♥" - [#103](https://github.com/Rigellute/spotify-tui/pull/103)
- Add ability to toggle the saved state of a track: pressing `s` on an already saved track will unsave it. [#104](https://github.com/Rigellute/spotify-tui/pull/104)
- Add collaborative playlists scope. You'll need to reauthenticate due to this change. [#115](https://github.com/Rigellute/spotify-tui/pull/115)
- Add Ctrl-f and Ctrl-b emacs style keybindings for left and right motion. [#114](https://github.com/Rigellute/spotify-tui/pull/114)

### Fixed

- Fix app crash when pressing `enter`, `q` and then `down`. [#109](https://github.com/Rigellute/spotify-tui/pull/109)
- Fix trying to save a track in the album view [#119](https://github.com/Rigellute/spotify-tui/pull/119)
- Fix UI saved indicator when toggling saved track [#119](https://github.com/Rigellute/spotify-tui/pull/119)

## [0.7.0] - 2019-10-20

- Implement library "Artists" view - [#67](https://github.com/Rigellute/spotify-tui/pull/67) thanks [@svenvNL](https://github.com/svenvNL). NOTE that this adds an additional scope (`user-follow-read`), so you'll be prompted to grant this new permissions when you upgrade.
- Fix searching with non-english characters - [#30](https://github.com/Rigellute/spotify-tui/pull/30). Thanks to [@fangyi-zhou](https://github.com/fangyi-zhou)
- Remove hardcoded country (was always set to UK). We now fetch the user to get their country. [#68](https://github.com/Rigellute/spotify-tui/pull/68). Thanks to [@svenvNL](https://github.com/svenvNL)
- Save currently playing track - the playbar is now selectable/hoverable [#80](https://github.com/Rigellute/spotify-tui/pull/80)
- Lay foundation for showing if a track is saved. You can now see if the currently playing track is saved (indicated by ♥)

## [0.6.0] - 2019-10-14

### Added

- Start a web server on localhost to display a simple webpage for the Redirect URI. Should hopefully improve the onboarding experience.
- Add ability to skip to tracks using `n` for next and `p` for previous - thanks to [@samcal](https://github.com/samcal)
- Implement seek functionality - you can now use `<` to seek backwards 5 seconds and `>` to go forwards 5 seconds
- The event `A` will jump to the album list of the first artist in the track's artists list - closing [#45](https://github.com/Rigellute/spotify-tui/issues/45)
- Add volume controls - use `-` to decrease and `+` to increase volume in 10% increments. Closes [#57](https://github.com/Rigellute/spotify-tui/issues/57)

### Fixed

- Keep format of highlighted track when it is playing - [#44](https://github.com/Rigellute/spotify-tui/pull/44) thanks to [@jfaltis](https://github.com/jfaltis)
- Search input bug: Fix "out-of-bounds" crash when pressing left too many times [#63](https://github.com/Rigellute/spotify-tui/issues/63)
- Search input bug: Fix issue that backspace always deleted the end of input, not where the cursor was [#33](https://github.com/Rigellute/spotify-tui/issues/33)

## [0.5.0] - 2019-10-11

### Added

- Add `Ctrl-r` to cycle repeat mode ([@baxtea](https://github.com/baxtea))
- Refresh token when token expires ([@fangyi-zhou](https://github.com/fangyi-zhou))
- Upgrade `rspotify` to fix [#39](https://github.com/Rigellute/spotify-tui/issues/39) ([@epwalsh](https://github.com/epwalsh))

### Changed

- Fix duplicate albums showing in artist discographies ([@baxtea](https://github.com/baxtea))
- Slightly better error message with some debug tips when tracks fail to play

## [0.4.0] - 2019-10-05

### Added

- Can now install `spotify-tui` using `brew reinstall Rigellute/tap/spotify-tui` and `cargo install spotify-tui` 🎉
- Credentials (auth token, chosen device, and CLIENT_ID & CLIENT_SECRET) are now all stored in the same place (`${HOME}/.config/spotify-tui/client.yml`), which closes [this issue](https://github.com/Rigellute/spotify-tui/issues/4)

## [0.3.0] - 2019-10-04

### Added

- Improved onboarding experience
- On first startup instructions will (hopefully) guide the user on how to get setup

## [0.2.0] - 2019-09-17

### Added

- General navigation improvements
- Improved search input: it should now behave how one would expect
- Add `Ctrl-d/u` for scrolling up and down through result pages (currently only implemented for "Liked Songs")
- Minor theme improvements
- Make tables responsive
- Implement resume playback feature
- Add saved albums table
- Show which track is currently playing within a table or list
- Add `a` event to jump to currently playing track's album
- Add `s` event to save a track from within the "Recently Played" view (eventually this should be everywhere)
- Add `Ctrl-s` to toggle shuffle
- Add the following journey: search -> select artist and see their albums -> select album -> go to album and play tracks

# What is this?

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
