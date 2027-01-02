### Alternative sources (Local / Subsonic / Radio / YouTube / Qobuz / YouTube Music)

- Qobuz (`src/infra/qobuz/`) plays each track through the web player's
  encrypted CMAF stream while it downloads: `stream/progressive.rs` is a
  `stream-download` source that yields the decrypted segments (and restarts at
  a seek), rebuilt as a `NamedTempFile` in the delivered format (FLAC or MP3)
  that the session keeps. The session itself is shared with YouTube Music: see
  `src/infra/progressive_playback/AGENTS.md`. Request signing
  (`sign.rs`) is pure; `stream/` does the network and file I/O. Both are unit
  tested. The three web-player constants are scraped at runtime (`auth.rs`),
  cached in `state.yml`, and overridable through `SPOTATUI_QOBUZ_*` env vars;
  they are never embedded. A call with a login uses the cached ones while the web
  player does not answer, so a start with no network keeps its session. Failures
  are status messages, never `handle_error`.
