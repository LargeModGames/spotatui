import { useEffect } from 'react';
import { Pressable, SectionList, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { TrackInfo } from '@gui/bindings/TrackInfo';

import { PanelHeader, Transport } from '@/components/Controls';
import { Icon } from '@/components/Icon';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { isSpotify, playingFrom, usePlayback } from '@/playback';
import { colors, fonts, TOUCH, type } from '@/theme';

export default function QueueScreen() {
  const queue = useChannel('queue');
  const insets = useSafeAreaInsets();
  const send = useSend();
  const { item } = usePlayback();
  const uri = item?.uri ?? null;
  useEffect(() => {
    send('RefreshQueue');
  }, [uri, send]);
  const queued = queue?.native ?? [];
  // Spotify's own next tracks only follow while a Spotify track plays.
  const fromSpotify = isSpotify(uri) ? (queue?.spotify.items ?? []).flatMap((entry) => (entry.track ? [entry.track] : [])) : [];
  const from = playingFrom(item);
  const now = queue?.now;
  const sections: { key: string; data: TrackInfo[] }[] = [];
  if (queued.length) sections.push({ key: 'queued', data: queued });
  if (fromSpotify.length) sections.push({ key: 'spotify', data: fromSpotify });
  return (
    <View style={styles.screen}>
      <PanelHeader title="Queue" />
      <SectionList<TrackInfo>
        sections={sections}
        contentContainerStyle={styles.sections}
        stickySectionHeadersEnabled={false}
        windowSize={5}
        initialNumToRender={14}
        maxToRenderPerBatch={4}
        keyExtractor={(track, index) => `${index}-${track.uri}`}
        ListHeaderComponent={
          now || item ? (
            <View>
              <Text style={[type.label, styles.section]}>NOW PLAYING</Text>
              <TrackRow
                image={now?.image_url ?? item?.image_url}
                title={now?.name ?? item?.title ?? ''}
                subtitle={(now?.artists ?? item?.artists ?? []).join(', ')}
                playing
              />
            </View>
          ) : null
        }
        renderSectionHeader={({ section }) => {
          const gap = now || item || (section.key === 'spotify' && queued.length > 0) ? styles.gap : undefined;
          return section.key === 'queued' ? (
            <View style={[styles.sectionRow, gap]}>
              <Text style={[type.label, styles.section]}>QUEUED BY YOU</Text>
              <Pressable style={styles.clear} onPress={() => send('ClearQueue')} accessibilityRole="button">
                <Text style={styles.clearText}>Clear</Text>
              </Pressable>
            </View>
          ) : (
            <Text style={[type.label, styles.section, gap]}>
              {from.name ? `NEXT FROM ${from.name.toUpperCase()}` : 'NEXT UP'}
            </Text>
          );
        }}
        renderItem={({ item: track, index: position, section }) => {
          // The core expects the position within the native queue, even for duplicate URIs.
          const uri = section.key === 'queued' ? track.uri : null;
          return (
            <TrackRow
              image={track.image_url}
              title={track.name}
              subtitle={track.artists.join(', ')}
              onPress={uri ? () => send({ PlayQueueItem: { uri, position } }) : undefined}>
              {uri && (
                <Pressable
                  style={styles.icon}
                  onPress={() => send({ RemoveFromQueue: { uri, position } })}
                  accessibilityLabel={`Remove ${track.name} from queue`}>
                  <Icon name="close" size={20} color={colors.muted} />
                </Pressable>
              )}
            </TrackRow>
          );
        }}
      />
      <View style={[styles.footer, { paddingBottom: 12 + insets.bottom }]}>
        <Transport />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.background },
  sections: { paddingTop: 16, paddingBottom: 32 },
  gap: { marginTop: 20 },
  section: { paddingHorizontal: 16, paddingVertical: 6 },
  sectionRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingRight: 4 },
  clear: { height: TOUCH, justifyContent: 'center', paddingHorizontal: 12 },
  clearText: { fontFamily: fonts.bold, fontSize: 13, color: colors.muted },
  icon: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  footer: { paddingHorizontal: 24, paddingTop: 8, paddingBottom: 12, backgroundColor: colors.background },
});
