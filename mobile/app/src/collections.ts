import { router } from 'expo-router';

/** Playlists use their URI (or "liked"). Albums and artists use a Spotify id. */
export type CollectionParams = { id: string; name?: string; image?: string };

/** Pass along the name and cover when known so the page can show them while it loads. */
export function openCollection(kind: 'artist' | 'album' | 'playlist', id: string | null, name?: string, image?: string | null) {
  if (!id) return;
  const params: CollectionParams = { id };
  if (name) params.name = name;
  if (image) params.image = image;
  router.push({ pathname: `/${kind}/[id]`, params });
}
