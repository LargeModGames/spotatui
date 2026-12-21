import { useState } from 'react';
import { Modal, Pressable, ScrollView, StyleSheet, Switch, Text, TextInput, View, type TextInputProps } from 'react-native';
import { SafeAreaView, useSafeAreaInsets } from 'react-native-safe-area-context';

import type { SettingRow } from '@gui/bindings/SettingRow';
import type { SettingRowValue } from '@gui/bindings/SettingRowValue';
import { commitValue, sections, setSetting } from '@gui/settingsModel';

import { GlassScreen } from '@/components/Backdrop';
import { BackButton } from '@/components/Controls';
import { Icon } from '@/components/Icon';
import { MINI_PLAYER_SPACE, MiniPlayer } from '@/components/MiniPlayer';
import { YouTubeMusicCard } from '@/components/YouTubeMusicCard';
import { useChannel, useSend } from '@/core-context';
import { Choice, Block, Field, Key, Line, Popup, T } from '@/terminal/kit';
import { Page } from '@/terminal/Playbar';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, TOUCH, type } from '@/theme';
import { sourceName } from '@/youtubeMusic';

const LOOK_HINTS: Record<string, string> = {
  glass: 'The cover is the screen',
  terminal: 'The blocks and colors of the TUI',
};

/** Both looks edit the same rows and always commit the raw option, never its translated label. */
export default function SettingsScreen() {
  const term = useTerminal();
  const rows = useChannel('settings')?.rows;
  const insets = useSafeAreaInsets();
  const groups = sections(rows ?? [], false).map(({ group, heading, rows }) => {
    const items = rows.map((row) => <SettingItem key={row.id} row={row} />);
    return term ? (
      <Block key={group} title={`${heading} Settings (${rows.length} ${rows.length === 1 ? 'item' : 'items'})`}>{items}</Block>
    ) : (
      <View key={group}>
        <Text style={[type.heading, { marginTop: 24, marginBottom: 4 }]}>{heading}</Text>
        {items}
      </View>
    );
  });
  const sources = <Sources />;
  if (term) {
    return <Page title="Settings" tabs={false}>{sources}{rows ? groups : <T color={term.T.dim}>Loading…</T>}</Page>;
  }
  return (
    <GlassScreen>
      <SafeAreaView edges={['top']} style={styles.header}>
        <BackButton />
        <Text style={styles.title}>Settings</Text>
        <View style={styles.spacer} />
      </SafeAreaView>
      <ScrollView contentContainerStyle={{ paddingHorizontal: 16, paddingBottom: MINI_PLAYER_SPACE + insets.bottom }}>
        {sources}
        {rows ? groups : <Text style={type.small}>Loading…</Text>}
      </ScrollView>
      <MiniPlayer edge />
    </GlassScreen>
  );
}

/** The library that Home, Search and Library show, and the YouTube Music account. */
function Sources() {
  const term = useTerminal();
  const send = useSend();
  const source = useChannel('source');
  if (!source || source.compiled.length < 2) return null;
  const options = source.compiled.map((each) => {
    const on = each === source.active;
    const pick = () => !on && send({ SelectSource: each });
    const name = sourceName(each);
    return term ? (
      <Choice key={each} label={name} on={on} onPress={pick} />
    ) : (
      <Option key={each} label={name} on={on} onPress={pick} inset={0} />
    );
  });
  const card = source.compiled.includes('YouTubeMusic') && <YouTubeMusicCard />;
  if (term) return <><Block title="Music source">{options}</Block>{card}</>;
  return (
    <View style={styles.sources}>
      <Text style={[type.heading, { marginTop: 24 }]}>Music source</Text>
      <View>{options}</View>
      {card}
    </View>
  );
}

function Option({ label, on, onPress, inset = 16 }: { label: string; on: boolean; onPress: () => void; inset?: number }) {
  return (
    <Pressable style={[styles.option, { paddingHorizontal: inset }]} onPress={onPress} accessibilityRole="radio" accessibilityState={{ checked: on }}>
      <Text style={[styles.name, on && { color: colors.accent }]}>{label}</Text>
      {on && <Icon name="saved" size={20} color={colors.accent} />}
    </Pressable>
  );
}

