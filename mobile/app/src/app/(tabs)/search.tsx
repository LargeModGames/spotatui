import { router } from 'expo-router';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, TextInput, useWindowDimensions, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { AlbumInfo } from '@gui/bindings/AlbumInfo';
import type { ArtistInfo } from '@gui/bindings/ArtistInfo';
import type { SearchPayload } from '@gui/bindings/SearchPayload';
import { sourceOf } from '@gui/format';
import { playRequest } from '@gui/libraryModel';
import { tabHasResults, TABS, type Tab } from '@gui/searchModel';

import { Backdrop } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Chip } from '@/components/Controls';
import { Cover } from '@/components/Cover';
import { Glyph } from '@/components/Glyph';
import { Icon } from '@/components/Icon';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { Card, Shelf } from '@/components/Shelf';
import { StatusScrim } from '@/components/StatusScrim';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { usePlayback } from '@/playback';
import { colors, fonts, gridTileWidth, type } from '@/theme';
import { useVisitedTab } from '@/useVisitedTab';

/** Songs shown under All; the Songs chip shows every hit. */
const ALL_SONGS = 4;
/** How long the field stays still before a search starts. */
const TYPE_PAUSE_MS = 350;
/** Followed artists shown before a search. */
const START_ARTISTS = 12;
/** With fewer artists than this, their row comes after the shelves: a row of one or two is a weak start. */
const ARTISTS_FIRST = 4;
/** Category tiles shown before "Show all". */
const START_TILES = 8;

export default function SearchTab() {
  return useVisitedTab() ? <SearchScreen /> : null;
}

function SearchScreen() {
  const send = useSend();
  const { item } = usePlayback();
  const insets = useSafeAreaInsets();
  const [text, setText] = useState('');
  const [asked, setAsked] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>('All');
  const search = useChannel('search');
  // The start page shows the followed artists, which the core fetches when a list of them is first shown.
  const hasLibrary = useChannel('library') !== undefined;
  const askedArtists = useRef(false);
  useEffect(() => {
    if (!hasLibrary || askedArtists.current) return;
    askedArtists.current = true;
    send({ OpenLibrary: 'Artists' });
  }, [hasLibrary, send]);
  const query = text.trim();
  // As in Spotify's app, the last results stay while a newer search runs.
  const results = query && search?.query ? search : null;
  const ask = useCallback(
    (next: string) => {
      setAsked(next);
      send({ SearchActiveSource: next });
    },
    [send],
  );
  // A pause in typing starts the search, as in Spotify's app.
  useEffect(() => {
    if (!query || query === asked) return;
    const timer = setTimeout(() => ask(query), TYPE_PAUSE_MS);
    return () => clearTimeout(timer);
  }, [query, asked, ask]);
  const submit = () => {
    if (!query) return;
    setTab('All');
    if (query !== asked) ask(query);
  };
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url} dark />
      {/* iOS adds the space of its bars; see the Home screen. */}
      <ScrollView
        keyboardShouldPersistTaps="handled"
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{ paddingTop: (Platform.OS === 'ios' ? 0 : insets.top) + 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}>
        <View style={styles.top}>
          <Text style={type.title}>Search</Text>
          <View style={styles.field}>
            <Icon name="search" size={19} color={colors.muted} />
            <TextInput
              value={text}
              onChangeText={setText}
              onSubmitEditing={submit}
              returnKeyType="search"
              placeholder="What do you want to hear?"
              placeholderTextColor={colors.muted}
              selectionColor={colors.accent}
              autoCorrect={false}
              style={styles.input}
              accessibilityLabel="Search songs, artists, albums"
            />
            {text.length > 0 && (
              <Pressable onPress={() => setText('')} accessibilityLabel="Clear search" style={styles.clear}>
                <Icon name="close" size={18} color={colors.muted} />
              </Pressable>
            )}
          </View>
          {results && (
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.chips}>
              {TABS.filter((each) => tabHasResults(results, each)).map((each) => (
                <Chip key={each} label={each} on={tab === each} onPress={() => setTab(each)} />
              ))}
            </ScrollView>
          )}
        </View>
        {!query && <Start />}
        {query && !results && <Text style={[type.small, styles.status]}>Searching…</Text>}
        {results && <Results results={results} tab={tab} playingUri={item?.uri ?? null} />}
      </ScrollView>
      <StatusScrim />
      <BottomShade />
      <MiniPlayer />
    </View>
  );
}

