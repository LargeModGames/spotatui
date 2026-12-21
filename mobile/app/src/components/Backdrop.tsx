import MaskedView from '@react-native-masked-view/masked-view';
import { Image } from 'expo-image';
import { Platform, StyleSheet, View } from 'react-native';

import { colors } from '@/theme';

/**
 * The cover as the screen: a blurred copy fills it, and with `hero` the sharp cover
 * is across the top and fades into that copy. `dark` is the stronger veil for lists.
 */
export function Backdrop({ uri, hero = 0, dark }: { uri: string | null | undefined; hero?: number; dark?: boolean }) {
  return (
    <View style={styles.fill} pointerEvents="none">
      {!!uri && (
        <View style={styles.lift}>
          <Image cachePolicy="memory-disk" source={{ uri }} style={styles.blur} blurRadius={50} contentFit="cover" transition={300} />
        </View>
      )}
      {hero > 0 && <CoverHero uri={uri} height={hero} />}
      <View style={[styles.fill, dark ? styles.veilDark : styles.veil]} />
    </View>
  );
}

/** The sharp cover across the top of a screen; its lower part fades out. */
export function CoverHero({ uri, height }: { uri: string | null | undefined; height: number }) {
  if (!uri) return null;
  return (
    <MaskedView style={{ height }} maskElement={<View style={[styles.mask, { height }]} />}>
      <Image cachePolicy="memory-disk" source={{ uri }} style={{ height }} contentFit="cover" contentPosition="top" transition={100} />
    </MaskedView>
  );
}

const styles = StyleSheet.create({
  fill: { ...StyleSheet.absoluteFill, backgroundColor: colors.background, overflow: 'hidden' },
  // A dark cover gives a dark blur, so the blur is made a little brighter and stronger in color.
  // iOS draws only the brightness filter, and a list with another filter draws nothing there.
  lift: {
    ...StyleSheet.absoluteFill,
    filter: Platform.OS === 'ios' ? [{ brightness: 1.3 }] : [{ brightness: 1.3 }, { saturate: 1.4 }],
  },
  // Larger than the screen, so the soft edge of the blur is outside it.
  blur: { position: 'absolute', top: -60, bottom: -60, left: -60, right: -60 },
  mask: { experimental_backgroundImage: 'linear-gradient(180deg, rgba(0,0,0,1) 56%, rgba(0,0,0,0) 99%)' },
  veil: {
    backgroundColor: 'transparent',
    experimental_backgroundImage: 'linear-gradient(180deg, rgba(20,22,38,0.1) 0%, rgba(20,22,38,0.34) 55%, rgba(20,22,38,0.6) 100%)',
  },
  veilDark: {
    backgroundColor: 'transparent',
    experimental_backgroundImage: 'linear-gradient(180deg, rgba(16,18,30,0.3) 0%, rgba(16,18,30,0.66) 100%)',
  },
});
