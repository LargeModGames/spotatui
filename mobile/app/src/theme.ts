import { StyleSheet } from 'react-native';

/** The tokens of the Glass Deck design: the cover gives the color, these give the rest. */
export const colors = {
  background: '#12131b',
  tabBar: '#0c0d14',
  surface: '#262838',
  sheet: '#1c1d2a',
  tile: 'rgba(255,255,255,0.12)',
  tileBorder: 'rgba(255,255,255,0.1)',
  border: '#3a3c52',
  glass: 'rgba(34,36,60,0.46)',
  glassSolid: 'rgba(34,36,58,0.97)',
  bar: '#1f2136',
  glassBorder: 'rgba(255,255,255,0.18)',
  shade: 'rgba(12,13,20,0.94)',
  text: '#ffffff',
  muted: 'rgba(255,255,255,0.68)',
  dim: 'rgba(255,255,255,0.5)',
  rail: 'rgba(255,255,255,0.2)',
  accent: '#f0a83a',
  onAccent: '#121212',
  onLight: '#141a33',
};

export const fonts = {
  regular: 'Geist_400Regular',
  medium: 'Geist_500Medium',
  semibold: 'Geist_600SemiBold',
  bold: 'Geist_700Bold',
  extrabold: 'Geist_800ExtraBold',
  mono: 'JetBrainsMono_400Regular',
  monoMedium: 'JetBrainsMono_500Medium',
};

/** Loaded at start; each weight is its own family, so no style sets a fontWeight. */
export const fontFiles = {
  [fonts.regular]: require('@/assets/fonts/Geist_400Regular.ttf'),
  [fonts.medium]: require('@/assets/fonts/Geist_500Medium.ttf'),
  [fonts.semibold]: require('@/assets/fonts/Geist_600SemiBold.ttf'),
  [fonts.bold]: require('@/assets/fonts/Geist_700Bold.ttf'),
  [fonts.extrabold]: require('@/assets/fonts/Geist_800ExtraBold.ttf'),
  [fonts.mono]: require('@/assets/fonts/JetBrainsMono_400Regular.ttf'),
  [fonts.monoMedium]: require('@/assets/fonts/JetBrainsMono_500Medium.ttf'),
};

export const type = StyleSheet.create({
  title: { fontFamily: fonts.extrabold, fontSize: 30, letterSpacing: -0.9, color: colors.text },
  heading: { fontFamily: fonts.extrabold, fontSize: 20, letterSpacing: -0.4, color: colors.text },
  body: { fontFamily: fonts.regular, fontSize: 14, color: colors.text },
  bodyBold: { fontFamily: fonts.semibold, fontSize: 14, color: colors.text },
  small: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  label: { fontFamily: fonts.monoMedium, fontSize: 10.5, letterSpacing: 1.05, color: colors.muted },
});

/** The smallest touch target. */
export const TOUCH = 44;

/**
 * One tile of a two-column grid with 20 dp edges and an 8 dp gap. A percent width
 * plus the gap is wider than the row on a 360 dp phone, so the grid shows one column.
 */
export function gridTileWidth(screenWidth: number) {
  return Math.floor((screenWidth - 2 * 20 - 8) / 2);
}
