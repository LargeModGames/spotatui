import type { ReactNode } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';

import { Cover } from '@/components/Cover';
import { Icon, type IconName } from '@/components/Icon';
import { colors, fonts, TOUCH } from '@/theme';

/**
 * One list row: an optional rank, the cover, the title (accent while it plays) and a
 * second line. `duration` and `onMore` add a time and a menu button at the end.
 */
export function TrackRow({
  image,
  title,
  subtitle,
  playing,
  rank,
  cover = true,
  round,
  fallback,
  duration,
  inset = 16,
  onPress,
  onMore,
  children,
}: {
  image: string | null | undefined;
  title: string;
  subtitle?: string;
  playing?: boolean;
  rank?: number;
  cover?: boolean;
  round?: boolean;
  fallback?: IconName;
  duration?: string;
  inset?: number;
  onPress?: () => void;
  onMore?: () => void;
  children?: ReactNode;
}) {
  return (
    <View style={[styles.row, { paddingLeft: inset, paddingRight: onMore ? inset - 16 : inset }]}>
      <Pressable style={styles.main} onPress={onPress} disabled={!onPress} accessibilityRole="button" accessibilityLabel={title}>
        {rank !== undefined && <Text style={[styles.rank, playing && styles.accent]}>{rank}</Text>}
        {cover && <Cover uri={image} size={48} radius={round ? 24 : 8} fallback={fallback} />}
        <View style={styles.words}>
          <View style={styles.titleLine}>
            {playing && <Icon name="playing" size={14} color={colors.accent} />}
            <Text style={[styles.title, playing && styles.accent]} numberOfLines={1}>
              {title}
            </Text>
          </View>
          {!!subtitle && (
            <Text style={styles.subtitle} numberOfLines={1}>
              {subtitle}
            </Text>
          )}
        </View>
        {!!duration && <Text style={styles.duration}>{duration}</Text>}
      </Pressable>
      {children}
      {onMore && (
        <Pressable style={styles.more} onPress={onMore} accessibilityLabel={`More for ${title}`}>
          {/* The Material icon mounts in two passes, which is slow in a long list. */}
          {Platform.OS === 'ios' ? <Icon name="more" size={20} color={colors.muted} /> : <Text style={styles.dots}>•••</Text>}
        </Pressable>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  row: { height: 62, flexDirection: 'row', alignItems: 'center' },
  main: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 13 },
  words: { flex: 1, minWidth: 0, gap: 3 },
  titleLine: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  title: { flexShrink: 1, fontFamily: fonts.semibold, fontSize: 15.5, color: colors.text },
  accent: { color: colors.accent },
  rank: { width: 22, textAlign: 'right', fontFamily: fonts.monoMedium, fontSize: 13, color: colors.dim },
  subtitle: { fontFamily: fonts.medium, fontSize: 13, color: colors.muted },
  duration: { fontFamily: fonts.monoMedium, fontSize: 12, color: colors.muted, fontVariant: ['tabular-nums'] },
  more: { width: TOUCH, height: TOUCH, alignItems: 'center', justifyContent: 'center' },
  dots: { fontSize: 17, lineHeight: 20, color: colors.muted },
});
