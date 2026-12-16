import { useLocalSearchParams } from 'expo-router';
import { useEffect, useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, TextInput, View } from 'react-native';

import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { songCount } from '@gui/libraryModel';
import { lengthLine } from '@gui/pagesModel';
import {
  createTrackFilter,
  isDefaultSort,
  parseSort,
  removeAction,
  shownPlayRequest,
  SORT_OPTIONS,
  sortTracks,
  sortValue,
  type Sort,
} from '@gui/sortModel';

import { Collection } from '@/components/Collection';
import { Icon } from '@/components/Icon';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { openMenu } from '@/menu';
import { usePlayback } from '@/playback';
import { colors, fonts, TOUCH } from '@/theme';
import { openTrackMenu } from '@/trackMenu';

/** One empty list for every render before the rows arrive, so the hooks see no change. */
const NO_TRACKS: TrackInfo[] = [];

/**
 * A playlist by its URI, or Liked Songs for the id "liked". `name` and `image` come
 * along for a playlist outside the library, such as a Made For You one.
 */
export default function PlaylistScreen() {
  const params = useLocalSearchParams<{ id: string; name?: string; image?: string }>();
  const id = params.id;
  const send = useSend();
  const { item } = usePlayback();
  const [query, setQuery] = useState('');
  const [sort, setSort] = useState<Sort>(() => parseSort(null));
  const liked = id === 'liked';
  const uri = liked ? null : id;
  useEffect(() => {
    send(liked ? { OpenLibrary: 'LikedSongs' } : { Open: { Playlist: { id: uri!, from_search: false } } });
  }, [liked, uri, send]);
  const library = useChannel('library');
  const info = library?.spotify.find((playlist) => playlist.uri === uri);
  const table = useChannel('track_table');
  const likedSongs = useChannel('liked');
  const likedMarks = useChannel('liked_marks');
  const tracks = liked ? (likedSongs?.tracks ?? NO_TRACKS) : table?.uri === uri ? table.tracks : NO_TRACKS;
  const hasMore = liked ? !!likedSongs?.has_more : table?.uri === uri && table.has_more;
  const total = liked ? likedSongs?.total : info?.track_count;
  const name = liked ? 'Liked Songs' : (info?.name ?? params.name ?? 'Playlist');
  // A playlist with no cover of its own shows the cover of its first song, as Spotify does.
  const image = info?.image_url ?? (params.image || null) ?? tracks.find((track) => track.image_url)?.image_url ?? null;
  const mine = !!uri && !!library?.editable.includes(uri) && !info?.collaborative;
  const playsHere = liked ? !!item?.context_uri?.includes(':collection') : !!uri && item?.context_uri === uri;
  const list = uri ? { source: 'Spotify' as const, uri } : null;
  const sorted = useMemo(() => sortTracks(tracks, sort), [tracks, sort]);
  const filtering = query.trim() !== '';
  const match = useMemo(() => (filtering ? createTrackFilter(sorted) : null), [filtering, sorted]);
  const rows = useMemo(() => match?.(query) ?? sorted, [match, sorted, query]);
  const reordered = !isDefaultSort(sort) || filtering;
  // A find or a sort needs every row, so the other pages are loaded.
  useEffect(() => {
    if (reordered && hasMore) send({ LoadMore: liked ? 'SavedTracks' : 'PlaylistTracks' });
  }, [reordered, hasMore, tracks.length, liked, send]);
  const editable = (library?.spotify ?? []).filter((playlist) => library?.editable.includes(playlist.uri));
  const playAt = (index: number) => {
    const shown = reordered ? rows.map((row) => row.track) : tracks;
    const window = liked ? likedSongs?.playback_window : table?.playback_window;
    const action = shownPlayRequest(list, reordered, shown, index, window);
    if (action) send(action);
  };
  const playAll = () => {
    if (playsHere && !reordered) return send('TogglePlayback');
    if (liked || reordered) return playAt(0);
    send({ PlayContext: { uri: uri!, offset: null } });
  };
  const pickSort = () =>
    openMenu({
      title: 'Sort by',
      groups: [
        SORT_OPTIONS.map((option) => ({
          id: option.value,
          label: option.label,
          selected: option.value === sortValue(sort),
          onPress: () => setSort(parseSort(option.value)),
        })),
      ],
    });
  return (
    <Collection
      image={liked ? null : image}
      art={liked ? <LikedArt /> : undefined}
      title={name}
      byline={!liked && (mine || info?.owner) ? <Text style={styles.owner}>{mine ? 'Your playlist' : info?.owner}</Text> : null}
      meta={(hasMore || tracks.length === 0 ? (total ? songCount(total) : 'Loading…') : lengthLine(tracks)).toUpperCase()}
      playing={playsHere && !!item?.is_playing && !reordered}
      canPlay={rows.length > 0 || !!uri}
      onPlay={playAll}
      shuffle={!!item?.shuffle}
      onShuffle={() => send({ SetShuffle: !item?.shuffle })}
      tools={
        <View style={styles.find}>
          <View style={styles.box}>
            <Icon name="search" size={17} color={colors.muted} />
            <TextInput
              style={styles.input}
              value={query}
              onChangeText={setQuery}
              placeholder={liked ? 'Find in Liked Songs' : 'Find in playlist'}
              placeholderTextColor={colors.muted}
              selectionColor={colors.accent}
              autoCorrect={false}
              autoCapitalize="none"
              returnKeyType="search"
              accessibilityLabel="Find in this list"
            />
            {query !== '' && (
              <Pressable style={styles.clear} onPress={() => setQuery('')} accessibilityLabel="Clear">
                <Icon name="close" size={16} color={colors.muted} />
              </Pressable>
            )}
          </View>
          <Pressable style={styles.icon} onPress={pickSort} accessibilityLabel="Sort">
            <Icon name="sort" color={isDefaultSort(sort) ? colors.text : colors.accent} />
          </Pressable>
        </View>
      }
      data={rows}
      keyExtractor={(row) => `${row.index}-${row.track.uri}`}
      onEndReached={() => hasMore && send({ LoadMore: liked ? 'SavedTracks' : 'PlaylistTracks' })}
      renderItem={({ item: row, index }) => (
        <TrackRow
          image={row.track.image_url}
          inset={30}
          title={row.track.name}
          subtitle={row.track.artists.join(', ')}
          playing={!!row.track.uri && row.track.uri === item?.uri}
          onPress={() => playAt(index)}
          onQueue={() => send({ QueueTrack: row.track })}
          onMore={() =>
            openTrackMenu(
              row.track,
              liked || (!!row.track.id && !!likedMarks?.includes(row.track.id)),
              editable,
              send,
              { remove: removeAction(list, library?.editable ?? [], table?.positions ?? null, row.track, row.index) },
            )
          }
        />
      )}
      footer={
        filtering && rows.length === 0 && !hasMore ? (
          <Text style={styles.none}>No song in this list matches “{query.trim()}”.</Text>
        ) : null
      }
    />
  );
}

/** The top of the Liked Songs screen, which has no cover. */
function LikedArt() {
  return (
    <View style={styles.liked}>
      <Icon name="heart" size={88} />
    </View>
  );
}

const styles = StyleSheet.create({
  owner: { fontFamily: fonts.semibold, fontSize: 14, color: 'rgba(255,255,255,0.86)' },
  find: { flexDirection: 'row', alignItems: 'center', gap: 2, marginTop: 6, marginRight: -12 },
  box: {
    flex: 1,
    height: 40,
    borderRadius: 20,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 9,
    paddingLeft: 14,
    paddingRight: 4,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  input: { flex: 1, height: 40, padding: 0, fontFamily: fonts.medium, fontSize: 14, color: colors.text },
  clear: { width: 36, height: 36, alignItems: 'center', justifyContent: 'center' },
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  none: { paddingHorizontal: 30, paddingTop: 20, fontFamily: fonts.medium, fontSize: 14, color: colors.muted },
  liked: {
    flex: 1,
    alignItems: 'center',
    paddingTop: 110,
    experimental_backgroundImage: 'linear-gradient(170deg, #5a4aa8 0%, #2f6f7a 55%, rgba(18,19,27,0) 96%)',
  },
});
