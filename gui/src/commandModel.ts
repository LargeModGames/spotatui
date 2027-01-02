import { deviceKind, EN, type GuiStrings, fmt } from "./i18n";
import type { Action } from "./bindings/Action";
import type { DeviceInfo } from "./bindings/DeviceInfo";
import type { SearchPayload } from "./bindings/SearchPayload";
import type { Source } from "./bindings/Source";
import type { TrackInfo } from "./bindings/TrackInfo";
import { sourceOf } from "./format";
import { playRequest } from "./libraryModel";
import { year } from "./searchModel";

export type Verb =
  "search" | "play" | "queue" | "source" | "device" | "party" | "quit";
export type Kind = "song" | "album" | "artist";

export const commands = (
  s: GuiStrings = EN,
): Record<Verb, { usage: string; what: string }> => ({
  search: { usage: s.command_search_usage, what: s.command_search_what },
  play: {
    usage: s.command_play_usage,
    what: s.command_play_what,
  },
  queue: { usage: s.command_queue_usage, what: s.command_queue_what },
  source: { usage: s.command_source_usage, what: s.command_source_what },
  device: { usage: s.command_device_usage, what: s.command_device_what },
  party: {
    usage: s.command_party_usage,
    what: s.command_party_what,
  },
  quit: { usage: s.command_quit_usage, what: s.command_quit_what },
});
export const COMMANDS = commands();

const VERBS = Object.keys(COMMANDS) as Verb[];
const KINDS: Kind[] = ["song", "album", "artist"];

export interface Parsed {
  verb: Verb | null;
  kind: Kind | null;
  arg: string;
}

/** A leading colon is dropped; an unknown first word, or quit with more words, makes the whole input a search. */
export function parse(input: string): Parsed {
  const text = input.replace(/^:/, "").trimStart();
  const [first = "", ...rest] = text.split(/\s+/);
  const verb = VERBS.find((name) => name === first.toLowerCase()) ?? null;
  if (!verb || (verb === "quit" && rest.join("") !== ""))
    return { verb: null, kind: null, arg: text.trim() };
  const kindWord = rest[0]?.toLowerCase();
  const kind =
    verb === "play" ? (KINDS.find((name) => name === kindWord) ?? null) : null;
  const words = kind ? rest.slice(1) : rest;
  return { verb, kind, arg: words.join(" ").trim() };
}

/** A typed source name matches with or without its spaces, so "youtube music" finds YouTubeMusic. */
function sourceKey(name: string): string {
  return name.toLowerCase().replaceAll(" ", "");
}

/** Tab: a unique verb prefix, or a compiled source after `source `, or a device after `device `. */
export function complete(
  input: string,
  sources: Source[],
  devices: DeviceInfo[],
): string {
  const text = input.replace(/^:/, "");
  const words = text.split(" ");
  if (words.length === 1) {
    const matches = VERBS.filter((verb) =>
      verb.startsWith(words[0].toLowerCase()),
    );
    return matches.length === 1 ? `${matches[0]} ` : input;
  }
  const verb = words[0].toLowerCase();
  const rest = words.slice(1).join(" ").toLowerCase();
  const names =
    verb === "source"
      ? sources.map(String)
      : verb === "device"
        ? devices.map((device) => device.name)
        : [];
  const matches = names.filter(
    (name) =>
      name.toLowerCase().startsWith(rest) ||
      (verb === "source" && sourceKey(name).startsWith(sourceKey(rest))),
  );
  return matches.length === 1 ? `${words[0]} ${matches[0]}` : input;
}

function spotifyUri(text: string): string | null {
  const [, kind, id] =
    /^spotify:(track|album|artist|playlist):([A-Za-z0-9]+)$/.exec(text) ??
    /^https?:\/\/open\.spotify\.com\/(?:intl-[a-z-]+\/)?(track|album|artist|playlist)\/([A-Za-z0-9]+)/.exec(
      text,
    ) ??
    [];
  return id ? `spotify:${kind}:${id}` : null;
}

