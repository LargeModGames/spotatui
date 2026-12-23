import { NavigationBar } from 'expo-navigation-bar';
import { StatusBar } from 'expo-status-bar';
import { createContext, useContext, type ReactNode } from 'react';
import { PixelRatio, useWindowDimensions } from 'react-native';

import type { SettingRow } from '@gui/bindings/SettingRow';

import { useCoreSelect } from '@/core-context';

type Rgb = [number, number, number];

/** Every phone has the same 40-column grid. Only the cell size changes. */
const COLS = 40;
/** The columns inside a block: the border and one column of space on each side. */
export const INNER = COLS - 4;

type Term = ReturnType<typeof grid>;
const TermContext = createContext<Term | null>(null);

const css = ([r, g, b]: Rgb) => `rgb(${r},${g},${b})`;
const mix = (a: Rgb, b: Rgb, t: number): Rgb => [0, 1, 2].map((i) => Math.round(a[i] + (b[i] - a[i]) * t)) as Rgb;

function terminalSelected(rows?: SettingRow[]) {
  const look = rows?.find((row) => row.id === 'behavior.mobile_look')?.value;
  return look?.kind === 'choice' && look.value === 'terminal';
}

/** Keep the navigator mounted when the look changes. Glass Deck has no terminal grid. */
export function TermProvider({ children }: { children: ReactNode }) {
  const theme = useCoreSelect((state) =>
    terminalSelected(state.channels.settings?.payload.rows) ? state.channels.theme?.payload : null,
  );
  const { width } = useWindowDimensions();
  const term = theme ? grid(width, (role) => theme[role]!) : null;
  const systemIcons = term?.light ? 'dark' : 'light';
  return (
    <TermContext.Provider value={term}>
      {term?.light && <StatusBar style="dark" />}
      <NavigationBar style={systemIcons} />
      {children}
    </TermContext.Provider>
  );
}

function grid(width: number, at: (role: string) => Rgb) {
  const cw = width / COLS;
  const bg = at('background');
  const text = at('text');
  const light = 0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2] > 128;
  return {
    cw,
    light,
    size: cw / 0.6,
    row: PixelRatio.roundToNearestPixel(cw * (24 / 9.75)),
    T: {
      bg: css(bg),
      text: css(text),
      dim: css(mix(text, bg, light ? 0.2 : 0.38)),
      border: css(mix(at('inactive'), bg, 0.35)),
      active: css(at('active')),
      sel: css(at('selected')),
      header: css(at('header')),
      hint: css(at('hint')),
      prog: css(at('playbar_progress')),
      lyric: css(at('highlighted_lyrics')),
      banner: css(at('banner')),
    },
  };
}

export function useTerminal() {
  return useContext(TermContext);
}

export function useTerm(): Term {
  const term = useTerminal();
  if (!term) throw new Error('useTerm outside TermProvider');
  return term;
}
