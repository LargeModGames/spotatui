import { EN, type GuiStrings } from "./i18n";
import type { Action } from "./bindings/Action";
import type { PlaybackWindow } from "./bindings/PlaybackWindow";
import type { Source } from "./bindings/Source";
import type { TrackInfo } from "./bindings/TrackInfo";
import { isAccountSource, YOUTUBE_MUSIC_LIKED } from "./format";
import { listPlayRequest, playRequest } from "./libraryModel";

export type SortField =
  "default" | "name" | "date_added" | "artist" | "album" | "duration";

export interface Sort {
  field: SortField;
  desc: boolean;
}

/** A shown row and its index in the list as loaded. */
export interface ShownRow {
  track: TrackInfo;
  index: number;
}

/** The sort select's options, the values `behavior.default_sort_playlist_tracks` takes. */
export function sortOptions(
  s: GuiStrings = EN,
): { value: string; label: string }[] {
  return [
    { value: "default", label: s.sort_custom },
    { value: "name", label: s.sort_title },
    { value: "name:desc", label: s.sort_title_desc },
    { value: "date_added", label: s.sort_date },
    { value: "date_added:desc", label: s.sort_date_desc },
    { value: "artist", label: s.sort_artist },
    { value: "artist:desc", label: s.sort_artist_desc },
    { value: "album", label: s.sort_album },
    { value: "album:desc", label: s.sort_album_desc },
    { value: "duration", label: s.sort_duration },
    { value: "duration:desc", label: s.sort_duration_desc },
  ];
}
export const SORT_OPTIONS = sortOptions();

const FIELDS: readonly SortField[] = [
  "default",
  "name",
  "date_added",
  "artist",
  "album",
  "duration",
];

const collator = new Intl.Collator(undefined, { sensitivity: "accent" });

/** `field[:desc]`; anything unknown is the list's own order. */
export function parseSort(value: string | null | undefined): Sort {
  const [field, order, extra] = (value ?? "").trim().split(":");
  if (
    !FIELDS.includes(field as SortField) ||
    extra !== undefined ||
    (order !== undefined && order !== "desc")
  )
    return { field: "default", desc: false };
  const desc = order === "desc" && field !== "default";
  return { field: field as SortField, desc };
}

/** The select value of a sort. */
export function sortValue(sort: Sort): string {
  return sort.desc ? `${sort.field}:desc` : sort.field;
}

/** True when the sort keeps the list's own order. */
export function isDefaultSort(sort: Sort): boolean {
  return (
    (sort.field === "default" || sort.field === "date_added") && !sort.desc
  );
}

function compare(field: SortField): (a: ShownRow, b: ShownRow) => number {
  switch (field) {
    case "name":
      return (a, b) => collator.compare(a.track.name, b.track.name);
    case "album":
      return (a, b) => collator.compare(a.track.album, b.track.album);
    case "artist":
      return (a, b) =>
        collator.compare(a.track.artists[0] ?? "", b.track.artists[0] ?? "");
    case "duration":
      return (a, b) => a.track.duration_ms - b.track.duration_ms;
    default:
      return () => 0;
  }
}

/** The rows in `sort` order; ties keep the loaded order. */
export function sortTracks(tracks: TrackInfo[], sort: Sort): ShownRow[] {
  const rows = tracks.map((track, index) => ({ track, index }));
  if (sort.field === "default") return rows;
  if (sort.field === "date_added") return sort.desc ? rows.reverse() : rows;
  const by = compare(sort.field);
  return rows.sort(sort.desc ? (a, b) => by(b, a) : by);
}

/** Index names, albums and artists once for the lifetime of a nonempty filter. */
export function createTrackFilter(rows: ShownRow[]) {
  const values = rows.map(({ track }) =>
    `${track.name} ${track.album} ${track.artists.join(" ")}`.toLowerCase(),
  );
  return (query: string) => {
    const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) return rows;
    return rows.filter((_, index) => {
      for (const term of terms) if (!values[index].includes(term)) return false;
      return true;
    });
  };
}

/** Count earlier copies of a URI only as far as the mounted rows.
 * A new page can leave thousands of rows below the current window. */
export function rowKeyAt(tracks: TrackInfo[]) {
  const occurrences: number[] = [];
  const seen = new Map<string, number>();
  return (index: number) => {
    while (occurrences.length <= index) {
      const uri = tracks[occurrences.length].uri;
      const count = uri ? (seen.get(uri) ?? 0) : 0;
      if (uri) seen.set(uri, count + 1);
      occurrences.push(count);
      if (occurrences.length === tracks.length) seen.clear();
    }
    const uri = tracks[index].uri;
    return uri ? `${uri}#${occurrences[index]}` : `@${index}`;
  };
}

/** The remove action for a row of a list: an editable playlist of an account or a YouTube one. */
export function removeAction(
  list: { source: Source; uri: string } | null,
  editable: string[],
  positions: number[] | null,
  track: TrackInfo,
  original: number,
): Action | null {
  if (!list) return null;
  if (list.source === "YouTube") {
    const video = track.id ?? track.uri;
    return video
      ? {
          RemoveTrackFromPlaylist: {
            playlist: list.uri,
            track: video,
            position: 0,
          },
        }
      : null;
  }
  if (!isAccountSource(list.source) || !editable.includes(list.uri))
    return null;
  const position = positions?.[original];
  if (position === undefined || !track.uri) return null;
  return {
    RemoveTrackFromPlaylist: { playlist: list.uri, track: track.uri, position },
  };
}

/** Play from a shown row: the list's own request in loaded order, the shown URIs once reordered.
 * A null list is Liked Songs, which has a context only for a YouTube Music song. */
export function shownPlayRequest(
  list: { source: Source; uri: string } | null,
  reordered: boolean,
  shown: TrackInfo[],
  index: number,
  window?: PlaybackWindow,
): Action | null {
  if (!list && shown[index]?.uri?.startsWith("ytmusic:track:"))
    list = { source: "YouTubeMusic", uri: YOUTUBE_MUSIC_LIKED };
  return list && !reordered
    ? listPlayRequest(list.source, list.uri, shown, index)
    : playRequest(shown, index, window);
}

/** Play the shown rows that have a URI, in a random order; null when none has one. */
export function shufflePlayRequest(
  shown: TrackInfo[],
  random: () => number = Math.random,
  window?: PlaybackWindow,
): Action | null {
  const uris = shown.flatMap((track) => (track.uri ? [track.uri] : []));
  if (uris.length === 0) return null;
  for (let i = uris.length - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [uris[i], uris[j]] = [uris[j], uris[i]];
  }
  if (window && uris.length > window.size) uris.length = window.size;
  return { PlayUris: { uris, offset: 0 } };
}
