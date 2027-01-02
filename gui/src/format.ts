import type { Source } from "./bindings/Source";

const PREFIXES: [string, Source][] = [
  ["spotify:", "Spotify"],
  ["file://", "Local"],
  ["qobuz:", "Qobuz"],
  ["applemusic:", "AppleMusic"],
  ["subsonic:", "Subsonic"],
  ["youtube:", "YouTube"],
  ["ytmusic:", "YouTubeMusic"],
  ["radio:", "Radio"],
];

/** The source that plays a URI, from its scheme; null for a scheme no source owns. */
export function sourceOf(uri: string | null): Source | null {
  if (!uri) return null;
  return PREFIXES.find(([prefix]) => uri.startsWith(prefix))?.[1] ?? null;
}

/** A provider with a library of its own: liked songs, saved albums and playlists that play as a context. */
export function isAccountSource(
  source: Source | null,
): source is "Spotify" | "YouTubeMusic" {
  return source === "Spotify" || source === "YouTubeMusic";
}

/** The kind in the URI of a Spotify or YouTube Music item; null for any other URI. */
export function accountKind(uri: string | null | undefined): string | null {
  return /^(?:spotify|ytmusic):(\w+):/.exec(uri ?? "")?.[1] ?? null;
}

/** A song of an account, not an episode. */
export function isAccountSong(uri: string | null): uri is string {
  return accountKind(uri) === "track";
}

/** An item that the heart can save: any of Spotify, and a song of YouTube Music. */
export function canLike(uri: string | null): uri is string {
  return sourceOf(uri) === "Spotify" || isAccountSong(uri);
}

/** The playlist that holds the Liked Songs of YouTube Music. */
export const YOUTUBE_MUSIC_LIKED = "ytmusic:playlist:LM";

/** Whether a play context is the Liked Songs of an account. */
export function isLikedContext(uri: string | null | undefined): boolean {
  return !!uri && (uri.includes(":collection") || uri === YOUTUBE_MUSIC_LIKED);
}

/** The URI of an item id: Spotify ids are bare, YouTube Music ids are URIs already. */
export function uriOfId(
  kind: "track" | "album" | "artist" | "show" | "episode",
  id: string,
): string {
  return id.includes(":") ? id : `spotify:${kind}:${id}`;
}

/** The item id of a URI, as `uriOfId` reads it. */
export function idOfUri(uri: string): string {
  return uri.replace(/^spotify:\w+:/, "");
}

const YOUTUBE_MUSIC_PATHS: Record<string, string> = {
  track: "watch?v=",
  playlist: "playlist?list=",
  album: "browse/",
  artist: "channel/",
  show: "browse/MPSP",
  episode: "podcast/",
};

/** The web page of a Spotify or YouTube Music item; null for any other URI. */
export function webLink(uri: string): string | null {
  const [, scheme, kind, id] =
    /^(spotify|ytmusic):(track|playlist|album|artist|show|episode):([\w-]+)$/.exec(
      uri,
    ) ?? [];
  if (!id) return null;
  return scheme === "spotify"
    ? `https://open.spotify.com/${kind}/${id}`
    : `https://music.youtube.com/${YOUTUBE_MUSIC_PATHS[kind]}${id}`;
}

/** A duration as `m:ss`, or `h:mm:ss` from one hour. */
export function clock(ms: number): string {
  const total = Math.floor(Math.max(0, ms) / 1000);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor(total / 60) % 60;
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}`
    : `${minutes}:${seconds}`;
}
