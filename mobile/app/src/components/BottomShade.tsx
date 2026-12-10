import { StyleSheet, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

const SHADE = 'rgb(12,13,20)';

/** A dark fade over the bottom of a list, so the rows do not show behind the mini player. Behind the system bar it is solid. */
export function BottomShade() {
  const insets = useSafeAreaInsets();
  return (
    <View pointerEvents="none" style={styles.shade}>
      <View style={styles.fade} />
      <View style={{ height: insets.bottom, backgroundColor: SHADE }} />
    </View>
  );
}

const styles = StyleSheet.create({
  shade: { position: 'absolute', left: 0, right: 0, bottom: 0 },
  fade: {
    height: 130,
    experimental_backgroundImage: `linear-gradient(180deg, rgba(12,13,20,0) 0%, rgba(12,13,20,0.86) 62%, ${SHADE} 100%)`,
  },
});
