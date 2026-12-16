import { router } from 'expo-router';
import { NativeTabs } from 'expo-router/unstable-native-tabs';
import { ActivityIndicator, Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Glyph } from '@/components/Glyph';
import { useLiveLine } from '@/components/LiveLine';
import { useSend } from '@/core-context';
import { useElapsed, usePlayback } from '@/playback';
import { colors, fonts, TOUCH } from '@/theme';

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
  const { item, playback } = usePlayback();
  // With floating tabs the tab layout shows `MiniPlayerAccessory` in place of this bar.
  if ((!item && !playback?.preview) || (!edge && FLOATING_TABS)) return null;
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
  const send = useSend();
  const { item, playback } = usePlayback();
  const shown = item ?? playback?.preview;
  if (!shown) return null;
  return (
    <>
      <Pressable
        style={styles.track}
        disabled={!item}
        onPress={() => router.push('/now-playing')}
        accessibilityRole={item ? 'button' : 'text'}
        accessibilityLabel={item ? `Now playing: ${item.title}` : `Reconnecting, last played ${shown.title}`}>
        <Cover uri={shown.image_url} size={compact ? 30 : 42} radius={compact ? 7 : 10} />
        <View style={styles.words}>
          <Text style={styles.title} numberOfLines={1}>
            {shown.title}
          </Text>
          <SecondLine artists={shown.artists.join(', ')} />
        </View>
      </Pressable>
      {!item ? (
        <ActivityIndicator style={styles.button} color={colors.muted} accessibilityLabel="Reconnecting" />
      ) : (
        <Pressable
          style={styles.button}
          onPress={() => send('TogglePlayback')}
          accessibilityRole="button"
          accessibilityLabel={item.is_playing ? 'Pause' : 'Play'}>
          <Glyph name={item.is_playing ? 'pause' : 'play'} size={30} />
        </Pressable>
      )}
      {item && !compact && (
        <Pressable style={styles.button} onPress={() => send('NextTrack')} accessibilityRole="button" accessibilityLabel="Next">
          <Glyph name="next" size={28} />
        </Pressable>
      )}
    </>
  );
}

/** The line that is sung now when the song has synced lyrics, the artists when it has none. */
function SecondLine({ artists }: { artists: string }) {
  const live = useLiveLine();
  return (
    <Text style={[styles.line, !!live && styles.live]} numberOfLines={1}>
      {live ? live.line : artists}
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
  button: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  rail: { position: 'absolute', left: 14, right: 14, bottom: 0, height: 2, backgroundColor: colors.rail },
  fill: { height: '100%', backgroundColor: colors.accent },
});

/** The space a scroll view leaves free under its content for the mini player. */
export const MINI_PLAYER_SPACE = 84;

/** The same space in a tab screen. With floating tabs the mini player is not in the screen, and iOS adds the space of its bars itself. */
export const TAB_SCREEN_SPACE = FLOATING_TABS ? 0 : MINI_PLAYER_SPACE;
