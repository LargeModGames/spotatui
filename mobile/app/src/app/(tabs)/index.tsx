import { Image } from 'expo-image';
import { router } from 'expo-router';
import { useEffect, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { asksDiscover } from '@gui/pagesModel';

import { isYouTubeMusic, openCollection } from '@/collections';
import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { Card, DiscoverShelf, Shelf } from '@/components/Shelf';
import { TabPage, Tile } from '@/components/TabPage';
import { useChannel, useCoreSelect, useSend } from '@/core-context';
import { featureOf, greeting, madeForYou, playlistRows, recentAlbums, SHELF_MAX } from '@/homeModel';
import { usePlayback, usePlayContext } from '@/playback';
import { Banner, Block, Item, Key, Line, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton, type } from '@/theme';
import { useShownLibrary } from '@/youtubeMusic';

/** Liked Songs plus five playlists fill the 2x3 grid. */
const GRID_PLAYLISTS = 5;

export default function HomeScreen() {
  const term = useTerminal();
  const [expanded, setExpanded] = useState(false);
  const play = usePlayContext();
  const discover = useChannel('discover') ?? null;
  const library = useChannel('library');
  const recentlyPlayed = useChannel('recently_played');
  const connected = useCoreSelect((state) => state.connected);
  const send = useSend();
  const { item, shown } = usePlayback();
  const { key, youtube, signedOut } = useShownLibrary();
  // Made For You is asked for once for each library; a reconnect may ask again, as on the browser's Home.
  const askedDiscover = useRef<string | null>(null);
  useEffect(() => {
    if (!connected) askedDiscover.current = null;
    if (askedDiscover.current === key || !asksDiscover(discover, connected)) return;
    askedDiscover.current = key;
    send({ OpenLibrary: 'Discover' });
  }, [connected, discover, key, send]);
  const playlists = playlistRows((library?.spotify ?? []).slice(0, GRID_PLAYLISTS), item?.context_uri);
  const recentTracks = recentAlbums(recentlyPlayed?.tracks ?? []);
  const made = madeForYou(discover);
  const forYou = made.slice(0, SHELF_MAX);
  const feature = featureOf(recentlyPlayed?.last_context ?? null, recentlyPlayed?.newest_album ?? null, recentTracks, library?.spotify ?? [], made);
  // The shelf leaves out the album that the large card shows.
  const recent = recentTracks.filter((album) => album.album_id !== feature?.track?.album_id).slice(0, SHELF_MAX);
  const featureHere = !!feature && item?.context_uri === feature.uri;
  const featurePlaying = featureHere && !!item?.is_playing;
  const openAlbum = (track: TrackInfo) => openCollection('album', track.album_id, track.album, track.image_url);
  const openFeature = () => {
    if (!feature) return;
    if (feature.track) openAlbum(feature.track);
    else openCollection('playlist', feature.uri, feature.name, feature.image);
  };
  const playFeature = () => feature && play(feature.uri, featureHere);
  // The core plays no list of YouTube Music by its URI; the page of the list plays the songs.
  const playable = !isYouTubeMusic(feature?.uri);
  const hello = greeting(new Date().getHours());
  const settings = () => router.push('/settings');
  const playLabel = `${featurePlaying ? 'Pause' : 'Play'} ${feature?.name}`;
  const featured = feature && (term ? (
    <Item name={feature.name} meta={feature.byline} playing={featureHere} onPress={openFeature} hint={`Open ${feature.name}`}>
      {playable && <Key label={featurePlaying ? 'Pause' : 'Play'} hint={playLabel} onPress={playFeature} />}
    </Item>
  ) : (
    <Pressable style={styles.feature} onPress={openFeature} accessibilityRole="button" accessibilityLabel={`Open ${feature.name}`}>
      <Image cachePolicy="memory-disk" source={{ uri: feature.image ?? undefined }} style={StyleSheet.absoluteFill} contentFit="cover" transition={100} />
      <View style={styles.strip}>
        <View style={styles.words}>
          <Text style={styles.featureName} numberOfLines={1}>
            {feature.name}
          </Text>
          <Text style={styles.featureBy} numberOfLines={1}>
            {feature.byline}
          </Text>
        </View>
        {playable && (
          <Pressable style={iconButton} onPress={playFeature} accessibilityLabel={playLabel}>
            <Glyph name={featurePlaying ? 'pause' : 'play'} size={30} />
          </Pressable>
        )}
      </View>
    </Pressable>
  ));
  const tiles = !signedOut && playlists.map(({ id, ...row }) => (
    <Tile key={id} {...row} liked={id === 'liked'} onPress={() => openCollection('playlist', id)} />
  ));
  const albums = recent.map((track) => (
    <Card key={track.album_id} image={track.image_url} title={track.album}
      subtitle={`${term ? 'Album · ' : ''}${track.artists.join(', ')}`} onPress={() => openAlbum(track)} />
  ));
  // The shelves of YouTube Music's home page have their own names.
  const discoverShelf = youtube
    ? discover?.shelves?.map((shelf, index) => <DiscoverShelf key={`${index}-${shelf.title}`} title={shelf.title} playlists={shelf.playlists} />)
    : forYou.length > 0 && <DiscoverShelf title={term ? 'Discover' : 'Made For You'} playlists={forYou} />;
  const cover = shown?.image_url ?? feature?.image;
  if (term) {
    // Leave room for Discover while keeping every recent album accessible.
    const limit = feature ? 3 : 4;
    return (
      <TabPage>
        <Block round title="Welcome!">
          <Banner />
          <Line h={2}>
            <T grow>{hello}</T>
            <Key label="Settings" onPress={settings} />
          </Line>
        </Block>
        {(feature || albums.length > 0) && (
          <Block round title="Recently Played">
            {featured}
            {expanded ? albums : albums.slice(0, limit)}
            {albums.length > limit && (
              <Line h={2}>
                <Key label={expanded ? 'Show less' : 'Show all'} onPress={() => setExpanded(!expanded)} />
              </Line>
            )}
          </Block>
        )}
        {discoverShelf}
        {tiles && <Block round title="Playlists">{tiles}</Block>}
      </TabPage>
    );
  }
  return (
    <TabPage cover={cover}>
      <View style={styles.head}>
        <Text style={type.title}>{hello}</Text>
        <Pressable style={iconButton} onPress={settings} accessibilityRole="button" accessibilityLabel="Settings">
          <Icon name="settings" size={24} />
        </Pressable>
      </View>
      {featured}
      {tiles && <View style={styles.grid}>{tiles}</View>}
      {albums.length > 0 && <Shelf title="Recently played">{albums}</Shelf>}
      {discoverShelf}
    </TabPage>
  );
}

const styles = StyleSheet.create({
  head: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingLeft: 20, paddingRight: 8 },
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
});
