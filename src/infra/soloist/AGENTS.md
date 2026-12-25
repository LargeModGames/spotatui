### The Soloist engine (feature `soloist`)

Spotify Soloist plays the audio behind spotatui's own Connect device when
`behavior.playback_engine: soloist`. Soloist IS the device: it registers itself
under `streaming_device_name`, and spotatui starts no librespot Spirc device.

- In soloist mode `App.streaming_player` and `streaming_recovery_tx` stay `None`
  and `native_parked` is never set, so every librespot path stays off. The owner
  stays `PlaybackOwner::Spotify`; the engine adds narrow
  `App::soloist_is_target()` arms instead of a new owner.
- The librespot recovery supervisor runs under both engines. Under Soloist its
  sender waits in `App.librespot_standby`. A Playback Engine change in Settings
  dispatches `IoEvent::ApplyPlaybackEngine`: Soloist stops, then
  `App::apply_playback_engine` shuts librespot down before Soloist starts, or
  moves the sender back and asks for an idle librespot player. A rebuild that
  ends under Soloist is refused (`accept_rebuilt_native_backend`). The event
  carries the request's number: an older request that arrives late does
  nothing, and a stop that times out waits for the old supervisor to exit
  before the latest switch goes on.
- Each start has a generation (`begin_soloist_start`). Before its link is
  installed, a supervisor writes to the `App` only while its generation is
  current; after, it also needs its link to be the installed one. A
  superseded child still folds WebSocket events into its own link, so a
  device change cancels its queued pause or deactivation.
- When Spotify refuses librespot the audio key two times in a row, or three
  tracks in a row are unavailable, the player event handler calls
  `App::offer_soloist_setup`: once per run, a modal offers Soloist and opens
  Settings at the Playback Engine row.
- Call sites outside this folder and `core/app/soloist.rs` use only the
  ungated bool predicates
  `soloist_is_target()` and `soloist_engine_installed()`.
- Every write from the supervisor or the WebSocket reader goes through an `App`
  method that checks `Arc::ptr_eq` against the installed link first. A restart
  installs a new link, so a reader of a replaced child cannot write.
- Transports go over the loopback WebSocket. Context and URI-list starts go over
  connect-state with `device_id=<soloist id>`, because WS `play` takes no offset;
  they pay one round trip on the serial pump. WS transports skip the 429 hold
  only while Soloist is the target (`soloist_ws_transport`).
- State comes from WebSocket events, never from `command_result`, which only
  means "dispatched".
- The API key goes on Soloist's argv (no other input exists), so other local
  programs can read it. Never log the argv, the key, or the account name:
  `logline::redact` runs on every stdout line before it reaches the log.
- After each login the supervisor stores the user's quality and normalization off
  in the device's server settings (`infra/spotify/playback_settings.rs`), which
  replaces a choice from the mobile app. The playback keys in
  `settings/Users/*/prefs` are undocumented internal state and count only on
  accounts without those settings. The playbar badge shows what the log measured,
  never the setting.
- Never host, bundle or redistribute the Soloist binary. The Soloist Path
  row's button downloads the official build from Spotify's CDN
  (`download.rs`), and only when the user presses it.
