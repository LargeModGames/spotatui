import { router, useNavigation } from 'expo-router';
import type { BottomTabBarProps } from 'expo-router/js-tabs';
import type { ReactNode } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { NowPlaying } from '@gui/bindings/NowPlaying';

import { MiniTrack } from '@/components/MiniPlayer';
import { clock, usePlayback, useSeek, useTransport } from '@/playback';
import { Block, Fit, Gauge, Key, Line, Screen, T, TopRow } from '@/terminal/kit';
import { INNER, useTerm } from '@/terminal/term';

/** The title of the playbar in the TUI, without the device and the volume. */
export function playbarTitle(item: NowPlaying | null): string {
  if (!item) return 'Reconnecting';
  const repeat = item.repeat === 'off' ? 'Off' : item.repeat === 'track' ? 'Track' : 'All';
  const state = item.is_playing ? 'Playing' : 'Paused';
  const shuffle = item.shuffle ? 'On' : 'Off';
  return `${state} (Shuffle: ${shuffle}${repeat === 'Track' ? '|' : ' | '}Repeat: ${repeat})`;
}

/** The playbar block of the TUI: the track and the artists, the keys of the full player, and the time with its gauge. */
function Playbar({ panel }: { panel?: 'queue' | 'lyrics' }) {
  const { item, shown } = usePlayback();
  if (!shown && !panel) return null;
  return (
    <Block round title={shown ? playbarTitle(item) : undefined}>
      <MiniTrack showArtists={panel === 'lyrics'} />
      {(item || panel) && <TransportKeys full={panel === 'queue'} />}
      {item && <Progress item={item} />}
    </Block>
  );
}

/** The queue and full player also expose shuffle and repeat. */
export function TransportKeys({ full, children }: { full?: boolean; children?: ReactNode }) {
  const { playing, shuffle, repeat, previous, toggle, next, toggleShuffle, cycleRepeat } = useTransport();
  return (
    <>
      <Line h={2} gap={2} justify="center">
        <Key label="Prev" onPress={previous} hint="Previous" />
        <Key focus label="Play/Pause" onPress={toggle} hint={playing ? 'Pause' : 'Play'} />
        <Key label="Next" onPress={next} />
      </Line>
      {full && (
        <Line h={2} gap={2} justify="center">
          <Key label="Shuffle" on={shuffle} onPress={toggleShuffle} />
          <Key label="Repeat" on={repeat !== 'off'} onPress={cycleRepeat} />
          {children}
        </Line>
      )}
    </>
  );
}

/** The time as the TUI writes it, `1:10/3:27 (-2:17)`, and the gauge. A finger on the gauge sets the position. `tall` gives the line two rows. */
export function Progress({ item, tall }: { item: NowPlaying; tall?: boolean }) {
  const { row } = useTerm();
  const total = clock(item.duration_ms);
  // The label keeps its width while a song plays, so the gauge keeps its columns.
  const labelCols = item.is_live ? 12 : total.length * 3 + 5;
  const cols = INNER - labelCols - 1;
  const { ms, shown, remaining, ratio, track } = useSeek(item);
  const label = item.is_live
    ? `LIVE • ${clock(shown)}`
    : ms === null
      ? '--:--'
      : `${clock(shown).padStart(total.length)}/${total} (-${clock(remaining).padStart(total.length)})`;
  return (
    // In one row, the touch area of the gauge also takes the half row of space below it.
    <Line h={tall ? 2 : 1} style={!tall && { height: row * 1.5, marginBottom: -row / 2, alignItems: 'flex-start' }}>
      <T>{label.padEnd(labelCols)}</T>
      <View
        style={{ alignSelf: 'stretch', justifyContent: tall ? 'center' : 'flex-start' }}
        {...track}>
        <View pointerEvents="none">
          <Gauge cols={cols} done={ratio} />
        </View>
      </View>
    </Line>
  );
}

const TABS = [
  { name: 'index', label: 'Home' },
  { name: 'search', label: 'Search' },
  { name: 'library', label: 'Library' },
] as const;

type TabName = (typeof TABS)[number]['name'];

/** The tabs as one block with three cells; the open tab is in the selected color. */
function TabBlock({ active, onPick }: { active: string; onPick: (name: TabName) => void }) {
  const { row, T: colors } = useTerm();
  return (
    <Block round bare>
      <View style={{ flexDirection: 'row', height: row * 2 }} accessibilityRole="tablist">
        {TABS.map((tab, index) => {
          const on = tab.name === active;
          return (
            <Pressable
              key={tab.name}
              onPress={() => onPick(tab.name)}
              accessibilityRole="tab"
              accessibilityState={{ selected: on }}
              style={[{ flex: 1, alignItems: 'center', justifyContent: 'center' }, index > 0 && { borderLeftWidth: 1, borderLeftColor: colors.border }]}>
              <T bold={on} color={on ? colors.sel : colors.text}>
                {tab.label}
              </T>
            </Pressable>
          );
        })}
      </View>
    </Block>
  );
}

/** The tab navigator owns focus. A pushed screen reads the selected tab from the stack below it. */
export function TermTabBar({ state, navigation }: BottomTabBarProps) {
  return <Footer bar={<TabBlock active={state.routes[state.index].name} onPick={(name) => navigation.navigate(name)} />} />;
}

function StackTabs() {
  const tabs = useNavigation().getState()?.routes.find((route) => route.name === '(tabs)')?.state;
  const active = tabs?.routes[tabs.index ?? 0]?.name ?? 'index';
  return (
    <TabBlock
      active={active}
      onPick={(name) => {
        router.dismissAll();
        router.navigate(name === 'index' ? '/' : `/${name}`);
      }}
    />
  );
}

export function Footer({ bar, panel }: { bar?: ReactNode; panel?: 'queue' | 'lyrics' }) {
  const { row, T: colors } = useTerm();
  const insets = useSafeAreaInsets();
  return (
    <View style={{ backgroundColor: colors.bg, paddingTop: row / 2, paddingBottom: insets.bottom }}>
      <Playbar panel={panel} />
      {!panel && (bar === undefined ? <StackTabs /> : bar)}
    </View>
  );
}

/** Pushed pages keep their navigation and playbar outside the scrolling blocks. */
export function Page({ title, children, tabs = true }: { title?: string; children: ReactNode; tabs?: boolean }) {
  const { row } = useTerm();
  return (
    <Screen>
      <TopRow title={title} />
      <Fit>
        <ScrollView keyboardShouldPersistTaps="handled" snapToInterval={row}>{children}</ScrollView>
      </Fit>
      <Footer bar={tabs ? undefined : null} />
    </Screen>
  );
}
