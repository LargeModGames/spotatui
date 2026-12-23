import { Tabs } from 'expo-router/js-tabs';
import { NativeTabs } from 'expo-router/unstable-native-tabs';

import { FLOATING_TABS, MiniPlayerAccessory } from '@/components/MiniPlayer';
import { usePlayback } from '@/playback';
import { TermTabBar } from '@/terminal/Playbar';
import { useTerminal } from '@/terminal/term';
import { colors, fonts } from '@/theme';

export default function TabsLayout() {
  const terminal = useTerminal();
  if (!terminal) return <GlassTabs />;
  return (
    <Tabs screenOptions={{ headerShown: false, sceneStyle: { backgroundColor: terminal.T.bg } }} tabBar={(props) => <TermTabBar {...props} />}>
      <Tabs.Screen name="index" />
      <Tabs.Screen name="search" />
      <Tabs.Screen name="library" />
    </Tabs>
  );
}

function GlassTabs() {
  const { shown } = usePlayback();
  return (
    <NativeTabs
      backgroundColor={colors.tabBar}
      indicatorColor={colors.surface}
      iconColor={{ default: colors.dim, selected: colors.text }}
      labelStyle={{
        default: { color: colors.dim, fontFamily: fonts.semibold, fontSize: 11 },
        selected: { color: colors.text, fontFamily: fonts.bold, fontSize: 11 },
      }}>
      {FLOATING_TABS && shown && (
        <NativeTabs.BottomAccessory>
          <MiniPlayerAccessory />
        </NativeTabs.BottomAccessory>
      )}
      <NativeTabs.Trigger name="index">
        <NativeTabs.Trigger.Label>Home</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="house" md="home" />
      </NativeTabs.Trigger>
      <NativeTabs.Trigger name="search">
        <NativeTabs.Trigger.Label>Search</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="magnifyingglass" md="search" />
      </NativeTabs.Trigger>
      <NativeTabs.Trigger name="library">
        <NativeTabs.Trigger.Label>Your Library</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="books.vertical" md="library_music" />
      </NativeTabs.Trigger>
    </NativeTabs>
  );
}
