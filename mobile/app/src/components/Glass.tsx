import { GlassView, isLiquidGlassAvailable } from 'expo-glass-effect';
import type { ReactNode } from 'react';
import { Platform, ScrollView, StyleSheet, useWindowDimensions, View, type StyleProp, type ViewStyle } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { colors, TOUCH } from '@/theme';

const LIQUID = isLiquidGlassAvailable();

/**
 * A glass panel: the system glass where iOS has it, a tinted panel with a light edge elsewhere.
 * `solid` is for a bar over a list: without a blur, the rows must not show through it.
 */
export function Glass({ style, solid, children }: { style?: StyleProp<ViewStyle>; solid?: boolean; children?: ReactNode }) {
  if (LIQUID) {
    return (
      <GlassView style={[styles.liquid, style]} glassEffectStyle="regular" colorScheme="dark">
        {children}
      </GlassView>
    );
  }
  return <View style={[styles.panel, solid && styles.solid, style]}>{children}</View>;
}

/** On iOS the whole sheet must scroll together. Android keeps the header above a scrolling list. */
export function GlassSheet({ header, children, style, inset = 0 }: {
  header: ReactNode;
  children: ReactNode;
  style: StyleProp<ViewStyle>;
  inset?: number;
}) {
  const { height } = useWindowDimensions();
  const { top } = useSafeAreaInsets();
  const rows = { marginHorizontal: -inset };
  // Leave one touch target above a full Android sheet to dismiss it.
  return Platform.OS === 'ios' ? (
    <ScrollView contentContainerStyle={style}>
      {header}
      <View style={rows}>{children}</View>
    </ScrollView>
  ) : (
    <View style={[style, { maxHeight: height - top - TOUCH }]}>
      {header}
      <ScrollView style={rows}>{children}</ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  liquid: { overflow: 'hidden' },
  solid: { backgroundColor: colors.glassSolid },
  panel: {
    overflow: 'hidden',
    backgroundColor: colors.glass,
    borderWidth: StyleSheet.hairlineWidth * 2,
    borderColor: colors.glassBorder,
    boxShadow: '0 16px 40px rgba(14,15,28,0.36)',
  },
});
