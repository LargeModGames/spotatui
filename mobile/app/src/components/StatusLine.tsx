import { useState } from 'react';
import { Platform, Pressable, StyleSheet } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { FullWindowOverlay } from 'react-native-screens';

import { Glass } from '@/components/Glass';
import { LinkText } from '@/components/LinkText';
import { useChannel, useCoreSelect } from '@/core-context';
import { useTerminal } from '@/terminal/term';
import { fonts, type } from '@/theme';

/** The short messages of the core while YouTube Music is the source. For Spotify only the login, which has an address. */
export function StatusLine() {
  const status = useChannel('status');
  const youtube = useCoreSelect(({ channels }) => channels.source?.payload.active === 'YouTubeMusic');
  const signedOut = useCoreSelect(({ channels }) => channels.liked?.payload.available === false);
  const text = status?.api_error || status?.message;
  if (!text || !(youtube || (signedOut && text.includes('https://')))) return null;
  const toast = <Toast key={text} text={text} />;
  // On iOS the player, the queue and the menus are presented over the root view, and only a window overlay is above them.
  return Platform.OS === 'ios' ? (
    <FullWindowOverlay unstable_accessibilityContainerViewIsModal={false}>{toast}</FullWindowOverlay>
  ) : toast;
}

/** It covers the top bar, so a tap hides it. */
function Toast({ text }: { text: string }) {
  const term = useTerminal();
  const insets = useSafeAreaInsets();
  const [hidden, setHidden] = useState(false);
  if (hidden) return null;
  const box = term && { borderWidth: 1, borderColor: term.T.sel, backgroundColor: term.T.bg, padding: term.cw };
  return (
    <Pressable style={[styles.place, { top: insets.top + 6 }, box]} onPress={() => setHidden(true)} accessibilityLiveRegion="polite" accessibilityHint="Hides the message">
      {term ? (
        <LinkText text={text} style={{ fontFamily: fonts.mono, fontSize: term.size, lineHeight: term.row, color: term.T.text }} />
      ) : (
        <Glass solid style={styles.glass}>
          <LinkText text={text} style={type.body} />
        </Glass>
      )}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  place: { position: 'absolute', left: 12, right: 12 },
  glass: { borderRadius: 16, paddingHorizontal: 16, paddingVertical: 12 },
});
