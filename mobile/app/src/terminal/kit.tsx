import { Image } from 'expo-image';
import { router } from 'expo-router';
import { Fragment, useState, type ReactNode } from 'react';
import {
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
  type TextInputProps,
  type StyleProp,
  type TextStyle,
  type ViewStyle,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Icon } from '@/components/Icon';
import { INNER, useTerm } from '@/terminal/term';
import { fonts } from '@/theme';

/** Text in the cell grid: one size, and `bold` or a color for the emphasis. `lines` 0 lets it wrap. */
export function T({
  children,
  color,
  bold,
  grow,
  w,
  align,
  lines = 1,
  style,
  onPress,
}: {
  children: ReactNode;
  color?: string;
  bold?: boolean;
  grow?: boolean;
  /** The width in columns. */
  w?: number;
  align?: 'left' | 'center' | 'right';
  lines?: number;
  style?: StyleProp<TextStyle>;
  onPress?: () => void;
}) {
  const { cw, row, size, T: colors } = useTerm();
  return (
    <Text
      numberOfLines={lines}
      onPress={onPress}
      suppressHighlighting
      allowFontScaling={false}
      style={[
        { fontFamily: bold ? fonts.monoBold : fonts.mono, fontSize: size, lineHeight: row, color: color ?? colors.text, includeFontPadding: false },
        grow && styles.grow,
        w !== undefined && { width: w * cw },
        align && { textAlign: align },
        style,
      ]}>
      {children}
    </Text>
  );
}

/** One or more rows of the grid, with its children side by side. */
export function Line({
  children,
  h = 1,
  gap = 1,
  justify,
  style,
}: {
  children?: ReactNode;
  h?: number;
  gap?: number;
  justify?: ViewStyle['justifyContent'];
  style?: StyleProp<ViewStyle>;
}) {
  const { cw, row } = useTerm();
  return <View style={[styles.line, { height: row * h, gap: gap * cw, justifyContent: justify }, style]}>{children}</View>;
}

/**
 * A block of the TUI: a border with its titles in the border line. `round` is the
 * rounded border of the shell; tables, lyrics, settings and popups have the plain one.
 */
export function Block({
  title,
  right,
  round,
  grow,
  titleColor,
  line,
  bare,
  style,
  children,
}: {
  title?: string;
  right?: string;
  round?: boolean;
  grow?: boolean;
  titleColor?: string;
  line?: string;
  /** No space inside the border. */
  bare?: boolean;
  style?: StyleProp<ViewStyle>;
  children?: ReactNode;
}) {
  const { cw, row, T: colors } = useTerm();
  const half = row / 2;
  const label = { position: 'absolute', paddingHorizontal: cw, backgroundColor: colors.bg } as const;
  // The two texts in the top border share its columns; a long text on the right leaves the title at least half.
  const room = INNER - 1;
  const rightCols = right ? Math.min(right.length, Math.max(room - (title?.length ?? 0), Math.floor(room / 2))) : 0;
  return (
    <View style={[{ marginVertical: half, marginHorizontal: cw / 2 }, grow && styles.grow, style]}>
      <View pointerEvents="none" style={[StyleSheet.absoluteFill, { borderWidth: 1, borderColor: line ?? colors.border, borderRadius: round ? 6 : 0 }]} />
      {!!title && (
        <T color={titleColor ?? colors.dim} style={[label, { top: -half, left: cw / 2, maxWidth: (room - rightCols + (right ? 0 : 3)) * cw }]}>
          {title}
        </T>
      )}
      {!!right && (
        <T color={colors.hint} style={[label, { top: -half, right: cw / 2, maxWidth: (rightCols + 2) * cw }]}>
          {right}
        </T>
      )}
      <View style={[grow && styles.grow, !bare && { paddingVertical: half, paddingHorizontal: cw * 1.5 }]}>{children}</View>
    </View>
  );
}

