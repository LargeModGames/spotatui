### Alternative sources (Local / Subsonic / Radio / YouTube / Qobuz / YouTube Music)

- Repeat/shuffle for decoded sources live in the pure module
  `src/infra/queue/mod.rs` (`advance_decision`, `resume_index_after_queue`, …);
  state is player-global on `App` (`decoded_repeat`, `decoded_shuffle`).
  Repeat-one affects auto-advance only, never a manual skip. Note
  `resume_index_after_queue` returning `None` means "context exhausted, tear
  down" - the *opposite* of `advance_index`'s `None` ("clamp, no-op").
- A playing list can grow (`extend_queue`). Under shuffle, rows of the list mix
  with the tracks that still wait, and the tracks of a radio stay at the end.
