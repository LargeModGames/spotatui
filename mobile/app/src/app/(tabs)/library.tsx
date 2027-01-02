import { useState } from 'react';
import { FlatList, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { AlbumInfo } from '@gui/bindings/AlbumInfo';
import type { ArtistInfo } from '@gui/bindings/ArtistInfo';
import type { ListTarget } from '@gui/bindings/ListTarget';
import type { PlaylistInfo } from '@gui/bindings/PlaylistInfo';
import type { ShowInfo } from '@gui/bindings/ShowInfo';
import { isLikedContext } from '@gui/format';
import { songCount } from '@gui/libraryModel';

import { openCollection } from '@/collections';
import { GlassScreen } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Filters } from '@/components/Controls';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { TabPage } from '@/components/TabPage';
import { TrackRow } from '@/components/TrackRow';
import { YouTubeMusicCard } from '@/components/YouTubeMusicCard';
import { useChannel, useCoreSelect, useSend } from '@/core-context';
import { usePlayback, usePlayContext } from '@/playback';
import { Block, Fit, Screen, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { type } from '@/theme';
import { useVisitedTab } from '@/useVisitedTab';
import { useShownLibrary } from '@/youtubeMusic';

const FILTERS = ['Playlists', 'Albums', 'Artists', 'Podcasts'] as const;
type Filter = (typeof FILTERS)[number];
type LibraryItem = PlaylistInfo | AlbumInfo | ArtistInfo | ShowInfo;

export default function LibraryTab() {
  const { key } = useShownLibrary();
  return useVisitedTab() ? <LibraryScreen key={key} /> : null;
}

function LibraryScreen() {
  const { signedOut } = useShownLibrary();
  const term = useTerminal();
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [filter, setFilter] = useState<Filter>('Playlists');
  const library = useChannel('library');
  const likedCount = useCoreSelect((state) => state.channels.liked?.payload.total);
  const play = usePlayContext();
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
          onPress={() => openCollection('playlist', row.uri)}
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
  const filters = !signedOut && <Filters options={FILTERS} value={filter} onPick={pick} inset={20} />;
  const list = (
    <FlatList
      key={filter}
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
            playing={isLikedContext(item?.context_uri)}
            onPress={() => openCollection('playlist', 'liked')}
          />
        ) : null
      }
      contentInsetAdjustmentBehavior={term ? 'never' : 'automatic'}
      contentContainerStyle={term ? undefined : { paddingTop: 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}
      snapToInterval={term ? term.row * 2 : undefined}
      getItemLayout={term ? (_, index) => ({ length: term.row * 2, offset: term.row * 2 * (filter === 'Playlists' ? index + 1 : index), index }) : undefined}
      onEndReached={() => more && send({ LoadMore: more })}
      ListEmptyComponent={filter === 'Playlists' ? null : term ? <T color={term.T.dim}>Nothing here yet.</T> : <Text style={[type.small, styles.empty]}>Nothing here yet.</Text>}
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
