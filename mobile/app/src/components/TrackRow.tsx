import { useState, type ReactNode } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { Gesture, GestureDetector } from 'react-native-gesture-handler';
import Animated, {
  Easing,
  interpolate,
  ReduceMotion,
  type SharedValue,
  useAnimatedStyle,
  useSharedValue,
  withDelay,
  withSequence,
  withSpring,
  withTiming,
} from 'react-native-reanimated';
import { scheduleOnRN } from 'react-native-worklets';

import type { TrackInfo } from '@gui/bindings/TrackInfo';

import { Cover } from '@/components/Cover';
import { Icon, type IconName } from '@/components/Icon';
import { useCoreSelect, useSend } from '@/core-context';
import { clock } from '@/playback';
import { Item, Track } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton } from '@/theme';

/** Every playable song row uses the same swipe, including search hits and artist tracks. */
export function SongRow({
  track,
  rank,
  cover = true,
  inset = 16,
  liked,
  onPress,
  onMore,
}: {
  track: TrackInfo;
  rank?: number;
  cover?: boolean;
  inset?: number;
  liked?: boolean;
  onPress: () => void;
  onMore?: () => void;
}) {
  const terminal = useTerminal();
  const send = useSend();
  const playing = useCoreSelect((state) => !!track.uri && state.channels.playback?.payload.item?.uri === track.uri);
  const title = track.name;
  const artists = track.artists.join(', ');
  const length = clock(track.duration_ms);
  const row = { title, playing, rank, onPress, onMore };
  return (
    <QueueSwipe onQueue={() => send({ QueueTrack: track })} edge={terminal ? 0 : Math.max(inset - ROW_PADDING, 0)}>
      {terminal ? (
        <Track {...row} artists={artists} length={length} liked={liked} />
      ) : (
        <TrackRow
          {...row}
          image={track.image_url}
          cover={cover}
          inset={inset}
          subtitle={rank && cover ? undefined : artists}
          duration={cover ? undefined : length}
        />
      )}
    </QueueSwipe>
  );
}

/** One list row with an optional rank, cover and subtitle. */
export function TrackRow({
  image,
  title,
  subtitle,
  playing,
  rank,
  cover = true,
  round,
  fallback,
  duration,
  inset = 16,
  onPress,
  onMore,
  children,
}: {
  image: string | null | undefined;
  title: string;
  subtitle?: string;
  playing?: boolean;
  rank?: number;
  cover?: boolean;
  round?: boolean;
  fallback?: IconName;
  duration?: string;
  inset?: number;
  onPress?: () => void;
  onMore?: () => void;
  children?: ReactNode;
}) {
  if (useTerminal()) {
    return <Item name={title} meta={subtitle} playing={playing} onPress={onPress}>{children}</Item>;
  }
  return (
    <View style={[styles.row, { paddingLeft: inset, paddingRight: onMore ? inset - 16 : inset }]}>
      <Pressable style={styles.main} onPress={onPress} disabled={!onPress} accessibilityRole="button" accessibilityLabel={title}>
        {rank !== undefined && <Text style={[styles.rank, playing && styles.accent]}>{rank}</Text>}
        {cover && <Cover uri={image} size={48} radius={round ? 24 : 8} fallback={fallback} />}
        <View style={styles.words}>
          <View style={styles.titleLine}>
            {playing && <Icon name="playing" size={14} color={colors.accent} />}
            <Text style={[styles.title, playing && styles.accent]} numberOfLines={1}>
              {title}
            </Text>
          </View>
          {!!subtitle && (
            <Text style={styles.subtitle} numberOfLines={1}>
              {subtitle}
            </Text>
          )}
        </View>
        {!!duration && <Text style={styles.duration}>{duration}</Text>}
      </Pressable>
      {children}
      {onMore && (
        <Pressable style={iconButton} onPress={onMore} accessibilityLabel={`More for ${title}`}>
          {/* The Material icon mounts in two passes, which is slow in a long list. */}
          {Platform.OS === 'ios' ? <Icon name="more" size={20} color={colors.muted} /> : <Text style={styles.dots}>•••</Text>}
        </Pressable>
      )}
    </View>
  );
}

/** The space between the edge of a sheet and the content of its rows. */
const ROW_PADDING = 20;
const QUEUE_DISTANCE = 56;
const QUEUE_PANEL = 72;
const MAX_PULL = 112;

/** Track the finger up to the panel, then gradually resist pulling the row farther. */
function pull(dx: number) {
  'worklet';
  if (dx <= QUEUE_PANEL) return Math.max(0, dx);
  const extra = dx - QUEUE_PANEL;
  return QUEUE_PANEL + extra / (1 + extra / (MAX_PULL - QUEUE_PANEL));
}

/** Recover the drag distance from the current animation frame before applying resistance again. */
function unpull(x: number) {
  'worklet';
  if (x <= QUEUE_PANEL) return x;
  const extra = x - QUEUE_PANEL;
  return QUEUE_PANEL + extra / (1 - extra / (MAX_PULL - QUEUE_PANEL));
}

