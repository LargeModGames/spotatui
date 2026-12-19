import { useCallback, useEffect, useState } from "react";
import type { LyricsPayload } from "./bindings/LyricsPayload";
import { shownAt, type Position } from "./connection";
import { activeLyric } from "./roomModel";

export function nextSecond(ms: number) {
  return (Math.floor(ms / 1000) + 1) * 1000;
}

/** Interpolate only when a label can change. A late server tick can put the anchor in the future. */
export function usePosition(
  position: Position | null,
  playing: boolean,
  next: (ms: number) => number | undefined = nextSecond,
): number {
  const [now, setNow] = useState(() => performance.now());
  const ms = shownAt(position, playing, now) ?? 0;
  const target = playing && position?.ms != null ? next(ms) : undefined;
  const due =
    target !== undefined && position?.ms != null
      ? position.at + (target - position.ms)
      : null;
  useEffect(() => {
    if (due === null) return;
    let frame = 0;
    const timer = setTimeout(
      () => {
        // As with a continuous animation, hidden tabs wait for the next visible frame.
        frame = requestAnimationFrame(() =>
          setNow(Math.max(due, performance.now())),
        );
      },
      Math.ceil(due - performance.now()),
    );
    return () => {
      clearTimeout(timer);
      cancelAnimationFrame(frame);
    };
  }, [due]);
  return ms;
}

export function useCurrentLyric(
  position: Position | null,
  playing: boolean,
  lyrics: LyricsPayload | null,
) {
  const lines = lyrics?.synced ? lyrics.lines : null;
  const ms = usePosition(
    position,
    playing && !!lines,
    (value) => lines?.[activeLyric(lines, value) + 1]?.at_ms,
  );
  return lines ? activeLyric(lines, ms) : -1;
}

/** The slider exposes whole seconds and a rounded percent to assistive technology. */
export function nextProgress(ms: number, duration: number) {
  if (!duration) return nextSecond(ms);
  if (ms >= duration) return undefined;
  const percent = Math.round((ms / duration) * 100);
  const boundary = ((percent + 0.5) * duration) / 100;
  return Math.min(nextSecond(ms), Math.max(ms + 1, boundary), duration);
}

export function fillTransform(ratio: number) {
  return `translateX(${(ratio - 1) * 100}%)`;
}

/** Let the browser move the meter continuously from the same clock as its labels. */
export function useFill(
  position: Position | null,
  playing: boolean,
  duration: number,
) {
  return useCallback(
    (element: HTMLDivElement | null) => {
      if (
        !element ||
        !playing ||
        position?.ms == null ||
        position.ms >= duration
      )
        return;
      const animation = element.animate(
        [
          { transform: fillTransform(position.ms / duration) },
          { transform: fillTransform(1) },
        ],
        { duration: duration - position.ms, fill: "both" },
      );
      animation.startTime = position.at;
      return () => animation.cancel();
    },
    [position, playing, duration],
  );
}

export function useProgress(
  position: Position | null,
  playing: boolean,
  duration: number,
) {
  const elapsed = usePosition(position, playing, (ms) =>
    nextProgress(ms, duration),
  );
  const fill = useFill(position, playing, duration);
  return { elapsed, fill };
}
