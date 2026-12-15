import { router } from 'expo-router';
import { useState } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Cover } from '@/components/Cover';
import { Icon } from '@/components/Icon';
import { shownMenu, type MenuRow } from '@/menu';
import { colors, fonts } from '@/theme';

/** An iOS sheet lays out only a scroll view that is its whole content, so there the sheet scrolls and not the list. */
const SHEET_SCROLLS = Platform.OS === 'ios';

/** The menu sheet: the rows of `openMenu`, one level at a time. */
export default function MenuSheet() {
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
  const body = (
    <>
      <View style={styles.head}>
        {parent ? (
          <Pressable style={styles.back} onPress={() => setPath(path.slice(0, -1))} accessibilityLabel="Back">
            <Icon name="back" size={22} />
          </Pressable>
        ) : (
          menu.image !== undefined && <Cover uri={menu.image} size={46} radius={8} />
        )}
        <View style={styles.words}>
          <Text style={styles.title} numberOfLines={1}>
            {parent ? parent.label : menu.title}
          </Text>
          {!parent && !!menu.subtitle && (
            <Text style={styles.subtitle} numberOfLines={1}>
              {menu.subtitle}
            </Text>
          )}
        </View>
      </View>
      {groups.map((group, index) => (
        <View key={index} style={styles.group}>
          {group.map((row) => (
            <Pressable key={row.id} style={styles.row} onPress={() => press(row)} accessibilityRole="button" accessibilityState={{ selected: !!row.selected }}>
              {row.icon && <Icon name={row.icon} size={22} color={row.selected ? colors.accent : colors.text} />}
              <Text style={[styles.label, row.selected && styles.on]} numberOfLines={1}>
                {row.label}
              </Text>
              {row.selected && <Icon name="check" size={18} color={colors.accent} />}
              {row.entries && <Icon name="forward" size={16} color={colors.muted} />}
            </Pressable>
          ))}
        </View>
      ))}
    </>
  );
  const pad = { paddingBottom: insets.bottom + 20 };
  return SHEET_SCROLLS ? (
    <ScrollView contentContainerStyle={[styles.sheet, pad]}>{body}</ScrollView>
  ) : (
    <View style={[styles.sheet, pad]}>{body}</View>
  );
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
