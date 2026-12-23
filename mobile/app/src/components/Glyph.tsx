import { Platform, StyleSheet, View } from 'react-native';

import { Icon } from '@/components/Icon';
import { colors } from '@/theme';

type Name = 'play' | 'pause' | 'next' | 'previous';

/**
 * A filled transport glyph. iOS has them as SF Symbols; the Material font of
 * expo-symbols has outlines only, so Android draws them.
 */
export function Glyph({ name, size, color = colors.text }: { name: Name; size: number; color?: string }) {
  if (Platform.OS === 'ios') return <Icon name={name} size={size} color={color} />;
  const box = { width: size, height: size };
  if (name === 'pause') {
    const bar = { width: size * 0.2, height: size * 0.6, borderRadius: size * 0.05, backgroundColor: color };
    return (
      <View style={[styles.box, box, { gap: size * 0.16 }]}>
        <View style={bar} />
        <View style={bar} />
      </View>
    );
  }
  if (name === 'play') {
    return (
      <View style={[styles.box, box, { paddingLeft: size * 0.1 }]}>
        <Triangle width={size * 0.52} height={size * 0.6} color={color} />
      </View>
    );
  }
  const height = size * 0.5;
  return (
    <View style={[styles.box, box, name === 'previous' && styles.flip]}>
      <Triangle width={size * 0.42} height={height} color={color} />
      <View style={{ width: size * 0.11, height, borderRadius: size * 0.03, backgroundColor: color }} />
    </View>
  );
}

/** A triangle that points right, made from the borders of an empty view. */
function Triangle({ width, height, color }: { width: number; height: number; color: string }) {
  return (
    <View
      style={{
        width: 0,
        height: 0,
        borderTopWidth: height / 2,
        borderBottomWidth: height / 2,
        borderLeftWidth: width,
        borderTopColor: 'transparent',
        borderBottomColor: 'transparent',
        borderLeftColor: color,
      }}
    />
  );
}

const styles = StyleSheet.create({
  box: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center' },
  flip: { transform: [{ scaleX: -1 }] },
});
