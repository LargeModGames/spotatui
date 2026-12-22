import { EN, type GuiStrings, fmt } from "./i18n";
import { uriOfId, webLink } from "./format";
import type { Action } from "./bindings/Action";
import type { EpisodeInfo } from "./bindings/EpisodeInfo";
import type { PodcastPage } from "./bindings/PodcastPage";

/** The row this far from the end of the loaded episodes asks for the next page once it scrolls into view. */
export const NEAR_END = 5;

/** Play the selected episode, counting only available rows in a URI list. */
export function episodePlay(
  episodes: EpisodeInfo[],
  index: number,
  context?: string | null,
): Action | null {
  const track = episodes[index]?.uri;
  if (!track || !episodes[index].is_playable) return null;
  if (context?.startsWith("ytmusic:show:"))
    return { PlayTrackInContext: { context, track } };
  const uris = episodes.flatMap((episode) =>
    episode.uri && episode.is_playable ? [episode.uri] : [],
  );
  const offset = episodes
    .slice(0, index)
    .filter((episode) => episode.uri && episode.is_playable).length;
  return { PlayUris: { uris, offset } };
}

/** The newest episode that can play; the list is newest first. -1 when none can. */
export function newestEpisode(episodes: EpisodeInfo[]): number {
  return episodes.findIndex((episode) => episode.uri && episode.is_playable);
}

/** "45 min", "1 hr 5 min", "2 hr", or "30 sec" under a minute; empty for no length. */
export function episodeLength(ms: number, s: GuiStrings = EN): string {
  if (ms <= 0) return "";
  const minutes = Math.round(ms / 60_000);
  if (minutes === 0)
    return fmt(s.seconds_short, { seconds: Math.round(ms / 1000) });
  if (minutes < 60) return fmt(s.minutes_short, { minutes });
  const hours = Math.floor(minutes / 60);
  return minutes % 60
    ? fmt(s.hours_minutes, { hours, minutes: minutes % 60 })
    : fmt(s.hours_short, { hours });
}

/** A full release date as "Oct 1, 2026"; a year or a month stays as given. */
export function episodeDate(date: string, s: GuiStrings = EN): string {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) return date;
  const releaseDate = new Intl.DateTimeFormat(s.date_locale, {
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });
  return releaseDate.format(new Date(`${date}T00:00:00Z`));
}

/** How far the user got: played through, part way, or not started (null). */
export type Resume =
  { played: true } | { played: false; percent: number; left: string };

export function resumeOf(
  episode: EpisodeInfo,
  s: GuiStrings = EN,
): Resume | null {
  const point = episode.resume_point;
  if (!point) return null;
  if (point.fully_played) return { played: true };
  if (point.resume_position_ms <= 0 || episode.duration_ms <= 0) return null;
  const at = Math.min(point.resume_position_ms, episode.duration_ms);
  const left = episodeLength(episode.duration_ms - at, s);
  return {
    played: false,
    percent: Math.round((at / episode.duration_ms) * 100),
    left: left ? fmt(s.time_left, { time: left }) : "",
  };
}

/** Lets each episode list on screen ask for the next page once. */
export interface EpisodePager {
  /** Note the list on screen; another show or another length may ask again. */
  land(showId: string, length: number): void;
  /** Whether LoadMore should go out for this page now. */
  ask(page: PodcastPage): boolean;
  /** Let the list on screen ask again, after a fetch that failed. */
  retry(): void;
}

export function episodePager(): EpisodePager {
  let shown = "";
  let asked = false;
  const land = (showId: string, length: number) => {
    const key = `${showId}:${length}`;
    if (key === shown) return;
    shown = key;
    asked = false;
  };
  return {
    land,
    ask(page) {
      land(page.show.id ?? "", page.episodes.length);
      if (!page.has_more || asked) return false;
      asked = true;
      return true;
    },
    retry() {
      asked = false;
    },
  };
}

/** A description the three-line clamp likely cuts: a long one or one with more than three lines. */
export function longDescription(text: string): boolean {
  return text.length > 240 || text.split("\n").length > 3;
}

export function showLink(id: string): string {
  return webLink(uriOfId("show", id)) ?? "";
}

export function episodeLink(id: string): string {
  return webLink(uriOfId("episode", id)) ?? "";
}

/** The show the channel holds for navigation: only one whose episodes landed, so back to a failed show fetches again. */
export function heldShowId(
  page: PodcastPage | null | undefined,
): string | null {
  return page?.loaded ? page.show.id : null;
}
