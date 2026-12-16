import { router } from 'expo-router';
import { useEffect, useState, type ReactElement, type ReactNode, type Ref } from 'react';
import {
  Animated,
  FlatList,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  useWindowDimensions,
  View,
  type FlatListProps,
  type ListRenderItem,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Backdrop, CoverHero } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Glass } from '@/components/Glass';
import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { MINI_PLAYER_SPACE, MiniPlayer } from '@/components/MiniPlayer';
import { colors, fonts, TOUCH } from '@/theme';

// Animated inspects arrays and nested objects for animated values. Let the
// FlatList read the rows after that pass, forwarding its native scroll ref.
type RowsProps<T> = Omit<FlatListProps<T>, 'data'> & { getRows: () => T[]; ref?: Ref<FlatList<T>> };
function Rows<T>({ getRows, ...props }: RowsProps<T>) {
  return <FlatList {...props} data={getRows()} />;
}
const AnimatedList = Animated.createAnimatedComponent(Rows) as typeof Rows;

/** The gap between the glass sheet and the screen edges before a scroll. */
const INSET = 10;
/** How far the sheet goes above the screen after a scroll, so its round corners are out of view. */
const LIFT = 44;
// Android can reuse the panel as one layer while it moves. Include the
// shadow outside its bounds or the layer clips the top and side fades.
const SHADOW = Platform.OS === 'android' ? 72 : 0;

/**
 * An album or a playlist. The cover is the top of the screen, and a glass sheet holds
 * the name, the play buttons and the rows. On a scroll the sheet goes up and fills the
 * screen: the cover stays only as the blurred background, and a bar keeps the name
 * and a play button.
 */
