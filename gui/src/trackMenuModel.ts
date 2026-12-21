import { EN, type GuiStrings } from "./i18n";
import type { Action } from "./bindings/Action";
import type { PlaylistInfo } from "./bindings/PlaylistInfo";
import type { TrackInfo } from "./bindings/TrackInfo";
import {
  isAccountSong,
  isAccountSource,
  sourceOf,
  uriOfId,
  webLink,
} from "./format";
import type { View } from "./nav";

/** One entry of a track's menu: it sends an action, opens a view, copies text or opens a submenu. */
export type MenuEntry = { id: string } & (
  | { label: string; kind: "action"; action: Action }
  | { label: string; kind: "open"; view: View }
  | {
      label: string;
      kind: "copy";
      text: string;
      done: "copied_song_link" | "copied_album_link";
    }
  | {
      label: string;
      kind: "submenu";
      entries: MenuEntry[];
    }
);

/** What the list around a row adds to its menu. */
export interface RowContext {
  /** Removes this row from the playlist the list shows. */
  remove?: Action | null;
}

/** A track of an account, which the heart and the account's entries can act on. */
export function accountTrack(track: TrackInfo): boolean {
  return isAccountSource(sourceOf(track.uri)) && track.id !== null;
}

/** The menu of a track row, in groups the menu separates with a rule. */
export function trackMenu(
  track: TrackInfo,
  liked: boolean,
  playlists: PlaylistInfo[],
  context: RowContext = {},
  s: GuiStrings = EN,
): MenuEntry[][] {
  const uri = track.uri;
  const source = sourceOf(uri);
  const account = accountTrack(track);
  const song = account && isAccountSong(uri);
  const targets = playlists.filter(
    (playlist) => sourceOf(playlist.uri) === source,
  );
  const edit: MenuEntry[] = [];
  if (account && uri && targets.length > 0)
    edit.push({
      id: "add-playlist",
      label: s.add_playlist,
      kind: "submenu",
      entries: targets.map((playlist) => ({
        id: playlist.uri,
        label: playlist.name,
        kind: "action",
        action: { AddTrackToPlaylist: { playlist: playlist.uri, track: uri } },
      })),
    });
  if (context.remove)
    edit.push({
      id: "remove",
      label: s.remove_from_playlist,
      kind: "action",
      action: context.remove,
    });
  if (account && uri)
    edit.push({
      id: "save",
      label: liked ? s.remove_your_liked : s.save_your_liked,
      kind: "action",
      action: { ToggleSaveTrack: uri },
    });
  if (uri && source !== "Radio" && source !== "AppleMusic")
    edit.push({
      id: "queue",
      label: s.add_queue,
      kind: "action",
      action: { QueueTrack: track },
    });

  const go: MenuEntry[] = [];
  if (song && track.id)
    go.push({
      id: "radio",
      label: s.go_song_radio,
      kind: "open",
      view: { page: "radio", id: track.id, name: track.name },
    });
  if (account) {
    const artists: MenuEntry[] = track.artist_refs.flatMap((artist) =>
      artist.id
        ? [
            {
              id: artist.id,
              label: artist.name,
              kind: "open" as const,
              view: { page: "artist", id: artist.id, name: artist.name },
            },
          ]
        : [],
    );
    if (artists.length === 1) go.push({ ...artists[0], label: s.go_artist });
    else if (artists.length > 1)
      go.push({
        id: "artists",
        label: s.go_artist,
        kind: "submenu",
        entries: artists,
      });
    if (track.album_id)
      go.push({
        id: "album",
        label: s.go_album,
        kind: "open",
        view: { page: "album", id: track.album_id },
      });
  }

  const links: MenuEntry[] = [];
  const songLink = song && track.id && webLink(uriOfId("track", track.id));
  if (songLink) {
    links.push({
      id: "copy-song",
      label: s.copy_song_link,
      kind: "copy",
      text: songLink,
      done: "copied_song_link",
    });
    const albumLink =
      track.album_id && webLink(uriOfId("album", track.album_id));
    if (albumLink)
      links.push({
        id: "copy-album",
        label: s.copy_album_link,
        kind: "copy",
        text: albumLink,
        done: "copied_album_link",
      });
  }
  const share: MenuEntry[] =
    links.length > 0
      ? [{ id: "share", label: s.share, kind: "submenu", entries: links }]
      : [];

  return [edit, go, share].filter((group) => group.length > 0);
}
