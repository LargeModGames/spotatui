import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Animated, Platform, Pressable, StyleSheet, Text, View, type GestureResponderEvent } from 'react-native';

import { Cover } from '@/components/Cover';
import { Icon, type IconName } from '@/components/Icon';
import { colors, fonts, TOUCH } from '@/theme';

/**
 * One list row: an optional rank, the cover, the title (accent while it plays) and a
 * second line. `duration` and `onMore` add a time and a menu button at the end.
 * With `onQueue`, a swipe to the right calls it.
 */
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
  onQueue,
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
  onQueue?: () => void;
  children?: ReactNode;
}) {
  const row = (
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
        <Pressable style={styles.more} onPress={onMore} accessibilityLabel={`More for ${title}`}>
          {/* The Material icon mounts in two passes, which is slow in a long list. */}
          {Platform.OS === 'ios' ? <Icon name="more" size={20} color={colors.muted} /> : <Text style={styles.dots}>•••</Text>}
        </Pressable>
      )}
    </View>
  );
  return onQueue ? (
    <QueueSwipe onQueue={onQueue} edge={Math.max(inset - ROW_PADDING, 0)}>
      {row}
    </QueueSwipe>
  ) : (
    row
  );
}

/** The space between the edge of a sheet and the content of its rows. */
const ROW_PADDING = 20;
const QUEUE_PANEL = 84;
/** How long the check stays in view before the row closes. */
const QUEUE_HOLD_MS = 450;

/** How far the row moves for a drag of `dx`: slower than the finger, and much slower past the panel. */
function pull(dx: number): number {
  const moved = Math.max(dx, 0) / 1.4;
  return moved > QUEUE_PANEL ? QUEUE_PANEL + (moved - QUEUE_PANEL) / 6 : moved;
}

/**
 * A swipe to the right adds the row's song to the queue, then the row closes again.
 * `edge` is where the row's sheet starts. A row at rest holds no panel and no icon,
 * because each part in a row slows a long list.
 */
function QueueSwipe({ onQueue, edge, children }: { onQueue: () => void; edge: number; children: ReactNode }) {
  const [state, setState] = useState<'idle' | 'drag' | 'added'>('idle');
  const [x] = useState(() => new Animated.Value(0));
  const origin = useRef({ x: 0, y: 0 });
  const hold = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (hold.current) clearTimeout(hold.current);
    },
    [],
  );
  const dragged = (event: GestureResponderEvent) => ({
    dx: event.nativeEvent.pageX - origin.current.x,
    dy: event.nativeEvent.pageY - origin.current.y,
  });
  const move = (toValue: number, duration: number, then?: () => void) =>
    Animated.timing(x, { toValue, duration, useNativeDriver: false }).start(then);
  const close = () => move(0, 180, () => setState('idle'));
  const settle = (add: boolean) => {
    if (!add) return close();
    onQueue();
    setState('added');
    move(QUEUE_PANEL, 120);
    hold.current = setTimeout(close, QUEUE_HOLD_MS);
  };
  // The amber area that the row uncovers: from `edge` to where the row moved.
  const width = x.interpolate({ inputRange: [edge, edge + 1], outputRange: [0, 1], extrapolateLeft: 'clamp' });
  return (
    <View>
      {state !== 'idle' && (
        <Animated.View style={[styles.queue, edge > 0 && styles.queueInSheet, { left: edge, width }]}>
          <Icon name={state === 'added' ? 'check' : 'queueAdd'} size={22} color={colors.onAccent} />
        </Animated.View>
      )}
      <Animated.View
        style={{ transform: [{ translateX: x }] }}
        onStartShouldSetResponderCapture={(event) => {
          origin.current = { x: event.nativeEvent.pageX, y: event.nativeEvent.pageY };
          return false;
        }}
        onMoveShouldSetResponder={(event) => {
          const { dx, dy } = dragged(event);
          return state === 'idle' && dx > 12 && dx > Math.abs(dy) * 2;
        }}
        onResponderGrant={() => setState('drag')}
        onResponderMove={(event) => x.setValue(pull(dragged(event).dx))}
        onResponderRelease={(event) => settle(pull(dragged(event).dx) >= QUEUE_PANEL * 0.6)}
        onResponderTerminate={() => settle(false)}>
        {children}
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  row: { height: 62, flexDirection: 'row', alignItems: 'center' },
  queue: {
    position: 'absolute',
    left: 0,
    top: 5,
    bottom: 5,
    overflow: 'hidden',
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: colors.accent,
    borderTopRightRadius: 16,
    borderBottomRightRadius: 16,
  },
  queueInSheet: { borderTopLeftRadius: 16, borderBottomLeftRadius: 16 },
  main: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 13 },
  words: { flex: 1, minWidth: 0, gap: 3 },
  titleLine: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  title: { flexShrink: 1, fontFamily: fonts.semibold, fontSize: 15.5, color: colors.text },
  accent: { color: colors.accent },
  rank: { width: 22, textAlign: 'right', fontFamily: fonts.monoMedium, fontSize: 13, color: colors.dim },
  subtitle: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  duration: { fontFamily: fonts.monoMedium, fontSize: 12, color: colors.muted, fontVariant: ['tabular-nums'] },
  more: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  dots: { fontSize: 17, lineHeight: 20, color: colors.muted },
});
