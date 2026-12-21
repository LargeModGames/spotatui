import { router } from 'expo-router';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { GlassScreen } from '@/components/Backdrop';
import { SeekBar, Transport } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Icon } from '@/components/Icon';
import { useLyrics } from '@/components/LiveLine';
import { usePlayback } from '@/playback';
import { Block, Fit, Screen, T, TopRow } from '@/terminal/kit';
import { Footer } from '@/terminal/Playbar';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton, TOUCH, type } from '@/theme';

export default function LyricsScreen() {
  const term = useTerminal();
  const { status, lines, current, synced } = useLyrics();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [viewport, setViewport] = useState(0);
  const scroll = useRef<ScrollView>(null);
  const offsets = useRef<number[]>([]);
  // Center the active line on the cell grid. Glass keeps it near the top of the panel.
  const row = term?.row;
  const reveal = useCallback((offset: number | undefined) => {
    if (offset === undefined) return;
    const y = row ? Math.round((offset - viewport / 2) / row + 1) * row : offset - 110;
    scroll.current?.scrollTo({ y: Math.max(0, y), animated: true });
  }, [row, viewport]);
  useEffect(() => reveal(offsets.current[current]), [current, reveal]);
  const message = note(status, synced, lines.length);
  const lyrics = (
    <ScrollView
      ref={scroll}
      snapToInterval={row}
      contentContainerStyle={!term && styles.lines}
      showsVerticalScrollIndicator={false}
      onLayout={term ? (event) => setViewport(event.nativeEvent.layout.height) : undefined}>
      {!!message && (term ? <T lines={0} align="center" color={term.T.dim}>{message}</T> : <Text style={[type.body, styles.note]}>{message}</Text>)}
      {lines.map((line, index) => {
        const text = line.text || '♪';
        const now = index === current;
        // The initial layout follows the first effect, so reveal the active line here too.
        return (
          <View key={index} onLayout={(event) => {
            const y = event.nativeEvent.layout.y;
            offsets.current[index] = y;
            if (now) reveal(y);
          }}>
            {term ? (
              <T lines={0} align="center" bold={now} color={now ? term.T.lyric : term.T.dim}>{text}</T>
            ) : (
              <Text style={[styles.line, current >= 0 && !now && (index < current ? styles.past : styles.future)]}>{text}</Text>
            )}
          </View>
        );
      })}
    </ScrollView>
  );
  if (term) {
    return (
      <Screen>
        <TopRow close="lyrics" />
        <Block grow title="Lyrics"><Fit>{lyrics}</Fit></Block>
        <Footer panel="lyrics" />
      </Screen>
    );
  }
  return (
    <GlassScreen uri={item?.image_url ?? null}>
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
        {lyrics}
        <View style={styles.footer}>
          <SeekBar />
          <Transport compact />
        </View>
      </Glass>
    </GlassScreen>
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
  header: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingLeft: 24, paddingRight: 14 },
  words: { flex: 1, minWidth: 0, gap: 1 },
  title: { fontFamily: fonts.bold, fontSize: 15, color: colors.text },
  artist: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  close: {
    ...iconButton,
    borderRadius: TOUCH / 2,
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
