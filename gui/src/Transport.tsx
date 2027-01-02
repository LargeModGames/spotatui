import type { PointerEvent, Ref, WheelEvent } from "react";
import { EN, type GuiStrings, fmt } from "./i18n";
import type { Action } from "./bindings/Action";
import type { NowPlaying } from "./bindings/NowPlaying";
import type { Position } from "./connection";
import { clock } from "./format";
import { Glyph } from "./Icon";
import { fillTransform, usePosition } from "./usePosition";

/** Shuffle, previous, play or pause, next and repeat for the playing item. */
export function Transport({
  s = EN,
  item,
  connected,
  send,
}: {
  s?: GuiStrings;
  item: NowPlaying | null;
  connected: boolean;
  send: (action: Action) => void;
}) {
  const playing = item?.is_playing ?? false;
  const repeat = item?.repeat ?? "off";
  return (
    <div className="buttons">
      <button
        type="button"
        className="icon-button"
        aria-label={s.shuffle}
        title={s.shuffle}
        aria-pressed={item?.shuffle ?? false}
        disabled={!connected}
        onClick={() => send("ToggleShuffle")}
      >
        <Glyph name="shuffle" />
      </button>
      <button
        type="button"
        className="icon-button"
        aria-label={s.previous}
        title={s.previous}
        disabled={!connected}
        onClick={() => send("PreviousTrack")}
      >
        <Glyph name="previous" />
      </button>
      <button
        type="button"
        className="play-toggle"
        aria-label={playing ? s.pause : s.play}
        title={playing ? s.pause : s.play}
        disabled={!connected}
        onClick={() => send("TogglePlayback")}
      >
        <Glyph name={playing ? "pause" : "play"} />
      </button>
      <button
        type="button"
        className="icon-button"
        aria-label={s.next}
        title={s.next}
        disabled={!connected}
        onClick={() => send("NextTrack")}
      >
        <Glyph name="next" />
      </button>
      <button
        type="button"
        className="icon-button"
        aria-label={repeat === "track" ? s.repeat_one : s.repeat}
        title={repeat === "track" ? s.repeat_one : s.repeat}
        aria-pressed={repeat !== "off"}
        disabled={!connected}
        onClick={() => send("CycleRepeat")}
      >
        <Glyph name="repeat" />
        {repeat === "track" && <sup>1</sup>}
      </button>
    </div>
  );
}

/** Keep clock updates local to the text, even beside a large queue. */
export function ElapsedTime({
  position,
  active,
  item,
}: {
  position: Position | null;
  active: boolean;
  item: NowPlaying;
}) {
  const ms = usePosition(position, active && item.is_playing);
  return clock(Math.min(ms, item.duration_ms || ms));
}

/** The elapsed time, the seek slider and the length of the playing item. */
export function Progress({
  s = EN,
  item,
  elapsed,
  fill,
  connected,
  send,
}: {
  s?: GuiStrings;
  item: NowPlaying | null;
  elapsed: number;
  fill?: Ref<HTMLDivElement>;
  connected: boolean;
  send: (action: Action) => void;
}) {
  const duration = item?.duration_ms ?? 0;
  const ms = duration ? Math.min(elapsed, duration) : elapsed;
  const length = item?.is_live ? s.live : clock(duration);
  return (
    <div className="progress">
      <span>{clock(ms)}</span>
      <Meter
        label={s.seek}
        fill={fill}
        ratio={duration ? ms / duration : 0}
        text={fmt(s.seek_position, { position: clock(ms), length })}
        disabled={!connected || !duration}
        onPick={(ratio) => send({ SeekTo: Math.round(ratio * duration) })}
        onStep={(up) => send(up ? "SeekForward" : "SeekBackward")}
      />
      <span>{length}</span>
    </div>
  );
}

const STEP_KEYS: Record<string, boolean> = {
  ArrowRight: true,
  ArrowUp: true,
  ArrowLeft: false,
  ArrowDown: false,
};

const WHEEL_NOTCH = 100;
const WHEEL_PAUSE_MS = 200;

/** A thin slider: a press or a drag picks the fraction of its width left of the pointer on release, an arrow key steps, and so does the wheel when `onWheelStep` is set. */
export function Meter({
  label,
  ratio,
  text,
  disabled,
  onPick,
  fill,
  onStep,
  onWheelStep,
}: {
  label: string;
  ratio: number;
  text: string;
  disabled: boolean;
  onPick: (ratio: number) => void;
  fill?: Ref<HTMLDivElement>;
  onStep: (up: boolean) => void;
  onWheelStep?: (up: boolean) => void;
}) {
  const style = { transform: fillTransform(clamp(ratio)) };
  return (
    <div
      className="meter"
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamp(ratio) * 100)}
      aria-valuetext={text}
      aria-disabled={disabled}
      onPointerDown={(event) => {
        if (disabled || event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.dataset.drag = String(event.pointerId);
        follow(event.currentTarget, pointerRatio(event));
      }}
      onPointerMove={(event) => {
        if (!disabled && dragging(event))
          follow(event.currentTarget, pointerRatio(event));
      }}
      onPointerUp={(event) => {
        if (!disabled && dragging(event)) onPick(pointerRatio(event));
      }}
      onLostPointerCapture={(event) => {
        if (dragging(event)) delete event.currentTarget.dataset.drag;
      }}
      onKeyDown={(event) => {
        const up = STEP_KEYS[event.key];
        if (disabled || up === undefined) return;
        event.preventDefault();
        onStep(up);
      }}
      onWheel={(event) => {
        if (!disabled && onWheelStep) wheel(event, onWheelStep);
      }}
    >
      <div className="meter-track">
        <div ref={fill} style={style} />
      </div>
      <div ref={fill} className="meter-thumb" style={style} />
    </div>
  );
}

function pointerRatio(event: PointerEvent<HTMLDivElement>): number {
  const box = event.currentTarget.getBoundingClientRect();
  return clamp((event.clientX - box.left) / box.width);
}

/** Adds the wheel delta to a total kept on the meter and steps once per notch of it, so a trackpad burst is not a step per event; a pause starts a new total. */
function wheel(
  event: WheelEvent<HTMLDivElement>,
  onStep: (up: boolean) => void,
) {
  const data = event.currentTarget.dataset;
  const paused =
    data.wheelAt === undefined ||
    event.timeStamp - Number(data.wheelAt) > WHEEL_PAUSE_MS;
  let total =
    (paused ? 0 : Number(data.wheel)) +
    event.deltaY * (event.deltaMode === 1 ? WHEEL_NOTCH : 1);
  while (Math.abs(total) >= WHEEL_NOTCH) {
    onStep(total < 0);
    total -= Math.sign(total) * WHEEL_NOTCH;
  }
  data.wheel = String(total);
  data.wheelAt = String(event.timeStamp);
}

/** The event comes from the pointer whose press the meter took; a touch the browser captured on its own does not. */
function dragging(event: PointerEvent<HTMLDivElement>): boolean {
  return event.currentTarget.dataset.drag === String(event.pointerId);
}

/** Draws the bar at the pointer outside React, so a playback push during the drag cannot move it back. */
function follow(meter: HTMLDivElement, ratio: number) {
  meter.style.setProperty("--drag", `${ratio * 100}%`);
}

function clamp(ratio: number): number {
  return Math.min(1, Math.max(0, ratio));
}
