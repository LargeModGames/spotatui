import { router, useFocusEffect, useLocalSearchParams } from 'expo-router';
import { useCallback, useEffect, useState } from 'react';

import type { AlbumInfo } from '@gui/bindings/AlbumInfo';
import type { ArtistInfo } from '@gui/bindings/ArtistInfo';
import type { BrowseItem } from '@gui/bindings/BrowseItem';
import { sourceOf } from '@gui/format';
import type { Tab } from '@gui/searchModel';

import { openCollection } from '@/collections';
import { useChannel, useSend } from '@/core-context';
import { usePlayback } from '@/playback';

/** How long the field stays still before a search starts. */
const TYPE_PAUSE_MS = 350;

/** The data and the actions of the Search screen, for each look. */
export function useSearch() {
  const send = useSend();
  const { item } = usePlayback();
  const [text, setText] = useState('');
  const [asked, setAsked] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>('All');
  const search = useChannel('search');
  // The start page shows the followed artists, which the core fetches when a list of them is first shown.
  const hasLibrary = useChannel('library') !== undefined;
  useEffect(() => {
    if (hasLibrary) send({ OpenLibrary: 'Artists' });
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
  return { item, text, setText, query, results, tab, setTab, submit };
}

/** Spotify's Browse categories. They are asked for one time, when a Spotify session is known. */
export function useBrowseCategories() {
  const send = useSend();
  const browse = useChannel('browse');
  const missing = browse?.available && browse.categories === null;
  useEffect(() => {
    if (missing) send('FetchBrowseCategories');
  }, [missing, send]);
  return browse?.categories ?? [];
}

/** One page of Spotify's Browse, for each look. `name` and `color` come along from the tile. */
export function useBrowsePage() {
  const params = useLocalSearchParams<{ id: string; name?: string; color?: string }>();
  const uri = `spotify:page:${params.id}`;
  const send = useSend();
  const { item } = usePlayback();
  const browse = useChannel('browse');
  const page = browse?.page?.uri === uri ? browse.page : null;
  const ask = useCallback(() => send({ OpenBrowsePage: { uri } }), [uri, send]);
  // The core keeps one page, so a screen under a newer page asks again when it shows.
  useFocusEffect(
    useCallback(() => {
      if (!page) ask();
    }, [page, ask]),
  );
  return { item, page, failed: browse?.page_failed === uri, ask, title: page?.title ?? params.name ?? '', color: page?.color ?? (params.color || null) };
}

/** A Browse card opens the screen of its kind: a playlist, an album, or the page below this one. */
export function openBrowseItem(entry: BrowseItem) {
  const [, kind, id] = entry.uri.split(':');
  if (kind === 'playlist' || kind === 'album') {
    openCollection(kind, kind === 'playlist' ? entry.uri : id, entry.name, entry.image_url);
  } else if (kind === 'page') {
    router.push({ pathname: '/browse/[id]', params: { id, name: entry.name } });
  }
}

/** Only Spotify hits have detail pages. Hits from other sources play directly. */
export function openHit(kind: 'artist' | 'album', hit: ArtistInfo | AlbumInfo, play: (uri: string | null) => void) {
  if (hit.id && sourceOf(hit.uri) === 'Spotify') openCollection(kind, hit.id, hit.name, hit.image_url);
  else play(hit.uri);
}
