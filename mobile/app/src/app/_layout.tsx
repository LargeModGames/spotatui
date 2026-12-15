import { useFonts } from 'expo-font';
import { DarkTheme, Stack, ThemeProvider } from 'expo-router';
import * as SplashScreen from 'expo-splash-screen';
import { StatusBar } from 'expo-status-bar';
import { useEffect, useState, type ReactNode } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';

import type { Connection } from '@gui/connection';
import { showsOnboarding } from '@gui/connection';

import { Onboarding } from '@/components/Onboarding';
import { connect } from '@/core';
import { CoreProvider, useConnectionSend, useCoreSelect } from '@/core-context';
import { colors, fontFiles, TOUCH, type } from '@/theme';

SplashScreen.preventAutoHideAsync();

const navTheme = {
  ...DarkTheme,
  colors: { ...DarkTheme.colors, background: colors.background, card: colors.tabBar, primary: colors.accent },
};

export default function RootLayout() {
  const [fontsLoaded] = useFonts(fontFiles);
  const [connection, setConnection] = useState<Connection | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    connect().then(setConnection, (e) => setError(String(e)));
  }, [attempt]);
  useEffect(() => {
    if (fontsLoaded) SplashScreen.hideAsync();
  }, [fontsLoaded]);
  if (!fontsLoaded) return null;
  return (
    <ThemeProvider value={navTheme}>
      <StatusBar style="light" />
      {error ? (
        // A start that timed out keeps its core, so a retry can still reach it.
        <Message
          text={error}
          onRetry={() => {
            setError(null);
            setAttempt((n) => n + 1);
          }}
        />
      ) : !connection ? (
        <Message text="Starting spotatui…" />
      ) : (
        <CoreProvider connection={connection}>
          <Gate>
            <Stack screenOptions={{ headerShown: false, contentStyle: { backgroundColor: colors.background } }}>
              <Stack.Screen name="(tabs)" />
              {/* A swipe to the right on a song row adds it to the queue, so these screens go back from the left edge only. */}
              <Stack.Screen name="playlist/[id]" options={EDGE_BACK} />
              <Stack.Screen name="artist/[id]" options={EDGE_BACK} />
              <Stack.Screen name="album/[id]" options={EDGE_BACK} />
              <Stack.Screen name="browse/[id]" />
              <Stack.Screen name="settings" />
              <Stack.Screen name="now-playing" options={{ presentation: 'fullScreenModal', animation: 'slide_from_bottom' }} />
              <Stack.Screen name="lyrics" options={{ presentation: 'fullScreenModal', animation: 'slide_from_bottom' }} />
              <Stack.Screen name="queue" options={{ presentation: 'fullScreenModal', animation: 'slide_from_bottom' }} />
              <Stack.Screen
                name="menu"
                options={{
                  presentation: 'formSheet',
                  sheetAllowedDetents: Platform.OS === 'ios' ? [0.5, 1] : 'fitToContents',
                  sheetCornerRadius: 24,
                  contentStyle: { backgroundColor: colors.sheet },
                }}
              />
              <Stack.Screen
                name="devices"
                options={{
                  presentation: 'formSheet',
                  sheetAllowedDetents: Platform.OS === 'ios' ? [0.5, 1] : 'fitToContents',
                  sheetCornerRadius: 24,
                  contentStyle: { backgroundColor: colors.sheet },
                }}
              />
            </Stack>
          </Gate>
        </CoreProvider>
      )}
    </ThemeProvider>
  );
}

/** The app once the core has booted; before that its connection state or first-launch questions. */
function Gate({ children }: { children: ReactNode }) {
  const expired = useCoreSelect((state) => state.expired);
  const connected = useCoreSelect((state) => state.connected);
  const onboarding = useCoreSelect((state) => (state.onboarding && showsOnboarding(state) ? state.onboarding : null));
  const send = useConnectionSend();
  if (expired) return <Message text="The connection to spotatui was refused or closed." />;
  if (!connected) return <Message text="Connecting…" />;
  if (onboarding) return <Onboarding view={onboarding} onReply={(reply) => send({ type: 'onboarding', reply })} />;
  return children;
}

function Message({ text, onRetry }: { text: string; onRetry?: () => void }) {
  return (
    <View style={styles.message}>
      <Text style={type.body}>{text}</Text>
      {onRetry && (
        <Pressable style={styles.retry} onPress={onRetry} accessibilityRole="button">
          <Text style={[type.body, styles.retryLabel]}>Try again</Text>
        </Pressable>
      )}
    </View>
  );
}

/** From iOS 26 a swipe from any point of a screen goes back, unless the screen turns that off. */
const EDGE_BACK = { fullScreenGestureEnabled: false };

const styles = StyleSheet.create({
  message: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 24, backgroundColor: colors.background },
  retry: { minHeight: TOUCH, justifyContent: 'center', marginTop: 12, paddingHorizontal: 16 },
  retryLabel: { color: colors.accent },
});
