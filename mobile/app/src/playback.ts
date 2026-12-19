import { useIsFocused, useSegments } from 'expo-router';
import { useEffect, useState } from 'react';
import { AppState, type AppStateStatus } from 'react-native';

import type { NowPlaying } from '@gui/bindings/NowPlaying';
import type { State } from '@gui/connection';
import { lyricsOfItem } from '@gui/roomModel';

import { useChannel, useConnection, useCoreSelect } from '@/core-context';

/** The playback channel; a position tick does not re-render its caller. `shown` falls back to the last song's preview. */
export function usePlayback() {
  const playback = useChannel('playback') ?? null;
  const item = playback?.item ?? null;
  return { playback, item, shown: item ?? playback?.preview ?? null };
}

/** The lyrics channel when it belongs to the playing item (`lyricsOfItem`). */
export function useItemLyrics() {
  const lyrics = useChannel('lyrics') ?? null;
  const { item } = usePlayback();
  return lyricsOfItem(lyrics, item);
}

function isPlaying(state: State): boolean {
  return state.channels.playback?.payload.item?.is_playing ?? false;
}

/** The position at `now` (a performance.now() value), interpolated while playing; null while the tick loop is stale. */
function elapsedAt(state: State, now: number): number | null {
  const position = state.position;
  if (!position || position.ms === null) return null;
  return isPlaying(state) ? position.ms + Math.max(0, now - position.at) : position.ms;
}

/** How often a playing position is read. A progress line and a sung word need no more, and a read on each frame fills the JS thread. */
const TICK_MS = 100;

/** Every mounted position reader. One timer calls them together, so React commits once for each tick. */
const readers = new Set<() => void>();
let ticker: ReturnType<typeof setInterval> | undefined;

function onTick(read: () => void): () => void {
  readers.add(read);
  ticker ??= setInterval(() => readers.forEach((reader) => reader()), TICK_MS);
  return () => {
    readers.delete(read);
    if (readers.size > 0) return;
    clearInterval(ticker);
    ticker = undefined;
  };
}

/** `select` over the interpolated position; the caller re-renders only when its result changes, so pass a stable `select`. */
export function usePositionSelect<T extends number | string | boolean | null>(select: (ms: number | null) => T): T {
  const connection = useConnection();
  // A form sheet can leave the preceding screen visible underneath.
  const focused = useIsFocused();
  const top = useSegments().at(-1);
  const visible = focused || top === 'menu' || top === 'devices';
  const playing = useCoreSelect(isPlaying);
  const [value, setValue] = useState(() => select(elapsedAt(connection.getState(), performance.now())));
  useEffect(() => {
    if (!visible) return;
    const read = () => setValue(select(elapsedAt(connection.getState(), performance.now())));
    // The native media session keeps running. Only the visible UI needs
    // interpolation, and its first foreground read uses the latest anchor.
    let unsubscribe: (() => void) | undefined;
    let stop: (() => void) | undefined;
    const sync = (state: AppStateStatus) => {
      if (state === 'background') {
        unsubscribe?.();
        stop?.();
        unsubscribe = stop = undefined;
      } else if (!unsubscribe) {
        read();
        unsubscribe = connection.subscribe(read);
        if (playing) stop = onTick(read);
      }
    };
    const subscription = AppState.addEventListener('change', sync);
    sync(AppState.currentState);
    return () => {
      subscription.remove();
      unsubscribe?.();
      stop?.();
    };
  }, [connection, select, playing, visible]);
  return value;
}

const identity = (ms: number | null) => ms;

/** The position at each tick while playing, null while stale; call it only in a small leaf. */
export function useElapsed(): number | null {
  return usePositionSelect(identity);
}

/** "3:07" for a millisecond count. */
export function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}

/** Whether a URI is Spotify's, so the like button applies to it. */
export function isSpotify(uri: string | null | undefined): boolean {
  return !!uri?.startsWith('spotify:');
}

/** "PLAYING FROM PLAYLIST" from the context URI, and the core's name for it. */
export function playingFrom(item: NowPlaying | null): { kind: string; name: string | null } {
  const context = item?.context_uri;
  if (!item || !context) return { kind: 'NOW PLAYING', name: null };
  const name = item.context_name;
  if (context.includes(':collection')) return { kind: 'PLAYING FROM YOUR LIBRARY', name };
  switch (context.split(':')[1]) {
    case 'playlist':
      return { kind: 'PLAYING FROM PLAYLIST', name };
    case 'album':
      return { kind: 'PLAYING FROM ALBUM', name };
    case 'artist':
      return { kind: 'PLAYING FROM ARTIST', name };
    default:
      return { kind: 'PLAYING FROM', name };
  }
}
