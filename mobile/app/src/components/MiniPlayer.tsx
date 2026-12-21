import { router } from 'expo-router';
import { NativeTabs } from 'expo-router/unstable-native-tabs';
import { ActivityIndicator, Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Glyph } from '@/components/Glyph';
import { useLiveLine } from '@/components/LiveLine';
import { Icon } from '@/components/Icon';
import { Line, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { useElapsed, usePlayback, useTransport } from '@/playback';
import { colors, fonts, iconButton } from '@/theme';

/** iOS 26 and later float the tab bar over the screen and give the bar above it a slot of its own. */
export const FLOATING_TABS = Platform.OS === 'ios' && parseInt(String(Platform.Version), 10) >= 26;

/** The tab bar an earlier iOS draws over the bottom of a tab screen, without the home indicator. */
const IOS_TAB_BAR = 49;

/**
 * The glass bar above the tabs: the playing track, the line that is sung now, pause and next.
 * A screen without tabs passes `edge`, so the bar clears the system navigation instead.
 */
export function MiniPlayer({ edge }: { edge?: boolean }) {
  const insets = useSafeAreaInsets();
  const { item, shown } = usePlayback();
  // With floating tabs the tab layout shows `MiniPlayerAccessory` in place of this bar.
  if (!shown || (!edge && FLOATING_TABS)) return null;
  const covered = edge ? insets.bottom : Platform.OS === 'ios' ? IOS_TAB_BAR + insets.bottom : 0;
  return (
    <Glass solid style={[styles.bar, { bottom: 8 + covered }]}>
      <Row />
      {item && <MiniProgress duration={item.duration_ms} />}
    </Glass>
  );
}

/** The same bar as the accessory iOS 26 floats above its tab bar; `inline` is the narrow slot beside a minimized tab bar. */
export function MiniPlayerAccessory() {
  const inline = NativeTabs.BottomAccessory.usePlacement() === 'inline';
  return (
    <View style={styles.accessory}>
      <Row compact={inline} />
    </View>
  );
}

function Row({ compact }: { compact?: boolean }) {
  const { item, shown } = usePlayback();
  const { playing, toggle, next } = useTransport();
  if (!shown) return null;
  return (
    <>
      <MiniTrack compact={compact} />
      {!item ? (
        <ActivityIndicator style={iconButton} color={colors.muted} accessibilityLabel="Reconnecting" />
      ) : (
        <Pressable
          style={iconButton}
          onPress={toggle}
          accessibilityRole="button"
          accessibilityLabel={playing ? 'Pause' : 'Play'}>
          <Glyph name={playing ? 'pause' : 'play'} size={30} />
        </Pressable>
      )}
      {item && !compact && (
        <Pressable style={iconButton} onPress={next} accessibilityRole="button" accessibilityLabel="Next">
          <Glyph name="next" size={28} />
        </Pressable>
      )}
    </>
  );
}

/** The preview during reconnection is readable but cannot open the player. */
export function MiniTrack({ compact, showArtists }: { compact?: boolean; showArtists?: boolean }) {
  const term = useTerminal();
  const { item, shown, playback } = usePlayback();
  if (!shown) return null;
  const artists = shown.artists.join(', ');
  const subtitle = showArtists ? <T>{artists}</T> : <SecondLine artists={artists} />;
  return (
    <Pressable
      style={!term && styles.track}
      disabled={!item}
      onPress={() => router.navigate('/now-playing')}
      accessibilityRole={item ? 'button' : 'text'}
      accessibilityLabel={item ? `Now playing: ${item.title}` : `Reconnecting, last played ${shown.title}`}>
      {term ? (
        <>
          <Line gap={0}>
            {!!playback?.liked && (
              <View style={{ width: 2 * term.cw }}><Icon name="heart" size={term.size * 0.8} color={term.T.sel} /></View>
            )}
            <T grow bold color={term.T.sel}>{shown.title}</T>
          </Line>
          {subtitle}
        </>
      ) : (
        <>
          <Cover uri={shown.image_url} size={compact ? 30 : 42} radius={compact ? 7 : 10} />
          <View style={styles.words}>
            <Text style={styles.title} numberOfLines={1}>{shown.title}</Text>
            {subtitle}
          </View>
        </>
      )}
    </Pressable>
  );
}

/** Only this line re-renders as the words change. */
function SecondLine({ artists }: { artists: string }) {
  const term = useTerminal();
  const live = useLiveLine();
  const text = live?.line ?? artists;
  if (term) return <T color={live ? term.T.lyric : term.T.text}>{text}</T>;
  return (
    <Text style={[styles.line, !!live && styles.live]} numberOfLines={1}>
      {text}
    </Text>
  );
}

/** The line under the bar: the only part that follows the position. */
function MiniProgress({ duration }: { duration: number }) {
  const ms = useElapsed();
  const progress = ms !== null && duration > 0 ? Math.min(1, ms / duration) : 0;
  return (
    <View style={styles.rail}>
      <View style={[styles.fill, { width: `${progress * 100}%` }]} />
    </View>
  );
}

const styles = StyleSheet.create({
  bar: {
    position: 'absolute',
    left: 12,
    right: 12,
    height: 58,
    flexDirection: 'row',
    alignItems: 'center',
    paddingLeft: 8,
    paddingRight: 2,
    borderRadius: 20,
  },
  accessory: { flex: 1, flexDirection: 'row', alignItems: 'center', paddingLeft: 10, paddingRight: 2 },
  track: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 11 },
  words: { flex: 1, minWidth: 0, gap: 1 },
  title: { fontFamily: fonts.semibold, fontSize: 14, color: colors.text },
  line: { fontFamily: fonts.medium, fontSize: 12.5, color: colors.muted },
  live: { color: colors.text },
  rail: { position: 'absolute', left: 14, right: 14, bottom: 0, height: 2, backgroundColor: colors.rail },
  fill: { height: '100%', backgroundColor: colors.accent },
});

/** The space a scroll view leaves free under its content for the mini player. */
export const MINI_PLAYER_SPACE = 84;

/** The same space in a tab screen. With floating tabs the mini player is not in the screen, and iOS adds the space of its bars itself. */
export const TAB_SCREEN_SPACE = FLOATING_TABS ? 0 : MINI_PLAYER_SPACE;
