import { router, useFocusEffect, useLocalSearchParams } from 'expo-router';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { BrowseItem } from '@gui/bindings/BrowseItem';

import { Backdrop } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Icon } from '@/components/Icon';
import { MINI_PLAYER_SPACE, MiniPlayer } from '@/components/MiniPlayer';
import { Card, Shelf } from '@/components/Shelf';
import { useChannel, useSend } from '@/core-context';
import { usePlayback } from '@/playback';
import { colors, TOUCH, type } from '@/theme';

/** One page of Spotify's Browse: shelves of playlists, albums and the pages below it. `name` and `color` come along from the tile. */
export default function BrowseScreen() {
  const params = useLocalSearchParams<{ id: string; name?: string; color?: string }>();
  const uri = `spotify:page:${params.id}`;
  const send = useSend();
  const insets = useSafeAreaInsets();
  const { item } = usePlayback();
  const browse = useChannel('browse');
  const page = browse?.page?.uri === uri ? browse.page : null;
  const loading = browse?.page_loading === uri;
  const [failed, setFailed] = useState(false);
  const ask = useCallback(() => {
    setFailed(false);
    send({ OpenBrowsePage: { uri } });
  }, [uri, send]);
  // The core keeps one page, so a screen under a newer page asks again when it shows.
  useFocusEffect(
    useCallback(() => {
      if (!page) ask();
    }, [page, ask]),
  );
  // A fetch that ends without this page failed, or a newer page replaced it.
  const wasLoading = useRef(false);
  useEffect(() => {
    if (loading) wasLoading.current = true;
    else if (wasLoading.current) {
      wasLoading.current = false;
      setFailed(!page);
    }
  }, [loading, page]);
  const color = page?.color ?? (params.color || null);
  return (
    <View style={styles.screen}>
      <Backdrop uri={item?.image_url} dark />
      {color && (
        <View pointerEvents="none" style={[styles.wash, { experimental_backgroundImage: `linear-gradient(180deg, ${color}cc 0%, ${color}00 100%)` }]} />
      )}
      <ScrollView contentContainerStyle={{ paddingTop: insets.top + 2, paddingBottom: MINI_PLAYER_SPACE + insets.bottom + 16 }}>
        <Pressable style={styles.back} onPress={() => router.back()} accessibilityLabel="Back">
          <Icon name="back" size={24} />
        </Pressable>
        <Text style={[type.title, styles.title]}>{page?.title ?? params.name ?? ''}</Text>
        {page ? (
          page.shelves.map((shelf, index) => (
            <Shelf key={`${index}-${shelf.title}`} title={shelf.title}>
              {shelf.items.map((entry, at) => (
                <Card key={`${at}-${entry.uri}`} image={entry.image_url} title={entry.name} subtitle={entry.subtitle ?? ''} onPress={() => open(entry)} />
              ))}
            </Shelf>
          ))
        ) : failed ? (
          <View style={styles.status}>
            <Text style={type.small}>This page did not load.</Text>
            <Pressable style={styles.retry} onPress={ask} accessibilityRole="button">
              <Text style={[type.body, styles.retryLabel]}>Try again</Text>
            </Pressable>
          </View>
        ) : (
          <Text style={[type.small, styles.status]}>Loading…</Text>
        )}
      </ScrollView>
      <BottomShade />
      <MiniPlayer edge />
    </View>
  );
}

/** A card opens the screen of its kind: a playlist, an album, or the page below this one. */
function open(entry: BrowseItem) {
  const [, kind, id] = entry.uri.split(':');
  const image = entry.image_url ?? '';
  if (kind === 'playlist') router.push({ pathname: '/playlist/[id]', params: { id: entry.uri, name: entry.name, image } });
  else if (kind === 'album') router.push({ pathname: '/album/[id]', params: { id, name: entry.name, image } });
  else if (kind === 'page') router.push({ pathname: '/browse/[id]', params: { id, name: entry.name } });
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  wash: { position: 'absolute', top: 0, left: 0, right: 0, height: 300 },
  back: { width: TOUCH, height: TOUCH, marginLeft: 6, alignItems: 'center', justifyContent: 'center' },
  title: { paddingHorizontal: 20, marginTop: 6 },
  status: { paddingHorizontal: 20, paddingTop: 24 },
  retry: { minHeight: TOUCH, justifyContent: 'center', alignSelf: 'flex-start', marginTop: 12 },
  retryLabel: { color: colors.accent },
});