/** A button of the TUI, `[Label]`, two rows high for a finger. `focus` draws it in reverse video. */
export function Key({
  label,
  onPress,
  on,
  focus,
  disabled,
  hint,
}: {
  label: string;
  onPress?: () => void;
  on?: boolean;
  focus?: boolean;
  disabled?: boolean;
  hint?: string;
}) {
  const { row, T: colors } = useTerm();
  return (
    <Pressable
      onPress={onPress}
      disabled={disabled}
      accessibilityRole="button"
      accessibilityLabel={hint ?? label}
      accessibilityState={on === undefined ? { disabled: !!disabled } : { selected: on, disabled: !!disabled }}
      style={({ pressed }) => [{ height: row * 2, justifyContent: 'center' }, pressed && styles.pressed]}>
      {focus ? (
        <T bold color={colors.bg} style={{ backgroundColor: colors.sel }}>
          [{label}]
        </T>
      ) : (
        <T color={colors.dim}>
          [
          <T bold={on} color={on ? colors.sel : disabled ? colors.dim : colors.text}>
            {label}
          </T>
          ]
        </T>
      )}
    </Pressable>
  );
}

/** A list row of two lines: a name, then what it is. `playing` marks the one that plays. */
export function Item({
  name,
  meta,
  playing,
  onPress,
  hint,
  children,
}: {
  name: string;
  meta?: string;
  playing?: boolean;
  onPress?: () => void;
  hint?: string;
  children?: ReactNode;
}) {
  const { cw, row, T: colors } = useTerm();
  return (
    <View style={styles.line}>
      <Pressable
        onPress={onPress}
        disabled={!onPress}
        accessibilityRole="button"
        accessibilityLabel={hint ?? name}
        style={({ pressed }) => [styles.grow, { height: row * 2, justifyContent: 'center' }, pressed && styles.pressed]}>
        <Line gap={0}>
          {playing && (
            <T w={2} color={colors.active}>
              ▶
            </T>
          )}
          <T grow bold={playing} color={playing ? colors.active : colors.text}>
            {name}
          </T>
        </Line>
        {meta !== undefined && (
          <Line gap={0} style={playing && { paddingLeft: 2 * cw }}>
            <T grow color={colors.dim}>
              {meta}
            </T>
          </Line>
        )}
      </Pressable>
      {children}
    </View>
  );
}

/** A row of the track table: the title and the length, then the artists. The playing row is in reverse video. */
export function Track({
  title,
  artists,
  length,
  rank,
  playing,
  liked,
  onPress,
  onMore,
}: {
  title: string;
  artists: string;
  length: string;
  rank?: number;
  playing?: boolean;
  liked?: boolean;
  onPress: () => void;
  onMore?: () => void;
}) {
  const { cw, row, size, T: colors } = useTerm();
  const lead = rank === undefined ? 2 : 3;
  const ink = playing ? colors.bg : colors.text;
  return (
    <Line h={2}>
      <Pressable
        onPress={onPress}
        onLongPress={onMore}
        accessibilityRole="button"
        accessibilityLabel={title}
        accessibilityState={{ selected: !!playing }}
        style={({ pressed }) => [styles.grow, { height: row * 2 }, pressed && styles.pressed]}>
        <Line gap={0} style={playing && { backgroundColor: colors.sel }}>
          <T w={lead} align="center" color={playing ? colors.bg : colors.dim}>
            {playing ? '▶' : (rank ?? '')}
          </T>
          <T grow bold={playing} color={ink}>
            {title}
          </T>
          <T w={6} align="right" bold={playing} color={ink}>
            {length}
          </T>
        </Line>
        <Line gap={0}>
          <View style={{ width: lead * cw, alignItems: 'center' }}>{liked && <Icon name="heart" size={size * 0.8} color={playing ? colors.active : colors.dim} />}</View>
          <T grow color={playing ? colors.active : colors.dim}>
            {artists}
          </T>
        </Line>
      </Pressable>
      {onMore && <Key label="..." hint={`More for ${title}`} onPress={onMore} />}
    </Line>
  );
}

const DOT_ROWS = [0, 1, 2, 3];

/**
 * The line gauge of the TUI playbar. A filled cell has all eight dots of a Braille cell,
 * and the other cells keep the top and the bottom dots. The font has no Braille glyphs,
 * so each row of dots is a line of bullets at half the size.
 */