function QueueSwipe({ onQueue, edge, children }: { onQueue: () => void; edge: number; children: ReactNode }) {
  const origin = useSharedValue(0);
  const offset = useSharedValue(0);
  const x = useSharedValue(0);
  const confirmed = useSharedValue(false);
  // Keep the panel, its worklets and the native symbols out of untouched rows.
  const [showPanel, setShowPanel] = useState(false);
  const swipe = Gesture.Pan()
    .maxPointers(1)
    .hitSlop({ left: -20 }) // Leave the back gesture at the screen edge.
    .activeOffsetX(9)
    .failOffsetX(-9)
    .failOffsetY([-8, 8]) // Once a scroll starts, sideways drift must not queue a song.
    .onBegin((event) => {
      // Pan resets translationX when it activates. Keep the start of short flicks.
      origin.set(event.absoluteX);
    })
    .onStart((event) => {
      // Re-grab a closing row where it is. Only the new drag counts toward queuing.
      offset.set(unpull(x.get()));
      x.set(pull(offset.get() + event.absoluteX - origin.get()));
      confirmed.set(false);
      if (!showPanel) scheduleOnRN(setShowPanel, true);
    })
    .onUpdate((event) => {
      x.set(pull(offset.get() + event.absoluteX - origin.get()));
    })
    .onEnd((event, success) => {
      const dx = event.absoluteX - origin.get();
      const flick = dx >= 28 && event.velocityX >= 500;
      const close = withSpring(0, { duration: 200, overshootClamping: true, reduceMotion: ReduceMotion.System });
      if (!success || (dx < QUEUE_DISTANCE && !flick)) {
        x.set(close);
        return;
      }
      confirmed.set(true);
      scheduleOnRN(onQueue);
      // Keep the check visible briefly even when the system skips the animations.
      x.set(
        withSequence(
          withTiming(QUEUE_PANEL, { duration: 90, easing: Easing.out(Easing.cubic) }),
          withDelay(100, close, ReduceMotion.Never),
        ),
      );
    });

  const row = useAnimatedStyle(() => ({ transform: [{ translateX: x.get() }] }));
  return (
    <GestureDetector gesture={swipe}>
      <View style={styles.swipe}>
        {showPanel && <QueuePanel x={x} edge={edge} confirmed={confirmed} />}
        <Animated.View style={row}>{children}</Animated.View>
      </View>
    </GestureDetector>
  );
}

/** Clip a fixed-width panel at the sheet edge so a drag never changes the row layout. */
function QueuePanel({ x, edge, confirmed }: { x: SharedValue<number>; edge: number; confirmed: SharedValue<boolean> }) {
  const term = useTerminal();
  const ink = term?.T.bg ?? colors.onAccent;
  const panel = useAnimatedStyle(() => ({
    transform: [{ translateX: x.get() - MAX_PULL - edge }],
    opacity: interpolate(x.get(), [QUEUE_DISTANCE - 10, QUEUE_DISTANCE], [0.55, 1], 'clamp'),
  }));
  const symbol = useAnimatedStyle(() => ({
    transform: [{ translateX: (MAX_PULL - x.get() + edge) / 2 }],
    opacity: interpolate(x.get() - edge, [14, 26], [0, 1], 'clamp'),
  }));
  const add = useAnimatedStyle(() => ({ opacity: confirmed.get() ? 0 : 1 }));
  const check = useAnimatedStyle(() => ({ opacity: confirmed.get() ? 1 : 0 }));

  return (
    <View pointerEvents="none" style={[styles.queueClip, { left: edge }, edge > 0 && styles.queueInSheet]}>
      <Animated.View style={[styles.queue, term && { backgroundColor: term.T.sel, borderRadius: 0 }, panel]}>
        <Animated.View style={symbol}>
          <Animated.View style={add}>
            <Icon name="queueAdd" size={22} color={ink} />
          </Animated.View>
          <Animated.View style={[StyleSheet.absoluteFill, check]}>
            <Icon name="check" size={22} color={ink} />
          </Animated.View>
        </Animated.View>
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  row: { height: 62, flexDirection: 'row', alignItems: 'center' },
  swipe: { overflow: 'hidden' },
  queueClip: { position: 'absolute', top: 5, bottom: 5, width: MAX_PULL, overflow: 'hidden' },
  queueInSheet: { borderTopLeftRadius: 16, borderBottomLeftRadius: 16 },
  queue: {
    flex: 1,
    overflow: 'hidden',
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: colors.accent,
    borderTopRightRadius: 16,
    borderBottomRightRadius: 16,
  },
  main: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 13 },
  words: { flex: 1, minWidth: 0, gap: 3 },
  titleLine: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  title: { flexShrink: 1, fontFamily: fonts.semibold, fontSize: 15.5, color: colors.text },
  accent: { color: colors.accent },
  rank: { width: 22, textAlign: 'right', fontFamily: fonts.monoMedium, fontSize: 13, color: colors.dim },
  subtitle: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  duration: { fontFamily: fonts.monoMedium, fontSize: 12, color: colors.muted, fontVariant: ['tabular-nums'] },
  dots: { fontSize: 17, lineHeight: 20, color: colors.muted },
});
