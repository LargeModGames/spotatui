import type { DiscoverPayload } from '@gui/bindings/DiscoverPayload';
import type { DiscoverPlaylist } from '@gui/bindings/DiscoverPlaylist';
import type { PlaylistInfo } from '@gui/bindings/PlaylistInfo';
import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { uriOfId } from '@gui/format';
import { songCount } from '@gui/libraryModel';

import { isYouTubeMusic } from '@/collections';

/** One row of cards, as Spotify's Home shows it. */
export const SHELF_MAX = 8;

/** The Home greeting for a local hour. */
export function greeting(hour: number): string {
  if (hour >= 5 && hour < 12) return 'Good morning';
  if (hour >= 12 && hour < 18) return 'Good afternoon';
  return 'Good evening';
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

/** Home's large card. */
export interface Feature {
  uri: string;
  name: string;
  image: string | null;
  byline: string;
  /** The song an album card opens its page from; `null` for a playlist. */
  track: TrackInfo | null;
}

/** The playlist of the newest listen when Home knows it, as Spotify shows it; else the album of the newest listen. */
export function featureOf(
  lastContext: string | null,
  newestAlbum: string | null,
  albums: TrackInfo[],
  playlists: PlaylistInfo[],
  forYou: DiscoverPlaylist[],
): Feature | null {
  const own = playlists.find((playlist) => playlist.uri === lastContext);
  if (own) return { uri: own.uri, name: own.name, image: own.image_url, byline: `Playlist · ${own.owner}`, track: null };
  const made = forYou.find((playlist) => playlist.uri === lastContext);
  if (made) return { uri: made.uri, name: made.name, image: made.image_url, byline: `Playlist · ${makerOf(made.uri)}`, track: null };
  const track = albums.find((album) => album.album_id && uriOfId('album', album.album_id) === newestAlbum) ?? albums[0];
  if (!track?.album_id) return null;
  return {
    uri: uriOfId('album', track.album_id),
    name: track.album,
    image: track.image_url,
    byline: `Album · ${track.artists.join(', ')}`,
    track,
  };
}

/** The service that made a playlist with no other owner. */
export function makerOf(uri: string): string {
  return isYouTubeMusic(uri) ? 'YouTube Music' : 'Spotify';
}

/** Every Made For You playlist once, in page order: a playlist can sit on two shelves. */
export function madeForYou(discover: DiscoverPayload | null): DiscoverPlaylist[] {
  const seen = new Set<string>();
  return (discover?.shelves ?? [])
    .flatMap((shelf) => shelf.playlists)
    .filter((playlist) => !seen.has(playlist.uri) && seen.add(playlist.uri));
}

/** Home and Library both lead with Liked Songs, followed by the user's playlists. */
export function playlistRows(playlists: PlaylistInfo[], context?: string | null, likedTotal?: number) {
  return [
    {
      id: 'liked',
      image: null,
      title: 'Liked Songs',
      subtitle: likedTotal ? `Playlist · ${songCount(likedTotal)}` : 'Playlist',
      playing: !!context?.includes(':collection'),
    },
    ...playlists.map((playlist) => ({
      id: playlist.uri,
      image: playlist.image_url,
      title: playlist.name,
      subtitle: `Playlist · ${playlist.track_count ? songCount(playlist.track_count) : playlist.owner}`,
      playing: context === playlist.uri,
    })),
  ];
}
