# Configuration

spotatui reads `config.yml` from the app config directory:

- `$XDG_CONFIG_HOME/spotatui/config.yml` when `XDG_CONFIG_HOME` is set to an absolute path.
- `${HOME}/.config/spotatui/config.yml` otherwise.

You can also point spotatui at a specific config file with `--config <path>`.

All fields are optional; omitted values use the built-in defaults. A commented example of commonly used settings lives in [`examples/config.example.yml`](../examples/config.example.yml).

Simple values (numbers, toggles, icons, positions) can also be changed live in the in-app **Settings** screen (`Alt+,`, or `Ctrl+,` on macOS; the desktop app has a Settings page). Press the search key (`/` by default) there to fuzzy-filter the rows by name or by their key in this file, so you can reach a setting without scrolling for it. Structured config (`format:` templates, `tables:` columns, and `playbar_control_labels`) is file-only. Edit the file while the app is closed: saving from the Settings screen rewrites the `behavior`, `theme`, and `keybindings` sections, but your `format:`, `tables:`, and `plugin_commands:` sections survive in-app saves untouched.

Machine-managed runtime state lives separately in `$XDG_STATE_HOME/spotatui/state.yml` when `XDG_STATE_HOME` is set to an absolute path, or `${HOME}/.local/state/spotatui/state.yml` when it is unset or not absolute. This includes volume, shuffle, active source, the saved Spotify device, seen announcements, resized pane dimensions, and saved radio stations. The local listening history also lives under the app state directory. The Spotify login and the native-streaming audio cache live under `$XDG_CACHE_HOME/spotatui/streaming_cache` when `XDG_CACHE_HOME` is set to an absolute path, or `${HOME}/.cache/spotatui/streaming_cache` when it is unset or not absolute. `sync_token` remains user config and is stored in `config.yml`.

## Safe by default

Most invalid values log a warning and fall back to the default. A misspelled key is usually ignored. Structural mistakes (an unknown sort field, a bad template placeholder, an invalid column id, an icon that is too wide) are logged as warnings and the affected value falls back to its built-in default. Warnings go to the log file whose path is printed at startup, a `spotatui_logs/spotatui_<timestamp>.log` file inside your system temp directory (`%TEMP%` on Windows, `$TMPDIR` where set, otherwise `/tmp`). The startup line reports the resolved path, so copy it from there rather than guessing.

Fatal errors include YAML syntax errors (the file cannot be parsed at all), and a handful of out-of-range numeric values that bypass the warn-and-fallback policy: `volume_increment` outside 0–100, a tick rate (or animation tick rate) outside 1–999ms, an unparseable `auto_update_delay`, `playback_poll_seconds` below 1, and `like_animation_frames` below 1.

## Interface language

`behavior.language` accepts `auto` (the default), `en`, `zh-Hans` (Simplified Chinese),
and `zh-Hant` (Traditional Chinese). Common spellings such as `zh-CN`, `zh_CN`,
`zh`, and `ZH-HANS` are accepted and saved canonically. Unknown values warn and
fall back to `auto` without aborting configuration loading. Change it live in Settings; the terminal and
browser/desktop frontends share the same table. The language picker displays `auto` as
**Auto (system)** / **自动（跟随系统）** / **自動（跟隨系統）**, while the saved value stays
`auto`. CLI output and logs remain English, and strings without a Chinese translation yet
display in English.

`auto` reads the first nonempty `LC_ALL`, `LC_MESSAGES`, or `LANG`. Without one,
macOS uses the first preferred `AppleLanguages` entry and Windows uses its UI
culture. Other platforms, unavailable preferences, and every non-Chinese language
use English. `zh_CN`, `zh_SG`, and `zh-Hans` select Simplified Chinese; `zh_TW`,
`zh_HK`, `zh_MO`, and `zh-Hant` select Traditional Chinese. Explicit script tags
win over regions; bare `zh` selects Simplified Chinese. Locale encodings such as
`.UTF-8` are ignored. The system locale is sampled once at startup; choose a language
explicitly or restart after changing the system preference.

`LANGUAGE` is not used: it is a gettext fallback list, while this setting selects
one interface language and follows POSIX message-locale precedence.

Translations preserve product names, keybinding letters, configuration keys, and
user/server content such as track titles. A message without a translation falls
back to English.

## Behavior

`behavior` controls interaction, timing, icons, and layout. The most commonly customized fields:

```yaml
behavior:
  language: auto                  # auto | en | zh-Hans | zh-Hant
  # Timing
  seek_milliseconds: 5000          # seek step for < / >
  tick_rate_milliseconds: 250      # UI event-loop cadence (1..=999, fatal if outside)
  animation_tick_rate_milliseconds: 16
                                   # animation-only cadence, e.g. the like-heart burst
                                   #   (1..=999, fatal if outside)
  playback_poll_seconds: 5         # how often playback state is polled (min 1, fatal if 0;
                                   #   near track end the app polls faster regardless)
  status_message_ttl_percent: 100  # scales how long status messages stay visible
                                   #   (10..=1000; 200 = twice as long)
  like_animation_frames: 10        # length of the heart burst when liking a track (min 1, fatal if 0)

  # Volume
  volume_increment: 10             # step for + / - (0..=100, fatal if outside)
  volume_percent: 100              # initial volume default; saved runtime volume wins once present

  # Scrolling
  table_scroll_padding: 5          # rows kept visible below the selection before
                                   #   the table scrolls; clamped to half the table
                                   #   height so huge values cannot break scrolling
```

## Native streaming

Builds with the `streaming` feature play Spotify themselves as a Connect device. These fields also appear in Settings; a change takes effect after a restart, except `playback_engine`, which switches at once while `enable_streaming` is on, and `streaming_autoplay` for YouTube Music.

