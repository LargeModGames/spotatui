### Alternative sources (Local / Subsonic / Radio / YouTube / Qobuz / YouTube Music)

- All six decode through **one** shared rodio sink, `LocalPlayer`
  (`src/infra/audio/player.rs`), where the decoded-source rodio types live. The
  only other file that names them is the Windows-only native-streaming sink,
  `src/infra/player/sink.rs` (see `src/infra/player/AGENTS.md`); nothing on the
  decoded-source path touches rodio outside `audio/player.rs`.
  Subsonic and YouTube download each track to a `NamedTempFile` first (YouTube by
  shelling out to `yt-dlp`); Radio streams through a non-seekable ring buffer;
  Qobuz and YouTube Music play a track while it downloads (`progressive.rs`).
- A second stream can wait in the sink behind the playing one
  (`LocalPlayer::queue_next`), so the two play with no gap. Its `QueuedTrack`
  says when it plays, and a drop of a waiting one takes it back. A stream of
  another format is refused: rodio plays its first block in the old format.
- A track change cancels the streams in the sink before it clears them: the
  clear waits for the audio thread, and a stalled stream holds that thread.
  The next track gets a new rodio `Player`, because a seek or a clear that the
  old track did not answer stays in its `Player`.
- Set the `advancing` flag synchronously before dispatching a track change: the
  sink is empty for the whole decode/download, and the tick would otherwise
  re-fire auto-advance and skip several tracks.
- Per-source playback state is one `Option` field on `App`
  (`local_playback`, …), published only on success; position/pause are read live
  from the player at render time. The progressive session (Qobuz, YouTube Music)
  is the exception: see `src/infra/progressive_playback/AGENTS.md`.
- `App.active_source` (`core/source.rs`) is **browse scope only** - it never
  changes playback routing, so switching sources must not interrupt playback.
- OS integrations (MPRIS, SMTC, macOS Now Playing, Discord RPC, window title) all
  read one `PlaybackSnapshot` from `infra/media_metadata.rs`, which checks
  decoded sources first so the paused Spotify track is not published.
- YouTube is unofficial-fragile by design: when it breaks, the fix is a newer
  `yt-dlp`, not a spotatui release. One in-repo mitigation: a failed download
  retries once through the embedded player clients (`web_embedded,tv_embedded`),
  which PO-token enforcement leaves tokenless for embeddable videos - most
  label uploads. A non-embeddable gated video still fails.
- All three platforms play decoded sources. macOS was gated off in
  `LocalPlayer` until rodio 0.22 / cpal 0.17 were measured on CoreAudio; the
  SIGSEGVs behind that gate (#9/#20) were librespot's own rodio-backend, which
  is why librespot still uses portaudio-backend there and this player does not.
- Losing the output device has **two** shapes and only one is an error. cpal
  reports the device being *removed* (`DeviceNotAvailable`); it cannot report the
  common case - the OS moving its **default output** elsewhere (headphones out,
  AirPods in the case), which leaves the stream bound to a device nobody hears.
  So `LocalPlayer` both raises a `lost` flag from its own cpal error callback
  *and* remembers the device name it opened, comparing it against the current
  default in `device_lost()`. It then *refuses* `play_file`/`play_prepared`/
  `stop`/`seek`: those wait on rodio's audio callback with no timeout, and they
  run on the serial pump, so blocking one wedges the whole app rather than just
  falling silent. Every such wait also goes through `bounded()`, which re-asks
  the device every 3s rather than timing out blind - a dead device and a source
  stalled on the network are indistinguishable from the caller's side, and
  Qobuz's stream stall alone is 60s.
  The driver's tick polls `device_lost()` (one device read a second), calls
  `LocalPlayer::recover_device()` to rebuild on the new default device (a
  spaced, bounded retry - a Bluetooth output takes seconds to come back), and
  restages the track: it sets the session's `resume_at` (the seek, and paused
  only when `device_removed()` says cpal saw a *removal* or the session was
  already paused - a default that merely moved means the user plugged
  something in and keeps playing) and dispatches `ReplayCurrentTrack`. The
  path that stages the track applies `resume_at` itself
  (`infra::queue::restage`, or `commit_fetch` of the progressive session), so no
  `Seek` or `PausePlayback` is ever queued blind behind work that ends in
  `play()`. That recovery must stay *before*
  every advance block: a dead sink never drains, so `is_finished()` is false
  and would otherwise read as a still-playing track. The queue slot has no
  replay event: a removal clears `queue_slot_desired_playing`, which the
  paths that stage the next item and the suspended context's resume read,
  and a device given up on hands the slot to `FinishNativeQueue` (the same
  teardown a drained queue runs) rather than dropping `queue_now`. Every
  `LocalPlayer` wait runs off the `App` lock (`stop_detached`,
  `stop_detached_holding`, `spawn_blocking`): the runner takes that lock on
  every frame.