function SettingItem({ row }: { row: SettingRow }) {
  const term = useTerminal();
  const send = useSend();
  const [open, setOpen] = useState(false);
  const v = row.value;
  const inline = v.kind === 'bool' || v.kind === 'choice';
  const words = (value?: React.ReactNode) => term ? (
    <>
      <View style={{ flexDirection: 'row', flexWrap: 'wrap', columnGap: term.cw }}>
        <T>{row.name}:</T>
        {value}
      </View>
      <T lines={0} color={term.T.dim}>{row.description}</T>
    </>
  ) : (
    <View style={inline && styles.words}>
      <Text style={styles.name}>{row.name}</Text>
      <Text style={type.small}>{row.description}</Text>
    </View>
  );
  if (v.kind === 'bool') {
    const set = (on: boolean) => send(setSetting(row.id, { Bool: on }));
    if (term) {
      return (
        <Pressable onPress={() => set(!v.value)} accessibilityRole="switch" accessibilityState={{ checked: v.value }} accessibilityLabel={row.name}>
          {words(<T bold={v.value} color={v.value ? term.T.sel : term.T.text}>{v.value ? '[●] On' : '[ ] Off'}</T>)}
        </Pressable>
      );
    }
    return (
      <View style={[styles.item, styles.inline]}>
        {words()}
        <Switch value={v.value} onValueChange={set} trackColor={{ false: colors.surface, true: colors.accent }}
          thumbColor={colors.text} accessibilityLabel={row.name} />
      </View>
    );
  }
  if (v.kind === 'choice') {
    const label = v.labels[v.options.indexOf(v.value)] ?? v.value;
    return (
      <>
        <Pressable style={!term && [styles.item, styles.inline]} onPress={() => setOpen(true)}
          accessibilityRole="button" accessibilityLabel={row.name} accessibilityValue={{ text: label }}>
          {words(term && <T>◆ {label} ◆</T>)}
          {!term && <Text style={type.small}>{label}</Text>}
          {!term && <Icon name="forward" size={18} color={colors.dim} />}
        </Pressable>
        {open && <ChoiceSheet row={row} choice={v} onClose={() => setOpen(false)} />}
      </>
    );
  }
  return (
    <View style={!term && styles.item}>
      {words()}
      <SettingField row={row} />
    </View>
  );
}

function ChoiceSheet({ row, choice, onClose }: {
  row: SettingRow;
  choice: Extract<SettingRowValue, { kind: 'choice' }>;
  onClose: () => void;
}) {
  const term = useTerminal();
  const insets = useSafeAreaInsets();
  const send = useSend();
  const options = choice.options.map((option, index) => {
    const checked = option === choice.value;
    const label = choice.labels[index] ?? option;
    const pick = () => {
      if (!checked) send(setSetting(row.id, { Text: option }));
      onClose();
    };
    return term ? (
      <Choice key={option} label={label} meta={row.id === 'behavior.mobile_look' ? LOOK_HINTS[option] : undefined} on={checked} onPress={pick} />
    ) : (
      <Option key={option} label={label} on={checked} onPress={pick} />
    );
  });
  return (
    <Modal visible transparent animationType={term ? 'fade' : 'slide'} statusBarTranslucent navigationBarTranslucent onRequestClose={onClose}>
      {term ? (
        <Popup title={row.name} onClose={onClose}>
          <ScrollView style={{ maxHeight: term.row * 20, marginHorizontal: -term.cw }} contentContainerStyle={{ paddingHorizontal: term.cw }}>
            {options}
          </ScrollView>
          <Line h={2} justify="flex-end"><Key label="Cancel" onPress={onClose} /></Line>
        </Popup>
      ) : (
        <>
          <Pressable style={styles.backdrop} onPress={onClose} accessibilityRole="button" accessibilityLabel="Close" />
          <View style={[styles.sheet, { paddingBottom: insets.bottom + 16 }]}>
            <Text style={[type.bodyBold, styles.sheetTitle]}>{row.name}</Text>
            <ScrollView>{options}</ScrollView>
          </View>
        </>
      )}
    </Modal>
  );
}

/** A secret starts and ends blank. The core only tells us whether a value has been saved. */
function SettingField({ row }: { row: SettingRow }) {
  const term = useTerminal();
  const send = useSend();
  const [draft, setDraft] = useState<string | null>(null);
  const v = row.value;
  if (v.kind !== 'number' && v.kind !== 'text' && v.kind !== 'secret') return null;
  const input: TextInputProps = {
    value: draft ?? (v.kind === 'secret' ? '' : String(v.value)),
    onChangeText: setDraft,
    onEndEditing: () => {
      const value = draft === null ? null : commitValue(row, draft);
      if (value) send(setSetting(row.id, value));
      setDraft(null);
    },
    secureTextEntry: v.kind === 'secret',
    placeholder: v.kind === 'secret' ? (v.set ? 'Saved' : 'Not set') : undefined,
    autoComplete: v.kind === 'secret' ? 'new-password' : undefined,
    keyboardType: v.kind === 'number' ? 'number-pad' : 'default',
    autoCorrect: false,
    autoCapitalize: 'none',
    returnKeyType: 'done',
    accessibilityLabel: row.name,
  };
  return term ? <Field {...input} /> : <TextInput style={styles.field} placeholderTextColor={colors.dim} {...input} />;
}

const styles = StyleSheet.create({
  header: { flexDirection: 'row', alignItems: 'center' },
  title: { flex: 1, textAlign: 'center', fontFamily: fonts.bold, fontSize: 16, color: colors.text },
  spacer: { width: TOUCH },
  item: { paddingVertical: 12, minHeight: TOUCH },
  inline: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  words: { flex: 1 },
  name: { fontFamily: fonts.semibold, fontSize: 15, color: colors.text },
  field: {
    fontFamily: fonts.regular,
    fontSize: 15,
    color: colors.text,
    borderBottomWidth: 1,
    borderColor: colors.border,
    paddingVertical: 8,
    marginTop: 8,
  },
  backdrop: { flex: 1, backgroundColor: 'rgba(0,0,0,0.6)' },
  sheet: {
    backgroundColor: colors.sheet,
    borderTopLeftRadius: 16,
    borderTopRightRadius: 16,
    maxHeight: '70%',
  },
  sheetTitle: { padding: 16 },
  sources: { gap: 8 },
  option: {
    minHeight: TOUCH,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
  },
});
