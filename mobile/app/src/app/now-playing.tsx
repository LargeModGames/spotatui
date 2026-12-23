import { router } from 'expo-router';
import { Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { TrackInfo } from '@gui/bindings/TrackInfo';

import { GlassScreen } from '@/components/Backdrop';
import { SeekBar, Transport } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Icon } from '@/components/Icon';
import { useLiveLine } from '@/components/LiveLine';
import { Line, Rule, T } from '@/terminal/kit';
import { TermPlayer } from '@/terminal/Player';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton, TOUCH, type } from '@/theme';
import { useNowPlaying } from '@/useNowPlaying';

/** The share of the screen height that the sharp cover takes. */
const HERO = 0.57;

/** The player: the cover is the screen, and one glass panel holds the song and its controls. */
export default function NowPlayingScreen() {
  const term = useTerminal();
  const model = useNowPlaying();
  const { like, playback, item, openAlbum, openArtist, next } = model;
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  const line = <NowLine next={next} />;
  if (term) return <TermPlayer model={model}>{line}</TermPlayer>;
  return (
    <GlassScreen uri={item?.image_url ?? null} hero={Math.round(height * HERO)}>
      <View style={styles.shade} pointerEvents="none" />
      <View style={[styles.top, { paddingTop: insets.top + 2 }]}>
        <Pressable style={iconButton} onPress={() => router.back()} accessibilityLabel="Close now playing">
          <Icon name="down" size={26} />
        </Pressable>
        {!!item?.context_name && (
          <Text style={styles.from} numberOfLines={1}>
            From {item.context_name}
          </Text>
        )}
        <View style={iconButton} />
      </View>
      <Glass style={[styles.deck, { bottom: Math.max(insets.bottom, 12) + 10 }]}>
        {item ? (
          <>
            <View style={styles.titleRow}>
              <View style={styles.words}>
                <Text style={styles.title} numberOfLines={1} onPress={openAlbum} suppressHighlighting>
                  {item.title}
                </Text>
                <Text style={styles.artist} numberOfLines={1} onPress={openArtist} suppressHighlighting>
                  {item.artists.join(', ')}
                </Text>
              </View>
              {like && (
                <Pressable
                  style={iconButton}
                  onPress={like.onPress}
                  accessibilityLabel={like.label}
                  accessibilityState={{ selected: like.liked }}>
                  <Icon name="heart" size={26} color={like.liked ? colors.accent : colors.muted} />
                </Pressable>
              )}
            </View>
            {line}
            <SeekBar />
            <Transport />
            <View style={styles.tools}>
              <Pressable style={styles.device} onPress={() => router.push('/devices')} accessibilityLabel="Connect to a device">
                <Icon name="devices" size={20} color={colors.accent} />
                <Text style={styles.deviceName} numberOfLines={1}>
                  {playback?.device ?? 'No device'}
                </Text>
              </Pressable>
              <Pressable style={iconButton} onPress={() => router.push('/lyrics')} accessibilityLabel="Lyrics">
                <Icon name="lyrics" color={colors.text} />
              </Pressable>
              <Pressable style={iconButton} onPress={() => router.push('/queue')} accessibilityLabel="Queue">
                <Icon name="queue" color={colors.text} />
              </Pressable>
            </View>
          </>
        ) : (
          <Text style={[type.body, styles.nothing]}>Nothing is playing</Text>
        )}
      </Glass>
    </GlassScreen>
  );
}

/** The line that is sung now with the next one under it; without synced lyrics, the next track. */
function NowLine({ next }: { next?: TrackInfo }) {
  const term = useTerminal();
  const live = useLiveLine();
  if (!live && !next && !term) return <View style={styles.gap} />;
  const label = live ? 'Open lyrics' : next ? `Up next: ${next.name}` : 'Queue';
  return (
    <Pressable
      style={!term && (live ? styles.line : styles.next)}
      onPress={() => router.push(live ? '/lyrics' : '/queue')}
      accessibilityRole="button"
      accessibilityLabel={label}>
      {term ? (
        <>
          <Rule label={live ? 'Lyrics' : 'Up next'} />
          <View style={{ height: term.row * 2 }}>
            {live ? <T lines={2} bold color={term.T.lyric}>{live.line}</T> : (
              <>
                <T>{next?.name ?? ''}</T>
                <T color={term.T.dim}>{next?.artists.join(', ') ?? ''}</T>
              </>
            )}
          </View>
          <Line><T grow color={term.T.dim}>{live?.next ?? ''}</T></Line>
        </>
      ) : live ? (
        <>
          <Text style={styles.lineNow} numberOfLines={2}>{live.line}</Text>
          {!!live.next && <Text style={styles.lineNext} numberOfLines={1}>{live.next}</Text>}
        </>
      ) : next && (
        <>
          <Cover uri={next.image_url} size={40} radius={8} />
          <View style={styles.words}>
            <Text style={type.label}>UP NEXT</Text>
            <Text style={styles.nextTitle} numberOfLines={1}>
              {next.name}
              <Text style={styles.nextArtist}> · {next.artists.join(', ')}</Text>
            </Text>
          </View>
        </>
      )}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  shade: {
    position: 'absolute',
    top: 0,
    left: 0,
    right: 0,
    height: 130,
    experimental_backgroundImage: 'linear-gradient(180deg, rgba(16,17,28,0.5), rgba(16,17,28,0))',
  },
  top: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 8 },
  from: { flex: 1, textAlign: 'center', fontFamily: fonts.semibold, fontSize: 13.5, color: 'rgba(255,255,255,0.9)' },
  deck: { position: 'absolute', left: 10, right: 10, paddingTop: 18, paddingHorizontal: 20, paddingBottom: 8, borderRadius: 38, gap: 8 },
  titleRow: { flexDirection: 'row', alignItems: 'center', gap: 8, marginRight: -10 },
  words: { flex: 1, minWidth: 0, gap: 3 },
  title: { fontFamily: fonts.bold, fontSize: 26, letterSpacing: -0.57, color: colors.text },
  artist: { fontFamily: fonts.medium, fontSize: 16, color: 'rgba(255,255,255,0.8)' },
  line: { minHeight: 96, justifyContent: 'center', gap: 8, paddingVertical: 6 },
  lineNow: { fontFamily: fonts.extrabold, fontSize: 26, lineHeight: 30, letterSpacing: -0.62, color: colors.text },
  lineNext: { fontFamily: fonts.bold, fontSize: 17, letterSpacing: -0.2, color: 'rgba(255,255,255,0.42)' },
  gap: { height: 12 },
  next: { flexDirection: 'row', alignItems: 'center', gap: 12, marginVertical: 8 },
  nextTitle: { fontFamily: fonts.semibold, fontSize: 14, color: colors.text },
  nextArtist: { fontFamily: fonts.medium, color: colors.muted },
  tools: { flexDirection: 'row', alignItems: 'center', marginLeft: -10, marginRight: -10 },
  device: { flex: 1, minWidth: 0, height: TOUCH, flexDirection: 'row', alignItems: 'center', gap: 9, paddingHorizontal: 10 },
  deviceName: { flexShrink: 1, fontFamily: fonts.semibold, fontSize: 13.5, color: colors.accent },
  nothing: { paddingVertical: 40, textAlign: 'center' },
});
