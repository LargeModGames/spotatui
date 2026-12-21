import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { GlassScreen } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { BackButton } from '@/components/Controls';
import { MINI_PLAYER_SPACE, MiniPlayer } from '@/components/MiniPlayer';
import { Card, Shelf } from '@/components/Shelf';
import { openPage } from '@/collections';
import { Block, Key, Line, T } from '@/terminal/kit';
import { Page } from '@/terminal/Playbar';
import { useTerminal } from '@/terminal/term';
import { colors, TOUCH, type } from '@/theme';
import { useBrowsePage } from '@/useSearch';

/** One page of Browse: shelves of playlists, albums and the pages below it. `name` and `color` come along from the tile. */
export default function BrowseScreen() {
  const term = useTerminal();
  const { item, page, failed, ask, title, color } = useBrowsePage();
  const insets = useSafeAreaInsets();
  const shelves = page?.shelves.map((shelf, index) => (
    <Shelf key={`${index}-${shelf.title}`} title={shelf.title}>
      {shelf.items.map((entry, at) => (
        <Card key={`${at}-${entry.uri}`} image={entry.image_url} title={entry.name} subtitle={entry.subtitle ?? ''} onPress={() => openPage(entry.uri, entry.name, entry.image_url)} />
      ))}
    </Shelf>
  ));
  const message = failed ? 'This page did not load.' : 'Loading…';
  if (term) {
    return (
      <Page title={title}>
        {shelves ?? (
          <Block round title={title}>
            <T color={term.T.dim}>{message}</T>
            {failed && <Line h={2}><Key label="Try again" onPress={ask} /></Line>}
          </Block>
        )}
      </Page>
    );
  }
  return (
    <GlassScreen uri={item?.image_url ?? null}>
      {color && (
        <View pointerEvents="none" style={[styles.wash, { experimental_backgroundImage: `linear-gradient(180deg, ${color}cc 0%, ${color}00 100%)` }]} />
      )}
      <ScrollView contentContainerStyle={{ paddingTop: insets.top + 2, paddingBottom: MINI_PLAYER_SPACE + insets.bottom + 16 }}>
        <BackButton style={{ marginLeft: 6 }} />
        <Text style={[type.title, styles.title]}>{title}</Text>
        {shelves ?? (
          <View style={styles.status}>
            <Text style={type.small}>{message}</Text>
            {failed && <Pressable style={styles.retry} onPress={ask} accessibilityRole="button">
              <Text style={[type.body, styles.retryLabel]}>Try again</Text>
            </Pressable>}
          </View>
        )}
      </ScrollView>
      <BottomShade />
      <MiniPlayer edge />
    </GlassScreen>
  );
}

const styles = StyleSheet.create({
  wash: { position: 'absolute', top: 0, left: 0, right: 0, height: 300 },
  title: { paddingHorizontal: 20, marginTop: 6 },
  status: { paddingHorizontal: 20, paddingTop: 24 },
  retry: { minHeight: TOUCH, justifyContent: 'center', alignSelf: 'flex-start', marginTop: 12 },
  retryLabel: { color: colors.accent },
});
