import { StyleSheet, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

/** A dark fade behind the status bar, so scrolled content does not run under the clock. */
export function StatusScrim() {
  const insets = useSafeAreaInsets();
  return <View pointerEvents="none" style={[styles.scrim, { height: insets.top + 28 }]} />;
}

const styles = StyleSheet.create({
  scrim: {
    position: 'absolute',
    top: 0,
    left: 0,
    right: 0,
    experimental_backgroundImage: 'linear-gradient(180deg, rgba(12,13,20,0.92) 0%, rgba(12,13,20,0.7) 55%, rgba(12,13,20,0) 100%)',
  },
});
