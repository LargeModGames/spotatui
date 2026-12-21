import { useIsFocused, useSegments } from 'expo-router';
import { useEffect, useRef, useState } from 'react';
import { AppState, type AppStateStatus, type GestureResponderEvent, type LayoutChangeEvent } from 'react-native';

import type { NowPlaying } from '@gui/bindings/NowPlaying';
import { shownAt, type State } from '@gui/connection';
import { lyricsOfItem } from '@gui/roomModel';

import { useChannel, useConnection, useCoreSelect, useSend } from '@/core-context';

/** The playback channel; a position tick does not re-render its caller. `shown` falls back to the last song's preview. */
export function usePlayback() {
  const playback = useChannel('playback') ?? null;
  const item = playback?.item ?? null;
  return { playback, item, shown: item ?? playback?.preview ?? null };
}

/** A collection's play button toggles the current context. A plain result always starts it. */
export function usePlayContext() {
  const send = useSend();
  return (uri: string | null, current = false) => {
    if (current) send('TogglePlayback');
    else if (uri) send({ PlayContext: { uri, offset: null } });
  };
}

/** Collection buttons set a specific shuffle state, unlike the player's toggle. */
export function useShuffle() {
  const send = useSend();
  const shuffle = useCoreSelect((state) => !!state.channels.playback?.payload.item?.shuffle);
  return { shuffle, toggleShuffle: () => send({ SetShuffle: !shuffle }) };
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
  return shownAt(state.position, isPlaying(state), now);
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

/** Volume and seek both follow the finger, commit once on release and abandon a cancelled drag. */
export function useSlider(value: number, max: number, commit: (value: number) => void, enabled = true) {
  const width = useRef(0);
  const [drag, setDrag] = useState<number | null>(null);
  const at = (event: GestureResponderEvent) => Math.round(Math.min(1, Math.max(0, event.nativeEvent.locationX / width.current)) * max);
  const canDrag = () => enabled && width.current > 0;
  const move = (event: GestureResponderEvent) => setDrag(at(event));
  return {
    dragging: drag !== null,
    shown: drag ?? value,
    handlers: {
      onLayout: (event: LayoutChangeEvent) => { width.current = event.nativeEvent.layout.width; },
      onStartShouldSetResponder: canDrag,
      onResponderGrant: move,
      onResponderMove: move,
      onResponderRelease: (event: GestureResponderEvent) => {
        if (canDrag()) commit(at(event));
        setDrag(null);
      },
      onResponderTerminate: () => setDrag(null),
    },
  };
}

/** Only the track takes touches so locationX is relative to the measured width. */
export function useSeek(item: NowPlaying | null) {
  const send = useSend();
  const ms = useElapsed();
  const duration = item?.duration_ms ?? 0;
  const seekable = !!item && !item.is_live && duration > 0;
  const elapsed = item?.is_live ? (ms ?? 0) : Math.min(ms ?? 0, duration);
  const { shown, dragging, handlers } = useSlider(elapsed, duration, (value) => send({ SeekTo: value }), seekable);
  return {
    ms, shown, dragging,
    // Both clocks change on the same second boundary.
    remaining: Math.max(0, Math.floor(duration / 1000) - Math.floor(shown / 1000)) * 1000,
    ratio: seekable ? shown / duration : 0,
    track: {
      ...handlers,
      accessibilityRole: seekable ? 'adjustable' as const : undefined,
      accessibilityLabel: seekable ? 'Seek' : undefined,
      accessibilityValue: seekable ? { text: `${clock(shown)} of ${clock(duration)}` } : undefined,
    },
  };
}

/** Playback controls shared by the mini player, player, queue and lyrics. */
export function useTransport() {
  const send = useSend();
  const { item } = usePlayback();
  return {
    playing: !!item?.is_playing,
    shuffle: !!item?.shuffle,
    repeat: item?.repeat ?? 'off',
    previous: () => send('PreviousTrack'),
    toggle: () => send('TogglePlayback'),
    next: () => send('NextTrack'),
    toggleShuffle: () => send('ToggleShuffle'),
    cycleRepeat: () => send('CycleRepeat'),
  };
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
