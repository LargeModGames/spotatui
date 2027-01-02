### YouTube Music (feature `youtube-music`)

- This is the account source on the `ytmusic` crate, with `ytmusic:` URIs. The
  `youtube` source is another one: it uses `yt-dlp`, needs no account, has
  `youtube:` URIs and stays. The reasons for the design are in
  `docs/research/youtube-music-design.md`.
- The id of each item, in every app type, is its full URI
  (`ytmusic:track:<id>`). A bare base62 id is Spotify.
- `service.rs` holds one client for the process. A read takes a `Request` and
  writes through `Request::library()`, which gives nothing after an account
  change: never write a library field through `app.lock()`, because the other
  provider can own the live fields (`core/app/provider.rs`).
- Changes to the account go through one ordered worker. A read runs as its own
  task.
- Edit a playlist with `edit_playlist`: the server refuses the first edits of a
  new playlist.
- A reader of page tokens uses `PageTokens`. `visit` fails on a cycle: use it
  when the list must be complete. Use `is_new` when a partial list is enough.
- `browser.rs` is the sign-in window of a desktop. A phone builds
  `no_browser.rs` in its place.
- Audio calls never carry the account, so a dead login does not stop playback.
  Only the report of a qualified listen is a signed-in player call.
- Never log or show a cookie, a session, a stream address or a raw answer.
- Do not add a way around an access control: no PO token, no signature or `n`
  solving, no DRM, no captcha work, no rotation of the visitor id or the IP
  address, no read of the user's normal browser profile, no Google client id.
- Tests use `testing.rs`: a mock server on the loopback address with an `App`.
  The invented answers are in `test_answers.rs`.
