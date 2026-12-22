# YouTube Music

YouTube Music is a source of its own. Search and playback need no account and no extra program. With a Google sign-in, spotatui also shows and changes the library of your account.

**Before you sign in:** YouTube Music has no official interface for apps, and Google can restrict an account that an app uses.

## YouTube Music or YouTube

spotatui has both. They are two separate sources, each with its own playlists.

| | YouTube Music | YouTube |
|---|---|---|
| You need | Nothing; a Google sign-in for your library | [yt-dlp](https://github.com/yt-dlp/yt-dlp) |
| Search | Songs, albums, artists, playlists and podcasts | Songs and videos |
| Playlists | In your account | In a file on your computer |
| Liked songs, albums, artists, Discover, radio | Yes | No |
| Video | No | Yes, [in the terminal](configuration.md#youtube-video-in-the-tui) |

The rest of this page is about YouTube Music. For the other one, see [YouTube](configuration.md#youtube).

## What you need

- **A build with YouTube Music.** The prebuilt binaries and the desktop app have it. With `cargo install`, add `--features youtube-music` (see [Which build has which features](installation.md#which-build-has-which-features)).
- **For the sign-in on a computer:** Firefox, Chrome, Edge or Brave. On macOS and Linux, Chromium works too.
- **For the mobile app:** the releases do not include it, so you [build it yourself](../mobile/app/README.md).

## Choose the source

Pick **YouTube Music** at the first launch, or later:

- **Terminal:** press `d`, select **YouTube Music** and press Enter. If the picker starts on the devices, press Tab first. Without a sign-in, spotatui offers one; choose **Not now** to go on without it.
- **Browser page and desktop app:** use the source menu at the top of Your Library.
- **Mobile app:** open **Settings > Music source**.

Without a sign-in you can search, play, use Discover, open albums, artists and playlists, and start a radio. Likes, playlist changes, Recently Played and the rest of your library need the sign-in.

## Sign in

**Do not sign in on a computer that you share with people you do not trust.** For some seconds during the sign-in, a program of another user account on that computer can read the login of the sign-in window and use your account. This does not apply to the mobile app.

- **Terminal:** press `d`, pick **YouTube Music** and choose **Sign in**.
- **Browser page and desktop app:** pick **YouTube Music** in the source menu of Your Library, then click **Sign in** there or in **Settings > Sources**.
- **Command line:** run `spotatui youtube-music sign-in`. A spotatui that is already running uses the new sign-in after its next start.
- **Mobile app:** open **Settings > Music source** and tap **Sign in with Google** in the YouTube Music card. Google's page opens inside the app.

On a computer, a separate browser window opens with the Google sign-in. spotatui uses Firefox when it is installed, and one of the other browsers otherwise. The window has a new, empty profile, so you sign in there even if your normal browser is signed in already. spotatui never opens your normal profile.

After the sign-in the window closes by itself, and spotatui takes over the session and removes that profile. You have 15 minutes. Esc in the terminal, **Cancel** on the page, or Ctrl+C on the command line stops the sign-in.

spotatui keeps the session in `ytmusic_credentials.yml` next to [`config.yml`](configuration.md). The terminal, the browser page, the desktop app and the command line share it. The file gives access to your account, so do not share it.

## Channels

If your Google account has more than one YouTube channel, each channel has its own library. To change the channel:

- **Terminal:** press `d` and pick **YouTube Music** again while it is the source. Select the channel and press Enter.
- **Browser page and desktop app:** use the channel menu in **Settings > Sources**.
- **Mobile app:** tap the channel under **Settings > Music source**.
- **Command line:** `spotatui youtube-music channels` lists the channels, and `spotatui youtube-music use-channel <CHANNEL>` takes a name, a handle or an id.

## Sign out

**Sign out** is next to the channels: in the terminal, press `d` and pick **YouTube Music** again while it is the source; on the page and in the desktop app, open **Settings > Sources**; in the mobile app, open **Settings > Music source**. The command is `spotatui youtube-music sign-out`. spotatui then forgets the session and empties the library on screen. It does not end the session at Google.

## Copy your Spotify playlists

[Log in to Spotify](installation.md#connecting-to-spotify) and sign in to YouTube Music. Then, in the terminal app, make Spotify the source, highlight a playlist in the sidebar, press `M` and pick **YouTube Music**. spotatui creates a private playlist with the same name in your account, or uses the one you already have, and copies the songs. Every later start of spotatui copies the changes of the Spotify playlist too. Changes on YouTube Music are not copied back. The steps, the match rules and how to stop the sync are in [Playlist sync](playlist-sync.md).

## Opening a playlist

The first rows appear as soon as the first page arrives. You can play a song while the rest of the list loads. The table and player share those requests.

Pausing on a playlist for 200 ms in the terminal sidebar or hovering or focusing it on the desktop starts a first-page read. Only one preview loads at a time. spotatui keeps up to twelve pages of each of the four most recent playlists in memory for one minute. An edit in spotatui, a channel change or signing out clears the affected pages. If you edit on another device, reopen the list after a minute to see those changes. [Playlist sync](playlist-sync.md) always checks the server.

## Podcasts

Search for a show or paste its YouTube Music link. Open a show to choose a playable episode in the terminal or desktop app. On mobile, tapping a show starts playback. With a sign-in, follow shows to find them in **Podcasts** in your library. A show ends after its last episode without starting a song radio.

## Good to know

- **Links:** paste a `music.youtube.com`, `youtube.com` or `youtu.be` link into the search to get that song, album, artist, playlist, show or episode.
- **Radio:** press `r` on a song in the terminal, or use **Go to song radio** in its menu on the page. When the last song of a list ends and repeat is off, a radio of similar songs goes on. Turn off **Autoplay** in the Settings to stop there.
- **Listening history:** with a sign-in, the songs you hear go into the history of your account. [One setting](configuration.md#youtube-music) turns that off.
- **Up next** shows up to 20 upcoming songs or episodes from the playing list after the tracks you queued yourself. Changing the source you browse keeps the playing list.
- **[Listening Party](listening-party.md)** works when the host and guests all choose YouTube Music. Each listener needs access to the item.
- **New playlists are private.** Change that in YouTube Music.
- **Everywhere else:** the [command line](cli.md#spotify-and-youtube-music), the [MCP server](mcp-setup.md), the [AI DJ](ai-dj.md) and [Lua plugins](scripting.md) work with YouTube Music too.

## Limits

- **Audio quality:** spotatui plays AAC at about 128 kbps, and there is no setting for it. The 256 kbps files of YouTube Premium are not available, also with a Premium account.
- **Songs that do not play:** songs with an age limit, private songs, songs for paying members, songs that are not available in your country, and live streams. spotatui shows the reason and goes to the next song of the list.
- **Episodes** can lack descriptions, release dates and saved progress. The app does not sync episode bookmarks between devices.
- **Other limits** include uploaded songs, the picture of music videos, remote device transfer and changes to the name or order of a playlist.

## Troubleshooting

| Message | What to do |
|---------|------------|
| YouTube Music: sign in to use this | The function needs your account. [Sign in](#sign-in). |
| no browser found for the sign-in | Install Firefox, Chrome, Edge or Brave, then sign in again. |
| YouTube Music: the sign-in window is already open | Finish the sign-in in that window or cancel it. Another spotatui can have it open. |
| YouTube Music: the sign-in ended. Sign in again | YouTube Music refused the session. Sign in again. Until then, search and playback go on without your account. |
| YouTube Music rate limited this client | Wait and try again later. spotatui sends nothing for one minute, and longer after each further limit, up to 30 minutes. |
| This browser or app may not be secure (mobile app) | Google refused the sign-in inside the app. Search and playback still work without it. |
