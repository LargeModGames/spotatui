import { router } from 'expo-router';

import type { IconName } from '@/components/Icon';

/** One row of the menu sheet: it runs `onPress`, or opens `entries` as the next level. */
export interface MenuRow {
  id: string;
  label: string;
  icon?: IconName;
  selected?: boolean;
  onPress?: () => void;
  entries?: MenuRow[];
}

export interface Menu {
  title: string;
  subtitle?: string;
  image?: string | null;
  groups: MenuRow[][];
}

let current: Menu | null = null;

/** Opens the menu sheet with these rows. A route parameter cannot carry the callbacks, so the sheet reads them here. */
export function openMenu(menu: Menu) {
  current = menu;
  router.push('/menu');
}

export function shownMenu(): Menu | null {
  return current;
}