/** The page before a search: the followed artists, then each Made For You shelf. Home asks the core for them. */
function Start() {
  const send = useSend();
  const library = useChannel('library');
  const discover = useChannel('discover');
  const play = (uri: string | null) => uri && send({ PlayContext: { uri, offset: null } });
  const artists = (library?.followed_artists ?? []).slice(0, START_ARTISTS);
  const artistRow = artists.length > 0 && (
    <Shelf title="Your artists">
      {artists.map((artist, index) => (
        <Card key={`${index}-${artist.uri}`} round image={artist.image_url} title={artist.name} subtitle="Artist" fallback="artist" onPress={() => openArtist(artist, play)} />
      ))}
    </Shelf>
  );
  const artistsFirst = artists.length >= ARTISTS_FIRST;
  return (
    <>
      <Browse />
      {artistsFirst && artistRow}
      {(discover?.shelves ?? []).map((shelf, index) => (
        <Shelf key={`${index}-${shelf.title}`} title={shelf.title}>
          {shelf.playlists.map((playlist) => (
            <Card
              key={playlist.uri}
              image={playlist.image_url}
              title={playlist.name}
              subtitle={playlist.description ?? 'By Spotify'}
              onPress={() =>
                router.push({ pathname: '/playlist/[id]', params: { id: playlist.uri, name: playlist.name, image: playlist.image_url ?? '' } })
              }
            />
          ))}
        </Shelf>
      ))}
      {!artistsFirst && artistRow}
    </>
  );
}

/** Spotify's Browse categories as tiles in their own colors; a tile opens the page of its category. */
function Browse() {
  const send = useSend();
  const browse = useChannel('browse');
  const [all, setAll] = useState(false);
  const { width } = useWindowDimensions();
  // The categories are asked for one time, when a Spotify session is known.
  const available = browse?.available ?? false;
  const asked = useRef(false);
  useEffect(() => {
    if (!available || asked.current) return;
    asked.current = true;
    send('FetchBrowseCategories');
  }, [available, send]);
  const categories = browse?.categories ?? [];
  if (categories.length === 0) return null;
  return (
    <View style={styles.browse}>
      <Text style={[type.heading, styles.heading]}>Browse all</Text>
      <View style={styles.grid}>
        {(all ? categories : categories.slice(0, START_TILES)).map((category) => (
          <Pressable
            key={category.uri}
            style={[styles.tile, { width: gridTileWidth(width) }, !!category.color && { backgroundColor: `${category.color}99` }]}
            onPress={() =>
              router.push({ pathname: '/browse/[id]', params: { id: category.uri.split(':')[2], name: category.title, color: category.color ?? '' } })
            }
            accessibilityRole="button"
            accessibilityLabel={category.title}>
            <Cover uri={category.image_url} size={56} radius={0} />
            <Text style={styles.tileTitle} numberOfLines={2} android_hyphenationFrequency="normal">
              {category.title}
            </Text>
          </Pressable>
        ))}
      </View>
      {!all && categories.length > START_TILES && (
        <Pressable style={styles.more} onPress={() => setAll(true)} accessibilityRole="button">
          <Text style={styles.moreText}>Show all {categories.length}</Text>
        </Pressable>
      )}
    </View>
  );
}

