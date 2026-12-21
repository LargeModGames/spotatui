import { router } from 'expo-router';
import { Pressable, ScrollView, StyleSheet, Text, TextInput, View, type StyleProp, type TextInputProps, type ViewProps, type ViewStyle } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { clock, usePlayback, useSeek, useTransport } from '@/playback';
import { Field, TermFilters, type FilterProps } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton } from '@/theme';

export function BackButton({ style, size = 24 }: { style?: StyleProp<ViewStyle>; size?: number }) {
  return (
    <Pressable style={[iconButton, style]} onPress={() => router.back()} accessibilityLabel="Back" accessibilityRole="button">
      <Icon name="back" size={size} />
    </Pressable>
  );
}

/** Search and Find in playlist use the same input and clear action. */
export function SearchField({ compact, ...input }: TextInputProps & { compact?: boolean }) {
  const clear = compact ? 'Clear' : 'Clear search';
  if (useTerminal()) {
    return <Field label={compact ? 'Find:' : '>'} clear={clear} autoFocus={compact} returnKeyType="search" {...input} />;
  }
  return (
    <View style={[styles.field, compact && styles.compactField]}>
      <Icon name="search" size={compact ? 17 : 19} color={colors.muted} />
      <TextInput
        autoCorrect={false}
        autoCapitalize="none"
        returnKeyType="search"
        placeholderTextColor={colors.muted}
        selectionColor={colors.accent}
        style={[styles.input, compact && styles.compactInput]}
        {...input}
      />
      {!!input.value && (
        <Pressable onPress={() => input.onChangeText?.('')} accessibilityLabel={clear} style={[iconButton, compact && styles.compactClear]}>
          <Icon name="close" size={compact ? 16 : 18} color={colors.muted} />
        </Pressable>
      )}
    </View>
  );
}

/** Search and Library filters. */
export function Filters<Name extends string>({ inset = 0, ...props }: FilterProps<Name> & { inset?: number }) {
  if (useTerminal()) return <TermFilters {...props} />;
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8, paddingHorizontal: inset }}>
      {props.options.map((label) => {
        const on = label === props.value;
        return (
          <Pressable
            key={label}
            style={[styles.chip, on && styles.chipOn]}
            onPress={() => props.onPick(label)}
            accessibilityRole="button"
            accessibilityState={{ selected: on }}>
            <Text style={[styles.chipText, on && styles.chipTextOn]}>{label}</Text>
          </Pressable>
        );
      })}
    </ScrollView>
  );
}

/** The header of a full-screen panel: a close chevron and a centered title. */
export function PanelHeader({ title, subtitle }: { title: string; subtitle?: string }) {
  // The insets come from the root: a safe area view inside a modal screen can measure 0 on iOS.
  const insets = useSafeAreaInsets();
  return (
    <View style={[styles.header, { paddingTop: 8 + insets.top }]}>
      <Pressable style={iconButton} onPress={() => router.back()} accessibilityLabel={`Close ${title}`}>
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
      <View style={iconButton} />
    </View>
  );
}

/** Previous, play/pause and next as plain glyphs, with shuffle and repeat around them unless `compact`. */
export function Transport({ compact }: { compact?: boolean }) {
  const { playing, shuffle, repeat, previous, toggle, next, toggleShuffle, cycleRepeat } = useTransport();
  return (
    <View style={[styles.transport, compact && styles.compact]}>
      {!compact && (
        <Pressable
          style={iconButton}
          onPress={toggleShuffle}
          accessibilityLabel="Shuffle"
          accessibilityState={{ selected: shuffle }}>
          <Icon name="shuffle" color={shuffle ? colors.accent : colors.muted} />
          {shuffle && <View style={styles.onDot} />}
        </Pressable>
      )}
      <Pressable style={styles.skip} onPress={previous} accessibilityLabel="Previous">
        <Glyph name="previous" size={40} />
      </Pressable>
      <Pressable style={styles.play} onPress={toggle} accessibilityLabel={playing ? 'Pause' : 'Play'}>
        <Glyph name={playing ? 'pause' : 'play'} size={58} />
      </Pressable>
      <Pressable style={styles.skip} onPress={next} accessibilityLabel="Next">
        <Glyph name="next" size={40} />
      </Pressable>
      {!compact && (
        <Pressable
          style={iconButton}
          onPress={cycleRepeat}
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
  const { item } = usePlayback();
  const { ms, shown, remaining, dragging, ratio, track } = useSeek(item);
  return (
    <View style={styles.seek}>
      <GlassSlider percent={ratio * 100} dragging={dragging} {...track} />
      <View style={styles.times}>
        <Text style={styles.time}>{ms === null ? '--:--' : clock(shown)}</Text>
        <Text style={styles.time}>{item?.is_live ? 'LIVE' : `-${clock(remaining)}`}</Text>
      </View>
    </View>
  );
}

/** Only the track takes touches so the seek and volume positions are relative to its width. */
export function GlassSlider({ percent, volume, dragging, ...props }: ViewProps & { percent: number; volume?: boolean; dragging?: boolean }) {
  const offset = `${percent}%` as const;
  const bar = volume ? styles.volumeBar : styles.seekBar;
  return (
    <View style={volume ? styles.volume : styles.track} {...props}>
      <View pointerEvents="none" style={[bar, styles.rail]} />
      <View pointerEvents="none" style={[bar, styles.fill, { width: offset, backgroundColor: volume ? colors.text : colors.accent }]} />
      {(volume || dragging) && <View pointerEvents="none" style={[styles.thumb, volume && styles.smallThumb, { left: offset }]} />}
    </View>
  );
}

const styles = StyleSheet.create({
  field: {
    height: 46,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    paddingLeft: 15,
    borderRadius: 23,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  compactField: { flex: 1, height: 40, borderRadius: 20, gap: 9, paddingLeft: 14, paddingRight: 4 },
  input: { flex: 1, minWidth: 0, height: 46, padding: 0, fontFamily: fonts.medium, fontSize: 15, color: colors.text },
  compactInput: { height: 40, fontSize: 14 },
  compactClear: { width: 36, height: 36 },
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
  onDot: { position: 'absolute', bottom: 3, width: 4, height: 4, borderRadius: 2, backgroundColor: colors.accent },
  transport: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  compact: { justifyContent: 'center', gap: 36 },
  skip: { width: 60, height: 60, alignItems: 'center', justifyContent: 'center' },
  play: { width: 68, height: 68, alignItems: 'center', justifyContent: 'center' },
  seek: { gap: 2 },
  track: { height: 26, justifyContent: 'center' },
  volume: { flex: 1, height: 28, justifyContent: 'center' },
  seekBar: { height: 6, borderRadius: 3 },
  volumeBar: { height: 4, borderRadius: 2 },
  rail: { position: 'absolute', left: 0, right: 0, backgroundColor: colors.rail },
  fill: { position: 'absolute', left: 0 },
  thumb: {
    position: 'absolute',
    width: 16,
    height: 16,
    marginLeft: -8,
    borderRadius: 8,
    backgroundColor: colors.text,
    boxShadow: '0 2px 6px rgba(0,0,0,0.4)',
  },
  smallThumb: { width: 12, height: 12, marginLeft: -6, borderRadius: 6, boxShadow: 'none' },
  times: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  time: { fontFamily: fonts.monoMedium, fontSize: 11, color: colors.muted, fontVariant: ['tabular-nums'] },
});
