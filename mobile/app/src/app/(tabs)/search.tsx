import { router } from 'expo-router';
import { useState, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import type { SearchPayload } from '@gui/bindings/SearchPayload';
import { playRequest } from '@gui/libraryModel';
import { tabHasResults, TABS, type Tab } from '@gui/searchModel';

import { isYouTubeMusic, openCollection } from '@/collections';
import { Filters, SearchField } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glyph } from '@/components/Glyph';
import { Card, DiscoverShelf, Shelf } from '@/components/Shelf';
import { TabPage, Tile } from '@/components/TabPage';
import { SongRow, TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { usePlayContext } from '@/playback';
import { Block, Item, Key, Line, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, type } from '@/theme';
import { openHit, useBrowseCategories, useSearch } from '@/useSearch';
import { useVisitedTab } from '@/useVisitedTab';
import { useShownLibrary } from '@/youtubeMusic';

/** Songs shown under All; the Songs chip shows every hit. */
const ALL_SONGS = 4;
/** Followed artists shown before a search. */
const START_ARTISTS = 12;
/** With fewer artists than this, their row comes after the shelves: a row of one or two is a weak start. */
const ARTISTS_FIRST = 4;
/** Category tiles shown before "Show all". */
const START_TILES = 8;

export default function SearchTab() {
  const { key } = useShownLibrary();
  return useVisitedTab() ? <SearchScreen key={key} /> : null;
}

function SearchScreen() {
  const term = useTerminal();
  const { item, text, setText, query, results, tab, setTab, submit } = useSearch();
  const tabs = results ? TABS.filter((each) => tabHasResults(results, each)) : [];
  const active = tabs.includes(tab) ? tab : 'All';
  // All normally features songs, artists and albums. Fall back to the first group when none of those matched.
  const highlights = results && (results.artists.length || results.tracks.length || results.albums.length);
  const group = active === 'All' && !highlights ? tabs[1] : active;
  const content = !query ? <Start /> : results ? <Results results={results} tab={group} /> : <Status message="Searching…" />;
  const controls = (
    <>
      <SearchField
        value={text}
        onChangeText={setText}
        onSubmitEditing={submit}
        placeholder="What do you want to hear?"
        accessibilityLabel="Search songs, artists, albums"
      />
      {results && <Filters options={tabs} value={active} onPick={setTab} />}
    </>
  );
  const header = term ? (
    <Block round title="Search">{controls}</Block>
  ) : (
    <View style={styles.top}>
      <Text style={type.title}>Search</Text>
      {controls}
    </View>
  );
  return <TabPage cover={item?.image_url} header={header}>{content}</TabPage>;
}

/** The page before a search: the followed artists, then each Made For You shelf. Home asks the core for them. */
function Start() {
  const play = usePlayContext();
  const library = useChannel('library');
  const discover = useChannel('discover');
  const artists = (library?.followed_artists ?? []).slice(0, START_ARTISTS);
  const artistRow = artists.length > 0 && (
    <Shelf title="Your artists">
      {artists.map((artist, index) => (
        <Card key={`${index}-${artist.uri}`} round image={artist.image_url} title={artist.name} subtitle="Artist" fallback="artist" onPress={() => openHit('artist', artist, play)} />
      ))}
    </Shelf>
  );
  const artistsFirst = artists.length >= ARTISTS_FIRST;
  return (
    <>
      <Browse />
      {artistsFirst && artistRow}
      {(discover?.shelves ?? []).map((shelf, index) => (
        <DiscoverShelf key={`${index}-${shelf.title}`} title={shelf.title} playlists={shelf.playlists} />
      ))}
      {!artistsFirst && artistRow}
    </>
  );
}

/** The Browse categories as tiles in their own colors; a tile opens the page of its category. */
function Browse() {
  const term = useTerminal();
  const categories = useBrowseCategories();
  const [all, setAll] = useState(false);
  if (categories.length === 0) return null;
  const tiles = (all ? categories : categories.slice(0, START_TILES)).map((category) => (
    <Tile
      key={category.uri}
      title={category.title}
      image={category.image_url}
      tint={category.color}
      onPress={() => router.push({
        pathname: '/browse/[id]',
        params: { id: category.uri, name: category.title, color: category.color ?? '' },
      })}
    />
  ));
  const label = `Show all ${categories.length}`;
  const more = !all && categories.length > START_TILES && (term ? (
    <Line h={2}><Key label={label} onPress={() => setAll(true)} /></Line>
  ) : (
    <Pressable style={styles.more} onPress={() => setAll(true)} accessibilityRole="button">
      <Text style={styles.moreText}>{label}</Text>
    </Pressable>
  ));
  if (term) return <Block round title="Browse all">{tiles}{more}</Block>;
  return (
    <View style={styles.browse}>
      <Text style={[type.heading, styles.heading]}>Browse all</Text>
      <View style={styles.grid}>{tiles}</View>
      {more}
    </View>
  );
}

function Status({ message }: { message: string }) {
  const term = useTerminal();
  return term ? (
    <Block round title="Results"><T color={term.T.dim}>{message}</T></Block>
  ) : (
    <Text style={[type.small, styles.status]}>{message}</Text>
  );
}

function Results({ results, tab }: { results: SearchPayload; tab?: Tab }) {
  const term = useTerminal();
  const send = useSend();
  const play = usePlayContext();
  if (!tab) return <Status message="No results." />;
  const top = results.artists[0];
  // The core plays no artist of YouTube Music by its URI; the page of the artist plays the songs.
  const playable = !isYouTubeMusic(top?.uri);
  const renderSong = (track: SearchPayload['tracks'][number], index: number) => (
    <SongRow key={`${index}-${track.uri}`} track={track} inset={20} onPress={() => {
      const action = playRequest(results.tracks, index);
      if (action) send(action);
    }} />
  );
  const renderAlbum = (album: SearchPayload['albums'][number], index: number) => {
    const artists = album.artists.map((artist) => artist.name).join(', ');
    const open = () => openHit('album', album, play);
    const key = `${index}-${album.uri}`;
    return tab === 'All' ? (
      <Card key={key} image={album.image_url} title={album.name} subtitle={term ? `Album · ${artists}` : artists} onPress={open} />
    ) : (
      <TrackRow key={key} inset={20} image={album.image_url} title={album.name} subtitle={`Album · ${artists}`} onPress={open} />
    );
  };
  const list = (title: Tab, rows: ReactNode) => term ? (
    <Block round={title !== 'Songs'} title={title}>{rows}</Block>
  ) : (
    <View style={styles.results}>{rows}</View>
  );
  if (tab === 'Songs') return list(tab, results.tracks.map(renderSong));
  if (tab === 'Albums') return list(tab, results.albums.map(renderAlbum));
  if (tab === 'Artists') {
    return list(tab, results.artists.map((artist, index) => (
      <TrackRow
        key={`${index}-${artist.uri}`}
        inset={20}
        image={artist.image_url}
        title={artist.name}
        subtitle="Artist"
        round
        fallback="speaker"
        onPress={() => openHit('artist', artist, play)}
      />
    )));
  }
  if (tab === 'Playlists') {
    return list(tab, results.playlists.map((playlist, index) => (
      <TrackRow
        key={`${index}-${playlist.uri}`}
        inset={20}
        image={playlist.image_url}
        title={playlist.name}
        subtitle={`Playlist · ${playlist.owner}`}
        onPress={() => openCollection('playlist', playlist.uri, playlist.name, playlist.image_url)}
      />
    )));
  }
  if (tab === 'Podcasts') {
    return list(tab, results.shows.map((show, index) => (
      <TrackRow key={`${index}-${show.uri}`} inset={20} image={show.image_url} title={show.name} subtitle={show.publisher} onPress={() => play(show.uri)} />
    )));
  }
  const tracks = results.tracks.slice(0, ALL_SONGS).map(renderSong);
  const albums = results.albums.map(renderAlbum);
  return (
    <View style={!term && styles.results}>
      {top && (term ? (
        <Block round title="Top result">
          <Item name={top.name} meta="Artist" onPress={() => openHit('artist', top, play)}>
            {playable && <Key label="Play" onPress={() => play(top.uri)} hint={`Play ${top.name}`} />}
          </Item>
        </Block>
      ) : (
        <View style={styles.section}>
          <Text style={[type.heading, styles.heading]}>Top result</Text>
          <Pressable style={styles.topCard} onPress={() => openHit('artist', top, play)} accessibilityRole="button" accessibilityLabel={top.name}>
            <Cover uri={top.image_url} size={92} radius={46} fallback="speaker" />
            <View style={styles.topWords}>
              <Text style={styles.topName} numberOfLines={2}>
                {top.name}
              </Text>
              <Text style={type.small}>Artist</Text>
            </View>
            {playable && (
              <Pressable style={styles.playRound} onPress={() => play(top.uri)} accessibilityLabel={`Play ${top.name}`}>
                <Glyph name="play" size={20} color={colors.onLight} />
              </Pressable>
            )}
          </Pressable>
        </View>
      ))}
      {tracks.length > 0 && (term ? (
        <Block title="Songs">{tracks}</Block>
      ) : (
        <View>
          <Text style={[type.heading, styles.heading, styles.songsHeading]}>Songs</Text>
          {tracks}
        </View>
      ))}
      {albums.length > 0 && <Shelf title="Albums">{albums}</Shelf>}
    </View>
  );
}

const styles = StyleSheet.create({
  top: { gap: 14, paddingHorizontal: 20 },
  status: { paddingHorizontal: 20, paddingTop: 24 },
  results: { gap: 24, paddingTop: 24 },
  section: { gap: 12 },
  heading: { paddingHorizontal: 20 },
  browse: { gap: 14, marginTop: 30 },
  grid: { flexDirection: 'row', flexWrap: 'wrap', gap: 8, paddingHorizontal: 20 },
  more: {
    alignSelf: 'center',
    height: 40,
    paddingHorizontal: 18,
    borderRadius: 20,
    justifyContent: 'center',
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  moreText: { fontFamily: fonts.semibold, fontSize: 13.5, color: colors.text },
  songsHeading: { marginBottom: 4 },
  topCard: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 16,
    marginHorizontal: 20,
    padding: 16,
    borderRadius: 18,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  topWords: { flex: 1, gap: 4 },
  topName: { fontFamily: fonts.extrabold, fontSize: 26, letterSpacing: -0.5, color: colors.text },
  playRound: { width: 46, height: 46, borderRadius: 23, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.text },
});
