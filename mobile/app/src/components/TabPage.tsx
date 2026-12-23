import type { ReactNode } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { GlassScreen } from '@/components/Backdrop';
import { BottomShade } from '@/components/BottomShade';
import { Cover } from '@/components/Cover';
import { Icon } from '@/components/Icon';
import { MiniPlayer, TAB_SCREEN_SPACE } from '@/components/MiniPlayer';
import { StatusScrim } from '@/components/StatusScrim';
import { Fit, Item, Screen } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, gridTileWidth } from '@/theme';

/** Home and Search scroll under the native bars. Terminal keeps the search field above the list. */
export function TabPage({ cover, header, children }: { cover?: string | null; header?: ReactNode; children: ReactNode }) {
  const term = useTerminal();
  const insets = useSafeAreaInsets();
  if (term) {
    return (
      <Screen>
        {header}
        <Fit>
          <ScrollView keyboardShouldPersistTaps="handled" snapToInterval={term.row}>
            {children}
          </ScrollView>
        </Fit>
      </Screen>
    );
  }
  return (
    <GlassScreen uri={cover}>
      <ScrollView
        keyboardShouldPersistTaps="handled"
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{ paddingTop: (Platform.OS === 'ios' ? 0 : insets.top) + 6, paddingBottom: TAB_SCREEN_SPACE + 24 }}>
        {header}
        {children}
      </ScrollView>
      <StatusScrim />
      <BottomShade />
      <MiniPlayer />
    </GlassScreen>
  );
}

/** A Home playlist or Browse category. Only the latter supplies a tint. */
export function Tile({ title, subtitle, image, liked, playing, tint, onPress }: {
  title: string;
  subtitle?: string;
  image: string | null;
  liked?: boolean;
  playing?: boolean;
  tint?: string | null;
  onPress: () => void;
}) {
  const term = useTerminal();
  const { width } = useWindowDimensions();
  if (term) return <Item name={title} meta={subtitle} playing={playing} onPress={onPress} />;
  return (
    <Pressable
      style={[styles.tile, { width: gridTileWidth(width) }, !!tint && { backgroundColor: `${tint}99` }]}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={title}>
      {liked ? <View style={styles.blank}><Icon name="heart" size={22} /></View> : <Cover uri={image} size={56} radius={0} />}
      <Text style={[styles.title, tint !== undefined && styles.category, playing && styles.on]} numberOfLines={2} android_hyphenationFrequency="normal">
        {title}
      </Text>
      {playing && <Icon name="playing" size={14} color={colors.accent} />}
    </Pressable>
  );
}

const styles = StyleSheet.create({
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
  blank: { width: 56, height: 56, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(255,255,255,0.1)' },
  title: { flex: 1, fontFamily: fonts.semibold, fontSize: 13.5, color: colors.text },
  category: { fontFamily: fonts.bold },
  on: { color: colors.accent },
});
