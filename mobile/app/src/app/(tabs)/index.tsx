import { Image } from 'expo-image';
import { router } from 'expo-router';
import { useEffect, useRef } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { asksDiscover } from '@gui/pagesModel';

import { Backdrop } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Cover } from '@/components/Cover';
import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { Card, Shelf } from '@/components/Shelf';
import { StatusScrim } from '@/components/StatusScrim';
import { useChannel, useCoreSelect, useSend } from '@/core-context';
import { type Feature, featureOf, greeting, madeForYou, recentAlbums, SHELF_MAX } from '@/homeModel';
import { usePlayback } from '@/playback';
import { colors, fonts, gridTileWidth, TOUCH, type } from '@/theme';

/** Liked Songs plus five playlists fill the 2x3 grid. */
const GRID_PLAYLISTS = 5;

export default function HomeScreen() {
  const liked = useChannel('liked');
  const discoverPayload = useChannel('discover');
  const library = useChannel('library');
  const recentlyPlayed = useChannel('recently_played');
  const connected = useCoreSelect((state) => state.connected);
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const spotify = liked?.available ?? false;
  const discover = discoverPayload ?? null;
  // Home asks for its data once a Spotify session is known, as the browser does.
  const asked = useRef(false);
  useEffect(() => {
    if (!spotify || asked.current) return;
    asked.current = true;
    send({ Navigate: 'RecentlyPlayed' });
  }, [spotify, send]);
  // Made For You is asked for once; a reconnect may ask again, as on the browser's Home.
  const askedDiscover = useRef(false);
  useEffect(() => {
    if (!connected) askedDiscover.current = false;
    if (askedDiscover.current || !asksDiscover(discover, connected)) return;
    askedDiscover.current = true;
    send({ OpenLibrary: 'Discover' });
  }, [connected, discover, send]);
  const playlists = (library?.spotify ?? []).slice(0, GRID_PLAYLISTS);
  const albums = recentAlbums(recentlyPlayed?.tracks ?? []);
  const made = madeForYou(discover);
  const forYou = made.slice(0, SHELF_MAX);
  const feature = featureOf(
    recentlyPlayed?.last_context ?? null,
    recentlyPlayed?.newest_album ?? null,
    albums,
    library?.spotify ?? [],
    made,
  );
  // The shelf leaves out the album that the large card shows.
  const recent = albums.filter((album) => album.album_id !== feature?.track?.album_id).slice(0, SHELF_MAX);
  const featureHere = !!feature && item?.context_uri === feature.uri;
  const featurePlaying = featureHere && !!item?.is_playing;
  const openAlbum = (track: TrackInfo) =>
    router.push({ pathname: '/album/[id]', params: { id: track.album_id!, name: track.album, image: track.image_url ?? '' } });
  const openFeature = (shown: Feature) =>
    shown.track
      ? openAlbum(shown.track)
      : router.push({ pathname: '/playlist/[id]', params: { id: shown.uri, name: shown.name, image: shown.image ?? '' } });
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url ?? feature?.image} dark />
      {/* iOS adds the space of its bars. Native tabs do that only for a scroll view that is the first child, and the backdrop is first here. */}
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{ paddingTop: (Platform.OS === 'ios' ? 0 : insets.top) + 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}>
        <View style={styles.head}>
          <Text style={type.title}>{greeting(new Date().getHours())}</Text>
          <Pressable style={styles.icon} onPress={() => router.push('/settings')} accessibilityRole="button" accessibilityLabel="Settings">
            <Icon name="settings" size={24} />
          </Pressable>
        </View>
        {feature && (
          <Pressable style={styles.feature} onPress={() => openFeature(feature)} accessibilityRole="button" accessibilityLabel={`Open ${feature.name}`}>
            <Image source={{ uri: feature.image ?? undefined }} style={StyleSheet.absoluteFill} contentFit="cover" transition={200} />
            <View style={styles.strip}>
              <View style={styles.words}>
                <Text style={styles.featureName} numberOfLines={1}>
                  {feature.name}
                </Text>
                <Text style={styles.featureBy} numberOfLines={1}>
                  {feature.byline}
                </Text>
              </View>
              <Pressable
                style={styles.icon}
                onPress={() => send(featureHere ? 'TogglePlayback' : { PlayContext: { uri: feature.uri, offset: null } })}
                accessibilityLabel={`${featurePlaying ? 'Pause' : 'Play'} ${feature.name}`}>
                <Glyph name={featurePlaying ? 'pause' : 'play'} size={30} />
              </Pressable>
            </View>
          </Pressable>
        )}
        <View style={styles.grid}>
          <Tile
            title="Liked Songs"
            playing={!!item?.context_uri?.includes(':collection')}
            onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: 'liked' } })}>
            <View style={styles.blank}>
              <Icon name="heart" size={22} />
            </View>
          </Tile>
          {playlists.map((playlist) => (
            <Tile
              key={playlist.uri}
              title={playlist.name}
              playing={item?.context_uri === playlist.uri}
              onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: playlist.uri } })}>
              <Cover uri={playlist.image_url} size={56} radius={0} />
            </Tile>
          ))}
        </View>
        {recent.length > 0 && (
          <Shelf title="Recently played">
            {recent.map((track) => (
              <Card key={track.album_id} image={track.image_url} title={track.album} subtitle={track.artists.join(', ')} onPress={() => openAlbum(track)} />
            ))}
          </Shelf>
        )}
        {forYou.length > 0 && (
          <Shelf title="Made For You">
            {forYou.map((playlist) => (
              <Card
                key={playlist.uri}
                image={playlist.image_url}
                title={playlist.name}
                subtitle={playlist.description ?? 'By Spotify'}
                onPress={() =>
                  router.push({
                    pathname: '/playlist/[id]',
                    params: { id: playlist.uri, name: playlist.name, image: playlist.image_url ?? '' },
                  })
                }
              />
            ))}
          </Shelf>
        )}
      </ScrollView>
      <StatusScrim />
      <BottomShade />
      <MiniPlayer />
    </View>
  );
}

