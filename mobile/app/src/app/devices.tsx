import { router } from 'expo-router';
import { useEffect } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';

import type { DeviceInfo } from '@gui/bindings/DeviceInfo';

import { GlassSlider } from '@/components/Controls';
import { GlassSheet } from '@/components/Glass';
import { Icon, type IconName } from '@/components/Icon';
import { useChannel, useSend } from '@/core-context';
import { usePlayback, useSlider } from '@/playback';
import { Gauge, Item, Key, Line, Popup, Rule, T } from '@/terminal/kit';
import { INNER, useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton } from '@/theme';

export default function DevicesSheet() {
  const term = useTerminal();
  const send = useSend();
  const { playback } = usePlayback();
  const current = playback?.device ?? null;
  useEffect(() => {
    send('RefreshDevices');
  }, [send, current]);
  const devices = useChannel('devices') ?? [];
  // The device list is only as fresh as its last refresh; the playback names the device now.
  const active = devices.find((device) => device.name === current) ?? devices.find((device) => device.is_active);
  const others = devices.filter((device) => device !== active);
  const volume = playback?.volume ?? active?.volume_percent ?? 0;
  const currentName = active?.name ?? current ?? 'None';
  // The volume buttons of the phone are the control for what the phone itself plays.
  const slider = !playback?.phone_volume && (current || active) && (
    <Volume value={volume} onChange={(percent) => send({ SetVolume: percent })} />
  );
  const rows = others.map(({ id, name, kind }, index) => {
    const key = id ?? `${index}-${name}`;
    const transfer = id ? () => send({ TransferPlayback: { device_id: id, persist: false } }) : undefined;
    const label = `Play on ${name}`;
    if (term) return <Item key={key} name={name} meta={DEVICE_KINDS[kind] ?? kind} onPress={transfer} hint={label} />;
    return (
      <Pressable key={key} style={styles.device} disabled={!id} onPress={transfer} accessibilityRole="button" accessibilityLabel={label}>
        <Icon name={iconFor(kind)} size={24} color={colors.muted} />
        <View style={styles.words}>
          <Text style={styles.deviceName} numberOfLines={1}>{name}</Text>
          <Text style={styles.kind}>{kind}</Text>
        </View>
      </Pressable>
    );
  });
  if (term) {
    return (
      <Popup title="Devices" onClose={() => router.back()}>
        <T bold color={term.T.active}>▶ {currentName}</T>
        {slider}
        {rows.length > 0 && <Rule label="Select another device" />}
        <ScrollView style={{ maxHeight: term.row * 14 }} snapToInterval={term.row * 2}>{rows}</ScrollView>
      </Popup>
    );
  }
  const header = (
    <>
      <Text style={styles.title}>Connect to a device</Text>
      <View style={styles.current}>
        <View style={styles.currentRow}>
          <Icon name={iconFor(active?.kind)} size={28} color={colors.accent} />
          <View style={styles.words}>
            <Text style={styles.currentLabel}>Current device</Text>
            <Text style={styles.currentName} numberOfLines={1}>
              {currentName}
            </Text>
          </View>
        </View>
        {slider}
      </View>
      {others.length > 0 && <Text style={styles.subtitle}>Select another device</Text>}
    </>
  );
  return <GlassSheet style={styles.sheet} header={header} inset={16}>{rows}</GlassSheet>;
}

/** The volume of the playing device; it follows the finger and is sent on release. */
function Volume({ value, onChange }: { value: number; onChange: (percent: number) => void }) {
  const term = useTerminal();
  const { shown, handlers } = useSlider(value, 100, onChange);
  const label = shown > 0 ? 'Mute' : 'Unmute';
  const mute = () => onChange(shown > 0 ? 0 : 50);
  const slider = {
    ...handlers,
    accessibilityRole: 'adjustable' as const,
    accessibilityLabel: 'Volume',
    accessibilityValue: { min: 0, max: 100, now: shown },
  };
  if (term) {
    // Two columns for the popup inset, eight for [Unmute], four for 100% and two gaps.
    const cols = INNER - 2 - 8 - 4 - 2;
    return (
      <Line h={2}>
        <View style={{ width: term.cw * 8 }}><Key label={label} onPress={mute} /></View>
        <View style={{ alignSelf: 'stretch', justifyContent: 'center' }} {...slider}>
          <View pointerEvents="none"><Gauge cols={cols} done={shown / 100} /></View>
        </View>
        <T w={4} align="right">{shown}%</T>
      </Line>
    );
  }
  return (
    <View style={styles.volume}>
      <Pressable style={iconButton} onPress={mute} accessibilityLabel={label}>
        <Icon name={shown > 0 ? 'volume' : 'mute'} size={20} color={colors.muted} />
      </Pressable>
      <GlassSlider volume percent={shown} {...slider} />
      <Text style={styles.percent}>{shown}%</Text>
    </View>
  );
}

const DEVICE_KINDS: Record<string, string> = {
  smartphone: 'Phone',
  tablet: 'Tablet',
  computer: 'Computer',
  tv: 'TV',
  stb: 'TV box',
  castvideo: 'Cast TV',
  castaudio: 'Cast speaker',
  avr: 'AV receiver',
  speaker: 'Speaker',
};

function iconFor(kind: DeviceInfo['kind'] | undefined): IconName {
  switch (kind) {
    case 'smartphone':
    case 'tablet':
      return 'phone';
    case 'computer':
      return 'computer';
    case 'tv':
    case 'castvideo':
    case 'stb':
      return 'tv';
    default:
      return 'speaker';
  }
}

const styles = StyleSheet.create({
  sheet: { paddingHorizontal: 16, paddingTop: 20, paddingBottom: 36, backgroundColor: colors.sheet },
  title: { fontFamily: fonts.extrabold, fontSize: 20, letterSpacing: -0.2, color: colors.text },
  current: { gap: 4, marginTop: 16, padding: 14, paddingBottom: 6, borderRadius: 8, backgroundColor: colors.surface },
  currentRow: { flexDirection: 'row', alignItems: 'center', gap: 14 },
  words: { flex: 1, minWidth: 0, gap: 2 },
  currentLabel: { fontFamily: fonts.bold, fontSize: 13, color: colors.accent },
  currentName: { fontFamily: fonts.bold, fontSize: 16, color: colors.text },
  volume: { flexDirection: 'row', alignItems: 'center', gap: 6, marginLeft: -6 },
  percent: { width: 40, textAlign: 'right', fontFamily: fonts.regular, fontSize: 12, color: colors.muted },
  subtitle: { marginTop: 24, marginBottom: 4, fontFamily: fonts.bold, fontSize: 14, color: colors.text },
  device: { height: 60, flexDirection: 'row', alignItems: 'center', gap: 14, paddingHorizontal: 24 },
  deviceName: { fontFamily: fonts.semibold, fontSize: 15, color: colors.text },
  kind: { fontFamily: fonts.mono, fontSize: 11, color: colors.muted },
});
