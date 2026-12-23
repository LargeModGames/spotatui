import { router } from 'expo-router';
import { useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Cover } from '@/components/Cover';
import { GlassSheet } from '@/components/Glass';
import { Icon } from '@/components/Icon';
import { shownMenu, type MenuRow } from '@/menu';
import { Choice, Popup, Rule, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts } from '@/theme';

/** The menu sheet: the rows of `openMenu`, one level at a time. */
export default function MenuSheet() {
  const term = useTerminal();
  const menu = shownMenu();
  const insets = useSafeAreaInsets();
  const [path, setPath] = useState<MenuRow[]>([]);
  if (!menu) return null;
  const parent = path[path.length - 1];
  const groups = parent ? [parent.entries ?? []] : menu.groups;
  const press = (row: MenuRow) => {
    if (row.entries) return setPath([...path, row]);
    router.back();
    row.onPress?.();
  };
  const back = () => setPath(path.slice(0, -1));
  const title = parent?.label ?? menu.title;
  const subtitle = !parent && menu.subtitle;
  const entries = groups.map((group, index) => (
    <View key={index} style={!term && styles.group}>
      {term && index > 0 && <Rule label="" />}
      {group.map((row) => {
        const onPress = () => press(row);
        if (term) return <Choice key={row.id} label={row.entries ? `${row.label} ▸` : row.label} on={row.selected} onPress={onPress} />;
        return (
          <Pressable key={row.id} style={styles.row} onPress={onPress} accessibilityRole="button" accessibilityLabel={row.label} accessibilityState={{ selected: !!row.selected }}>
            {row.icon && <Icon name={row.icon} size={22} color={row.selected ? colors.accent : colors.text} />}
            <Text style={[styles.label, row.selected && styles.on]} numberOfLines={1}>{row.label}</Text>
            {row.selected && <Icon name="check" size={18} color={colors.accent} />}
            {row.entries && <Icon name="forward" size={16} color={colors.muted} />}
          </Pressable>
        );
      })}
    </View>
  ));
  if (term) {
    return (
      <Popup title={title} onClose={() => router.back()}>
        {!!subtitle && <T color={term.T.dim}>{subtitle}</T>}
        {parent && <Choice label="← Back" onPress={back} />}
        <ScrollView key={parent?.id} style={{ maxHeight: term.row * (parent ? 20 : 22) }} snapToInterval={term.row * 2}>
          {entries}
        </ScrollView>
      </Popup>
    );
  }
  const header = (
    <View style={styles.head}>
      {parent ? (
        <Pressable style={styles.back} onPress={back} accessibilityLabel="Back">
          <Icon name="back" size={22} />
        </Pressable>
      ) : (
        menu.image !== undefined && <Cover uri={menu.image} size={46} radius={8} />
      )}
      <View style={styles.words}>
        <Text style={styles.title} numberOfLines={1}>{title}</Text>
        {!!subtitle && <Text style={styles.subtitle} numberOfLines={1}>{subtitle}</Text>}
      </View>
    </View>
  );
  const pad = { paddingBottom: insets.bottom + 20 };
  return <GlassSheet key={parent?.id} style={[styles.sheet, pad]} header={header}>{entries}</GlassSheet>;
}

const styles = StyleSheet.create({
  sheet: { paddingHorizontal: 20, paddingTop: 22, backgroundColor: colors.sheet },
  head: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: 46, marginBottom: 8 },
  back: { width: 36, height: 44, justifyContent: 'center' },
  words: { flex: 1, minWidth: 0, gap: 2 },
  title: { fontFamily: fonts.bold, fontSize: 16, color: colors.text },
  subtitle: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  group: { paddingVertical: 6, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border },
  row: { height: 52, flexDirection: 'row', alignItems: 'center', gap: 14 },
  label: { flex: 1, fontFamily: fonts.semibold, fontSize: 15.5, color: colors.text },
  on: { color: colors.accent },
});
