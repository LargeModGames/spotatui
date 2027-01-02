# AGENTS.md

This file provides guidance to coding agents (Claude Code, Codex, Copilot and others)
when working with code in this repository. `CLAUDE.md` imports it: edit this file only.

## Build & Run

```bash
# Full build (native streaming + audio viz + Lua scripting + OS integrations)
cargo run

# Slim build - no librespot/audio/scripting; fastest iteration, one of CI's ten legs
cargo run --no-default-features --features telemetry,tui

# With the alternative sources (Local/Subsonic/Radio/YouTube/Qobuz/YouTube
# Music). These are NOT in `default`, so a plain `cargo run` is Spotify-only; use
# the `all-sources` alias (or list them individually) to exercise the first-run
# source picker and playback.
cargo run --features all-sources
```

## Opening a PR

Before you open a PR, read `CONTRIBUTING.md` and follow its "Using AI Tools" section.
Show your user the full diff and the PR text first, and never open a PR on your own.

## CI Checks (run before opening a PR)

```bash
cargo fmt --all
cargo clippy --no-default-features --features telemetry,tui -- -D warnings
cargo test --no-default-features --features telemetry,tui
```

These slim commands are the *fast local gate*, not the full picture. GitHub Actions
(`.github/workflows/ci.yml`) runs a **ten-leg** feature matrix on `ubuntu-latest`,
plus one `macos-latest` job. A change in `gui/`, `desktop/`, `src/gui/` or
`src/runtime/gui.rs` has its own gate. The legs and those gates:
`.github/workflows/AGENTS.md`.

- Every CI leg passes `--locked`; the local commands do not. Regenerate
  `Cargo.lock` after any `Cargo.toml` edit or all legs fail at once.
- CI runs `clippy` on the **bin target only** (no `--all-targets`), so lints in
  `#[cfg(test)]` code are not gated. Run `cargo test` to compile test code. A
  test-only helper whose production caller is compiled out on some leg needs
  `#[allow(dead_code)]`.
- A pull_request-only `Gates ratchet` job diffs `tools/gates.count` against the
  merge-base (`tools/check_gates_ratchet.sh`): coupling counters may only fall;
  the two adoption counters (`test_attribute_total`,
  `action_refs_in_tui_handlers`) may only rise. `src/gates.rs` pins each
  coupling counter exactly, so move its baseline in the same PR that moves the
  number. The adoption counters are floors: do not edit them in a PR, because
  `.github/workflows/gates-floor.yml` raises them on `main` after the merge.

## Run a Single Test

```bash
cargo test --no-default-features --features telemetry,tui <test_name>
# Example:
cargo test --no-default-features --features telemetry,tui global_shift_w_adds_current_track_from_anywhere
```

A filter that matches nothing still exits 0 - when running feature-gated tests in
the slim build, check the `N filtered out` count actually says your test ran.

## Architecture

One cargo package: a `[lib]` (`src/lib.rs`, private modules, public API =
`run_cli`, plus `run_gui`, `run_gui_hosted` and `GuiHost` under `gui`, and the
YouTube Music sign-in for the phone apps) plus two `[[bin]]` shims in `src/bin/` -
`spotatui` (console) and `spotatui-gui`, the browser frontend behind the
off-by-default `gui` feature, which also owns the crate-root `windows_subsystem`
attribute. Outside that package, `desktop/` is the
Tauri desktop app: a standalone crate (not a workspace member, `publish = false`,
its own `Cargo.lock`) that depends on the root crate by path with `gui` and shows
the same loopback page in a native window through `run_gui_hosted`. Tauri never
enters the root package, its lock, crates.io or Nix. Six top-level units under `src/`:

