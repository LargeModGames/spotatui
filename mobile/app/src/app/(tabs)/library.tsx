import { useState, type ComponentProps } from 'react';
import { FlatList, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { ListTarget } from '@gui/bindings/ListTarget';

import { openCollection, openPage } from '@/collections';
import { GlassScreen } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Filters } from '@/components/Controls';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { TabPage } from '@/components/TabPage';
import { TrackRow } from '@/components/TrackRow';
import { YouTubeMusicCard } from '@/components/YouTubeMusicCard';
import { useChannel, useSend } from '@/core-context';
import { playlistRows } from '@/homeModel';
import { usePlayback, usePlayContext } from '@/playback';
import { Block, Fit, Screen, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { type } from '@/theme';
import { useVisitedTab } from '@/useVisitedTab';
import { useShownLibrary } from '@/youtubeMusic';

const FILTERS = ['Playlists', 'Albums', 'Artists', 'Podcasts'] as const;
type Filter = (typeof FILTERS)[number];

export default function LibraryTab() {
  const { key } = useShownLibrary();
  return useVisitedTab() ? <LibraryScreen key={key} /> : null;
}

function LibraryScreen() {
  const { youtube, signedOut } = useShownLibrary();
  const term = useTerminal();
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [filter, setFilter] = useState<Filter>('Playlists');
  const library = useChannel('library');
  const liked = useChannel('liked');
  const play = usePlayContext();
  const pick = (next: Filter) => {
    setFilter(next);
    // Albums, artists and shows are fetched when their list is first shown.
    if (next !== 'Playlists') send({ OpenLibrary: next });
  };
  // The core plays no album and no artist of YouTube Music by its URI, so a row opens the page.
  const open = (uri: string | null, name: string, image: string | null) => (youtube && uri ? openPage(uri, name, image) : play(uri));
  let rows: (ComponentProps<typeof TrackRow> & { id: string })[];
  let more: ListTarget | null = null;
  switch (filter) {
    case 'Playlists':
      rows = playlistRows(library?.spotify ?? [], item?.context_uri, liked?.total).map((row) => ({
        ...row,
        fallback: row.id === 'liked' ? 'heart' : undefined,
        onPress: () => openCollection('playlist', row.id),
      }));
      break;
    case 'Albums':
      rows = (library?.saved_albums ?? []).map((album, index) => ({
        id: `${index}-${album.uri}`,
        image: album.image_url,
        title: album.name,
        subtitle: `Album · ${album.artists.map((artist) => artist.name).join(', ')}`,
        playing: !!album.uri && item?.context_uri === album.uri,
        onPress: () => open(album.uri, album.name, album.image_url),
      }));
      if (library?.saved_albums_has_more) more = 'SavedAlbums';
      break;
    case 'Artists':
      rows = (library?.followed_artists ?? []).map((artist, index) => ({
        id: `${index}-${artist.uri}`,
        image: artist.image_url,
        title: artist.name,
        subtitle: 'Artist',
        round: true,
        fallback: 'speaker',
        onPress: () => open(artist.uri, artist.name, artist.image_url),
      }));
      break;
    case 'Podcasts':
      rows = (library?.saved_shows ?? []).map((show, index) => ({
        id: `${index}-${show.uri}`,
        image: show.image_url,
        title: show.name,
        subtitle: `Podcast · ${show.publisher}`,
        onPress: () => play(show.uri),
      }));
      if (library?.saved_shows_has_more) more = 'SavedShows';
      break;
  }
  // YouTube Music has no podcasts here.
  const filters = !signedOut && <Filters options={youtube ? FILTERS.slice(0, 3) : FILTERS} value={filter} onPick={pick} inset={20} />;
  const list = (
    <FlatList
      key={filter}
      data={rows}
      renderItem={({ item: row }) => <TrackRow {...row} inset={20} />}
      keyExtractor={(row) => row.id}
      contentInsetAdjustmentBehavior={term ? 'never' : 'automatic'}
      contentContainerStyle={term ? undefined : { paddingTop: 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}
      snapToInterval={term ? term.row * 2 : undefined}
      getItemLayout={term ? (_, index) => ({ length: term.row * 2, offset: term.row * 2 * index, index }) : undefined}
      onEndReached={() => more && send({ LoadMore: more })}
      ListEmptyComponent={term ? <T color={term.T.dim}>Nothing here yet.</T> : <Text style={[type.small, styles.empty]}>Nothing here yet.</Text>}
    />
  );
  if (term) {
    if (signedOut) return <TabPage><YouTubeMusicCard /></TabPage>;
    return (
      <Screen>
        <Block round title="Library">{filters}</Block>
        <Block round grow title={filter}><Fit rows={2}>{list}</Fit></Block>
      </Screen>
    );
  }
  return (
    <GlassScreen uri={item?.image_url ?? null}>
      <View style={[styles.top, { paddingTop: insets.top + 6 }]}>
        <Text style={[type.title, styles.title]}>Your Library</Text>
        {filters}
      </View>
      {signedOut ? <ScrollView contentContainerStyle={styles.card}><YouTubeMusicCard /></ScrollView> : list}
      <BottomShade />
      <MiniPlayer />
    </GlassScreen>
  );
}

const styles = StyleSheet.create({
  top: { gap: 14, paddingBottom: 8 },
  title: { paddingHorizontal: 20 },
  empty: { paddingHorizontal: 20, paddingTop: 16 },
  card: { paddingHorizontal: 20, paddingTop: 6, paddingBottom: TAB_SCREEN_SPACE + 24 },
});
