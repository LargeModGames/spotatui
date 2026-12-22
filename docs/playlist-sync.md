# Playlist Sync

Playlist sync keeps one playlist copied onto other sources. You pick a **master**
playlist and one or more **mirrors**, and every run adds the tracks that
a mirror does not have yet and removes the ones that left the master.

Spotify, Qobuz, Subsonic, YouTube and YouTube Music can each be a master or a
mirror. Local Files, Internet Radio and Apple Music cannot be linked: a local
playlist is a directory on disk, radio has stations rather than playlists, and
spotatui does not edit Apple Music playlists.

## Copy a Spotify playlist to YouTube Music

The same steps work for every other pair of sources.

1. [Log in to Spotify](installation.md#connecting-to-spotify), and
   [sign in to YouTube Music](youtube-music.md#sign-in).
2. In the terminal app, press `d` and make Spotify the source.
3. Highlight the playlist in the sidebar and press `M`.
4. Pick **YouTube Music** and press Enter.

spotatui creates a private playlist with the same name in your YouTube Music
account, or uses the one you already have, and adds the songs. The Playlist sync
screen opens and shows the first songs that have no match.

The two playlists stay linked, and every start of spotatui syncs them again. If
you want a single copy, press `D` on the Playlist sync screen when the run is
done: the link goes and the playlist stays.

## What a link is

A **link** is one master playlist plus its mirrors:

- The master is the playlist you actually edit, on your phone or in any client.
- Each mirror is a playlist on another source that the sync writes. Put a mirror
  on a different source from the master; mirroring a source onto itself has
  nothing to resolve.
- Each mirror keeps its own match cache, so adding a second mirror does not make
  the first one search for its matched tracks again.
- A link with no mirrors is skipped.

Links live in `playlist_sync.yml`, described under [The file](#the-file).

## Master wins

The sync is one way. On every run:

- Tracks added to the master are appended to each mirror, in master order. A
  track that the master holds twice is added once.
- Tracks removed from the master are removed from each mirror.
- A row the sync paired with a master track, or added itself, follows the
  master from then on: when the track leaves the master, that row goes. A row
  that matches nothing in the master is never touched, so add what you like to
  a mirror by hand and the sync leaves it alone.
- Removal takes one row per track. When a track leaves the master, the sync
  removes the last row on the mirror with that id and leaves an earlier copy
  you added by hand. Spotify is the exception: its API removes a track by id
  from every position, so a hand-added copy of the same track goes with it.
- A track the sync did add and you then deleted on the mirror comes back on the
  next run. The master is the truth.

Nothing is ever copied back from a mirror onto the master.

Before a run removes anything, it reads the master a second time. When the two
reads differ, or when one fails, the run removes nothing, and the next run looks
again. A YouTube Music list that did not arrive completely is a failed read. When the
answer to a removal is lost, the next run counts the copies on the mirror first,
so it does not take your own copy too.

A YouTube Music song can disappear from the service, and its entry then no
longer tells which song it was. In a master, such an entry removes nothing from
a mirror. In a mirror, the sync searches for another version of the song.

## Both directions

To carry changes both ways, make two links: from the first playlist to the
second one, and from the second one back. For the second link, press `d` and
switch to the source of the second playlist, press `M` on that playlist and pick
the source of the first one: the sync finds the first playlist also when the two
names differ, as long as it is your own. Each link adds what its master has. A pair that one link knows also counts for the other, so no
song is added a second time under another version.

The links run in the order of the file, and the first one decides about
removals:

- A track that you remove from the first playlist leaves both playlists. When the
  first link cannot remove it yet, the second link does not bring it back.
- A track that you remove from the second playlist comes back. The second link
  never removes anything from the first playlist, also when the first link cannot
  put the track back.
- A track that came from the second playlist counts for the first link from the
  next run on. When you remove it from the first playlist before that run, it
  comes back once.
- When the second playlist holds a track twice, a removal takes one copy, and the
  other copy brings the track back to the first playlist.

A track that an earlier link still has to put back on a playlist counts as
present there. So a write that fails in one link removes nothing through the next
one. Remove a link that you no longer use, because its tracks count too.

## How tracks are matched

For each master track that has no pair yet, the sync searches the mirror source
and takes the best candidate that is the same recording:

1. **ISRC exact.** The recording code both tracks carry, compared with case and
   separators ignored. On Spotify the ISRC is searched first, so a match costs
   one call.
2. **Title, artist and duration.** The two durations have to be within two seconds,
   or within four when YouTube Music is on either side. When a duration is unknown,
   title and artist decide alone, and the candidate can then have no suffix that
   the master title does not have.
   - *Titles* have to be equal once lowercased with punctuation collapsed. "&" and
     "and" are equal, and so are "Pt." and "Part". The search and comparison can
     drop trailing parentheses, brackets or ` - …` suffixes, including collaborator
     credits, `- Mono`, `- 2011 Remaster` and `(Bonus Track)`. A suffix stays when
     it names another recording: when it contains a full word such as `live`,
     `acoustic`, `unplugged`, `demo`, `instrumental`, `karaoke`, `remix`, `mix`,
     `sped` or `slowed`, when it starts with `part` or `pt`, or when it is a
     re-recording such as `(Taylor's Version)`, regardless of case. Collaborator
     credits are still stripped when a name contains one of those words, and also
     when they stand before such a suffix. With both durations known, brackets with
     a guest or a film, such as `(From "Film")`, do not count anywhere in the title.
     A title can also start with the surname of its artist: "Einaudi: Experience"
     is "Experience" by Ludovico Einaudi.
   - *Artists.* The first artist has to be the same, or the first artist of one
     track has to be credited anywhere on the other. Names are compared without
     spaces and without "and". A joined name such as "Ann & Bob" or "Ann feat. Bob"
     counts when the other track credits every name in it. One part of it is never
     enough, so "Fire" and "Wind & Fire" are not "Earth, Wind & Fire". Qobuz and
     Subsonic give the sync only one artist per track.
   - *Several candidates.* The same first artist wins, then the same full title,
     then a title that has a guest credit when the master has one, then the closest
     duration.
3. **Nothing else.** A cover by another artist is left unmatched rather than
   silently substituted, and so is a live version when its title or its duration
   shows it.

Before it searches, the sync looks at the rows that the mirror already holds, and
this check is stricter. A row counts as the song only with an equal ISRC, or when
artist and duration match and its title is the master title, with or without the
suffixes of the master. Brackets with a guest or a film do not count here either,
but every other label does. So "Song (Spanish Version)" on the mirror does not
stand in for "Song".

YouTube Music carries no ISRC, so a song there always matches by title, artist and
duration. The sync searches its songs, not its videos, for the first artist and the
whole title. When no result is the same recording, it searches a second time with
the title without its suffixes.

YouTube has a rule of its own. The video title has to contain the master title,
with the same trailing suffixes optional. A video on the artist's own channel
(spaces, case and symbols in the channel name ignored) or on a ` - Topic` channel
wins when its duration is within three seconds or unknown. Failing that, a video on
any other channel is taken only when both durations are known and within two
seconds, which is what a re-upload of the same audio looks like.

Every resolved pair is remembered per mirror. If an add fails, its search result
is kept for retry. A track that a YouTube Music playlist refuses is listed as
unmatched instead, so a later run can find another version. The pair follows the
master once sync sees the track on the mirror or successfully adds it. On the first
run of a YouTube mirror, sync searches YouTube Music once per track it needs to
place, and `yt-dlp` only when that search fails for another reason than a rate
limit.

An upgrade from version 1 of `playlist_sync.yml` treats saved matches as
candidates. A cached pair can follow a later master removal after a sync sees
its track on the mirror while the master still has it, or adds it successfully.
A track you removed from the master before upgrading stays on the mirror because
the first sync drops its migrated pair. Remove it from the mirror by hand.

## Unmatched tracks

A master track with no mirror track is listed per mirror on the Playlist sync
screen, with one of three reasons. The screen shows the first ones, and
`playlist_sync.yml` holds all of them under `unmatched`.

| Reason | Meaning |
|--------|---------|
| `no match` | The mirror source returned nothing that is the same recording, or its playlist refused the track |
| `cannot sync` | The master track cannot be mirrored at all, such as a local file in a Spotify playlist, a podcast episode or a deleted YouTube Music song |
| `search failed` | The search itself failed, and the message is what the source said |

The list is rebuilt on every run, so a track that becomes available simply stops
appearing, and a failed search is tried again next run. A track with no
match is searched again only on a run you start yourself (`s` on the sync
screen, **Sync all now** in the browser page and the desktop app, a new mirror, or
the CLI); the startup run keeps last time's verdict, so a long unmatched list does
not cost a search per track on every launch.

## Making a link

In the terminal app, switch to the source of the master (`d`), highlight that
playlist in the sidebar and press `M`. The browser page and the desktop app can run
and remove links, but not make one.

A picker lists the other sources that can take a mirror: the ones compiled into
this build, with Spotify only while a session exists, Subsonic only with a
server configured and YouTube Music only with a sign-in. A source that already
mirrors this playlist is left out. Enter looks for a playlist of yours on that
source and adopts it: the one that a link already copies to the master, or else one
with the master's name. When there is none, it creates an empty one. Then it
records the link and starts a run. An adopted playlist keeps every track it already
has: the run pairs them with the master by ISRC, or by title, artist and duration,
before it searches anything, adds what is missing, and leaves every row that
matches nothing in the master alone. A paired row follows the master from then on,
like a row the sync added. Enter also opens the sync screen, where the run's
progress shows. Press `M` on the same master again to add a second mirror to the
same link.

The **Playlist sync** row in the Library block of the sidebar opens the sync
screen at any time; the row sits below Stats, so move the cursor down inside
the Library block to reach it. The screen shows one row per link, and for the
highlighted link each mirror's counts, its last run, and the first unmatched
tracks with their reason. With the screen focused, `s` runs every link now and `D`
removes the highlighted link after a confirmation; the mirror playlists stay
where they are. The help menu (`?`) lists both keys under "Playlist sync". In the
browser page and the desktop app, the same list is under **Library health**.

## Running a sync

A new link runs at once. After that there are three triggers, and no timer:

- **Startup.** A run starts in the background when spotatui launches, in the
  terminal, the browser page and the desktop app, so the interface stays usable
  while it works.
- **The Playlist sync screen.** `s` runs every link on demand. In the browser page
  and the desktop app, the button is **Sync all now**.
- **The CLI.** `spotatui sync`, below.

One run at a time: a second trigger while a run is in flight answers
`Playlist sync already running`. A finished run posts one line, for example
`Playlist sync: 3 added, 1 removed, 2 unmatched`.

A mirror receives its tracks in batches of ten as they resolve, and the file
is saved after every batch, so a run cut short by quitting continues where it
stopped on the next start. The status bar counts the progress every ten searched
tracks.

YouTube and YouTube Music mirrors are the slow ones, because every track needs a
search on the first run, so a long playlist can take minutes. A YouTube mirror
sends about one search per second. A YouTube Music mirror sends about three
requests per second, with one or two searches per track.

When YouTube Music rate limits spotatui, the run stops and keeps what it found, and
the next run continues. Wait before you start it: spotatui sends nothing for one
minute, and longer after each further limit, up to 30 minutes.

## The CLI

```bash
spotatui sync                      # every link
spotatui sync --link "Road Trip"   # one link
spotatui sync --dry-run            # report the changes, write nothing
```

`--link` trims whitespace and looks for an exact link ID first. If no ID matches,
it looks up the master playlist name ignoring case.

`--dry-run` does every read and every search and prints how many tracks each link
would add and remove, and how many have no match. It writes nothing at all, not even
the match cache, so the next real run repeats those searches. It needs a link that
exists, and making one with `M` already starts a real run.

The command needs no Spotify login when no link uses Spotify, so a Qobuz to
Subsonic link syncs on a machine with no Spotify session. A link whose source is
not connected, not logged in, not configured, not reachable, or not compiled into
your build is **skipped** with a message, and so is a link whose master changes
during the run. A skip is not a failure. A YouTube Music sign-in that ends during a
run is a failure: the link stops, and nothing is removed.

Exit code: zero when every link ran or was skipped, non-zero when a link failed,
for instance when a write was rejected or a rate limit stopped the run. It is also
non-zero when `--link` names no link or the file cannot be read.

## The file

Links and their match caches live in `playlist_sync.yml` in the app state
directory: `$XDG_STATE_HOME/spotatui/playlist_sync.yml` when `XDG_STATE_HOME` is
set to an absolute path, or `~/.local/state/spotatui/playlist_sync.yml` when it
is unset or not absolute. `SPOTATUI_PLAYLIST_SYNC_PATH` overrides the whole path.

A missing file means no links. A malformed file is reported and never
overwritten, so a hand edit that went wrong stays yours to fix.

You can write a link by hand. The fields a run fills in are optional (`matches`,
`pending_matches`, `removing`, `unmatched`, and `last_run`).

```yaml
version: 2
links:
  - id: road-trip
    master:
      source: Spotify
      playlist_uri: "spotify:playlist:37i9dQZF1DX0XUsuxWHRQd"
      name: Road Trip
    mirrors:
      - endpoint:
          source: Qobuz
          playlist_uri: "qobuz:playlist:24601"
          name: Road Trip
      - endpoint:
          source: Subsonic
          playlist_uri: "subsonic:playlist:42"
          name: Road Trip
```

- `id` is any string, unique in the file. It is what `--link` matches exactly.
- `source` is one of `Spotify`, `Qobuz`, `Subsonic`, `YouTube`,
  `YouTubeMusic`, spelled exactly like that.
- `playlist_uri` is the URI spotatui uses for that playlist:
  `spotify:playlist:<id>`, `qobuz:playlist:<id>`, `subsonic:playlist:<id>`,
  `youtube:playlist:<id>` from `youtube_playlists.yml`, or
  `ytmusic:playlist:<id>` with the id after `list=` in a YouTube Music link.
- `name` is a label only, used in the report and by `--link`.

A spotatui that does not know YouTube Music cannot read a file with a
`YouTubeMusic` link. It reports a malformed file, syncs no link at all, and
leaves the file as it is. A newer spotatui then goes on where it stopped. To use
the file with the older one, remove those links first.

## Notes

- **One writer at a time.** `spotatui sync` and a running spotatui are separate
  processes, and the file is saved whole. The last one to save wins and there is
  no lock file, so do not run the CLI while the app is syncing.
- **A YouTube mirror is local only.** It is the `youtube_playlists.yml` file on
  this machine, not a playlist in a YouTube account, so your phone never sees it.
  A YouTube Music mirror is a playlist in your account. It is private when the sync
  created it. It belongs to the channel that was in use when you made the link, and
  the sync can change it only while you use that channel.
- **Lists of the account are no playlists.** The liked songs, the saved episodes
  and the mixes of YouTube Music cannot be linked: they show other songs after a
  switch of the channel, and a run would replace the whole mirror.
