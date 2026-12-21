import { router, useIsFocused } from 'expo-router';
import { useEffect } from 'react';

import { upNext } from '@gui/libraryModel';

import { isYouTubeMusic, openCollection } from '@/collections';
import { useChannel, useSend } from '@/core-context';
import { openMenu } from '@/menu';
import { isSpotify, usePlayback } from '@/playback';

/** Closes the player and opens a page, as Spotify does. */
function leaveTo(kind: 'artist' | 'album', id: string | null, name: string, image?: string | null) {
  router.back();
  openCollection(kind, id, name, image);
}

/** The player stays mounted under Queue. Only the visible screen should request a refresh. */
export function useQueue() {
  const send = useSend();
  const { item, playback } = usePlayback();
  const queue = useChannel('queue');
  const uri = item?.uri ?? null;
  const focused = useIsFocused();
  useEffect(() => {
    if (focused) send('RefreshQueue');
  }, [focused, uri, send]);
  return { send, item, playback, queue, next: upNext(queue, isSpotify(uri)) };
}

/** The data and the actions of the player, for each look. */
export function useNowPlaying() {
  const { send, playback, item, queue, next } = useQueue();
  const youtube = isYouTubeMusic(item?.uri);
  const known = isSpotify(item?.uri) || youtube;
  // The playback item has no ids; the queue's current song has them, in the native slot or in Spotify's queue.
  const now = known ? ([queue?.now, queue?.spotify.currently_playing?.track].find((track) => track?.uri === item?.uri) ?? null) : null;
  const artists = (now?.artist_refs ?? []).flatMap(({ id, name }) => (id ? [{ id, name }] : []));
  const openAlbum = now?.album_id ? () => leaveTo('album', now.album_id, now.album, now.image_url) : undefined;
  const openArtist =
    artists.length === 0
      ? undefined
      : artists.length === 1
        ? () => leaveTo('artist', artists[0].id, artists[0].name)
        : () =>
            openMenu({
              title: 'Artists',
              groups: [
                artists.map((artist) => ({
                  id: artist.id,
                  label: artist.name,
                  icon: 'artist' as const,
                  onPress: () => leaveTo('artist', artist.id, artist.name),
                })),
              ],
            });
  const liked = !!playback?.liked;
  const like = known ? {
    onPress: () => send(youtube && item?.uri ? { ToggleSaveTrack: item.uri } : 'ToggleSaveCurrentItem'),
    label: liked ? 'Remove from Liked Songs' : 'Save to Liked Songs',
    liked,
  } : null;
  return { playback, item, openAlbum, openArtist, like, next: next[0] };
}
