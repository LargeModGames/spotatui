import { useLocalSearchParams } from 'expo-router';
import { useEffect, useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { isLikedContext, sourceOf } from '@gui/format';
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

import type { CollectionParams } from '@/collections';
import { Collection } from '@/components/Collection';
import { SearchField } from '@/components/Controls';
import { Icon } from '@/components/Icon';
import { SongRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { openMenu } from '@/menu';
import { usePlayback, usePlayContext } from '@/playback';
import { Key, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton } from '@/theme';
import { useTrackMenu } from '@/trackMenu';

const NO_TRACKS: TrackInfo[] = [];

/** A playlist by URI, or Liked Songs for the id "liked". */
export default function PlaylistScreen() {
  const term = useTerminal();
  const params = useLocalSearchParams<CollectionParams>();
  const { id } = params;
  const send = useSend();
  const { item } = usePlayback();
  const play = usePlayContext();
  const [finding, setFinding] = useState(false);
  const [query, setQuery] = useState('');
  const [sort, setSort] = useState<Sort>(() => parseSort(null));
  const liked = id === 'liked';
  const uri = liked ? null : id;
  useEffect(() => {
    send(liked ? { OpenLibrary: 'LikedSongs' } : { Open: { Playlist: { id, from_search: false } } });
  }, [liked, id, send]);
  const { library, isLiked, open } = useTrackMenu(liked);
  const info = library?.spotify.find((playlist) => playlist.uri === uri);
  const table = useChannel('track_table');
  const likedSongs = useChannel('liked');
  const tracks = liked ? (likedSongs?.tracks ?? NO_TRACKS) : table?.uri === uri ? table.tracks : NO_TRACKS;
  const hasMore = liked ? !!likedSongs?.has_more : table?.uri === uri && table.has_more;
  const total = liked ? likedSongs?.total : info?.track_count;
  const name = liked ? 'Liked Songs' : (info?.name ?? params.name ?? 'Playlist');
  // A playlist with no cover of its own shows the cover of its first song, as Spotify does.
  const image = info?.image_url ?? (params.image || null) ?? tracks.find((track) => track.image_url)?.image_url ?? null;
  const mine = !!uri && !!library?.editable.includes(uri) && !info?.collaborative;
  const playsHere = liked ? isLikedContext(item?.context_uri) : !!uri && item?.context_uri === uri;
  const list = uri ? { source: sourceOf(uri) ?? 'Spotify', uri } : null;
  const ordered = useMemo(() => sortTracks(tracks, sort), [tracks, sort]);
  const filtering = query.trim() !== '';
  const match = useMemo(() => (filtering ? createTrackFilter(ordered) : null), [filtering, ordered]);
  const rows = useMemo(() => match?.(query) ?? ordered, [match, ordered, query]);
  const sorted = !isDefaultSort(sort);
  const reordered = sorted || filtering;
  const more = hasMore ? (liked ? 'SavedTracks' : 'PlaylistTracks') : null;
  // A find or a sort needs every row, so the other pages are loaded.
  useEffect(() => {
    if (reordered && more) send({ LoadMore: more });
  }, [reordered, more, tracks.length, send]);
  const playAt = (index: number) => {
    const shown = reordered ? rows.map((row) => row.track) : tracks;
    const window = liked ? likedSongs?.playback_window : table?.playback_window;
    const action = shownPlayRequest(list, reordered, shown, index, window);
    if (action) send(action);
  };
  const playAll = () => {
    if (reordered || (liked && !playsHere)) return playAt(0);
    play(uri, playsHere);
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
  const owner = mine ? 'Your playlist' : info?.owner;
  const loaded = liked ? !!likedSongs?.loaded : table?.uri === uri;
  const whole = tracks.length > 0 ? lengthLine(tracks) : songCount(0);
  const meta = loaded && !hasMore ? whole : total ? songCount(total) : 'Loading…';
  const noMatch = filtering && rows.length === 0 && !hasMore;
  const field = (
    <SearchField
      compact
      value={query}
      onChangeText={setQuery}
      placeholder={liked ? 'Find in Liked Songs' : 'Find in playlist'}
      accessibilityLabel="Find in this list"
    />
  );
  const empty = `No song in this list matches “${query.trim()}”.`;
  return (
    <Collection
      image={liked ? null : image}
      art={liked ? <LikedArt /> : undefined}
      title={name}
      byline={owner && (term ? <T color={term.T.dim}>{owner}</T> : <Text style={styles.owner}>{owner}</Text>)}
      meta={meta}
      playing={playsHere && !!item?.is_playing && !reordered}
      canPlay={rows.length > 0 || (!!uri && !reordered)}
      onPlay={playAll}
      action={term && (
        <>
          <Key label="Find" on={finding || query !== ''} onPress={() => setFinding(!finding)} />
          <Key label="Sort" on={sorted} onPress={pickSort} />
        </>
      )}
      tools={term ? finding && field : (
        <View style={styles.find}>
          {field}
          <Pressable style={iconButton} onPress={pickSort} accessibilityLabel="Sort">
            <Icon name="sort" color={sorted ? colors.accent : colors.text} />
          </Pressable>
        </View>
      )}
      data={rows}
      keyExtractor={(row) => `${row.index}-${row.track.uri}`}
      onEndReached={more ? () => send({ LoadMore: more }) : undefined}
      renderItem={({ item: row, index }) => (
        <SongRow
          track={row.track}
          inset={30}
          liked={isLiked(row.track)}
          onPress={() => playAt(index)}
          onMore={() => open(row.track, {
            remove: removeAction(list, library?.editable ?? [], table?.positions ?? null, row.track, row.index),
          })}
        />
      )}
      footer={!noMatch ? null : term ? <T lines={0} color={term.T.dim}>{empty}</T> : <Text style={styles.none}>{empty}</Text>}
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
  none: { paddingHorizontal: 30, paddingTop: 20, fontFamily: fonts.medium, fontSize: 14, color: colors.muted },
  liked: {
    flex: 1,
    alignItems: 'center',
    paddingTop: 110,
    experimental_backgroundImage: 'linear-gradient(170deg, #5a4aa8 0%, #2f6f7a 55%, rgba(18,19,27,0) 96%)',
  },
});