export function Collection<T>({
  image,
  art,
  title,
  byline,
  meta,
  action,
  playing,
  canPlay,
  onPlay,
  shuffle,
  onShuffle,
  tools,
  data,
  renderItem,
  keyExtractor,
  onEndReached,
  footer,
}: {
  image: string | null;
  /** Shown as the top of the screen when there is no cover. */
  art?: ReactElement;
  title: string;
  byline?: ReactNode;
  meta?: string;
  action?: ReactNode;
  playing: boolean;
  canPlay: boolean;
  onPlay: () => void;
  shuffle: boolean;
  onShuffle: () => void;
  tools?: ReactNode;
  data: T[];
  renderItem: ListRenderItem<T>;
  keyExtractor: (item: T, index: number) => string;
  onEndReached?: () => void;
  footer?: ReactElement | null;
}) {
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const [scrollY] = useState(() => new Animated.Value(0));
  const [collapsed, setCollapsed] = useState(false);
  const hero = Math.round(height * 0.51);
  const top = Math.round(height * 0.345);
  const bar = insets.top + 52;
  // The bar's play button takes touches only when it shows.
  useEffect(() => {
    const id = scrollY.addListener(({ value }) => setCollapsed(value > top - bar));
    return () => scrollY.removeListener(id);
  }, [scrollY, top, bar]);
  const clamp = { extrapolate: 'clamp' as const };
  const sheetY = scrollY.interpolate({ inputRange: [0, top + LIFT], outputRange: [top, -LIFT], ...clamp });
  const sheetX = scrollY.interpolate({ inputRange: [0, top], outputRange: [(width - 2 * INSET) / width, 1], ...clamp });
  const heroOpacity = scrollY.interpolate({ inputRange: [0, top * 0.8], outputRange: [1, 0], ...clamp });
  const barOpacity = scrollY.interpolate({ inputRange: [top - bar - 30, top - bar + 10], outputRange: [0, 1], ...clamp });
  return (
    <View style={styles.screen}>
      <Backdrop uri={image} dark />
      <Animated.View style={[styles.hero, { height: hero, opacity: heroOpacity }]} pointerEvents="none">
        {image ? <CoverHero uri={image} height={hero} /> : art}
      </Animated.View>
      <View style={styles.shade} pointerEvents="none" />
      <Animated.View
        pointerEvents="none"
        renderToHardwareTextureAndroid
        style={[styles.sheet, { height: height + LIFT + 2 * SHADOW, transform: [{ translateY: sheetY }, { scaleX: sheetX }] }]}>
        <Glass style={styles.glass} />
      </Animated.View>
      <AnimatedList
        getRows={() => data}
        renderItem={renderItem}
        keyExtractor={keyExtractor}
        onEndReached={onEndReached}
        // The default prepares about 170 rows ahead, which keeps the JS thread busy for seconds on a slow phone.
        initialNumToRender={6}
        windowSize={9}
        scrollEventThrottle={16}
        keyboardShouldPersistTaps="handled"
        onScroll={Animated.event([{ nativeEvent: { contentOffset: { y: scrollY } } }], { useNativeDriver: true })}
        contentContainerStyle={{ paddingTop: top, paddingBottom: MINI_PLAYER_SPACE + insets.bottom + 16 }}
        ListHeaderComponent={
          <View style={styles.head}>
            <View style={styles.titleRow}>
              <Text style={styles.title} numberOfLines={2}>
                {title}
              </Text>
              {action}
            </View>
            {byline}
            {!!meta && <Text style={styles.meta}>{meta}</Text>}
            <View style={styles.cta}>
              <Pressable
                style={[styles.pill, styles.play]}
                disabled={!canPlay}
                onPress={onPlay}
                accessibilityRole="button"
                accessibilityLabel={playing ? `Pause ${title}` : `Play ${title}`}>
                <Glyph name={playing ? 'pause' : 'play'} size={20} color={colors.onLight} />
                <Text style={[styles.pillText, styles.playText]}>{playing ? 'Pause' : 'Play'}</Text>
              </Pressable>
              <Pressable
                style={[styles.pill, styles.shuffle]}
                onPress={onShuffle}
                accessibilityRole="button"
                accessibilityLabel="Shuffle"
                accessibilityState={{ selected: shuffle }}>
                <Icon name="shuffle" size={18} color={shuffle ? colors.accent : colors.text} />
                <Text style={[styles.pillText, shuffle && styles.on]}>Shuffle</Text>
              </Pressable>
            </View>
            {tools}
          </View>
        }
        ListFooterComponent={footer}
      />
      <BottomShade />
      <Animated.View pointerEvents="none" style={[styles.barBack, { height: bar, opacity: barOpacity }]} />
      <View style={[styles.bar, { paddingTop: insets.top + 2 }]} pointerEvents="box-none">
        <Pressable style={styles.icon} onPress={() => router.back()} accessibilityLabel="Back">
          <Icon name="back" size={24} />
        </Pressable>
        <Animated.Text style={[styles.barTitle, { opacity: barOpacity }]} numberOfLines={1}>
          {title}
        </Animated.Text>
        <Animated.View style={{ opacity: barOpacity }} pointerEvents={collapsed ? 'auto' : 'none'}>
          <Pressable
            style={styles.barPlay}
            disabled={!canPlay}
            onPress={onPlay}
            accessibilityLabel={playing ? `Pause ${title}` : `Play ${title}`}>
            <Glyph name={playing ? 'pause' : 'play'} size={18} color={colors.onLight} />
          </Pressable>
        </Animated.View>
      </View>
      <MiniPlayer edge />
    </View>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  hero: { position: 'absolute', top: 0, left: 0, right: 0 },
  shade: {
    position: 'absolute',
    top: 0,
    left: 0,
    right: 0,
    height: 120,
    experimental_backgroundImage: 'linear-gradient(180deg, rgba(16,17,28,0.5), rgba(16,17,28,0))',
  },
  sheet: { position: 'absolute', top: -SHADOW, left: -SHADOW, right: -SHADOW, padding: SHADOW },
  glass: { flex: 1, borderTopLeftRadius: 36, borderTopRightRadius: 36 },
  head: { paddingHorizontal: INSET + 20, paddingTop: 22, paddingBottom: 8, gap: 6 },
  titleRow: { flexDirection: 'row', alignItems: 'flex-start', gap: 8 },
  title: { flex: 1, fontFamily: fonts.extrabold, fontSize: 25, lineHeight: 28, letterSpacing: -0.7, color: colors.text },
  meta: { marginTop: 2, fontFamily: fonts.monoMedium, fontSize: 10.5, letterSpacing: 1.05, color: colors.muted },
  cta: { flexDirection: 'row', gap: 10, marginTop: 12, marginBottom: 6 },
  pill: { flex: 1, height: 46, borderRadius: 23, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8 },
  play: { backgroundColor: colors.text },
  shuffle: { backgroundColor: colors.tile, borderWidth: 1, borderColor: colors.tileBorder },
  pillText: { fontFamily: fonts.bold, fontSize: 15, color: colors.text },
  playText: { color: colors.onLight },
  on: { color: colors.accent },
  barBack: {
    position: 'absolute',
    top: 0,
    left: 0,
    right: 0,
    backgroundColor: colors.bar,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: colors.glassBorder,
  },
  bar: { position: 'absolute', top: 0, left: 0, right: 0, flexDirection: 'row', alignItems: 'center', paddingLeft: 6, paddingRight: 14, gap: 4 },
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  barTitle: { flex: 1, textAlign: 'center', fontFamily: fonts.bold, fontSize: 16, letterSpacing: -0.16, color: colors.text },
  barPlay: { width: 38, height: 38, borderRadius: 19, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.text },
});
