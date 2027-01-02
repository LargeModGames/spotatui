import { type RefObject, useLayoutEffect, useRef, useState } from "react";

export const ROW_HEIGHT = 56;
const BLOCK = 8;
type ListPage = ".panel-body" | ".session" | ".party";

/** The page scrolls, including its header. Keep an extra block at each edge. */
export function useRowWindow(
  list: RefObject<HTMLElement | null>,
  count: number,
  cursor: number,
  container: ".screen" | ListPage,
) {
  const [range, setRange] = useState({ start: 0, end: 32 });
  const windowed = count > 64;
  useLayoutEffect(() => {
    const rows = list.current;
    const screen = rows?.closest<HTMLElement>(container);
    if (!windowed || !rows || !screen) return;
    const update = () => {
      if (!screen.clientHeight) return;
      const top =
        screen.getBoundingClientRect().top - rows.getBoundingClientRect().top;
      const block = BLOCK * ROW_HEIGHT;
      const start = Math.max(0, Math.floor(top / block) - 1) * BLOCK;
      const end =
        Math.max(1, Math.ceil((top + screen.clientHeight) / block) + 1) * BLOCK;
      // A focused button in a row that unmounts would leave the keys on <body>.
      const focused = document.activeElement?.closest("[aria-posinset]");
      const index = Number(focused?.getAttribute("aria-posinset")) - 1;
      if (rows.contains(focused ?? null) && (index < start || index >= end))
        rows.focus({ preventScroll: true });
      setRange((old) =>
        old.start === start && old.end === end ? old : { start, end },
      );
    };
    update();
    screen.addEventListener("scroll", update, { passive: true });
    const observer = new ResizeObserver(update);
    observer.observe(screen);
    // A neighbor that grows moves the rows. Only a shared parent changes its size then.
    for (
      let box: HTMLElement | null = rows;
      box && box !== screen;
      box = box.parentElement
    )
      observer.observe(box);
    return () => {
      screen.removeEventListener("scroll", update);
      observer.disconnect();
    };
  }, [list, windowed, container]);
  const start = windowed ? Math.min(range.start, count) : 0;
  const end = windowed ? Math.min(range.end, count) : count;
  const indices = Array.from({ length: end - start }, (_, i) => start + i);
  // Keep the active descendant mounted, even on a jump to the opposite end.
  if (cursor >= 0 && cursor < count) {
    if (cursor < start) indices.unshift(cursor);
    else if (cursor >= end) indices.push(cursor);
  }
  return { windowed, indices };
}

export function showCursor(list: HTMLElement | null) {
  list
    ?.querySelector('[aria-selected="true"]')
    ?.scrollIntoView({ block: "nearest" });
}

/** Queue and history listboxes share the same fixed row height and ARIA positions. */
export function useListWindow(
  count: number,
  cursor: number,
  move: unknown,
  page: ListPage,
) {
  const ref = useRef<HTMLOListElement>(null);
  const { indices, windowed } = useRowWindow(ref, count, cursor, page);
  // `move` is the user's own last move, or false until its row is in place.
  // A song change shifts `cursor` too, and must not scroll the page.
  const handled = useRef<unknown>(null);
  useLayoutEffect(() => {
    // Another client can take the row away and bring it back: that is no new move.
    if (!move || move === handled.current) return;
    handled.current = move;
    if (document.activeElement === ref.current) showCursor(ref.current);
  }, [move]);
  return {
    indices,
    list: {
      ref,
      className: windowed ? "windowed" : undefined,
      style: windowed ? { height: count * ROW_HEIGHT } : undefined,
    },
    row: (index: number) =>
      windowed
        ? {
            style: { top: index * ROW_HEIGHT },
            "aria-posinset": index + 1,
            "aria-setsize": count,
          }
        : undefined,
  };
}