function Results({ results, tab, playingUri }: { results: SearchPayload; tab: Tab; playingUri: string | null }) {
  const send = useSend();
  const play = (uri: string | null) => uri && send({ PlayContext: { uri, offset: null } });
  const songs = tab === 'All' ? results.tracks.slice(0, ALL_SONGS) : results.tracks;
  const top = results.artists[0];
  if (tab === 'All' && results.tracks.length === 0 && !top) {
    return <Text style={[type.small, styles.status]}>No results.</Text>;
  }
  return (
    <View style={styles.results}>
      {tab === 'All' && top && (
        <View style={styles.section}>
          <Text style={[type.heading, styles.heading]}>Top result</Text>
          <Pressable style={styles.topCard} onPress={() => openArtist(top, play)} accessibilityRole="button" accessibilityLabel={top.name}>
            <Cover uri={top.image_url} size={92} radius={46} fallback="speaker" />
            <View style={styles.topWords}>
              <Text style={styles.topName} numberOfLines={2}>
                {top.name}
              </Text>
              <Text style={type.small}>Artist</Text>
            </View>
            <Pressable style={styles.playRound} onPress={() => play(top.uri)} accessibilityLabel={`Play ${top.name}`}>
              <Glyph name="play" size={20} color={colors.onLight} />
            </Pressable>
          </Pressable>
        </View>
      )}
      {(tab === 'All' || tab === 'Songs') && songs.length > 0 && (
        <View>
          {tab === 'All' && <Text style={[type.heading, styles.heading, styles.songsHeading]}>Songs</Text>}
          {songs.map((track, index) => (
            <TrackRow
              key={`${index}-${track.uri}`}
              image={track.image_url}
              inset={20}
              title={track.name}
              subtitle={track.artists.join(', ')}
              playing={!!track.uri && track.uri === playingUri}
              onPress={() => {
                const action = playRequest(results.tracks, results.tracks.indexOf(track));
                if (action) send(action);
              }}
              onQueue={() => send({ QueueTrack: track })}
            />
          ))}
        </View>
      )}
      {tab === 'All' && results.albums.length > 0 && (
        <Shelf title="Albums">
          {results.albums.map((album, index) => (
            <Card
              key={`${index}-${album.uri}`}
              image={album.image_url}
              title={album.name}
              subtitle={album.artists.map((artist) => artist.name).join(', ')}
              onPress={() => openAlbum(album, play)}
            />
          ))}
        </Shelf>
      )}
      {tab === 'Artists' &&
        results.artists.map((artist, index) => (
          <TrackRow key={`${index}-${artist.uri}`} inset={20} image={artist.image_url} title={artist.name} subtitle="Artist" round fallback="speaker" onPress={() => openArtist(artist, play)} />
        ))}
      {tab === 'Albums' &&
        results.albums.map((album, index) => (
          <TrackRow
            key={`${index}-${album.uri}`}
            inset={20}
            image={album.image_url}
            title={album.name}
            subtitle={`Album · ${album.artists.map((artist) => artist.name).join(', ')}`}
            onPress={() => openAlbum(album, play)}
          />
        ))}
      {tab === 'Playlists' &&
        results.playlists.map((playlist, index) => (
          <TrackRow
            key={`${index}-${playlist.uri}`}
            inset={20}
            image={playlist.image_url}
            title={playlist.name}
            subtitle={`Playlist · ${playlist.owner}`}
            onPress={() => router.push({ pathname: '/playlist/[id]', params: { id: playlist.uri } })}
          />
        ))}
      {tab === 'Podcasts' &&
        results.shows.map((show, index) => (
          <TrackRow key={`${index}-${show.uri}`} inset={20} image={show.image_url} title={show.name} subtitle={show.publisher} onPress={() => play(show.uri)} />
        ))}
    </View>
  );
}

/** The page id of a Spotify hit; other sources have no artist or album page, so their hits play. */
function spotifyId(id: string | null, uri: string | null): string | null {
  return id !== null && sourceOf(uri) === 'Spotify' ? id : null;
}

function openArtist(artist: ArtistInfo, play: (uri: string | null) => void) {
  const id = spotifyId(artist.id, artist.uri);
  if (id) router.push({ pathname: '/artist/[id]', params: { id, name: artist.name, image: artist.image_url ?? '' } });
  else play(artist.uri);
}

function openAlbum(album: AlbumInfo, play: (uri: string | null) => void) {
  const id = spotifyId(album.id, album.uri);
  if (id) router.push({ pathname: '/album/[id]', params: { id, name: album.name, image: album.image_url ?? '' } });
  else play(album.uri);
}
const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  top: { gap: 14, paddingHorizontal: 20 },
  field: {
    height: 46,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    paddingLeft: 15,
    borderRadius: 23,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  input: { flex: 1, minWidth: 0, height: 46, padding: 0, fontFamily: fonts.medium, fontSize: 15, color: colors.text },
  clear: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
  chips: { gap: 8 },
  status: { paddingHorizontal: 20, paddingTop: 24 },
  results: { gap: 24, paddingTop: 24 },
  section: { gap: 12 },
  heading: { paddingHorizontal: 20 },
  browse: { gap: 14, marginTop: 30 },
  grid: { flexDirection: 'row', flexWrap: 'wrap', gap: 8, paddingHorizontal: 20 },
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
  tileTitle: { flex: 1, fontFamily: fonts.bold, fontSize: 13.5, color: colors.text },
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