/** The addresses that `webLink` writes, and a playlist opened from its browse page. */
const YOUTUBE_MUSIC_LINKS: [RegExp, string][] = [
  [/^watch\?(?:.*&)?v=([\w-]+)/, "track"],
  [/^playlist\?(?:.*&)?list=(?:VL)?([\w-]+)/, "playlist"],
  [/^browse\/VL([\w-]+)/, "playlist"],
  [/^browse\/MPSP([\w-]+)/, "show"],
  [/^browse\/MPED([\w-]{11})(?:[?#]|$)/, "episode"],
  [/^podcast\/([\w-]{11})(?:[?#]|$)/, "episode"],
  [/^podcast\/([\w-]+)/, "show"],
  [/^browse\/(MPREb_[\w-]+)/, "album"],
  [/^(?:channel|browse)\/(UC[\w-]+)/, "artist"],
];

function youtubeMusicUri(text: string): string | null {
  if (/^ytmusic:(track|album|artist|playlist|show|episode):[\w-]+$/.test(text))
    return text;
  const path = /^https?:\/\/music\.youtube\.com\/(.+)$/.exec(text)?.[1] ?? "";
  for (const [pattern, kind] of YOUTUBE_MUSIC_LINKS) {
    const id = pattern.exec(path)?.[1];
    if (id) return `ytmusic:${kind}:${id}`;
  }
  return null;
}

/** A pasted URI or web link of Spotify or YouTube Music plays at once instead of costing a search. */
export function pastedLink(
  text: string,
  compiled: Source[],
): { source: Source | null; action: Action } | null {
  const trimmed = text.trim();
  const uri =
    spotifyUri(trimmed) ??
    (compiled.includes("YouTubeMusic") ? youtubeMusicUri(trimmed) : null);
  if (!uri) return null;
  return {
    source: sourceOf(uri),
    action:
      uri.includes(":track:") || uri.includes(":episode:")
        ? { PlayUris: { uris: [uri], offset: null } }
        : { PlayContext: { uri, offset: null } },
  };
}

/** A result row of the palette. */
export interface Row {
  kind: Kind | "device";
  title: string;
  meta: string;
  uri: string | null;
  track?: TrackInfo;
  deviceId?: string;
}

const MAX_ROWS = 9;

/** The rows a parsed command offers from the search results and the device list. */
export function rowsFor(
  parsed: Parsed,
  search: SearchPayload | null,
  devices: DeviceInfo[],
  s: GuiStrings = EN,
): Row[] {
  if (parsed.verb === "device") {
    const want = parsed.arg.toLowerCase();
    return devices
      .filter((device) => device.id && device.name.toLowerCase().includes(want))
      .slice(0, MAX_ROWS)
      .map((device) => ({
        kind: "device",
        title: device.name,
        meta: device.is_active ? s.playing_here : deviceKind(device.kind, s),
        uri: null,
        deviceId: device.id ?? undefined,
      }));
  }
  if (!search || (parsed.verb !== "play" && parsed.verb !== "queue")) return [];
  const songs: Row[] = search.tracks.map((track) => ({
    kind: "song",
    title: track.name,
    meta: [
      track.artists.join(", "),
      track.album && fmt(s.from_album, { album: track.album }),
    ]
      .filter(Boolean)
      .join(" · "),
    uri: track.uri,
    track,
  }));
  if (parsed.verb === "queue" || parsed.kind === "song")
    return songs.slice(0, MAX_ROWS);
  const albums: Row[] = search.albums.map((album) => ({
    kind: "album",
    title: album.name,
    meta: [
      album.artists.map((artist) => artist.name).join(", "),
      year(album.release_date),
    ]
      .filter(Boolean)
      .join(" · "),
    uri: album.uri,
  }));
  const artists: Row[] = search.artists.map((artist) => ({
    kind: "artist",
    title: artist.name,
    meta: s.artist_meta,
    uri: artist.uri,
  }));
  if (parsed.kind === "album") return albums.slice(0, MAX_ROWS);
  if (parsed.kind === "artist") return artists.slice(0, MAX_ROWS);
  return [...albums.slice(0, 3), ...songs].slice(0, MAX_ROWS);
}

/** The Action a row runs. Songs play on through the results, as the terminal does. */
export function actionFor(
  parsed: Parsed,
  row: Row,
  search: SearchPayload | null,
  playNow: boolean,
): Action | null {
  if (row.kind === "device")
    return row.deviceId
      ? { TransferPlayback: { device_id: row.deviceId, persist: true } }
      : null;
  if (!row.uri) return null;
  if (row.kind !== "song")
    return { PlayContext: { uri: row.uri, offset: null } };
  if (parsed.verb === "queue" && !playNow && row.track)
    return { QueueTrack: row.track };
  const tracks = search?.tracks ?? [];
  const index = tracks.findIndex((track) => track.uri === row.uri);
  return index >= 0
    ? playRequest(tracks, index)
    : { PlayUris: { uris: [row.uri], offset: null } };
}

/** The Action a command runs with no row: party, and a source by name. */
export function directAction(parsed: Parsed, sources: Source[]): Action | null {
  if (parsed.verb === "source") {
    const want = sourceKey(parsed.arg);
    const source = sources.find((name) => sourceKey(name) === want);
    return source ? { SelectSource: source } : null;
  }
  if (parsed.verb !== "party") return null;
  const [sub = "", code = "", ...name] = parsed.arg.split(/\s+/);
  switch (sub.toLowerCase()) {
    case "start":
      return "StartParty";
    case "leave":
      return "LeaveParty";
    case "join":
      return code && name.length > 0
        ? { JoinParty: { code: code.toUpperCase(), name: name.join(" ") } }
        : null;
    default:
      return null;
  }
}

const RECENT_KEY = "spotatui.commands";
const RECENT_KEEP = 20;

/** The newest entry first, without duplicates. */
export function pushRecent(list: string[], entry: string): string[] {
  const trimmed = entry.trim();
  if (!trimmed) return list;
  return [trimmed, ...list.filter((item) => item !== trimmed)].slice(
    0,
    RECENT_KEEP,
  );
}

/** This browser's storage, or one that keeps nothing when the browser blocks access. */
export function pageStorage(): Pick<Storage, "getItem" | "setItem"> {
  try {
    return window.localStorage;
  } catch {
    return { getItem: () => null, setItem: () => {} };
  }
}

/** Recent commands from this browser; empty when storage is blocked. */
export function loadRecent(storage: Pick<Storage, "getItem">): string[] {
  try {
    const value: unknown = JSON.parse(storage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(value)
      ? value.filter((item): item is string => typeof item === "string")
      : [];
  } catch {
    return [];
  }
}

export function saveRecent(
  storage: Pick<Storage, "setItem">,
  list: string[],
): void {
  try {
    storage.setItem(RECENT_KEY, JSON.stringify(list));
  } catch {
    // Blocked storage only loses the history.
  }
}
