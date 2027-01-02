import { Pressable, ScrollView, SectionList, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { TrackInfo } from '@gui/bindings/TrackInfo';

import { GlassScreen } from '@/components/Backdrop';
import { PanelHeader, Transport } from '@/components/Controls';
import { Icon } from '@/components/Icon';
import { TrackRow } from '@/components/TrackRow';
import { Block, Fit, Key, Screen, TopRow } from '@/terminal/kit';
import { Footer } from '@/terminal/Playbar';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton, TOUCH, type } from '@/theme';
import { useQueue } from '@/useNowPlaying';

export default function QueueScreen() {
  const term = useTerminal();
  const insets = useSafeAreaInsets();
  const { send, item, queue, next } = useQueue();
  const now = queue?.now;
  const queued = queue?.native ?? [];
  const fromSpotify = next.slice(queued.length);
  const clear = () => send('ClearQueue');
  const sections: { key: string; data: TrackInfo[] }[] = [];
  if (queued.length) sections.push({ key: 'queued', data: queued });
  if (fromSpotify.length) sections.push({ key: 'spotify', data: fromSpotify });
  // The core expects the native queue position, even for duplicate URIs.
  const queuedRow = (track: TrackInfo, position: number) => {
    const { uri, name } = track;
    const target = uri ? { uri, position } : null;
    const remove = () => target && send({ RemoveFromQueue: target });
    const label = `Remove ${name} from queue`;
    return (
      <TrackRow key={`${position}-${uri}`} image={track.image_url} title={name} subtitle={track.artists.join(', ')}
        onPress={target ? () => send({ PlayQueueItem: target }) : undefined}>
        {target && (term ? (
          <Key label="x" onPress={remove} hint={label} />
        ) : (
          <Pressable style={iconButton} onPress={remove} accessibilityLabel={label}>
            <Icon name="close" size={20} color={colors.muted} />
          </Pressable>
        ))}
      </TrackRow>
    );
  };
  const list = term ? (
    <ScrollView snapToInterval={term.row}>
      {(now || item) && (
        <Block title="Now Playing">
          <TrackRow
            image={now?.image_url ?? item?.image_url}
            title={now?.name ?? item?.title ?? ''}
            subtitle={(now?.artists ?? item?.artists ?? []).join(', ')}
            playing
          />
        </Block>
      )}
      {queued.length > 0 && (
        <Block title="Queued by you">
          {queued.map(queuedRow)}
        </Block>
      )}
      {fromSpotify.length > 0 && (
        <Block title={item?.context_name ? `Next from ${item.context_name}` : 'Next up'}>
          {fromSpotify.map((track, index) => (
            <TrackRow key={`${index}-${track.uri}`} image={track.image_url} title={track.name} subtitle={track.artists.join(', ')} />
          ))}
        </Block>
      )}
    </ScrollView>
  ) : (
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
            <Pressable style={styles.clear} onPress={clear} accessibilityRole="button">
              <Text style={styles.clearText}>Clear</Text>
            </Pressable>
          </View>
        ) : (
          <Text style={[type.label, styles.section, gap]}>
            {item?.context_name ? `NEXT FROM ${item.context_name.toUpperCase()}` : 'NEXT UP'}
          </Text>
        );
      }}
      renderItem={({ item: track, index, section }) =>
        section.key === 'queued' ? queuedRow(track, index) : (
          <TrackRow image={track.image_url} title={track.name} subtitle={track.artists.join(', ')} />
        )
      }
    />
  );
  if (term) {
    return (
      <Screen>
        <TopRow close="Queue" title="Queue" right={queued.length > 0 && <Key label="Clear" onPress={clear} hint="Clear the queue" />} />
        <Fit>{list}</Fit>
        <Footer panel="queue" />
      </Screen>
    );
  }
  return (
    <GlassScreen>
      <PanelHeader title="Queue" />
      {list}
      <View style={[styles.footer, { paddingBottom: 12 + insets.bottom }]}>
        <Transport />
      </View>
    </GlassScreen>
  );
}

const styles = StyleSheet.create({
  sections: { paddingTop: 16, paddingBottom: 32 },
  gap: { marginTop: 20 },
  section: { paddingHorizontal: 16, paddingVertical: 6 },
  sectionRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingRight: 4 },
  clear: { height: TOUCH, justifyContent: 'center', paddingHorizontal: 12 },
  clearText: { fontFamily: fonts.bold, fontSize: 13, color: colors.muted },
  footer: { paddingHorizontal: 24, paddingTop: 8, paddingBottom: 12, backgroundColor: colors.background },
});
