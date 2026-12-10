import { router } from 'expo-router';
import { useCallback, useEffect, useRef } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { LyricLine } from '@gui/bindings/LyricLine';
import { activeLyric } from '@gui/roomModel';

import { Backdrop } from '@/components/Backdrop';
import { SeekBar, Transport } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Icon } from '@/components/Icon';
import { useChannel } from '@/core-context';
import { usePlayback, usePositionSelect } from '@/playback';
import { colors, fonts, TOUCH, type } from '@/theme';

/** One empty list for every render without lyrics, so the hooks see no change. */
const NO_LINES: LyricLine[] = [];

/** The lyrics: the glass panel of the player grown to the top, with the current line filled as it is sung. */
export default function LyricsScreen() {
  const lyrics = useChannel('lyrics');
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const found = lyrics?.status === 'found';
  const lines = found ? lyrics.lines : NO_LINES;
  const synced = found && lyrics.synced;
  const select = useCallback((ms: number | null) => (synced && ms !== null ? activeLyric(lines, ms) : -1), [synced, lines]);
  const current = usePositionSelect(select);
  const scroll = useRef<ScrollView>(null);
  const offsets = useRef<number[]>([]);
  // Keep the current line a quarter of the way down the panel.
  const reveal = useCallback((y: number | undefined) => {
    if (y !== undefined) scroll.current?.scrollTo({ y: Math.max(0, y - 110), animated: true });
  }, []);
  useEffect(() => reveal(offsets.current[current]), [current, reveal]);
  const message = note(lyrics?.status, synced, lines.length);
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url} dark />
      <View style={[styles.header, { paddingTop: insets.top + 6 }]}>
        <Cover uri={item?.image_url} size={46} radius={9} />
        <View style={styles.words}>
          <Text style={styles.title} numberOfLines={1}>
            {item?.title ?? 'Lyrics'}
          </Text>
          {!!item && (
            <Text style={styles.artist} numberOfLines={1}>
              {item.artists.join(', ')}
            </Text>
          )}
        </View>
        <Pressable style={styles.close} onPress={() => router.back()} accessibilityLabel="Close lyrics">
          <Icon name="down" size={22} />
        </Pressable>
      </View>
      <Glass style={[styles.deck, { top: insets.top + 68, bottom: Math.max(insets.bottom, 12) + 10 }]}>
        <ScrollView ref={scroll} contentContainerStyle={styles.lines} showsVerticalScrollIndicator={false}>
          {!!message && <Text style={[type.body, styles.note]}>{message}</Text>}
          {lines.map((line, index) => {
            const text = line.text || '♪';
            // The first layout comes after the first effect, so the current line scrolls into view from here too.
            const layout = (y: number) => {
              offsets.current[index] = y;
              if (index === current) reveal(y);
            };
            return (
              <Text
                key={index}
                onLayout={(event) => layout(event.nativeEvent.layout.y)}
                style={[styles.line, current >= 0 && index !== current && (index < current ? styles.past : styles.future)]}>
                {text}
              </Text>
            );
          })}
        </ScrollView>
        <View style={styles.footer}>
          <SeekBar />
          <Transport compact />
        </View>
      </Glass>
    </View>
  );
}

/** What the page says instead of, or above, the lines. */
function note(status: string | undefined, synced: boolean, count: number): string | null {
  if (status === 'loading' || status === 'not_started' || status === undefined) return 'Looking for lyrics…';
  if (status === 'not_found' || count === 0) return 'No lyrics for this song.';
  if (!synced) return 'These lyrics are not synced to the song.';
  return null;
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  header: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingLeft: 24, paddingRight: 14 },
  words: { flex: 1, minWidth: 0, gap: 1 },
  title: { fontFamily: fonts.bold, fontSize: 15, color: colors.text },
  artist: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  close: {
    width: TOUCH,
    height: TOUCH,
    borderRadius: TOUCH / 2,
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  deck: { position: 'absolute', left: 10, right: 10, borderRadius: 38 },
  lines: { gap: 18, paddingHorizontal: 20, paddingTop: 22, paddingBottom: 60 },
  note: { color: colors.muted },
  line: { fontFamily: fonts.extrabold, fontSize: 28, lineHeight: 33, letterSpacing: -0.67, color: colors.text },
  past: { color: 'rgba(255,255,255,0.28)' },
  future: { color: 'rgba(255,255,255,0.42)' },
  footer: { gap: 2, paddingHorizontal: 20, paddingTop: 6, paddingBottom: 6 },
});
