import type { ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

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
  const fromContext = next.slice(queued.length);
  const clear = () => send('ClearQueue');
  const list = (
    <ScrollView snapToInterval={term?.row} contentContainerStyle={!term && styles.sections}>
      {(now || item) && (
        <Section title="Now Playing">
          <TrackRow
            image={now?.image_url ?? item?.image_url}
            title={now?.name ?? item?.title ?? ''}
            subtitle={(now?.artists ?? item?.artists ?? []).join(', ')}
            playing
          />
        </Section>
      )}
      {queued.length > 0 && (
        <Section title="Queued by you" clear={clear}>
          {queued.map((track, position) => {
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
          })}
        </Section>
      )}
      {fromContext.length > 0 && (
        <Section title={item?.context_name ? `Next from ${item.context_name}` : 'Next up'}>
          {fromContext.map((track, index) => (
            <TrackRow key={`${index}-${track.uri}`} image={track.image_url} title={track.name} subtitle={track.artists.join(', ')} />
          ))}
        </Section>
      )}
    </ScrollView>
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

function Section({ title, clear, children }: { title: string; clear?: () => void; children: ReactNode }) {
  if (useTerminal()) return <Block title={title}>{children}</Block>;
  return (
    <View>
      <View style={clear && styles.sectionRow}>
        <Text style={[type.label, styles.section]}>{title.toUpperCase()}</Text>
        {clear && (
          <Pressable style={styles.clear} onPress={clear} accessibilityRole="button">
            <Text style={styles.clearText}>Clear</Text>
          </Pressable>
        )}
      </View>
      {children}
    </View>
  );
}

const styles = StyleSheet.create({
  sections: { gap: 20, paddingTop: 16, paddingBottom: 32 },
  section: { paddingHorizontal: 16, paddingVertical: 6 },
  sectionRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingRight: 4 },
  clear: { height: TOUCH, justifyContent: 'center', paddingHorizontal: 12 },
  clearText: { fontFamily: fonts.bold, fontSize: 13, color: colors.muted },
  footer: { paddingHorizontal: 24, paddingTop: 8, paddingBottom: 12, backgroundColor: colors.background },
});
