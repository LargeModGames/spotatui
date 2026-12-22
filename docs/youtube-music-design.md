# YouTube Music: design

This document holds the research results, the decisions with their reasons, the measured values and the known limits. The user guide is [youtube-music.md](youtube-music.md).

## Goal

YouTube Music is a provider with the same depth as Spotify: account library with two-way changes, discovery, radio, lyrics and native playback. It works with no Spotify account, with no external downloader and with no setup by the user.

## Limits that are fixed

The code does not do these things, also when they would give more features:

- PO-token or BotGuard work, signature or `n` parameter solving, DRM, captcha solving.
- Rotation of the IP address or of the visitor id to get around a limit.
- A read of the cookies of the normal browser of the user.
- A client id, API key or secret of Google in the source.

Some features are out of reach because of these limits. See "Known limits".

## Research results

Checked on 2026-12-21 against live answers, current sources and open issues.

| Question | Result |
|---|---|
| Official API | The YouTube Data API has 10,000 units a day for all users of a client, and 50 units for each write. It has no home feed, radio, history, albums, lyrics or audio. It cannot carry this feature. |
| OAuth device code | Only the TV client accepts a bearer token. That needs the client id of Google's own TV app, which the policy forbids, and it gives no music home, history or album library. Rejected. |
| Web session | The web client of music.youtube.com with the cookies of a sign-in gives the full account. All mature clients use it. Chosen. |
| Audio | Two official clients return plain addresses without a login: `IOS_PRODUCER` (AAC 128 kbps) and `VISIONOS` (AAC and Opus). Verified for 20 of 20 songs. The median time to the first bytes was 73 ms, where `yt-dlp` needed 4 s. |
| Existing crates | `ytmapi-rs` has no home feed, timed lyrics or streams, and does not keep rotated cookies. The others are a single release, archived, copyleft or not on crates.io. Chosen: a new crate. |
| Terms | YouTube forbids access by other clients. No suspension of an account for a music client was found, but it is possible. The app tells the user before the sign-in. |

## Decisions

1. **YouTube Music is a new source, and the YouTube source stays.** `Source::YouTubeMusic` is the native client with the account, the library and the fast stream. `Source::YouTube` keeps `yt-dlp`, needs no account and stays the free alternative. Its URIs, playlists, settings and saved sessions do not change, so no migration is necessary. All items of the new source use the scheme `ytmusic:` (`ytmusic:track:`, `ytmusic:playlist:`, `ytmusic:album:`, `ytmusic:artist:`, `ytmusic:show:`, `ytmusic:episode:` and `ytmusic:page:` for a page of the catalog). The cargo feature is `youtube-music`; `youtube` does not depend on it.
2. **A separate crate, `ytmusic`, in its own repository.** It knows nothing about spotatui. The lockfiles use the published crate. To test a checkout next to this one, run `cargo run --locked --features all-sources --config 'paths=["../ytmusic"]'` in the spotatui root. It uses reqwest 0.12, because the TLS verifier of reqwest 0.13 needs extra Java setup on Android.
3. **Audio calls never carry the account.** A dead login does not stop playback. The only known account restrictions happened with cookies on player calls, so the account gets only one kind of them: the report that adds a listen to its history, one time for each song that counts as played. `behavior.ytmusic_history: false` turns the report off.
4. **The same screens for both providers.** The library, home, artist, album and playlist screens read provider-neutral types. The state of each provider is a separate slot that changes with the active source. Events go to a provider by the URI in the event, or by the active source when the event has no id.
5. **Sign-in on the desktop** works as the Spotify login does: the browser opens, the user signs in, and the app continues. YouTube Music accepts no token of another app, so the sign-in uses an installed browser with a profile that the app owns. The window is a normal browser window, without a debug switch and without automation. The app sees in the history file of that profile that the sign-in is complete, closes the window, reads the YouTube cookies of the profile and removes it. To read them, it starts the browser one more time without a window and uses a control port of the browser on 127.0.0.1. The port is open for some seconds and has no password, so a program of another user account on the same computer can read the cookies in that time. Do not sign in on a computer that you share with people you do not trust. Firefox comes first: Chrome on Windows can bind a session to the browser, and a copy of a bound session ends after a few hours. The app does not turn that protection off.
6. **Sign-in on phones** uses the web view of the platform. The desktop app signs in as in decision 5.
7. **Credentials** are in one private file. A keyring is not possible: Windows limits an entry to 2560 bytes, headless Linux has no service, and the cookies change often.
8. **YouTube Music never starts an external program for playback.** Its audio comes from the crate as a stream: playback starts after the first packets, and the remaining part of the file arrives during playback. Only the YouTube source and its video view use `yt-dlp` and `ffmpeg`.
9. **AAC is the only format.** The bundled decoder has no Opus, and AAC is on both clients.
10. **One player session for Qobuz and YouTube Music.** Qobuz already played a track during its download. That session is now `progressive_playback`, and a small `Provider` holds what differs. Both sources get the same improvements: the next track is opened 30 seconds before the end, when the current file is complete, and follows with no gap when both have the same audio format, and a queued track plays during its download.
11. **One live and one parked library.** The library fields of the app hold the provider that is on screen. The other provider waits beside them. All screens, keys and plugins read the same fields, so no second set of screens is necessary.
12. **The id of an item is its full URI** (`ytmusic:track:<id>`) in every app type. No item can be taken for a Spotify item.
13. **Reads run as separate tasks, changes run in one ordered queue.** A slow page never delays a rating, and two changes of one playlist keep their order.
14. **A started list loads behind the first song.** The clicked song plays at once. The other rows arrive page by page, also under shuffle. A mix has no end, so only its first page is the list. With `behavior.streaming_autoplay` on and repeat off, the radio of the last song follows a music list. Podcast episodes never seed a song radio.

See the [Spotify parity review](youtube-music-review.md) for what the two sources share, how playlist loading works and how to verify the changes.

## Measured values

Windows 11, a wired connection, no sign-in, December 2026.

| Step | Time |
|---|---|
| Lookup of a song | 50 to 107 ms |
| First decoded sound of a song, in the crate | median 169 ms, worst 477 ms (8 songs) |
| First sound of an album from its URI, in the app | 452 ms (this includes the load of the album page) |
| First sound after "next", in the app | 186, 217 and 667 ms |
| The next song waits in the output | 460 ms after the point of 30 seconds before the end |
| Change to the next song | no gap |
| The first bytes with `yt-dlp`, for comparison | approximately 4 s |

## Known limits

- **No choice of the quality.** For each song the two clients offer two AAC files: 128 kbps (AAC-LC) and 48 kbps (HE-AAC). The bundled decoder cannot read HE-AAC, so one file is left.
- **A very short silence can stay at the end of a song.** The file does not name the padding of the encoder. The silent start is cut (at most 1600 frames), and the padding at the end is at most 23 ms.
- **No loudness normalization.** spotatui has no such setting for any source.
- **256 kbps for Premium accounts.** Only web clients with signature solving return these formats.
- **Uploaded files.** Their playback needs a signed-in player call, so spotatui does not load the lists of uploads.
- **Age-restricted videos.** They need a signed-in player call.
- **Approximately 300 song lookups an hour.** The server permits no more without an account, and audio calls never carry one. The crate sends up to 30 at once and then one each 13 seconds.
- **A mix cannot be linked for playlist sync.** Each account sees other songs in it.

