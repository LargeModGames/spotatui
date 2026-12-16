import { EN, type GuiStrings } from "./i18n";
import { useLayoutEffect, useRef } from "react";
import type { Action } from "./bindings/Action";
import type { LyricsPayload } from "./bindings/LyricsPayload";
import type { NowPlaying } from "./bindings/NowPlaying";
import { scrollBehavior } from "./motion";
import type { Position } from "./connection";
import "./LyricsPage.css";
import { LyricRows } from "./LyricText";
import { activeLyric } from "./roomModel";
import { usePosition } from "./usePosition";

/** The lyrics of the playing track in the main view. */
export function LyricsPage({
  s = EN,
  item,
  lyrics,
  position,
  active,
  connected,
  send,
}: {
  s?: GuiStrings;
  item: NowPlaying | null;
  lyrics: LyricsPayload | null;
  position: Position | null;
  active: boolean;
  connected: boolean;
  send: (action: Action) => void;
}) {
  const synced = lyrics?.synced ?? false;
  const ms = usePosition(position, !!item?.is_playing && active && synced);
  const lines = lyrics?.lines ?? [];
  const current = synced ? activeLyric(lines, ms) : -1;
  const page = useRef<HTMLDivElement>(null);
  // The page scrolls itself, so the current line can sit in its middle.
  useLayoutEffect(() => {
    const root = page.current;
    const line = root?.querySelector<HTMLElement>('[aria-current="true"]');
    if (!active || !root || !line) return;
    root.scrollTo({
      top: line.offsetTop + line.offsetHeight / 2 - root.clientHeight / 2,
      behavior: scrollBehavior(),
    });
  }, [current, active]);

  const note = !item
    ? s.lyrics_play_song
    : !lyrics || lyrics.status === "loading" || lyrics.status === "not_started"
      ? s.loading_lyrics
      : lyrics.status === "not_found" || lines.length === 0
        ? s.no_lyrics
        : null;
  return (
    <div ref={page} className="lyrics-page" data-focus tabIndex={-1}>
      {note ? (
        <p className="lyrics-page-note" role="status">
          {note}
        </p>
      ) : (
        <>
          {!synced && (
            <p className="lyrics-page-unsynced">{s.lyrics_not_synced}</p>
          )}
          <ol className={synced ? "lyrics-lines synced" : "lyrics-lines"}>
            <LyricRows
              lines={lines}
              current={current}
              synced={synced}
              connected={connected}
              send={send}
            />
          </ol>
        </>
      )}
    </div>
  );
}