export function Gauge({ cols, done }: { cols: number; done: number }) {
  const { cw, row, size, T: colors } = useTerm();
  const pitch = row / 5;
  const dots = '•'.repeat(cols * 2);
  const dot = (index: number, color: string) => (
    <Text
      key={index}
      numberOfLines={1}
      ellipsizeMode="clip"
      allowFontScaling={false}
      style={{
        position: 'absolute',
        left: 0,
        width: cols * cw * 2,
        top: pitch * (index + 1) - row / 2,
        height: row,
        fontFamily: fonts.monoBold,
        fontSize: size / 2,
        lineHeight: row,
        color,
        includeFontPadding: false,
      }}>
      {dots}
    </Text>
  );
  const filled = Math.round(cols * Math.min(1, Math.max(0, done)));
  return (
    <View
      style={{ width: cols * cw, height: row, overflow: 'hidden' }}
      accessible
      accessibilityRole="progressbar"
      accessibilityLabel="Progress"
      accessibilityValue={{ min: 0, max: 100, now: Math.round(done * 100) }}>
      {/* The dots are a drawing: a screen reader gets the value, not the bullets. */}
      <View style={StyleSheet.absoluteFill} importantForAccessibility="no-hide-descendants" accessibilityElementsHidden>
        {dot(0, colors.border)}
        {dot(3, colors.border)}
        <View style={{ position: 'absolute', left: 0, top: 0, width: filled * cw, height: row, overflow: 'hidden', backgroundColor: colors.bg }}>
          {DOT_ROWS.map((index) => dot(index, colors.prog))}
        </View>
      </View>
    </View>
  );
}

/** A rule with a label in it, as ` Up next ───` in the Now Playing panel of the TUI. */
export function Rule({ label }: { label: string }) {
  const { T: colors } = useTerm();
  return (
    <Line>
      <T color={colors.dim}>{label}</T>
      <View style={[styles.grow, { height: 1, backgroundColor: colors.border }]} />
    </Line>
  );
}

/** The Home banner of the TUI: `src/core/banner.rs` as a mask that takes the banner color. */
export function Banner() {
  const { cw, row, T: colors } = useTerm();
  const width = INNER * cw;
  return (
    <View style={[styles.banner, { height: row * 4 }]} accessibilityRole="image" accessibilityLabel="spotatui">
      <Image
        source={require('../../assets/images/terminal-banner.png')}
        tintColor={colors.banner}
        contentFit="fill"
        style={{ width, height: (width * 215) / 1053 }}
      />
    </View>
  );
}

/** The root of a screen: the ground color and the space of the status bar. */
export function Screen({ children, bottom }: { children: ReactNode; bottom?: boolean }) {
  const { T: colors } = useTerm();
  const insets = useSafeAreaInsets();
  return <View style={[styles.grow, { backgroundColor: colors.bg, paddingTop: insets.top, paddingBottom: bottom ? insets.bottom : 0 }]}>{children}</View>;
}

/** Back for pushed screens, Close for player panels. */
export function TopRow({ title, close, right }: { title?: string; close?: string; right?: ReactNode }) {
  const { cw } = useTerm();
  return (
    <Line h={2} gap={title ? 2 : 0} style={{ paddingHorizontal: 2 * cw }}>
      <Key label={close ? '↓ Close' : '← Back'} onPress={() => router.back()} hint={close ? `Close ${close}` : 'Back'} />
      {title && <T bold grow>{title}</T>}
      {right && <View style={[styles.line, { marginLeft: 'auto', gap: cw }]}>{right}</View>}
    </Line>
  );
}

/** A text field in the grid, with an optional clear key. */
export function Field({ label = '>', clear, ...input }: TextInputProps & { label?: string; clear?: string }) {
  const { row, size, T: colors } = useTerm();
  return (
    <Line h={2}>
      <T color={colors.dim}>{label}</T>
      <TextInput
        style={[styles.grow, { height: row * 2, padding: 0, fontFamily: fonts.mono, fontSize: size, color: colors.text }]}
        placeholderTextColor={colors.dim}
        selectionColor={colors.sel}
        cursorColor={colors.sel}
        allowFontScaling={false}
        autoCorrect={false}
        autoCapitalize="none"
        returnKeyType="done"
        {...input}
      />
      {!!clear && !!input.value && <Key label="Clear" hint={clear} onPress={() => input.onChangeText?.('')} />}
    </Line>
  );
}