function Tile({ title, playing, onPress, children }: { title: string; playing: boolean; onPress: () => void; children: React.ReactNode }) {
  const { width } = useWindowDimensions();
  return (
    <Pressable style={[styles.tile, { width: gridTileWidth(width) }]} onPress={onPress} accessibilityRole="button" accessibilityLabel={title}>
      {children}
      <Text style={[styles.tileTitle, playing && styles.on]} numberOfLines={2} android_hyphenationFrequency="normal">
        {title}
      </Text>
      {playing && <Icon name="playing" size={14} color={colors.accent} />}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  head: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingLeft: 20, paddingRight: 8 },
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  feature: {
    height: 198,
    marginTop: 12,
    marginHorizontal: 20,
    borderRadius: 26,
    overflow: 'hidden',
    justifyContent: 'flex-end',
    backgroundColor: colors.surface,
    boxShadow: '0 20px 40px rgba(10,12,24,0.5)',
  },
  strip: {
    height: 60,
    margin: 8,
    paddingLeft: 16,
    paddingRight: 4,
    borderRadius: 19,
    flexDirection: 'row',
    alignItems: 'center',
    backgroundColor: 'rgba(20,22,40,0.66)',
    borderWidth: 1,
    borderColor: colors.glassBorder,
  },
  words: { flex: 1, minWidth: 0, gap: 2 },
  featureName: { fontFamily: fonts.bold, fontSize: 15, color: colors.text },
  featureBy: { fontFamily: fonts.medium, fontSize: 12.5, color: 'rgba(255,255,255,0.78)' },
  grid: { flexDirection: 'row', flexWrap: 'wrap', gap: 8, marginTop: 16, paddingHorizontal: 20 },
  tile: {
    height: 56,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 11,
    paddingRight: 10,
    borderRadius: 14,
    overflow: 'hidden',
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  blank: { width: 56, height: 56, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(255,255,255,0.1)' },
  tileTitle: { flex: 1, fontFamily: fonts.semibold, fontSize: 13.5, color: colors.text },
  on: { color: colors.accent },
});
