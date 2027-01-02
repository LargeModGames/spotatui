## CI Checks (run before opening a PR)

GitHub Actions (`.github/workflows/ci.yml`) runs `check`, `test`, and `clippy` on
`ubuntu-latest` across a **ten-leg** feature matrix, plus one `macos-latest` job:

| Leg | Features |
|-----|----------|
| `default` | a plain `cargo test`: streaming + audio-viz-cpal + scripting + self-update + OS integrations |
| `all-sources` | the **Linux** release feature set from `cd.yml` (adds cover-art, mcp-server, ai-dj, audio-viz with the audio-viz-cpal fallback, all six sources, soloist) |
| `mcp-only` | `telemetry,tui,mcp-server` |
| `ai-dj-only` | `telemetry,tui,ai-dj` |
| `slim` | `telemetry,tui` |
| `headless` | `telemetry` - one of three legs without `tui`. `mod tui` is feature-gated, so this leg turns any `crate::tui` import from core/infra/cli into a compile error - what keeps a second frontend from silently re-coupling to the terminal one |
| `headless-streaming` | `telemetry,streaming` - `check` + `clippy` only, no `test` job. Proves native-streaming startup (`runtime/streaming/`) and the player-event wiring type-check and pass clippy with no terminal frontend in scope. Its entry points carry `allow(dead_code)` there, so the leg does not prove they are live |
| `gui` | `telemetry,gui,streaming,discord-rpc,self-update,scripting,mcp-server,mpris,local-files,subsonic,internet-radio,youtube,youtube-music,qobuz,audio-viz,audio-viz-cpal` - the third leg without `tui`: the Linux feature set a `spotatui-gui` build carries, the six sources and the player bar's visualizer included. `check`, `clippy` and `test` |
| `soloist` | the `gui` leg's list plus `tui,soloist`: the Soloist engine with both frontends (the GUI `owns_sound` arm, the TUI badge). `check`, `clippy` and `test` |
| `milkdrop` | `telemetry,tui,milkdrop,cover-art` - `check` + `clippy` only, no `test` job. The only leg that compiles the MilkDrop view (`tui/ui/milkdrop.rs`) and the tidewarp engine: no release row carries `milkdrop` |

- One further job, `macos`, runs `check` + `clippy` (no `test`) on
  `macos-latest` with cd.yml's macOS release feature set. It is the only leg
  that compiles the `#[cfg(target_os = "macos")]` arms, the portaudio playback
  backend, `macos-media`, and `audio-viz-cpal` - none of which the Linux legs
  can speak for. No `test`: the suite is platform-independent logic the Linux
  legs already run, and the device tests are `#[ignore]`d (CI runners have no
  audio output). Keep its feature list in sync with cd.yml's macOS rows.
- `.github/workflows/gui.yml` gates the `gui/` frontend on every PR: run
  `npm ci`, `npm run lint`, `npm run format:check`, `npm run typecheck`,
  `npm test` and `npm run build` in `gui/`; the cargo gate above does not cover it.
  `npm run shots` (Playwright, after a one-time `npx playwright install chromium firefox webkit`)
  renders the page against the fake bridge in `gui/e2e/` and writes one PNG per
  scene and browser to `gui/shots/`; CI uploads them as the `gui-shots` artifact.
- `.github/workflows/desktop.yml` is the only place that compiles the Tauri shell
  in `desktop/`: `ubuntu-24.04` on pull requests, plus `macos-latest` and
  `windows-latest` on `main` and manual runs. It lints the shell, lints the root
  crate with `--locked` under the shell's exact feature list on each OS, and runs
  the shell's tests on Linux. The local gate when `desktop/`, `src/runtime/gui.rs`
  or `src/gui/` changes:
  `cargo clippy --manifest-path desktop/Cargo.toml -- -D warnings` and
  `cargo test --manifest-path desktop/Cargo.toml`.
- **Two locks.** `desktop/` has its own committed `Cargo.lock`, separate from the
  root `Cargo.lock` the ten legs check. Desktop jobs run **without**
  `--locked`, so a root dependency change only makes the desktop lock stale: the
  job prints a `::warning::` and keeps going. Refresh it in the release commit
  (`how_to_release.md` step 1), together with the `desktop/Cargo.toml` version.
- `mcp-only` and `ai-dj-only` matter more than their size suggests: both enable
  `dj-core` **without** `streaming` (a combination nothing else covers), and each
  front door has to build without the other.
- Reproducing legs locally: `cargo test` reproduces `default`. For `all-sources`,
  copy the exact `--no-default-features --features …` string out of `ci.yml` -
  `cargo test --features all-sources` is **not** it (the alias only adds the six
  sources and `soloist` on top of default), and the leg includes `audio-viz`
  (PipeWire), so it only compiles on Linux.
