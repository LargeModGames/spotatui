import { router } from 'expo-router';

import { accountKind, idOfUri } from '@gui/format';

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
  const kind = accountKind(uri);
  if (kind === 'playlist') openCollection(kind, uri, name, image);
  else if (kind === 'album' || kind === 'artist') openCollection(kind, idOfUri(uri), name, image);
  else if (kind === 'page') router.push({ pathname: '/browse/[id]', params: { id: uri, name } });
}
