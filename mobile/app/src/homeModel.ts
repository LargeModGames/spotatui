import type { DiscoverPayload } from '@gui/bindings/DiscoverPayload';
import type { DiscoverPlaylist } from '@gui/bindings/DiscoverPlaylist';
import type { MobileStrings } from '@gui/bindings/MobileStrings';
import type { TrackInfo } from '@gui/bindings/TrackInfo';

/** One row of cards, as Spotify's Home shows it. */
export const SHELF_MAX = 8;

/** The Home greeting for a local hour. */
export function greeting(hour: number, s: MobileStrings): string {
  if (hour >= 5 && hour < 12) return s.greeting_morning;
  if (hour >= 12 && hour < 18) return s.greeting_afternoon;
  return s.greeting_evening;
}

/** The first track of each album in play order, for the Recently played shelf. */
export function recentAlbums(recent: TrackInfo[]): TrackInfo[] {
  const seen = new Set<string>();
  return recent.filter((track) => {
    if (!track.album_id || seen.has(track.album_id)) return false;
    seen.add(track.album_id);
    return true;
  });
}

/** Every Made For You playlist once, in page order: a playlist can sit on two shelves. */
export function madeForYou(discover: DiscoverPayload | null): DiscoverPlaylist[] {
  const seen = new Set<string>();
  return (discover?.shelves ?? [])
    .flatMap((shelf) => shelf.playlists)
    .filter((playlist) => !seen.has(playlist.uri) && seen.add(playlist.uri));
}
