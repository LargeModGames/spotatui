import { useCallback } from 'react';

import type { LyricLine } from '@gui/bindings/LyricLine';
import { activeLyric } from '@gui/roomModel';

import { useItemLyrics, usePositionSelect } from '@/playback';

const NO_LINES: LyricLine[] = [];

/** The mini player, full player and lyrics panel share timing and track matching. */
export function useLyrics() {
  const lyrics = useItemLyrics();
  const found = lyrics?.status === 'found';
  const lines = found ? lyrics.lines : NO_LINES;
  const synced = found && lyrics.synced;
  const select = useCallback((ms: number | null) => (synced && ms !== null ? activeLyric(lines, ms) : -1), [synced, lines]);
  const current = usePositionSelect(select);
  return { status: lyrics?.status, lines, synced, current };
}

export function useLiveLine() {
  const { lines, current } = useLyrics();
  const line = lines[current]?.text;
  return line ? { line, next: lines[current + 1]?.text || null } : null;
}
