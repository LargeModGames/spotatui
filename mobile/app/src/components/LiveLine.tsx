import { useCallback } from 'react';

import { activeLyric } from '@gui/roomModel';

import { useChannel } from '@/core-context';
import { usePositionSelect } from '@/playback';

/** The synced line at the playback position and the line after it; null without synced lyrics. */
export function useLiveLine(): { line: string; next: string | null } | null {
  const lyrics = useChannel('lyrics');
  const lines = lyrics?.status === 'found' && lyrics.synced ? lyrics.lines : null;
  const select = useCallback((ms: number | null) => (lines && ms !== null ? activeLyric(lines, ms) : -1), [lines]);
  const index = usePositionSelect(select);
  const line = lines?.[index]?.text;
  if (!lines || !line) return null;
  return { line, next: lines[index + 1]?.text || null };
}
