import { router } from 'expo-router';
import { useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { useSend } from '@/core-context';
import { clock, useElapsed, usePlayback } from '@/playback';
import { colors, fonts, TOUCH } from '@/theme';

/** A filter chip. */
export function Chip({ label, on, onPress }: { label: string; on: boolean; onPress: () => void }) {
  return (
    <Pressable
      style={[styles.chip, on && styles.chipOn]}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityState={{ selected: on }}>
      <Text style={[styles.chipText, on && styles.chipTextOn]}>{label}</Text>
    </Pressable>
  );
}

/** The header of a full-screen panel: a close chevron and a centered title. */
export function PanelHeader({ title, subtitle }: { title: string; subtitle?: string }) {
  // The insets come from the root: a safe area view inside a modal screen can measure 0 on iOS.
  const insets = useSafeAreaInsets();
  return (
    <View style={[styles.header, { paddingTop: 8 + insets.top }]}>
      <Pressable style={styles.icon} onPress={() => router.back()} accessibilityLabel={`Close ${title}`}>
        <Icon name="down" size={26} />
      </Pressable>
      <View style={styles.headerWords}>
        <Text style={styles.headerTitle} numberOfLines={1}>
          {title}
        </Text>
        {!!subtitle && (
          <Text style={styles.headerSubtitle} numberOfLines={1}>
            {subtitle}
          </Text>
        )}
      </View>
      <View style={styles.icon} />
    </View>
  );
}

/** Previous, play/pause and next as plain glyphs, with shuffle and repeat around them unless `compact`. */
export function Transport({ compact }: { compact?: boolean }) {
  const send = useSend();
  const { item } = usePlayback();
  const playing = item?.is_playing ?? false;
  const repeat = item?.repeat ?? 'off';
  return (
    <View style={[styles.transport, compact && styles.compact]}>
      {!compact && (
        <Pressable
          style={styles.icon}
          onPress={() => send('ToggleShuffle')}
          accessibilityLabel="Shuffle"
          accessibilityState={{ selected: !!item?.shuffle }}>
          <Icon name="shuffle" color={item?.shuffle ? colors.accent : colors.muted} />
          {!!item?.shuffle && <View style={styles.onDot} />}
        </Pressable>
      )}
      <Pressable style={styles.skip} onPress={() => send('PreviousTrack')} accessibilityLabel="Previous">
        <Glyph name="previous" size={40} />
      </Pressable>
      <Pressable style={styles.play} onPress={() => send('TogglePlayback')} accessibilityLabel={playing ? 'Pause' : 'Play'}>
        <Glyph name={playing ? 'pause' : 'play'} size={58} />
      </Pressable>
      <Pressable style={styles.skip} onPress={() => send('NextTrack')} accessibilityLabel="Next">
        <Glyph name="next" size={40} />
      </Pressable>
      {!compact && (
        <Pressable
          style={styles.icon}
          onPress={() => send('CycleRepeat')}
          accessibilityLabel="Repeat"
          accessibilityState={{ selected: repeat !== 'off' }}>
          <Icon name={repeat === 'track' ? 'repeatOne' : 'repeat'} color={repeat !== 'off' ? colors.accent : colors.muted} />
          {repeat !== 'off' && <View style={styles.onDot} />}
        </Pressable>
      )}
    </View>
  );
}

/** The seek bar: it follows the finger and seeks on release. The played part is the one amber line. */
export function SeekBar() {
  const send = useSend();
  const { item } = usePlayback();
  const ms = useElapsed();
  const [width, setWidth] = useState(0);
  const [drag, setDrag] = useState<number | null>(null);
  const duration = item?.duration_ms ?? 0;
  const seekable = !!item && !item.is_live && duration > 0;
  const shown = drag ?? (ms === null ? 0 : Math.min(ms, duration));
  const ratio = duration > 0 ? shown / duration : 0;
  const at = (x: number) => Math.round(Math.min(1, Math.max(0, x / Math.max(1, width))) * duration);
  return (
    <View style={styles.seek}>
      <View
        style={styles.track}
        onLayout={(event) => setWidth(event.nativeEvent.layout.width)}
        onStartShouldSetResponder={() => seekable}
        onResponderGrant={(event) => setDrag(at(event.nativeEvent.locationX))}
        onResponderMove={(event) => setDrag(at(event.nativeEvent.locationX))}
        onResponderRelease={(event) => {
          send({ SeekTo: at(event.nativeEvent.locationX) });
          setDrag(null);
        }}
        onResponderTerminate={() => setDrag(null)}
        accessibilityRole="adjustable"
        accessibilityLabel="Seek"
        accessibilityValue={{ text: `${clock(shown)} of ${clock(duration)}` }}>
        {/* Only the track takes touches, so locationX is always relative to it. */}
        <View pointerEvents="none" style={styles.rail} />
        <View pointerEvents="none" style={[styles.fill, { width: `${ratio * 100}%` }]} />
        {drag !== null && <View pointerEvents="none" style={[styles.thumb, { left: `${ratio * 100}%` }]} />}
      </View>
      <View style={styles.times}>
        <Text style={styles.time}>{ms === null ? '--:--' : clock(shown)}</Text>
        {!!item?.quality && <Text style={styles.quality}>{item.quality.toUpperCase()}</Text>}
        <Text style={styles.time}>{item?.is_live ? 'LIVE' : `-${clock(Math.max(0, duration - shown))}`}</Text>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  chip: {
    height: 34,
    justifyContent: 'center',
    paddingHorizontal: 15,
    borderRadius: 17,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  chipOn: { backgroundColor: colors.accent, borderColor: colors.accent },
  chipText: { fontFamily: fonts.semibold, fontSize: 13.5, color: colors.text },
  chipTextOn: { color: colors.onAccent },
  header: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 12 },
  headerWords: { flex: 1, alignItems: 'center', gap: 2 },
  headerTitle: { fontFamily: fonts.bold, fontSize: 15, color: colors.text },
  headerSubtitle: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  onDot: { position: 'absolute', bottom: 3, width: 4, height: 4, borderRadius: 2, backgroundColor: colors.accent },
  transport: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  compact: { justifyContent: 'center', gap: 36 },
  skip: { width: 60, height: 60, alignItems: 'center', justifyContent: 'center' },
  play: { width: 68, height: 68, alignItems: 'center', justifyContent: 'center' },
  seek: { gap: 2 },
  track: { height: 26, justifyContent: 'center' },
  rail: { position: 'absolute', left: 0, right: 0, height: 6, borderRadius: 3, backgroundColor: colors.rail },
  fill: { position: 'absolute', left: 0, height: 6, borderRadius: 3, backgroundColor: colors.accent },
  thumb: {
    position: 'absolute',
    width: 16,
    height: 16,
    marginLeft: -8,
    borderRadius: 8,
    backgroundColor: colors.text,
    boxShadow: '0 2px 6px rgba(0,0,0,0.4)',
  },
  times: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  time: { fontFamily: fonts.monoMedium, fontSize: 11, color: colors.muted, fontVariant: ['tabular-nums'] },
  quality: {
    paddingHorizontal: 7,
    paddingVertical: 3,
    borderRadius: 5,
    borderWidth: 1,
    borderColor: 'rgba(255,255,255,0.26)',
    fontFamily: fonts.monoMedium,
    fontSize: 9.5,
    letterSpacing: 0.9,
    color: colors.muted,
  },
});