/** A popup of the TUI: a plain block in the selected color over the screen. A touch outside closes it. */
export function Popup({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const { cw, T: colors } = useTerm();
  return (
    <View style={styles.popup}>
      <Pressable style={StyleSheet.absoluteFill} onPress={onClose} accessibilityRole="button" accessibilityLabel="Close" />
      <View style={{ marginHorizontal: cw, backgroundColor: colors.bg }}>
        <Block title={title} titleColor={colors.sel} line={colors.sel}>
          {children}
        </Block>
      </View>
    </View>
  );
}

/** One choice of a popup. The chosen one has the mark and the reverse video of the TUI. `meta` is a second line. */
export function Choice({ label, meta, on, onPress }: { label: string; meta?: string; on?: boolean; onPress: () => void }) {
  const { cw, row, T: colors } = useTerm();
  return (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityState={{ selected: !!on }}
      style={({ pressed }) => [{ height: row * 2, justifyContent: 'center' }, pressed && styles.pressed]}>
      <Line gap={0} style={on && { backgroundColor: colors.sel, marginHorizontal: -cw, paddingHorizontal: cw }}>
        <T w={2} color={colors.bg}>
          {on ? '▶' : ''}
        </T>
        <T grow bold={on} color={on ? colors.bg : colors.text}>
          {label}
        </T>
      </Line>
      {meta !== undefined && (
        <Line gap={0} style={{ paddingLeft: 2 * cw }}>
          <T grow color={on ? colors.active : colors.dim}>
            {meta}
          </T>
        </Line>
      )}
    </Pressable>
  );
}

export type FilterProps<Name extends string> = { options: readonly Name[]; value: Name; onPick: (name: Name) => void };

/**
 * The filters of a list as the Tabs widget of the TUI: the labels with a line between them, one cell for each line.
 * Labels that are wider than a block scroll, and a mark at an end of the row shows that more labels are on that side.
 */
export function TermFilters<Name extends string>({ options, value, onPick }: FilterProps<Name>) {
  const { cw, row, T: colors } = useTerm();
  const [left, setLeft] = useState(false);
  const [right, setRight] = useState(true);
  const labels = (
    <Line h={2} gap={0}>
      {options.map((each, index) => {
        const on = each === value;
        return (
          <Fragment key={each}>
            {index > 0 && (
              <View style={{ width: cw, alignItems: 'center' }}>
                <View style={{ width: 1, height: row, backgroundColor: colors.border }} />
              </View>
            )}
            <Pressable
              onPress={() => onPick(each)}
              accessibilityRole="button"
              accessibilityState={{ selected: on }}
              style={{ height: row * 2, justifyContent: 'center' }}>
              <T bold={on} color={on ? colors.sel : colors.text}>
                {each}
              </T>
            </Pressable>
          </Fragment>
        );
      })}
    </Line>
  );
  if (options.reduce((cols, each) => cols + each.length, options.length - 1) <= INNER) return labels;
  return (
    <Line h={2} gap={0}>
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        style={styles.grow}
        scrollEventThrottle={64}
        onScroll={({ nativeEvent: at }) => {
          setLeft(at.contentOffset.x > 1);
          setRight(at.contentOffset.x + at.layoutMeasurement.width < at.contentSize.width - 1);
        }}>
        {labels}
      </ScrollView>
      {left && (
        <T w={2} color={colors.dim} style={{ position: 'absolute', left: 0, backgroundColor: colors.bg }}>
          ◂
        </T>
      )}
      <T w={2} align="right" color={colors.dim}>
        {right ? '▸' : ''}
      </T>
    </Line>
  );
}

/** A scroll area that is a whole number of rows high, so no row is cut at its edge. Give the list in it `snapToInterval`. */
export function Fit({ children, rows = 1 }: { children: ReactNode; rows?: number }) {
  const { row } = useTerm();
  const [height, setHeight] = useState(0);
  const step = row * rows;
  return (
    <View style={styles.grow} onLayout={(event) => setHeight(event.nativeEvent.layout.height)}>
      <View style={height ? { height: Math.floor(height / step) * step } : styles.grow}>{children}</View>
    </View>
  );
}

/** Pushes what comes after it to the end of a line. */
export function Spacer() {
  return <View style={styles.grow} />;
}

const styles = StyleSheet.create({
  grow: { flex: 1, minWidth: 0, minHeight: 0 },
  line: { flexDirection: 'row', alignItems: 'center' },
  pressed: { opacity: 0.5 },
  banner: { justifyContent: 'center' },
  popup: { flex: 1, justifyContent: 'center', backgroundColor: 'rgba(0,0,0,0.6)' },
});
