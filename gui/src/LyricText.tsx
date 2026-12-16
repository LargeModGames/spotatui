import { memo } from "react";
import type { Action } from "./bindings/Action";
import type { LyricLine } from "./bindings/LyricLine";
import "./LyricText.css";

/** Keep the list stable while the playback clock advances within a line. */
export const LyricRows = memo(function LyricRows({
  lines,
  current,
  synced,
  connected,
  send,
  room = false,
}: {
  lines: LyricLine[];
  current: number;
  synced: boolean;
  connected: boolean;
  send: (action: Action) => void;
  room?: boolean;
}) {
  return lines.map((line, row) => {
    let style;
    if (synced && row < current) style = room ? "sung" : "past";
    if (synced && !room && row > current) style = "future";
    return (
      <li
        key={`${row}-${line.at_ms}`}
        aria-current={row === current ? "true" : undefined}
        className={style}
      >
        <LyricText
          line={line}
          synced={synced}
          tabStop={row === Math.max(current, 0)}
          connected={connected}
          send={send}
        />
      </li>
    );
  });
});

/** A lyric line: a button that seeks to its start when synced, plain text when not. */
export function LyricText({
  line,
  synced,
  tabStop,
  connected,
  send,
}: {
  line: LyricLine;
  synced: boolean;
  tabStop: boolean;
  connected: boolean;
  send: (action: Action) => void;
}) {
  const text = line.text || "♪";
  if (!synced) return text;
  return (
    <button
      type="button"
      className="lyric-seek"
      tabIndex={tabStop ? 0 : -1}
      onClick={() => {
        if (connected) send({ SeekTo: line.at_ms });
      }}
    >
      {text}
    </button>
  );
}