| Unit | Role |
|------|------|
| `core/` | Centralized state (`App`), the frontend-neutral tick scheduler (`driver/`), the shared action vocabulary (`action/`), config/state persistence, and the rspotify-free domain types (`plugin_api`, `pagination`, `source`) |
| `infra/` | Spotify: Web API shapes (`network/`) answered from Spotify's internal API (`spotify/`, feature `spotify-session`), native librespot streaming (`player/`), alternative sources (`local/`, `subsonic/`, `qobuz/`, `radio/`, `youtube/`, `ytmusic/`, `queue/`, and `progressive_playback/`, the player session of Qobuz and YouTube Music), audio viz (`audio/`), Lua scripting (`scripting/`), AI DJ + MCP (`dj/`, `mcp/`), OS integrations (Discord RPC, MPRIS, macOS/Windows media) |
| `tui/` | Terminal UI: the event/render loop (`runner.rs`), key plumbing (`event/`), per-block input handlers (`handlers/`), immutable draw fns (`ui/`) |
| `gui/` | Browser frontend (feature `gui`): the loopback page server with its Host/Origin/launch-code checks and a token-checked `/cover` with the playing item's art (`server.rs`), the JSON push protocol over the display revisions (`protocol.rs`), the socket bridge to the tick loop (`bridge.rs`), and the first-launch questions over the socket (`onboarding.rs`, a blocking `Onboarding` that waits for the page); `build.rs` embeds `gui/dist`. The `desktop/` shell shows the same page, served unchanged, through `run_gui_hosted` |
| `cli/` | clap subcommands: playback control, playlist sync, the YouTube Music sign-in, listening history, self-update, MCP relay, plugin management |
| `runtime/` | `mod.rs::run_cli` (entry point + CLI dispatch), `bootstrap.rs::boot` (frontend-neutral config/auth/`App` construction, `run_cli` and `run_gui` its callers, plus the boot login rule `spotify_auth_mode`: the device login only when the first-run picker chose Spotify or on `--reconfigure-auth`, a subcommand needs a cached login with a live session unless it is `sync` or YouTube Music answers it, a UI launch tolerates no session), `cli.rs` (clap assembly + self-update), `pump.rs::start_tokio` (the IoEvent pump), `streaming/` (native-streaming startup every frontend shares: the pure saved-device decision in `mod.rs`, the librespot bring-up in `launch.rs`, gated on `streaming`), `startup.rs` (the UI-launch half, gated on `tui` or `gui`), `gui.rs::run_gui` (the browser frontend: the loopback server first, boot with the first-launch questions answered in the page, then a tick loop with no terminal; `run_gui_hosted` is the same run with a desktop shell's window, a `GuiHost`, in place of the system browser), `instance.rs` (the single-instance lock a UI launch takes before boot; `restart_after_update` releases it before the re-exec) |

### Data flow

```text
crossterm thread (tui/event/) → runner.rs loop (draws the frame, then reads one event)
  → runner::dispatch_key   - exit prompt, ActiveBlock::Input, the configurable back key
  → handlers::handle_app   - plugin popup modal → help filter → global keybindings
  → handle_block_events    - dispatches to the per-screen handler
  → app.dispatch(IoEvent)  - hands async work to the pump in runtime/pump.rs
       → source routers by URI scheme, then infra/network/ (Spotify)
       → mutates App state; tui/ui/ re-renders from App on the next frame
```

`tui/event/` is only the crossterm→`Key` plumbing; the event loop itself is
`tui/runner.rs::start_ui`. Everything on a timer lives in `core/driver/`
(`Driver::tick`): the playback tick + debounced flushes,
Discord/MPRIS presence sync, the window title, lyrics + cover-art scheduling,
native-queue and decoded-source auto-advance, and `last_session.yml`
persistence. The runner draws frames, reads events, and calls `driver.tick`
with a `TickEnv` carrying the frontend-geometry inputs (visualizer bar count,
cover-art pixel support). A frontend that stops ticking is loud, not silent:
`App::playback_position_ms()` reads stale after 2s and the playbar says so.
Mouse input enters via `handlers::mouse_handler`.

### The IoEvent pump: account provider, source routing, three lanes, an auth gate

`runtime/pump.rs::start_tokio` drains IoEvents serially. The structural gates, all
worth knowing before adding an event:

The gates and the rule for a new IoEvent: `src/infra/network/AGENTS.md`.

### Navigation / routing

`App` holds a private navigation stack of `Route` values (`id: RouteId`,
`active_block: ActiveBlock`, `hovered_block: ActiveBlock` - there is no
`HoveredBlock` *type*). Invariants an agent cannot guess:

- `push_navigation_stack(RouteId::X, ActiveBlock::X)` is a **no-op when the top
  route already has that `RouteId`** - follow it with `set_current_route_state`
  when focus must move anyway.
- `pop_navigation_stack()` refuses to empty the stack.
- The stack is private: go through `get_current_route` / `set_current_route_state`.

### The `core/app/` module folder

- **Import from `crate::core::app`, never the submodule path.** `mod.rs` re-exports
  every module that declares public items, so `use crate::core::app::{App, RouteId,
  ActiveBlock}` works no matter which file an item lives in.
- **A field with no writer outside `core/app/` is private.** `pub_fields_on_app`
  counts the `pub` ones and may only fall. An outside reader gets an intent-named
  getter (`status_message()`, `api_error()`); a handler mutates shared state only
  through an `App` method or `app.apply(Action::…)`, never through a field write.
- `dispatch` pins the global loading spinner, except for a Spotify-lane event;
  other long work with its own progress surface uses `dispatch_without_spinner`.

More rules for this folder: `src/core/app/AGENTS.md`.

### Playback ownership

Multiple players share one UI, and the predicate order is the #1 source of
regressions. Check in this order: `apple_music_owns_playback()`, then
`queue_owns_playback()` / `queue_now_is_spotify()`, then `active_decoded_source()`, then
`is_native_streaming_active_for_playback()`. `App::playback_owner()` folds them
into one `PlaybackOwner`, and the transport chains (play/pause,
next, previous, shuffle, repeat, volume) end on `dispatch_spotify_fallback`,
which answers "Nothing is playing" instead of a Spotify dispatch when no
session exists.

Details: `src/core/app/AGENTS.md`.

## Key Conventions

### Dispatching network calls

Call `app.dispatch(IoEvent::…)` from a handler - never call async Spotify code
directly from handlers or UI code. Draw functions take `&App` and must not mutate.

Inside the network layer, call Spotify only through
`self.spotify_api_request_json(...)` / `self.spotify_get_typed::<T>(...)` from
`src/infra/network/requests.rs` (the rate-limit window, the deadline, payload
normalization). The funnel takes Web API paths, and `infra/spotify/router.rs`
answers each one from Spotify's internal API over the librespot session; a
path it has no `Route` arm for is a 501, so a new Spotify call starts there.
rspotify supplies id types and models only. There is no client id and no
token: the login is librespot's, cached in the streaming cache, and the
session refuses an account that is not Premium. Never send the internal
login's token to `api.spotify.com`.

### The shared Action vocabulary

`src/core/action/` holds `Action` (one enum of frontend-neutral state
changes), `App::apply` (the single write path, in `core/action/apply.rs`),
and `ActionOutcome`. Producers that are not the network layer's own result
handling mutate `App` via `app.apply(Action::…)`: the Lua scripting engine
drains its queued actions into it, the mutating DJ/MCP tools call it
directly, and TUI handlers adopt it as the conversion sub-PRs land
(`action_refs_in_tui_handlers` may only rise). Rules:

- No rspotify type and no raw `IoEvent` payload in `Action` - payloads are
  strings, scalars, and `core::plugin_api` snapshot types. Address by
  identity (URIs, ids, names), never by list ordinal.

The other rules: `src/core/action/AGENTS.md`.

### Paginated results

Page caches are `ScrollableResultPages<Paged<T>>` (`core/pagination.rs`). The
insert, prefetch and table-identity rules: `src/infra/network/AGENTS.md`.

Every background write into `App` re-checks its generation/epoch
(`dj.generation`, `native_shuffle_generation`, `liked_state_epoch`, …) so stale
tasks cannot write into a reloaded view.

### Status messages

In sync handlers/UI use `app.set_status_message(msg, ttl_secs)`, or
`app.set_error_status_message(...)` for errors - errors block normal messages
until they expire, so use the right one. TTLs are seconds, scaled by the user's
`status_message_ttl_percent`. In the async network layer use
`self.show_status_message(msg, ttl_secs).await`, which takes the `App` lock and
calls `set_status_message`. The message fields are private: `status_message()`
and `status_message_is_error()` read them.


### Errors

`App::handle_error(e)` records the message in `api_error`, stamps a 60s
lifetime on it, and pushes `RouteId::Error`. That route is a *presentation
hint*: the terminal frontend draws it full-screen, another frontend may render
`api_error` as a toast and ignore the frame entirely. Four rules:

- Dismiss with `app.clear_api_error()`, never by clearing the string or popping
  the route by hand. It drops the message, its lifetime, and every frame still
  showing it together - a cleared string under a surviving frame renders as an
  error page with nothing on it. `pop_navigation_stack` already calls it when
  the frame it pops is `Error`.
- A non-empty `api_error` is the CLI's only failure signal for every subcommand
  that reaches the bottom of `handle_matches` (`src/cli/handle.rs`; the two
  `share-*` flags return early and bypass it). Moving a call site off
  `handle_error` turns a failing CLI command into exit 0 unless that site is
  provably unreachable from the CLI.

The other two rules: `src/core/app/AGENTS.md`.

### Dialog state cleanup

Close dialogs with the single call `app.clear_dialog_state()` (clears `dialog`,
`confirm`, `pending_keybinding_persist`, and playlist-picker state). Do not
hand-clear the fields. Popping the nav stack is a separate step.

### Feature flags

- `default` = `telemetry, tui, streaming, audio-viz-cpal, macos-media,
  windows-media, mpris, discord-rpc, self-update, scripting`. Notably **not**
  in default: `cover-art` (so a plain `cargo run` has no album art, though
  every shipped binary enables it), the six sources, and the DJ features.
- `spotify-session` gates the Spotify login and the internal-API client
  (`infra/spotify/`); `streaming` pulls it in. A build without it has no
  Spotify at all: the slim, headless, mcp-only and ai-dj-only legs.
- `tui` gates `mod tui` and owns the terminal-only crates (ratatui, crossterm,
  tui-bar-graph, colorgrad - the last also pulled by `art-decode` for the
  adaptive-theme HSV math). `gui` gates `mod gui` (the browser frontend's
  loopback page server, with `httparse`), `run_gui` and the `spotatui-gui` bin shim.
- Cover art is two features: `art-decode` is the frontend-agnostic decode half
  (`dep:image`, fills `core::art::CoverArtStore`, feeds the adaptive theme;
  never enabled by hand); `cover-art` layers the ratatui-image terminal
  rendering on top and keeps its pre-split meaning for users and CI.
- `audio-viz` (PipeWire, Linux-only) and `audio-viz-cpal` are **visualizer
  capture** backends, not playback. With both on Linux (the release rows),
  `infra/audio/fallback_capture.rs` opens PipeWire and falls back to a cpal
  monitor or loopback device exposed through ALSA (never the default input,
  which can be a microphone) when no PipeWire server answers. The librespot *playback* backend is chosen by
  `[target.'cfg(...)']` dependency blocks in Cargo.toml, not by the `*-backend`
  features: linux-gnu→alsa, linux-musl→rodio, Windows→rodio, macOS→portaudio -
  the non-default picks avoid librespot's `pipe` sink writing raw audio to stdout
  and destroying the TUI.
- `audio-decode` (rodio) is the shared engine pulled in by the sources;
  `all-sources` = `local-files, subsonic, internet-radio, youtube, youtube-music, qobuz, soloist`.
- `dj-core` is a shared implementation feature pulled in by `mcp-server` and
  `ai-dj`; none of the three are in `default`, and neither front door may assume
  the other (or `streaming`) is present.
- `apple-music` is macOS-only and off by default (the macOS CI job and cd.yml's
  macOS rows enable it). Its code sits behind
  `all(feature = "apple-music", target_os = "macos")`; the `Source` variant and
  the `App` state compile everywhere so callers need no `#[cfg]`.
- `soloist` (pulls `streaming`) is the opt-in Spotify Soloist engine behind
  spotatui's own device: `behavior.playback_engine: soloist` starts the binary
  the user downloaded instead of a librespot Spirc device. Not in `default`;
  `all-sources`, the release rows in cd.yml and the macOS job carry it.
- `milkdrop` (pulls `tui` and `audio-viz-cpal`) is the off-by-default MilkDrop view on the
  visualizer screen, through the tidewarp engine on wgpu. It draws pixels only
  together with `cover-art`, whose terminal probe it reads.
- `scripting` (mlua Lua plugins) is default-on and gates `src/infra/scripting/` +
  `src/cli/plugin.rs`; the slim gate never compiles it, so verify scripting
  changes with a default `cargo test`.

### Domain-specific conventions

Before you change one of these areas, read its file. Claude Code loads it when it
reads a file in that directory. Other agents must open it.

| Area | Read first |
|------|------------|
| A new TUI screen or sidebar row, a new keybinding | `src/tui/AGENTS.md` |
| DJ lanes, guards, avoid-library filter | `src/infra/dj/AGENTS.md` |
| MCP server | `src/infra/mcp/AGENTS.md` |
| Lua plugins | `src/infra/scripting/AGENTS.md` |
| CLI subcommands | `src/cli/AGENTS.md` |
| CI workflows and legs, the `gui/` and `desktop/` gates | `.github/workflows/AGENTS.md` |
| `core/app/` layout, `App.view`, playback ownership, error reporting | `src/core/app/AGENTS.md` |
| Config and state files, a new `behavior.*` setting, `Requirement` | `src/core/AGENTS.md` |
| A new `Action` variant | `src/core/action/AGENTS.md` |
| A new `IoEvent`, page caches, the listening party | `src/infra/network/AGENTS.md` |
| Native streaming (librespot), the librespot fork | `src/infra/player/AGENTS.md` |
| Apple Music remote (macOS) | `src/infra/apple_music/AGENTS.md` |
| `LocalPlayer`, the decoded sources, output-device loss | `src/infra/audio/AGENTS.md` |
| Decoded repeat/shuffle | `src/infra/queue/AGENTS.md` |
| Radio tune-in | `src/infra/radio/AGENTS.md` |
| Qobuz streaming | `src/infra/qobuz/AGENTS.md` |
| The YouTube Music account, catalog and sign-in | `src/infra/ytmusic/AGENTS.md` |
| The player session of Qobuz and YouTube Music | `src/infra/progressive_playback/AGENTS.md` |
| The Soloist engine | `src/infra/soloist/AGENTS.md` |

### Alternative sources (Local / Subsonic / Radio / YouTube / Qobuz / YouTube Music)

All six decode through **one** shared rodio sink, `LocalPlayer`
(`src/infra/audio/player.rs`). `App.active_source` (`core/source.rs`) is
**browse scope only** - it never changes playback routing, so switching sources
must not interrupt playback. It also picks the account library on screen: YouTube
Music has its own, every other source shows the one of Spotify.

YouTube support depends on keeping `yt-dlp` up to date. Audio downloads retry
once through the embedded player clients (`web_embedded,tv_embedded`) for
recognized extraction or download errors, such as a YouTube video with no
available formats or a media HTTP 403, and when yt-dlp exits successfully
without writing audio. If both attempts fail, spotatui reports the first
error, including the external downloader's diagnostic when available.
Video downloads still retry once after any error within the shared deadline,
unless cancelled.

Details: `src/infra/audio/AGENTS.md` (`LocalPlayer`, output-device loss),
`src/infra/queue/AGENTS.md`, `src/infra/radio/AGENTS.md`, `src/infra/qobuz/AGENTS.md`,
`src/infra/ytmusic/AGENTS.md`, `src/infra/progressive_playback/AGENTS.md`.

### Testing conventions

- Tests are colocated (`#[cfg(test)] mod tests`) - there is no `tests/` dir. The
  dev-dependencies are `tempfile` and `ts-rs`: HTTP tests bind a real `127.0.0.1:0`
  listener into an injected base-URL field; UI tests use ratatui's `TestBackend`.
- `gui/src/bindings/` is generated. `Action`, every type it reaches and the GUI
  protocol types derive `ts_rs::TS` under `cfg_attr(all(test, feature = "gui"), ...)`;
  a `gui` test run rewrites the directory. Commit the result: the `gui` test leg
  fails on any difference. A GUI protocol type never reuses the name of another
  exported type, and a type's doc comment lands in its binding.
- `App::new` is `#[cfg(test)]`-only (production uses `App::new_with_state`).
  `App::default()` has no IoEvent channel and `dispatch` silently drops events -
  tests asserting on IoEvents use the house pattern
  `fn app_with_x() -> (App, Receiver<IoEvent>)` and keep the receiver alive.
- `IoEvent` derives nothing (not even `Debug`): assert with
  `assert!(matches!(rx.try_recv(), Ok(IoEvent::X(..))))`.
- Never `std::env::set_var` in a test (one process, shared threads); split the
  env read into a `*_with(value, …)` function and test that.
- Prefer extracting the decision into a pure function or plain-data enum taking
  scalars instead of `&App`/`Network` - the house style for testing without a
  Spotify client, audio device, network, or real clock.
- Gate whole test modules with `#[cfg(all(test, feature = "…"))]` where needed.
- Test names are behavior sentences without a `test_` prefix
  (`enter_on_stats_entry_opens_stats_screen`).
- Shared fixtures: `crate::core::test_helpers` crate-wide;
  `crate::core::app::test_support` inside `core/app/`.