```yaml
behavior:
  enable_streaming: true           # register spotatui as a Spotify Connect device
  streaming_device_name: spotatui  # the name in the Connect device list
  streaming_bitrate: 320           # 96, 160, or 320 kbps
  streaming_audio_cache: false     # keep played audio in the streaming cache
  streaming_audio_cache_limit: 1G  # cap the audio cache; empty or 0 = unlimited
  streaming_autoplay: true         # play related songs when a list ends (Spotify and YouTube Music)
  playback_engine: librespot       # or soloist: Spotify's own player (feature `soloist`)
  soloist_path: /path/to/soloist   # the Soloist program; Settings can download it
  soloist_audio_quality: lossless  # normal, high, very_high or lossless
```

The Soloist API key is in `soloist_credentials.yml` next to `config.yml` (`api_key: ...`), or in `SPOTATUI_SOLOIST_API_KEY`. The setup is in [Soloist](soloist.md).
## Cover art dithering

Build with `--features cover-art` to show the cover-art settings. Dithering is off by default and does not turn on cover art where terminal support has disabled it; `draw_cover_art_forced` still controls the basic-terminal fallback.

```yaml
behavior:
  cover_art_dither: true
  cover_art_dither_algorithm: stucki   # default; also bayer8x8 or atkinson
  cover_art_dither_pixel_scale: 1      # 1..=3; higher means larger visual pixels
theme:
  cover_art_dither_color: auto         # follows live playbar_progress
  # cover_art_dither_color: '120, 160, 220' # exact RGB override
```

The color override can also be a named theme color such as `LightBlue`. It survives theme-preset changes, and setting it back to `auto` clears it. Dithered art uses that accent with the surface's current background. Every slot, including a small playbar, makes its mask from the original decoded image at its own output resolution. Scale `1` uses every output pixel on graphics terminals or every Braille dot on basic terminals; higher values make larger visual pixels. The slot stays clear while a new dither is prepared, so the first artwork shown is already dithered. The basic-terminal grid has fewer dots than a graphics protocol, so its smallest images retain less detail. To give playbar art more room, increase `behavior.playbar_cover_art_size_percent` (up to `200`); the available playbar height still limits the final size.

## Startup route

`startup_route` picks which screen opens at launch. Its data is fetched automatically, so the screen arrives populated. Only context-free screens are valid (nothing that needs an album id, artist id, or search query):

| Value | Screen | Alias | Sign-in needed |
|---|---|---|---|
| `home` (default) | Home | | no |
| `recently_played` | Recently Played | `recent` | yes |
| `podcasts` | Podcasts | | yes |
| `discover` | Discover | | Spotify only |
| `artists` | Followed Artists | `library` | yes |
| `album_list` | Saved Albums | `albums` | yes |
| `stats` | Stats | | no |

Unknown values fall back to `home` with a warning. Settings offers screens
that the selected source can load, plus the value already in your config.
With YouTube Music selected, Discover works as a guest. Recently Played,
Podcasts, Followed Artists and Saved Albums use the signed-in YouTube Music
channel. For the other sources those screens and Discover use Spotify.

## Default sorting

Each sortable screen can start pre-sorted. The value is `"<field>"` for ascending or `"<field>:desc"` for descending:

```yaml
behavior:
  default_sort_playlist_tracks: artist
  default_sort_saved_albums: date_added:desc
  default_sort_saved_artists: name
  default_sort_recently_played: name:desc
```

Valid fields per screen:

| Setting | Valid fields |
|---|---|
| `default_sort_playlist_tracks` | `default`, `name`, `date_added`, `artist`, `album`, `duration`, `release_date` |
| `default_sort_saved_albums` | `default`, `name`, `date_added`, `artist`, `release_date` |
| `default_sort_saved_artists` | `default`, `name` |
| `default_sort_recently_played` | `default`, `name`, `artist`, `album` |

`default` keeps the order the API returns (playlist order, date saved, play order). A field that is not valid for that screen falls back to `default` with a warning. So does a direction other than `asc` or `desc`, such as `name:dsc` or `name:DESC`.

## Local Files

The `local-files` feature scans one music folder and turns each directory that directly contains audio files into a playlist. Playlist names are paths relative to the configured root; loose audio files in the root appear in `(root)`. Scanning goes up to eight directory levels deep, skips entries whose names start with `.`, and recognizes MP3, FLAC, OGG, M4A, AAC, and WAV files.

```yaml
behavior:
  local_music_path: "/home/you/Music"
```

When this key is omitted, spotatui uses the OS music directory. Setting it to an empty string disables that default and reports `No local music folder configured`. Paths are used exactly as written: `~` is not expanded, so use an absolute path (for example, `C:\\Users\\you\\Music` on Windows).

The `local-files` cargo feature is required. It is included in the release binaries.

## Subsonic

The `subsonic` feature works with Navidrome and other Subsonic-compatible servers. Include `http://` or `https://` in the full server URL:

```yaml
behavior:
  subsonic_url: "https://music.example.com"
  subsonic_username: "you"
  subsonic_password: "secret"
```

`subsonic_password` is stored in plaintext in `config.yml`; the first-run Subsonic setup also writes it there. Prefer the `SPOTATUI_SUBSONIC_PASSWORD` environment variable when the password should not be written to disk. For normal configured-source connections, the environment variable overrides `subsonic_password`. During first-run setup, spotatui tests the password entered during setup.

The `subsonic` cargo feature is required. It is included in the release binaries.

## YouTube

