import { router } from 'expo-router';
import { useEffect } from 'react';
import { Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { upNext } from '@gui/libraryModel';

import { Backdrop } from '@/components/Backdrop';
import { SeekBar, Transport } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glass } from '@/components/Glass';
import { Icon } from '@/components/Icon';
import { useLiveLine } from '@/components/LiveLine';
import { useChannel, useSend } from '@/core-context';
import { openMenu } from '@/menu';
import { isSpotify, usePlayback } from '@/playback';
import { colors, fonts, TOUCH, type } from '@/theme';

/** The share of the screen height that the sharp cover takes. */
const HERO = 0.57;

/** Closes the player and opens a page, as Spotify does. */
function leaveTo(href: Parameters<typeof router.push>[0]) {
  router.back();
  router.push(href);
}

/** The player: the cover is the screen, and one glass panel holds the song and its controls. */
export default function NowPlayingScreen() {
  const send = useSend();
  const { playback, item } = usePlayback();
  const queue = useChannel('queue');
  // The playback item has no ids; the queue's current song has them, in the native slot or in Spotify's queue.
  const now = isSpotify(item?.uri)
    ? ([queue?.now, queue?.spotify.currently_playing?.track].find((track) => track?.uri === item?.uri) ?? null)
    : null;
  const artists = (now?.artist_refs ?? []).flatMap(({ id, name }) => (id ? [{ id, name }] : []));
  const openAlbum = now?.album_id
    ? () => leaveTo({ pathname: '/album/[id]', params: { id: now.album_id!, name: now.album, image: now.image_url ?? '' } })
    : undefined;
  const openArtist =
    artists.length === 0
      ? undefined
      : artists.length === 1
        ? () => leaveTo({ pathname: '/artist/[id]', params: artists[0] })
        : () =>
            openMenu({
              title: 'Artists',
              groups: [
                artists.map((artist) => ({
                  id: artist.id,
                  label: artist.name,
                  icon: 'artist' as const,
                  onPress: () => leaveTo({ pathname: '/artist/[id]', params: artist }),
                })),
              ],
            });
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  const uri = item?.uri ?? null;
  // The queue is not pushed on its own: ask on open and on every track change.
  useEffect(() => {
    send('RefreshQueue');
  }, [uri, send]);
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url} hero={Math.round(height * HERO)} />
      <View style={styles.shade} pointerEvents="none" />
      <View style={[styles.top, { paddingTop: insets.top + 2 }]}>
        <Pressable style={styles.icon} onPress={() => router.back()} accessibilityLabel="Close now playing">
          <Icon name="down" size={26} />
        </Pressable>
        {!!item?.context_name && (
          <Text style={styles.from} numberOfLines={1}>
            From {item.context_name}
          </Text>
        )}
        <View style={styles.icon} />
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
              {isSpotify(item.uri) && (
                <Pressable
                  style={styles.icon}
                  onPress={() => send('ToggleSaveCurrentItem')}
                  accessibilityLabel={playback?.liked ? 'Remove from Liked Songs' : 'Save to Liked Songs'}
                  accessibilityState={{ selected: !!playback?.liked }}>
                  <Icon name="heart" size={26} color={playback?.liked ? colors.accent : colors.muted} />
                </Pressable>
              )}
            </View>
            <NowLine />
            <SeekBar />
            <Transport />
            <View style={styles.tools}>
              <Pressable style={styles.device} onPress={() => router.push('/devices')} accessibilityLabel="Connect to a device">
                <Icon name="devices" size={20} color={colors.accent} />
                <Text style={styles.deviceName} numberOfLines={1}>
                  {playback?.device ?? 'No device'}
                </Text>
              </Pressable>
              <Pressable style={styles.icon} onPress={() => router.push('/lyrics')} accessibilityLabel="Lyrics">
                <Icon name="lyrics" color={colors.text} />
              </Pressable>
              <Pressable style={styles.icon} onPress={() => router.push('/queue')} accessibilityLabel="Queue">
                <Icon name="queue" color={colors.text} />
              </Pressable>
            </View>
          </>
        ) : (
          <Text style={[type.body, styles.nothing]}>Nothing is playing</Text>
        )}
      </Glass>
    </View>
  );
}

/** The line that is sung now with the next one under it; without synced lyrics, the next track. */
function NowLine() {
  const live = useLiveLine();
  const queue = useChannel('queue');
  const { item } = usePlayback();
  if (live) {
    return (
      <Pressable style={styles.line} onPress={() => router.push('/lyrics')} accessibilityRole="button" accessibilityLabel="Open lyrics">
        <Text style={styles.lineNow} numberOfLines={2}>
          {live.line}
        </Text>
        {!!live.next && (
          <Text style={styles.lineNext} numberOfLines={1}>
            {live.next}
          </Text>
        )}
      </Pressable>
    );
  }
  const next = upNext(queue, isSpotify(item?.uri))[0];
  if (!next) return <View style={styles.gap} />;
  return (
    <Pressable style={styles.next} onPress={() => router.push('/queue')} accessibilityRole="button" accessibilityLabel={`Up next: ${next.name}`}>
      <Cover uri={next.image_url} size={40} radius={8} />
      <View style={styles.words}>
        <Text style={type.label}>UP NEXT</Text>
        <Text style={styles.nextTitle} numberOfLines={1}>
          {next.name}
          <Text style={styles.nextArtist}> · {next.artists.join(', ')}</Text>
        </Text>
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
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
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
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