- The `all-sources` leg must stay in sync with `cd.yml`'s Linux release row
  (macOS releases ship the same six sources but a different
  backend/OS-integration set).

## Desktop app

- `desktop.yml` checks the Tauri shell in `desktop/`. Pull requests run
  `ubuntu-24.04` only; `push: main` and `workflow_dispatch` add `macos-latest`
  and `windows-latest`, so a macOS or Windows break shows up after the merge.
  Linux rows add the WebKitGTK packages to ci.yml's apt list and set ci.yml's
  `RUSTFLAGS`; macOS installs `portaudio` and probes it statically.
- Its `FEATURES` env must match the `spotatui` dependency's features in
  `desktop/Cargo.toml`: the root clippy step lints `src/` under exactly that
  list, the only place the hosted GUI entry is linted on macOS and Windows.
- Desktop cargo commands run without `--locked`. A stale `desktop/Cargo.lock`
  gives a `::warning::`, never a failure; the release commit refreshes it.
- The cd.yml `desktop` job runs on tags only, after `release`, and uploads the
  installers to that draft release with `gh release upload --clobber`. It runs the prebuilt `@tauri-apps/cli` 2.12.2 from npm, builds
  `gui/dist` first (the shell's `build.rs` refuses a release build without
  it) and runs
  `npx @tauri-apps/cli@2.12.2 build --ci --bundles <list>` from `desktop/`.
- Only that build turns on `createUpdaterArtifacts` (through `--config`) and
  passes the `TAURI_SIGNING_PRIVATE_KEY` and `_PASSWORD` secrets, so
  `desktop.yml` and local builds need no key. It uploads the `.sig` of the
  `-setup.exe` and each `.AppImage`, and renames macOS's `<productName>.app.tar.gz`
  to `spotatui_<version>_<arch>.app.tar.gz` (both macOS rows build the same
  name) before uploading it with its `.sig`.
- The Windows row is split: `build --no-bundle`, `sed` sets the NSIS marker
  (without it the app does not update itself), SignPath signs the exe,
  `bundle --no-binary-patching` (the default patch breaks the signature),
  SignPath signs the installer, then `signer sign --app-version` makes the
  `.sig` over the final bytes. Setup: `how_to_release.md`.
- `desktop-manifest` (stable tags only, `needs: desktop`) builds `latest.json`
  from the release's `.sig` files and uploads it (`publish` deletes the `.sig`
  files later, since latest.json embeds them); the app's updater endpoint is
  `releases/latest/download/latest.json`. It fails without the
  `windows-x86_64` or `linux-x86_64` entry, and one failed desktop row skips it.
- On macOS it fails when the app binary links anything outside `/System` and
  `/usr/lib` (`otool -L`), so a Homebrew dylib can never ship. Linux rows print
  `ldd` for the rc review.
- Keep the installer names free of OS words (`linux`, `macos`, `windows`):
  self-update falls back to an OS+arch asset match, and the release job's `.deb`
  lookup matches `spotatui_*_<arch>.deb`.

## Mobile app

- `mobile-ios.yml` is the only place that compiles the Swift half of
  `mobile/app/modules/spotatui-core` and links the iOS app. It runs on
  `macos-latest` for pull requests that change `mobile/**` or the workflow
  file, and on `workflow_dispatch`. A change in `src/` alone does not run it.
- It builds `gui/dist`, then the core as a static library for
  `aarch64-apple-ios` with `--locked` against `mobile/core/Cargo.lock`, then
  the Xcode project from `expo prebuild`. The build is not signed; the
  artifact `spotatui-ios-unsigned` is an `.ipa` for a developer to sign.
- There is no Android job.

## Release page

- `release` creates a draft; `publish` (after `desktop` and `desktop-manifest`)
  writes `checksums.txt`, fails on a notes link with no matching asset, and
  makes a stable tag public. The publish jobs and the Discord post need
  `publish`. A `-` tag stays a draft for good: self-update in v0.45 and older
  installs a public prerelease without checking it.
- The notes link every file by name, the desktop ones from the
  `desktop/Cargo.toml` version, so a Tauri naming change shows up as a failed
  link check.
- Never remove the five TUI archive sidecars (`spotatui-<platform>.tar.gz.sha256`,
  `spotatui-windows-x86_64.zip.sha256`): self-update in v0.39.1 to v0.45 looks
  each one up by exact name and stops updating without it. From v0.46 the
  updater reads `checksums.txt` and pins the install to the checked tag.