This is the YouTube source, without an account. [YouTube Music](#youtube-music) is another source.

The `youtube` feature runs `yt-dlp` for playback. By default it invokes the bare command `yt-dlp`, found through `PATH`. Set `ytdlp_path` when the binary must be invoked by another name or path:

```yaml
behavior:
  ytdlp_path: "/opt/yt-dlp/yt-dlp"
```

yt-dlp downloads and the fallback search use `--ignore-config` and `--no-download-archive`.
This prevents personal download settings from skipping a video or changing its audio output.

Set `SPOTATUI_YTDLP_ARGS` to pass required yt-dlp options such as cookies, a proxy, a JS runtime or an ffmpeg path.
These options do not apply to YouTube search, which asks YouTube Music directly, without an account. For a proxy there, set `HTTPS_PROXY`.
Use a JSON array with each option and value as a separate string. On macOS or Linux, run

```sh
export SPOTATUI_YTDLP_ARGS='["--cookies-from-browser","firefox","--js-runtimes","node"]'
spotatui
```

For a native `yt-dlp.exe` on Windows, run the following in PowerShell.

```powershell
$env:SPOTATUI_YTDLP_ARGS = ConvertTo-Json -Compress -InputObject @('--cookies-from-browser', 'firefox')
spotatui.exe
```

Set the variable in the environment that launches spotatui.
An executable configured through `ytdlp_path` can also supply options before forwarding spotatui's arguments.
Both methods accept an explicit `--config-locations PATH`.
Keep these settings limited to authentication, networking and extraction. Spotatui supplies its own audio format and output arguments.

Local YouTube playlists are stored in `youtube_playlists.yml` in the app config directory. Set `SPOTATUI_YOUTUBE_PLAYLISTS_PATH` to replace that location; its value must be the full path to the `.yml` file, not a directory.

The `youtube` cargo feature is required. It is included in the release binaries.

### YouTube video in the TUI

Builds with the `youtube-video` cargo feature (included in the release binaries) can render the playing YouTube track's video inside the main pane. Press `Y` to open the video view (or start the highlighted YouTube row and open it), `f` to toggle fullscreen, and `Esc` to leave fullscreen and close the view while audio continues. Songs of the YouTube Music source have no video view.

A YouTube search shows two lists, Songs and Videos. A song is an audio track, and its video is only a still cover. A row in Videos plays the video with its own audio, so the picture and the sound stay in sync.

Video decoding requires `ffmpeg`. spotatui checks `--ffmpeg-location` inside `SPOTATUI_YTDLP_ARGS` first, then `ffmpeg` on `PATH`. Terminals with Sixel or Kitty graphics (with `cover-art` built in) show real pixels; other terminals fall back to colored half-blocks. Inside tmux, Kitty graphics fall back to half-blocks too, because tmux passes Kitty images only in its passthrough wrapper.

## Internet Radio

Preconfigured stations can be declared in `config.yml`:

```yaml
behavior:
  radio_stations:
    - name: SomaFM Groove Salad
      url: https://ice1.somafm.com/groovesalad-128-mp3
```

`url` accepts a direct HTTP(S) audio stream or a simple PLS or M3U playlist. Spotatui uses the first absolute HTTP(S) entry in an M3U, or the lowest numbered HTTP(S) `File` entry in a PLS. Playlists can use CR, LF or CRLF and UTF-16 with a BOM. The body is limited to 64 KiB and 15 seconds. Use a direct stream URL for nested playlists or HLS.

An explicit audio Content-Type takes precedence over a playlist-looking URL. Spotatui inspects the body when the type is ambiguous. Connecting, reading headers and playlists, format detection and the startup cushion share a 25-second deadline; handing the stream to the audio device comes after it. Playback starts after format detection and a cushion of about three seconds of unread audio or 64 KiB of unread stream data, whichever comes first.

For legacy SHOUTcast servers that send an `ICY 200 OK` status line, use a stream endpoint that returns a standard HTTP response.

Stations saved from inside the app are stored in `state.yml`. The sidebar merges configured stations first and app-saved stations second, deduped by stream URL. To remove a configured station, edit `config.yml`; the in-app remove action only removes app-saved stations from `state.yml`.

## Qobuz

Qobuz logs in through the browser (first-run picker, or `d` then Qobuz) and keeps the token in `qobuz_credentials.yml` next to `config.yml`. One key selects the stream quality:

```yaml
behavior:
  qobuz_quality: 6   # 5 = MP3 320, 6 = FLAC 16/44.1, 7 = FLAC 24/96, 27 = FLAC 24/192
```

This is the requested quality. Qobuz serves some tracks at a lower one, so the playbar shows the format it delivered, for example `FLAC 16/44.1`.

Environment variables: `SPOTATUI_QOBUZ_TOKEN` overrides the saved token. `SPOTATUI_QOBUZ_APP_ID`, `SPOTATUI_QOBUZ_APP_SECRET`, and `SPOTATUI_QOBUZ_OAUTH_KEY` (all three together) replace the constants spotatui otherwise reads from the Qobuz web player at runtime. Set them when Qobuz changes its web player and the login stops working, instead of waiting for a release.

Each track plays while it downloads: the encrypted stream is decrypted and rebuilt as a temporary file in the delivered format (FLAC, or MP3 at quality 5), playback starts after the first segments arrive, and a seek past the downloaded part continues the download from there. This is also true for a track from the queue. In a list, spotatui opens the next track shortly before the current one ends, so tracks with the same sample rate and number of channels play with no gap.

## YouTube Music

Search and playback need no account and no `yt-dlp`. How to sign in for your library, and what the source can do, is in [YouTube Music](youtube-music.md). The session is in `ytmusic_credentials.yml` next to `config.yml`.

When you are signed in and a song counts as played (half of it, or four minutes), spotatui adds it to the listening history of the account, which the recommendations use. This setting turns it off.

```yaml
behavior:
  ytmusic_history: false
```

The `youtube-music` cargo feature is required. It is included in the release binaries.

## Apple Music

macOS only (`apple-music` feature, in the macOS release binaries). Unlike the other sources, the audio does not go through spotatui: the Music app plays the songs with your own Apple Music login and library, and spotatui is its remote. Music starts in the background and never comes to the front. The first time, macOS asks if your terminal may control Music; allow it (or later under **System Settings > Privacy & Security > Automation**).

The sidebar lists **All songs** and your playlists, including Apple Music playlists you added to your library; search looks through your library. Play/pause, next, previous, seek, volume, the media keys and the playbar follow Music. Next and previous step through the playlist or search results a song was started from, and follow Music's shuffle setting. Starting a Music song from spotatui pauses Spotify and the other sources, and starting one of those pauses Music first. Pressing play in the Music app itself while another source plays is not detected.

Not available for Apple Music songs: the queue, the shuffle and repeat toggles (change them in Music), likes, and playlist edits. Songs Music cannot play are listed, but choosing one shows a message instead of playing it, and next and previous skip them, because Music would answer them with a dialog that blocks every later start. For the same reason spotatui never lets Music's volume reach 0.

## Resuming the last session

When you quit while a non-Spotify source plays, spotatui restores that track and its position on the next launch, following `behavior.startup_behavior` (`continue`, `play`, or `pause`). A Spotify song from the spotatui queue that plays through [native streaming](native-streaming.md) with librespot resumes the same way. Other Spotify playback is not saved.

## Discord Rich Presence

On by default with the built-in spotatui application id, so no setup is needed. Optional overrides:

```yaml
behavior:
  enable_discord_rpc: true
  discord_rpc_client_id: "your_client_id"
```

`SPOTATUI_DISCORD_APP_ID` also overrides the app id. Turn it off in Settings or with `enable_discord_rpc: false`.

For the tracks and episodes of Spotify and YouTube Music, and for videos of the YouTube source, the title, artist line and first button open the current item. For other sources, the text links open the spotatui repository. The **spotatui on GitHub** button is always available to other users. Discord hides buttons on your own profile, so check from another account.

## Global song counter

spotatui counts how many songs all users played, for the badge and chart in the README. It is **on by default** and anonymous: it sends no personal information, song names, artists or history, only one increment after a song played for 30 seconds, from any source. Internet radio counts one song for every 2.5 minutes. Turn it off with:

```yaml
behavior:
  enable_global_song_count: false
```

## GitHub profile widget

Show what you listen to as a live card on your GitHub profile. Create an account at [spotatui.com](https://spotatui.com), paste your sync token into Settings (`sync_token`), then pick a public username and turn on the widget on your dashboard. Add this to your profile README:

```markdown
[![Now playing on spotatui](https://spotatui.com/widget/your-username.svg)](https://spotatui.com)
```

The card shows cover art, title, artist, a progress bar and an animated equalizer while playing; internet radio gets a LIVE badge. Append `?theme=light` for the light variant. Only your current track is public, and only after you opt in.

## Audio visualizer

Press `v` for the visualizer and `V` to switch between Cava, Bar Graph, Head Unit, Analog VU, Winamp, Phosphor Scope, Outrun, Rack EQ, Cassette Deck and Spotify Pitch. All but Spotify Pitch analyse your system audio in real time, so they also react to videos, games and any other sound:

| Platform | Setup |
|---|---|
| Windows | None (WASAPI loopback) |
| Linux | None (PipeWire or PulseAudio monitor devices) |
| macOS | Install a virtual audio device such as [BlackHole](https://github.com/ExistentialAudio/BlackHole) or [Loopback](https://rogueamoeba.com/loopback/), route system audio through it, and set it as your default input |

While a Spotify track plays, `v` opens **Spotify Pitch**, the visualizer of the original spotify-tui: the strength of the twelve pitch classes (C to B) as bars, with the tempo, key and time signature of the current section, from Spotify's own audio analysis. It needs no audio capture, so it also works when Spotify plays on another device.

### Minimal visualizer

Enable `behavior.minimal_visualizer` to use the full terminal for
the visualizer without the capture status panel, FPS counter,
keyboard hints or surrounding borders.

```yaml
behavior:
  minimal_visualizer: true
```

The default is `false`. You can also change the setting under
Settings → Behavior → Minimal Visualizer and save it without
restarting spotatui.

Press `v` to open the visualizer and `V` to cycle styles. Existing
keyboard controls remain available while their hints are hidden.

Minimal mode applies to the full-screen terminal visualizer.
Detached panes keep their existing layout. Spotify Pitch keeps
its note labels.

If no visualization data is available, the minimal view stays
empty. Disable minimal mode to see capture and analysis status.

### MilkDrop

> **Photosensitivity warning.** MilkDrop presets can contain flashing lights and fast patterns.

Builds with the `milkdrop` cargo feature (`cargo run --features milkdrop`) play MilkDrop presets on the visualizer screen, through the [tidewarp](https://github.com/LargeModGames/tidewarp) engine. Press `m` to show MilkDrop and `v` to go back to the other styles. `[` and `]` step to the previous and the next preset, and every preset blends into the next after 30 seconds.

spotatui ships six presets of its own. It also plays every `.milk` preset and `.milk2` double preset in the `milkdrop` folder of the config directory (`~/.config/spotatui/milkdrop`, created at start), subfolders included. A shader preset that samples an image by file name gets the JPEG, PNG or TGA file with that name from this folder or its subfolders, except subfolders whose name starts with `_`. Presets with pixel shaders (most MilkDrop 2 presets) render on the GPU; without a usable GPU, only the presets without shaders play.

In a terminal with the Kitty graphics protocol or Sixel (for example kitty, Ghostty, WezTerm, foot or Windows Terminal), MilkDrop draws real pixels; other terminals, and a Kitty terminal inside tmux, get colored half-blocks. The protocol is detected in builds with the `cover-art` feature, which every release build has.

## Listening history

spotatui keeps a local play history at `$XDG_STATE_HOME/spotatui/history/listens.jsonl` when `XDG_STATE_HOME` is an absolute path, otherwise `~/.local/state/spotatui/history/listens.jsonl`. It powers the Stats screen and `spotatui history recap`. Short or skipped plays are stored but left out of recap totals.

## Layout

```yaml
behavior:
  sidebar_position: left    # left | right | hidden
  playbar_position: bottom  # bottom | top
  sidebar_width_percent: 20 # initial sidebar width default; saved runtime size wins once present
  library_height_percent: 30 # initial library height default; saved runtime size wins once present
  playbar_height_rows: 6    # initial playbar height default, 0..=50; 0 hides it; saved runtime size wins once present
  small_terminal_width: 150
  small_terminal_height: 45
```

- `sidebar_position: hidden` gives the content the full width, but the sidebar auto-reveals while the Library or Playlists panel has keyboard focus or is hovered, so it never becomes unreachable.
- `sidebar_width_percent`, `library_height_percent`, and `playbar_height_rows` are configured initial defaults. Runtime resize changes use `{` / `}` for sidebar width, `(` / `)` for playbar height, `(` / `)` while hovering Library or Playlists for the library/sidebar split, and `|` to reset sizes; those changes persist in `state.yml` and are not overwritten by configured defaults after state exists. Configured `playbar_height_rows` is capped at 50 rows when applied at startup or when resetting the layout.
- `small_terminal_width` / `small_terminal_height` are the responsive-layout breakpoints. At or above `small_terminal_width` columns the app uses the wide layout (search box inside the sidebar); below it the search box gets its own full-width top row. `enforce_wide_search_bar: true` forces the full-width search row regardless of width.
- Unknown position strings fall back to the default with a warning.
- Mouse hit-testing follows every arrangement automatically.

### Detached panes

The lyrics, the visualizer, cover art, the queue and the mini player can leave full screen and stay beside the main layout as panes. Open one of them and press `Alt+d`. The new pane goes beside the focused pane: side by side when that pane is wide, stacked when it is tall.

| Key | Does |
|-----|------|
| `Alt+d` | Detach the open full-screen view into a pane, or put the focused pane back to full screen |
| `Alt+x` | Close the focused pane, or hide the main layout when it has focus |
| `Alt+h` / `Alt+j` / `Alt+k` / `Alt+l`, or `Alt` with an arrow key | Focus the pane on the left, below, above, on the right |
| `Alt+H` / `Alt+J` / `Alt+K` / `Alt+L`, or `Alt+Shift` with an arrow key | Swap the focused pane with that neighbor |
| `Alt+r` | Turn the split of the focused pane (side by side or stacked) |
| `Alt+=` / `Alt+-` | Make the focused pane larger or smaller |
| `Alt+0` | Close every pane and show the main layout again |

- A focused pane gets the keys of its view (for example `V` cycles the visualizer style). `Esc` or the back key gives the focus back to the main layout. The open key of a detached view (`B` for the lyrics) focuses its pane. Closing the focused pane moves the focus to the adjacent surviving pane.
- Plain arrow keys also move focus between adjacent panes when the arrow has nothing to do in the focused view: `Right` from the main content enters the pane beside it, and `Left` from a pane that ignores it returns to the main layout. Lists keep the arrows that move them. A focused lyrics pane keeps all four arrows (`Up`/`Down` scroll, `Left`/`Right` nudge timing), so leave it with `Esc`/back or `Alt` with an arrow. `Alt` with an arrow always moves focus.
- With mouse input on, a click focuses a pane, `[x]` on its border closes it, and a drag on the line between two panes resizes them.
- The keys are `detach_pane`, `close_pane`, `focus_pane_left`, `focus_pane_down`, `focus_pane_up`, `focus_pane_right`, `move_pane_left`, `move_pane_down`, `move_pane_up`, `move_pane_right`, `rotate_pane`, `grow_pane`, `shrink_pane` and `reset_panes` under `keybindings` in `config.yml`.
- On macOS the terminal must send Option as Meta, or the `Alt` keys type special characters: turn on "Use Option as Meta key" in Terminal (Settings > Profiles > Keyboard), or set the Option key to "Esc+" in iTerm2 (Settings > Profiles > Keys). You can also rebind the keys to ones without `Alt`.
- The layout is saved as `pane_layout` in `state.yml`, a tree you can also edit by hand:

  ```yaml
  pane_layout:
    axis: horizontal   # horizontal = side by side, vertical = stacked
    percent: 60        # the share of `first`, 10..=90
    first: main
    second:
      axis: vertical
      percent: 50
      first: lyrics
      second: visualizer
  ```

  The leaves are `main`, `lyrics`, `visualizer`, `cover_art`, `queue` and `mini_player`. A leaf can appear only once; otherwise the layout loads as `main` alone. A layout without `main` is a hidden main layout.
- `Alt+d` refuses a new pane when it, or the main layout, would be too small for the terminal. If the window becomes smaller than a saved layout needs, the panes hide and the main layout takes the whole window. They come back when the window is large enough. While they hide, `Alt+x` closes one hidden pane at a time.
- `Alt+x` with the focus on the main layout hides it, when at least one pane is open. The search box, the help button and the settings button stay in a row above the panes, and the playbar stays in its usual place. The main layout comes back when a key opens a new screen in it, for example a search or a jump to an album, or when you press `Alt+0`.

### Panes in the desktop app and the browser GUI

The GUI has its own layout, saved as `gui_pane_layout` in `state.yml`. The Now Playing panel and the queue are panes there, and the lyrics, the visualizer and the cover art can join them.

- The button at the top right of the Lyrics and Visualizer pages, and the panel button in the Now Playing header for the cover art, open that view as a pane.
- Drag a pane by its header. A highlighted box shows where it will go: along an edge of the window, along an edge of another pane, or, in the middle of another pane, in its place. Release anywhere else and the pane floats over the page. A red box means there is not enough room, and the drop does nothing. `Esc` cancels a drag.
- Drag the line between two panes to resize them. It snaps to 25, 33, 50, 67 and 75 percent. A double-click sets 50 percent; arrow keys on a focused line move it.
- When a pane is docked beside the main view, the library button in the top bar hides the main view and the panes take its room. The same button, a new page, or `Alt+0` shows it again. `close_pane` with the focus in the main view hides it too.
- Drag the dots at the top of the top bar or the player bar to move the bar to another edge of the window. On the left or the right, the top bar becomes a column of icons and the player bar a column with the cover on top. The arrow keys on the focused dots do the same.
- The pane keys `detach_pane`, `close_pane`, `focus_pane_*` and `reset_panes` work in the GUI too. In a browser tab the browser can take `Alt` keys for itself; the desktop app gets them all.
- Below 1101 pixels of width the panes hide and the bars go back to the top and the bottom. The saved layout stays and comes back when the window is wider.

## Other behavior keys

These keys also go under `behavior:`. Defaults below are the built-in values when a key is omitted; most can also be changed in Settings.

| Key | Default | What it does |
|-----|---------|--------------|
| `enable_text_emphasis` | `true` | Enable bold/italic text styling. |
| `show_loading_indicator` | `true` | Show loading status in the UI. |
| `group_folders_first` | `false` | List folders at the top of the Playlists tab. |
| `disable_mouse_inputs` | `false` | Disable mouse inputs for keyboard-only navigation. |
| `enable_announcements` | `true` | Show one-time announcements from a remote JSON feed. |
| `announcement_feed_url` | Unset | Override the remote JSON feed URL (HTTPS). |
| `enable_lyrics` | `true` | Look up lyrics for each track. Spotify tracks try Spotify first and YouTube Music tracks try YouTube Music first, then both fall back to LRCLIB if lyrics are unavailable or the request fails; LRCLIB receives the title, artist and length. |
| `enable_monthly_recap_prompt` | `true` | Show a popup once a month when your listening recap is ready, and once in December for the recap of the year. |
| `now_playing_panel_on_startup` | `false` | Open the terminal app's now playing panel (cover, details and up next beside the content, the panel `Enter` on the playbar toggles) when spotatui starts. It still hides while searching and when the content is narrower than 90 columns. |
| `pin_community_playlist` | `true` | Pin the spotatui community playlist to the top of your Spotify playlists. |
| `visualizer_style` | `Cava` | Visualizer look: `Cava`, `BarGraph`, `HeadUnit`, `AnalogVu`, `Winamp`, `PhosphorScope`, `Outrun`, `RackEq` or `Cassette` (case-sensitive). Older `Classic` and `Equalizer` values are accepted as aliases for `Cava`. |
| `minimal_visualizer` | `false` | Use the full terminal for the visualizer without the status panel, FPS counter, key hints or surrounding borders. Applies to the full-screen terminal view only. |
| `player_bar_visualizer` | `spectrum` | What the desktop app and the browser GUI draw behind the player bar: `off`, `spectrum` or `waveform`. Linux and Windows only (Linux builds require the `audio-viz` feature). A click on empty space in the bar also changes it. Its look is set in `visualizer.yml` (see the Themes guide). |
| `artwork_background` | `ambient` | What the desktop app and the browser GUI show of the cover's colors behind every page: `off`, `static` or `ambient`, which moves slowly while music plays. The movement needs WebGPU; without it the colors stand still. A system set to reduced motion also gets no movement. |
| `artwork_background_intensity` | `80` | How strong those colors are, from `0` to `100` percent. |
| `artwork_background_audio` | `false` | Let the `ambient` background react softly to the bass while this computer plays. Same systems and builds as `player_bar_visualizer`. |
| `stop_after_current_track` | `false` | Pause when the current track finishes. Applies to native Spotify streaming and YouTube Music, not to other sources or remote Connect devices. |
| `draw_cover_art` | `true` | Enable rendering song/episode cover art; needs a cover-art build. |
| `cover_art_theme` | `false` | Recolor UI accents from the current cover art, fading on track change. Requires `art-decode`, which `cover-art` includes. |
| `keepawake_enabled` | `true` | Prevent the system from sleeping while music is playing. |
| `enable_media_keys` | `true` | Let OS media keys, headphone buttons and remote controls (`playerctl`, Now Playing) control playback. |
| `enable_global_song_count` | `true` | Contribute to the anonymous worldwide song counter: an increment after 30 seconds of playback (half the duration for tracks shorter than a minute), or every 2.5 minutes of radio; no personal info, song names or history. Requires `telemetry`. |
| `enable_discord_rpc` | `true` | Show your current track in Discord. Requires `discord-rpc`. |
| `discord_rpc_client_id` | Unset | Override the built-in Discord application ID with a string. A blank value counts as unset. Requires `discord-rpc`. |
| `startup_behavior` | `continue` | Playback state at launch: `continue` preserves Spotify's state and resumes a saved session (a non-Spotify source or a queued Spotify song) as it was; `play` always starts; `pause` always pauses. |
| `disable_auto_update` | `false` | Skip the automatic update check on startup; use `spotatui update` to update manually. Requires `self-update`. |

The `discord-rpc`, `telemetry` and `self-update` features are in the default build. Every release binary includes cover art, but a plain `cargo run` does not; build with `--features cover-art` for the cover-art keys above.

## Icons

All icons are under `behavior` and can also be edited in the Settings screen.

```yaml
behavior:
  # Free-form (any width)
  liked_icon: "♥"
  shuffle_icon: "🔀"
  repeat_track_icon: "🔂"
  repeat_context_icon: "🔁"
  paused_icon: "⏸"
  active_source_icon: "●"     # marks the active source in the device picker
  list_highlight_icon: "▶"    # cursor prefix in sidebar/menu lists

  # Fixed-cell: must be exactly ONE terminal column wide
  playing_icon: "▶"           # prefixes the playing row in track tables
  gauge_filled_icon: "⣿"      # progress/volume gauge fill
  gauge_unfilled_icon: "⣉"    # progress/volume gauge background
  episode_played_icon: "✔"    # played marker in the episodes table
  sort_ascending_icon: "↑"    # sort direction indicator in table headers
  sort_descending_icon: "↓"
```

The fixed-cell icons sit in columns whose alignment math assumes one cell; a wider glyph is rejected at load and the default is used, with a warning.

**Ambiguous-width caveat:** some glyphs (e.g. `↑ ↓ ● ▶`) have Unicode "East Asian Ambiguous" width. Terminals configured to render ambiguous-width characters as wide (common with CJK locales) draw them 2 cells wide, shifting column alignment even though the config validates. If that happens, set your terminal's ambiguous-width option to "narrow" or pick unambiguous glyphs.

## Playbar control labels

The clickable playbar buttons can be relabeled (config-only). Mouse hitboxes resize to fit the labels automatically.

```yaml
behavior:
  playbar_control_labels:
    prev: "⏮"
    play_pause: "[PLAY/PAUSE]"
    next: "⏭"
    shuffle: "shfl"
    repeat: "rpt"
    like: "♥+"
    vol_down: "vol-"
    vol_up: "vol+"
```

All eight keys are optional; omit a key (or set it to an empty string) to keep that button's built-in label. Unknown keys are skipped with a warning.

## Format templates

`format` controls the playbar status line and the terminal window title. Templates use `{key}` placeholders; write a literal brace as `{{` or `}}`. Newlines and tabs are stripped from rendered values. An unknown key or unbalanced brace falls back to the default template with a warning listing the valid keys.

```yaml
format:
  playbar_status: "{state} ({device} | Shuffle: {shuffle} | Repeat: {repeat} | Volume: {volume}%){party}"
  playbar_status_source: "{state} ({source}{queue}{shuffle}{repeat} | Volume: {volume}%)"
  window_title: "{title}{artist}"
```

The defaults above reproduce the built-in output exactly.

### `playbar_status` (Spotify playback) and `playbar_status_source` (local/Subsonic/Qobuz/Radio/YouTube/YouTube Music playback)

Both templates accept the same keys; keys that don't apply to the current mode render empty.

`{shuffle}` and `{repeat}` render differently in each template, so the two are not interchangeable:

- In `playbar_status`, they are bare values you label yourself (hence the `Shuffle: {shuffle}` in the default).
- In `playbar_status_source`, they come pre-composed with their own ` | Shuffle: ` / ` | Repeat: ` prefix, like `{queue}` and `{party}`. This lets the whole segment — label included — disappear for sources that have no such control (internet radio, and native queue slots), rather than leaving a blank `Shuffle:` behind. Don't write your own label around them there.

| Key | Renders as | Notes |
|---|---|---|
| `{state}` | `Playing` / `Paused` | padded to 7 characters, matching the default layout |
| `{device}` | Spotify device name | Spotify playback only |
| `{source}` | active source label (e.g. `Local`, `Subsonic`) | source playback only |
| `{queue}` | ` \| 3/12` queue position, or empty | source playback only |
| `{shuffle}` | `On` / `Off` | padded to 3 characters. In `playbar_status_source`: pre-composed as ` \| Shuffle: On `, empty for radio/queue slots |
| `{repeat}` | `Off` / `Track` / `All` | padded to 5 characters. In `playbar_status_source`: pre-composed as ` \| Repeat: All  `, empty for radio/queue slots |
| `{volume}` | volume percentage number | append your own `%` |
| `{party}` | ` \| Party: 3 listeners` / ` \| Party: following <host>`, or empty | pre-composed with its own separator |

### `window_title`

Applied only when `set_window_title: true`. Valid keys: `{title}` and `{artist}`. `{artist}` comes pre-composed as ` — <artist>` and renders empty when the artist is unknown, so the default `"{title}{artist}"` produces `Song — Artist` or just `Song`.

## Tables

`tables` reorders, removes, renames, and resizes the columns of every track/album/podcast table. Omit a table (or the whole section) to keep its built-in columns.

```yaml
tables:
  songs:
    - { id: liked }
    - { id: title, width_percent: 40 }
    - { id: artist, header: "Band", width_percent: 30 }
    - { id: album }
    - { id: length }
```

Each column entry supports:

| Field | Meaning |
|---|---|
| `id` | required — which column (see valid ids below) |
| `header` | optional display-name override |
| `width_percent` | optional width as a percentage of the table (0–100, exclusive of 0) |
| `width` | optional absolute width in cells (non-zero) |

Rules, all enforced at load (violations degrade that table to its defaults with a warning):

- ids must be valid for the table, with no duplicates and at least one column
- a column may set `width_percent` **or** `width`, not both; neither means the built-in default width
- no zero widths, and a table's `width_percent` values may not sum past 100 (trailing columns would be clipped)

Valid ids and default order per table:

| Table | Screen | Default columns | All valid ids |
|---|---|---|---|
| `songs` | playlists, liked songs, search results | `liked, title, artist, album, length` | + `index`, `year` |
| `album_tracks` | an album's track list | `liked, index, title, artist, length` | + `album`, `year` |
| `recently_played` | Recently Played | `liked, title, artist, length` | + `index`, `album`, `year` |
| `albums` | Saved Albums | `title, artist, date` | + `liked` |
| `podcasts` | Podcasts | `title, publisher` | — |
| `episodes` | a podcast's episodes | `played, date, title, duration` | — |

`year` is the release year of the track's album, 4 cells wide. No table shows it by default; add `- { id: year }` to a table to see it. Spotify and Subsonic tracks carry the year, and local files do when their tags have a date or year; YouTube Music tracks carry it only on an album page; Qobuz, YouTube, Internet Radio and Apple Music tracks leave the cell empty, as does a track whose date Spotify does not know.

The ▶ now-playing marker attaches to the `title` column, or to the first column if you remove `title`. Sort keyboard shortcuts are unaffected by column layout.

## Keybindings, theme, and plugins

The `keybindings:` section rebinds ~40 named actions (`back: q`, `next_track: n`, modifier syntax like `ctrl-s` / `alt-,`) — the full list of names and defaults is in [`docs/keybindings.md`](keybindings.md) — and `theme:` sets a preset plus 16 individual color slots (`"R, G, B"` or named colors) — both are easiest to edit from the in-app Settings screen, which writes them back to this file. `behavior.banner_gradient: false` draws the home-screen banner in the theme's banner color instead of the animated RGB gradient. The Terminal (ANSI) preset defaults this to `false` so the banner follows the terminal palette live (pywal etc.); every other preset defaults to `true`. An explicit `banner_gradient:` value in the config wins over the preset default. `plugin_commands:` maps extra keys to Lua plugin commands. See [`examples/config.example.yml`](../examples/config.example.yml) and the [scripting docs](scripting.md).

## AI DJ and the MCP server

Both are opt-in cargo features, so these keys only exist in a build that includes
them.

| Key | Feature | Default | Meaning |
|---|---|---|---|
| `mcp_enabled` | `mcp-server` | `false` | Open the local MCP control socket so a coding agent can drive playback |
| `dj_backend` | `ai-dj` | `agent_cli` | `agent_cli`, `anthropic`, or `openai_compat` |
| `dj_agent_command` | `ai-dj` | `["claude", "-p"]` | argv for `agent_cli`; a bare binary name expands to a known preset (`claude`, `codex`, `agy`, `copilot`, `opencode`, or the legacy `gemini`) |
| `dj_agent_model` | `ai-dj` | unset | Model passed as that CLI's own flag (`claude --model haiku`, `agy --model gemini-3.6-flash-low`); unset passes no flag |
| `dj_agent_prompt_via` | `ai-dj` | unset (the preset decides) | `stdin` or `arg`. `agy` ignores stdin, so leaving this unset is what keeps it working |
| `dj_agent_timeout_secs` | `ai-dj` | `90` | Clamped to 5–600 |
| `dj_model` | `ai-dj` | unset | Model id for the API backends; the agent CLIs use `dj_agent_model` instead |
| `dj_base_url` | `ai-dj` | Ollama's local endpoint | Base URL for `openai_compat` |
| `dj_api_key` | `ai-dj` | unset | Plaintext; prefer `SPOTATUI_DJ_API_KEY` |
| `dj_max_tokens` | `ai-dj` | `8192` | Completion token budget for `anthropic` and `openai_compat` (clamped to 256–131072, or the model's limit if lower; lower on small-context servers) |
| `dj_batch_size` | `ai-dj` | `6` | Tracks queued per round, max 8 |
| `dj_history_period` | `ai-dj` | `30d` | History window summarised for the model |
| `dj_avoid_library` | `ai-dj` | `false` | Start in "only tracks I don't already have" mode |
| `dj_configured` | `ai-dj` | unset | Written by the in-TUI AI/model picker (`Ctrl-g`). `true` stops the DJ asking which AI to use on your first visit |

`mcp_enabled` is off by default because opening a socket that can control the
player and read your listening history is a deliberate act. It binds loopback only
and requires the token in `~/.config/spotatui/mcp.json` (mode `0600`).

`SPOTATUI_DJ_API_KEY` overrides `dj_api_key` at request time and never touches
disk — the same arrangement as `SPOTATUI_SUBSONIC_PASSWORD`.

You do not have to write the `dj_backend` / `dj_agent_command` / model keys by hand:
the DJ asks which AI and which model on your first visit and writes the answer back
here, and `Ctrl-g` reopens that picker. It never touches `dj_api_key` or
`dj_base_url`, so those two remain yours.

Setup, tools, and troubleshooting: [`docs/mcp-setup.md`](mcp-setup.md) and
[`docs/ai-dj.md`](ai-dj.md).

## Logging

Every run writes a log file to the OS temp directory:
`$TMPDIR/spotatui_logs/spotatui_<timestamp>.log` (`%TEMP%\spotatui_logs\...` on Windows).
spotatui prints the path when it starts and again when it exits, so you never
have to guess which file belongs to the run you just had.

Two ways to make it more detailed:

| | Effect |
| :--- | :--- |
| `--debug` | Raises spotatui's own modules to `debug` and logs every Spotify Web API request: method, path with query, status, and duration |
| `SPOTATUI_LOG=<level>` | `error`, `warn`, `info` (default), `debug`, or `trace`. Unparsable values are ignored with a warning |

Both may be given; the more verbose of the two wins. `trace` additionally logs
API response bodies and turns on librespot's playback logging, which is loud
enough to be worth reaching for only when a maintainer asks.

Third-party dependencies (reqwest, hyper, rustls, ...) stay at `info`
regardless, so raising the level does not bury your own logs under TLS and HTTP
chatter. The embedded librespot crates are the exception: they follow
spotatui's own level, and the noisy playback one joins only at `trace`.

**What gets redacted.** spotatui never logs request headers, so your access
token is not in there. Values under keys such as `access_token`,
`refresh_token`, `password`, and `secret` are replaced in any JSON body it does
log, and your search terms are blanked out of the logged query string. Request
bodies appear only once the level is `debug` — through either `--debug` or
`SPOTATUI_LOG` — never in the warning a failed request writes on its own. That
list is maintained by hand and cannot be complete: a `debug` log can still
contain your display name, and a `trace` log can contain your country, because
Spotify returns it from `GET /v1/me`. Skim the file before you attach it to a
public issue.

If spotatui panics it writes `spotatui_panic.log` to the state directory (by
default `~/.local/state/spotatui/` on Linux,
`%USERPROFILE%\.local\state\spotatui\` on Windows) with the panic message, a
backtrace, and up to the last 200 log lines from the last 64 KiB, and prints
that path. That single file is usually enough for a bug report.

On Windows, starting the console executable `spotatui.exe` by double-clicking or
from a shortcut closes the window immediately when a panic occurs. To keep the
console open to read the crash message and log path, set
`SPOTATUI_PAUSE_ON_PANIC` to print `Press Enter to close...` and wait for input
(any set value enables it). This only helps console `spotatui.exe` (not GUI
builds or the desktop app) and has no effect on Linux or macOS:

```powershell
$env:SPOTATUI_PAUSE_ON_PANIC = '1'; spotatui
```
