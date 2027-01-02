import type { ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';

import type { DiscoverPlaylist } from '@gui/bindings/DiscoverPlaylist';

import { openPage } from '@/collections';
import { Cover } from '@/components/Cover';
import type { IconName } from '@/components/Icon';
import { makerOf } from '@/homeModel';
import { Block, Item } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, type } from '@/theme';

/** A titled row of cards that scrolls sideways. */
export function Shelf({ title, children }: { title: string; children: ReactNode }) {
  if (useTerminal()) return <Block round title={title}>{children}</Block>;
  return (
    <View style={styles.shelf}>
      <Text style={[type.heading, styles.title]}>{title}</Text>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.cards}>
        {children}
      </ScrollView>
    </View>
  );
}

/** A playlist outside the library needs its name and cover while tracks load. */
export function DiscoverShelf({ title, playlists }: { title: string; playlists: DiscoverPlaylist[] }) {
  const terminal = useTerminal();
  return (
    <Shelf title={title}>
      {playlists.map((playlist) => (
        <Card
          key={playlist.uri}
          image={playlist.image_url}
          title={playlist.name}
          subtitle={playlist.description ?? `${terminal ? 'Playlist · ' : 'By '}${makerOf(playlist.uri)}`}
          onPress={() => openPage(playlist.uri, playlist.name, playlist.image_url)}
        />
      ))}
    </Shelf>
  );
}

export function Card({
  image,
  title,
  subtitle,
  round,
  fallback,
  onPress,
}: {
  image: string | null;
  title: string;
  subtitle: string;
  round?: boolean;
  fallback?: IconName;
  onPress: () => void;
}) {
  if (useTerminal()) return <Item name={title} meta={subtitle} onPress={onPress} />;
  return (
    <Pressable style={styles.card} onPress={onPress} accessibilityRole="button" accessibilityLabel={title}>
      <Cover uri={image} size={CARD} radius={round ? CARD / 2 : 14} fallback={fallback} />
      <Text style={[styles.name, round && styles.center]} numberOfLines={1}>
        {title}
      </Text>
      <Text style={[styles.sub, round && styles.center]} numberOfLines={1}>
        {subtitle}
      </Text>
    </Pressable>
  );
}

const CARD = 140;

const styles = StyleSheet.create({
  shelf: { gap: 14, marginTop: 30 },
  title: { paddingHorizontal: 20 },
  cards: { gap: 14, paddingHorizontal: 20 },
  card: { width: CARD },
  name: { marginTop: 10, fontFamily: fonts.semibold, fontSize: 14, color: colors.text },
  sub: { marginTop: 2, fontFamily: fonts.medium, fontSize: 12.5, color: colors.muted },
  center: { textAlign: 'center' },
});
