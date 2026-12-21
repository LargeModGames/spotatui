import { router } from 'expo-router';

/** Playlists use their URI (or "liked"). Albums and artists use the id of the core: bare for Spotify, a URI for YouTube Music. */
export type CollectionParams = { id: string; name?: string; image?: string };

/** Pass along the name and cover when known so the page can show them while it loads. */
export function openCollection(kind: 'artist' | 'album' | 'playlist', id: string | null, name?: string, image?: string | null) {
  if (!id) return;
  const params: CollectionParams = { id };
  if (name) params.name = name;
  if (image) params.image = image;
  router.push({ pathname: `/${kind}/[id]`, params });
}

/** Opens the page that belongs to a URI: a playlist, an album, an artist or a page of Browse. */
export function openPage(uri: string, name?: string, image?: string | null) {
  const [scheme, kind, id] = uri.split(':');
  if (kind === 'playlist') openCollection(kind, uri, name, image);
  else if (kind === 'album' || kind === 'artist') openCollection(kind, scheme === 'spotify' ? id : uri, name, image);
  else if (kind === 'page') router.push({ pathname: '/browse/[id]', params: { id: uri, name } });
}

export function uriOf(kind: 'artist' | 'album', id: string): string {
  return isYouTubeMusic(id) ? id : `spotify:${kind}:${id}`;
}

export function isYouTubeMusic(uri: string | null | undefined): boolean {
  return !!uri?.startsWith('ytmusic:');
}
