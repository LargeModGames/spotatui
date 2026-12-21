import { router } from 'expo-router';
import { useState, type ReactElement } from 'react';
import { FlatList, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { ListTarget } from '@gui/bindings/ListTarget';
import { songCount } from '@gui/libraryModel';

import { Backdrop } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Chip } from '@/components/Controls';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { usePlayback } from '@/playback';
import { colors, type } from '@/theme';
import { useVisitedTab } from '@/useVisitedTab';

const FILTERS = ['Playlists', 'Albums', 'Artists', 'Podcasts'] as const;
type Filter = (typeof FILTERS)[number];

export default function LibraryTab() {
  return useVisitedTab() ? <LibraryScreen /> : null;
}

function LibraryScreen() {
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [filter, setFilter] = useState<Filter>('Playlists');
  const library = useChannel('library');
  const liked = useChannel('liked');
  const play = (uri: string | null) => uri && send({ PlayContext: { uri, offset: null } });
  const pick = (next: Filter) => {
    setFilter(next);
    // Albums, artists and shows are fetched when their list is first shown.
    if (next !== 'Playlists') send({ OpenLibrary: next });
  };
  const rows: ReactElement[] = [];
  let more: ListTarget | null = null;
  switch (filter) {
    case 'Playlists':
      rows.push(
        <TrackRow
          inset={20}
          key="liked"
          image={null}
          fallback="heart"
          title="Liked Songs"
          subtitle={liked?.total ? `Playlist · ${songCount(liked.total)}` : 'Playlist'}
          playing={!!item?.context_uri?.includes(':collection')}
          onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: 'liked' } })}
        />,
        ...(library?.spotify ?? []).map((playlist) => (
          <TrackRow
            inset={20}
            key={playlist.uri}
            image={playlist.image_url}
            title={playlist.name}
            subtitle={`Playlist · ${playlist.track_count ? songCount(playlist.track_count) : playlist.owner}`}
            playing={item?.context_uri === playlist.uri}
            onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: playlist.uri } })}
          />
        )),
      );
      break;
    case 'Albums':
      rows.push(
        ...(library?.saved_albums ?? []).map((album, index) => (
          <TrackRow
            inset={20}
            key={`${index}-${album.uri}`}
            image={album.image_url}
            title={album.name}
            subtitle={`Album · ${album.artists.map((artist) => artist.name).join(', ')}`}
            playing={!!album.uri && item?.context_uri === album.uri}
            onPress={() => play(album.uri)}
          />
        )),
      );
      if (library?.saved_albums_has_more) more = 'SavedAlbums';
      break;
    case 'Artists':
      rows.push(
        ...(library?.followed_artists ?? []).map((artist, index) => (
          <TrackRow
            inset={20}
            key={`${index}-${artist.uri}`}
            image={artist.image_url}
            title={artist.name}
            subtitle="Artist"
            round
            fallback="speaker"
            onPress={() => play(artist.uri)}
          />
        )),
      );
      break;
    case 'Podcasts':
      rows.push(
        ...(library?.saved_shows ?? []).map((show, index) => (
          <TrackRow inset={20} key={`${index}-${show.uri}`} image={show.image_url} title={show.name} subtitle={`Podcast · ${show.publisher}`} onPress={() => play(show.uri)} />
        )),
      );
      if (library?.saved_shows_has_more) more = 'SavedShows';
      break;
  }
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
        renderItem={({ item: row }) => row}
        keyExtractor={(row) => String(row.key)}
        // iOS adds the space of its bars; see the Home screen.
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{ paddingTop: 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}
        onEndReached={() => more && send({ LoadMore: more })}
        ListEmptyComponent={<Text style={[type.small, styles.empty]}>Nothing here yet.</Text>}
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
