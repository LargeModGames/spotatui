import type { Action } from "./bindings/Action";
import type { Source } from "./bindings/Source";
import { isAccountSource } from "./format";

/** What the main view shows. A list page names the list it shows. */
export type View =
  | { page: "home" }
  | { page: "liked" }
  | {
      page: "playlist";
      uri: string;
      name: string;
      source: Source;
      /** The cover, for a playlist that is not in the library. */
      image?: string | null;
    }
  | { page: "album"; id: string }
  | { page: "artist"; id: string; name: string }
  | { page: "show"; id: string; name: string }
  | { page: "radio"; id: string; name: string }
  | { page: "recent" }
  | { page: "search" }
  | { page: "lyrics" }
  | { page: "discover" }
  | { page: "session" }
  | { page: "stats" }
  | { page: "party" }
  | { page: "visualizer" }
  | { page: "health" }
  | { page: "settings" };

export type Page = View["page"];

/** Opens a view: pages call it, the shell fetches and navigates. */
export type OpenView = (view: View) => void;

export interface History {
  back: View[];
  now: View;
  forward: View[];
}

export const HOME: History = { back: [], now: { page: "home" }, forward: [] };

export function sameView(a: View, b: View): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** A new view drops the forward list; the view already shown changes nothing. */
export function push(history: History, view: View): History {
  if (sameView(history.now, view)) return history;
  return { back: [...history.back, history.now], now: view, forward: [] };
}

export function goBack(history: History): History {
  const now = history.back.at(-1);
  if (!now) return history;
  return {
    back: history.back.slice(0, -1),
    now,
    forward: [history.now, ...history.forward],
  };
}

export function goForward(history: History): History {
  const [now, ...forward] = history.forward;
  if (!now) return history;
  return { back: [...history.back, history.now], now, forward };
}

/** The fetch a view asks for when it opens; null for a page that loads by itself.
 * Only a fresh radio starts to play. */
export function openAction(view: View, fresh = true): Action | null {
  switch (view.page) {
    case "liked":
      return { OpenLibrary: "LikedSongs" };
    case "playlist":
      return isAccountSource(view.source)
        ? { Open: { Playlist: { id: view.uri, from_search: false } } }
        : { Open: { SourcePlaylist: view.uri } };
    case "album":
      return { Open: { Album: { id: view.id, from_search: false } } };
    case "artist":
      return { Open: { Artist: { id: view.id, name: view.name } } };
    case "show":
      return { Open: { Show: view.id } };
    case "radio":
      return {
        RecommendFromTrackId: { id: view.id, name: view.name, play: fresh },
      };
    case "recent":
      return { Navigate: "RecentlyPlayed" };
    case "stats":
      return { OpenLibrary: "Stats" };
    case "discover":
      return { OpenLibrary: "Discover" };
    default:
      return null;
  }
}

/** What the channels already hold, so a revisited page can skip its fetch. */
export interface Loaded {
  source: Source | null;
  spotify: boolean;
  /** The shown library has its session. */
  library: boolean;
  liked: boolean;
  /** The recent plays have rows; another library starts with none. */
  recent: boolean;
  tableUri: string | null;
  albumId: string | null;
  artistId: string | null;
  showId: string | null;
  /** The seed track id of the radio rows the track table holds. */
  radioId: string | null;
}

/** A show page whose provider's library does not show: the server has no rows for it. */
export function isParkedShow(view: View, source: Source | null): boolean {
  return (
    view.page === "show" &&
    view.id.startsWith("ytmusic:") !== (source === "YouTubeMusic")
  );
}

/** Whether the session a view needs is there. YouTube Music opens its catalog without one. */
export function canFetch(
  view: View,
  { source, spotify, library }: Pick<Loaded, "source" | "spotify" | "library">,
): boolean {
  if (isParkedShow(view, source)) return false;
  switch (view.page) {
    case "liked":
    case "recent":
      return library;
    case "discover":
      return library || source === "YouTubeMusic";
    case "album":
    case "artist":
    case "show":
    case "radio":
      return spotify || view.id.startsWith("ytmusic:");
    case "playlist":
      return spotify || view.source !== "Spotify";
    default:
      return true;
  }
}

/** The fetch to send when a view shows: a new open always fetches, back and
 * forward only when the channel holds another item. */
export function fetchFor(
  view: View,
  fresh: boolean,
  loaded: Loaded,
): Action | null {
  if (!canFetch(view, loaded)) return null;
  if (!fresh) {
    // Radio rows differ on every fetch, so back and forward keep the rows they had.
    const held =
      view.page === "discover" ||
      (view.page === "liked" && loaded.liked) ||
      (view.page === "recent" && loaded.recent) ||
      (view.page === "playlist" && loaded.tableUri === view.uri) ||
      (view.page === "album" && loaded.albumId === view.id) ||
      (view.page === "artist" && loaded.artistId === view.id) ||
      (view.page === "show" && loaded.showId === view.id) ||
      (view.page === "radio" && loaded.radioId === view.id);
    if (held) return null;
  }
  return openAction(view, fresh);
}
