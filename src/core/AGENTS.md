# src/core

### Requirements

`core/requirement.rs` says what a row or key needs (`Requirement::{None,
SpotifySession, Capability(_), Source(_), BrowseSource(_), AnyOf(_)}`) and `App::availability(req)`
answers for the active source and the two sign-ins (Spotify, YouTube Music).
Three tables carry it: the sidebar (`library_row_requirements()` in
`core/app/library.rs`), the help menu (`help_entries()` in `tui/keymap.rs`) and the
settings rows (`setting_requirement(id)` in `core/app/settings_schema.rs`). The
rule on every surface: a row with a rebindable key stays visible with the
`localized_hint()` as a suffix, a row with a fixed key or a sidebar row is
hidden. Gate a key on the same predicate the row uses, so the two cannot disagree.
`BrowseSource(Spotify)` allows local changes to cached Spotify rows without a
login; `Source(Spotify)` also requires a Spotify session.
Under YouTube Music, a `Capability` needs the sign-in, except `Search` and
`Catalog`.

### Config & on-disk files

Nine files, nine owners - a value that changes as the app runs goes in state,
never config:

| File | Owner | Contents |
|------|-------|----------|
| `config.yml` (config dir) | `core/user_config.rs` | hand-editable settings, keys, theme |
| `client.yml` (config dir) | `core/migrations.rs` (read only) | written by older releases; boot copies its streaming settings and saved device into `config.yml` and `state.yml` |
| `state.yml` (state dir) | `core/state.rs` | machine-written runtime values |
| `last_session.yml` (state dir) | `core/persisted_playback.rs` | non-Spotify playback, the native queue and the resume point of its playing Spotify song |
| `playlist_sync.yml` (state dir) | `core/playlist_sync/store.rs` | playlist links + match cache |
| `qobuz_credentials.yml` (config dir) | `infra/qobuz/auth.rs` | the Qobuz login token (feature `qobuz`) |
| `ytmusic_credentials.yml` (config dir) | `infra/ytmusic/credentials.rs` | the YouTube Music session: the cookies of the sign-in and the chosen channel (feature `youtube-music`). The service rewrites it when the server renews a cookie, under `ytmusic_credentials.lock`. `<state dir>/ytmusic-sign-in/` holds the lock of the sign-in and, until it ends, its browser profile; a snap browser has the profile in `~/snap/<browser>/common/ytmusic-sign-in` |
| `soloist_credentials.yml` (config dir) | `infra/soloist/auth.rs` | the Soloist API key (feature `soloist`), written by the Soloist API Key settings row; `SPOTATUI_SOLOIST_API_KEY` wins over it. Soloist owns its own `<state dir>/soloist/` and `<cache dir>/soloist/`; `infra/soloist/` writes only its playback keys (quality, normalization) in `settings/Users/*/prefs` and two `.spotatui-*` dot-files there. `infra/soloist/download.rs` owns `<state dir>/soloist-bin/`, one folder per build it downloaded from Spotify |
| `visualizer.yml` (config dir) | `core/visualizer_look.rs` (read only) | the GUI player-bar visualizer's look; `runtime/gui.rs` reads it at launch and again on each edit (feature `gui`, only where `gui::visualizer::AVAILABLE`) |

- All paths resolve through `core/paths.rs`, never `dirs::` directly.
- `state.yml` saves are read-modify-write **sparse patches** so a second running
  instance is never clobbered; never write a whole snapshot.
- Sensitive writes go through `core::auth::write_private_file_atomic`;
  `config.yml` can carry plaintext secrets, so never log the serialized config.
- `UserConfig::save_config()` regenerates only `behavior`/`theme`/`keybindings`;
  `plugin_commands`, `format`, and `tables` are passed through from disk.
- Adding a `behavior.*` setting = edits in `core/user_config.rs`
  (`BehaviorConfigString`, `BehaviorConfig`, `UserConfig::new`,
  `load_behaviorconfig`, `save_config`) **plus** matching arms in
  `core/app/settings_schema.rs` and `settings_apply.rs`, coupled only by the raw
  `"behavior.<name>"` string id - a typo silently drops the write. A row that
  only works with Spotify also needs a `setting_requirement` arm.
