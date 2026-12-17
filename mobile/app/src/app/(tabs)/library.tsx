import { router } from 'expo-router';
import { useState } from 'react';
import { FlatList, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { AlbumInfo } from '@gui/bindings/AlbumInfo';
import type { ArtistInfo } from '@gui/bindings/ArtistInfo';
import type { ListTarget } from '@gui/bindings/ListTarget';
import type { PlaylistInfo } from '@gui/bindings/PlaylistInfo';
import type { ShowInfo } from '@gui/bindings/ShowInfo';
import { songCount } from '@gui/libraryModel';

import { Backdrop } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Chip } from '@/components/Controls';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useCoreSelect, useSend } from '@/core-context';
import { usePlayback } from '@/playback';
import { colors, type } from '@/theme';
import { useVisitedTab } from '@/useVisitedTab';

const FILTERS = ['Playlists', 'Albums', 'Artists', 'Podcasts'] as const;
type Filter = (typeof FILTERS)[number];
type LibraryItem = PlaylistInfo | AlbumInfo | ArtistInfo | ShowInfo;

export default function LibraryTab() {
  return useVisitedTab() ? <LibraryScreen /> : null;
}

function LibraryScreen() {
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [filter, setFilter] = useState<Filter>('Playlists');
  const library = useChannel('library');
  const likedCount = useCoreSelect((state) => state.channels.liked?.payload.total);
  const play = (uri: string | null) => uri && send({ PlayContext: { uri, offset: null } });
  const pick = (next: Filter) => {
    setFilter(next);
    // Albums, artists and shows are fetched when their list is first shown.
    if (next !== 'Playlists') send({ OpenLibrary: next });
  };
  // Keep the channel arrays intact. FlatList only needs elements and press
  // handlers for its mounted window, even while the other tabs remain alive.
  let rows: LibraryItem[];
  let more: ListTarget | null = null;
  switch (filter) {
    case 'Playlists':
      rows = library?.spotify ?? [];
      break;
    case 'Albums':
      rows = library?.saved_albums ?? [];
      if (library?.saved_albums_has_more) more = 'SavedAlbums';
      break;
    case 'Artists':
      rows = library?.followed_artists ?? [];
      break;
    case 'Podcasts':
      rows = library?.saved_shows ?? [];
      if (library?.saved_shows_has_more) more = 'SavedShows';
      break;
  }
  const render = ({ item: row }: { item: LibraryItem }) => {
    if ('owner' in row) {
      return (
        <TrackRow
          inset={20}
          image={row.image_url}
          title={row.name}
          subtitle={`Playlist · ${row.track_count ? songCount(row.track_count) : row.owner}`}
          playing={item?.context_uri === row.uri}
          onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: row.uri } })}
        />
      );
    }
    const playRow = () => play(row.uri);
    if ('artists' in row) {
      return (
        <TrackRow
          inset={20}
          image={row.image_url}
          title={row.name}
          subtitle={`Album · ${row.artists.map((artist) => artist.name).join(', ')}`}
          playing={!!row.uri && item?.context_uri === row.uri}
          onPress={playRow}
        />
      );
    }
    if ('publisher' in row) {
      return <TrackRow inset={20} image={row.image_url} title={row.name} subtitle={`Podcast · ${row.publisher}`} onPress={playRow} />;
    }
    return <TrackRow inset={20} image={row.image_url} title={row.name} subtitle="Artist" round fallback="speaker" onPress={playRow} />;
  };
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url} dark />
      <View style={[styles.top, { paddingTop: insets.top + 6 }]}>
        <Text style={[type.title, styles.title]}>Your Library</Text>
        <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.chips}>
          {FILTERS.map((each) => (
            <Chip key={each} label={each} on={filter === each} onPress={() => pick(each)} />
          ))}
        </ScrollView>
      </View>
      <FlatList
        data={rows}
        renderItem={render}
        keyExtractor={(row, index) => ('owner' in row ? row.uri : `${index}-${row.uri}`)}
        ListHeaderComponent={
          filter === 'Playlists' ? (
            <TrackRow
              inset={20}
              image={null}
              fallback="heart"
              title="Liked Songs"
              subtitle={likedCount ? `Playlist · ${songCount(likedCount)}` : 'Playlist'}
              playing={!!item?.context_uri?.includes(':collection')}
              onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: 'liked' } })}
            />
          ) : null
        }
        // iOS adds the space of its bars; see the Home screen.
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{ paddingTop: 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}
        onEndReached={() => more && send({ LoadMore: more })}
        ListEmptyComponent={filter === 'Playlists' ? null : <Text style={[type.small, styles.empty]}>Nothing here yet.</Text>}
      />
      <BottomShade />
      <MiniPlayer />
    </View>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  top: { gap: 14, paddingBottom: 8 },
  title: { paddingHorizontal: 20 },
  chips: { gap: 8, paddingHorizontal: 20 },
  empty: { paddingHorizontal: 20, paddingTop: 16 },
});
