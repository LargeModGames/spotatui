import type { SettingRow } from "./bindings/SettingRow";
import type { VisualizerFrame } from "./bindings/VisualizerFrame";
import { SAMPLE_SIZE } from "./coverPalette";
import { fromLinear, luminance, toLinear, type Rgb } from "./visualizerModel";

type BackdropMode = "Off" | "Static" | "Ambient";

/** The backdrop rows of the Settings page. */
export interface BackdropLook {
  mode: BackdropMode;
  /** From 0 (the panel) to 1 (the full colours). */
  intensity: number;
  /** The movement follows the sound. */
  audio: boolean;
}

export const NO_BACKDROP: BackdropLook = {
  mode: "Off",
  intensity: 0,
  audio: false,
};

export function backdropLook(rows: SettingRow[] | undefined): BackdropLook {
  const value = (name: string) =>
    rows?.find((row) => row.id === `behavior.artwork_background${name}`)?.value;
  const mode = value("");
  const intensity = value("_intensity");
  const audio = value("_audio");
  if (
    mode?.kind !== "choice" ||
    (mode.value !== "Static" && mode.value !== "Ambient")
  )
    return NO_BACKDROP;
  return {
    mode: mode.value,
    intensity: intensity?.kind === "number" ? intensity.value / 100 : 1,
    audio: audio?.kind === "bool" && audio.value,
  };
}

/** The blur's standard deviation, in sample pixels. */
const BLUR = 5;
/** How much more a vivid pixel counts than a grey one: a plain average of a busy cover is mud. */
const VIVID_WEIGHT = 6;
/** How far the blurred colours move away from their grey; pastels move further, or dimming turns them to mud. */
const VIVID_STRETCH = 1.4;
const PASTEL_STRETCH = 1.4;
/** How much green a yellow loses: dimmed yellow reads as olive, dimmed amber as gold. */
const GOLD = 0.3;
/** The most relative luminance the backdrop reaches; the text colours in style.css count on it. */
export const LIGHT_LIMIT = 0.14;
/** The least one, near the panel's own: a black cover leaves no hole in the page. */
const DARK_LIMIT = 0.006;

const KERNEL = Array.from({ length: BLUR * 6 + 1 }, (_, at) =>
  Math.exp(-((at - BLUR * 3) ** 2) / (2 * BLUR * BLUR)),
);

/** `index` folded back into the sample, as the mirrored sampler does. */
function mirrored(index: number): number {
  if (index < 0) return -1 - index;
  return index < SAMPLE_SIZE ? index : 2 * SAMPLE_SIZE - 1 - index;
}

/** The sample `from` (four floats a pixel) blurred along `step`, with `across` between its lines. */
function blurred(from: Float32Array, step: number, across: number) {
  const to = new Float32Array(from.length);
  for (let line = 0; line < SAMPLE_SIZE; line++)
    for (let at = 0; at < SAMPLE_SIZE; at++) {
      const target = (line * across + at * step) * 4;
      KERNEL.forEach((weight, tap) => {
        const source =
          (line * across + mirrored(at + tap - BLUR * 3) * step) * 4;
        for (let part = 0; part < 4; part++)
          to[target + part] += from[source + part] * weight;
      });
    }
  return to;
}

/** A cover's sRGB pixels as the backdrop uses them: heavily blurred, a little more vivid, never brighter than `LIGHT_LIMIT`. */
export function softened(
  pixels: Uint8ClampedArray,
): Uint8ClampedArray<ArrayBuffer> {
  // The fourth part is the weight, which the blur carries along.
  const weighted = new Float32Array(pixels.length);
  for (let at = 0; at < pixels.length; at += 4) {
    const colour = [0, 1, 2].map((part) => toLinear(pixels[at + part]));
    const vivid = Math.max(...colour) - Math.min(...colour);
    const weight = (pixels[at + 3] / 255) * (1 + VIVID_WEIGHT * vivid) + 1e-6;
    colour.forEach((part, index) => {
      weighted[at + index] = part * weight;
    });
    weighted[at + 3] = weight;
  }
  const soft = blurred(blurred(weighted, 1, SAMPLE_SIZE), SAMPLE_SIZE, 1);
  const out = new Uint8ClampedArray(pixels.length);
  for (let at = 0; at < out.length; at += 4) {
    const colour = [0, 1, 2].map(
      (part) => soft[at + part] / soft[at + 3],
    ) as Rgb;
    const grey = luminance(colour);
    const stretch = VIVID_STRETCH + PASTEL_STRETCH * Math.min(1, grey);
    const vivid = colour.map((part) =>
      Math.max(0, grey + (part - grey) * stretch),
    ) as Rgb;
    const top = Math.max(...vivid);
    if (top > 0)
      vivid[1] *=
        1 - (GOLD * Math.max(0, Math.min(vivid[0], vivid[1]) - vivid[2])) / top;
    const light = luminance(vivid);
    // Dark covers stay as they are; bright ones ease into the limit.
    const scale =
      light > 0 ? (LIGHT_LIMIT * -Math.expm1(-light / LIGHT_LIMIT)) / light : 0;
    const lift = Math.max(0, DARK_LIMIT - light * scale);
    vivid.forEach((part, index) => {
      out[at + index] = fromLinear(part * scale + lift);
    });
    out[at + 3] = 255;
  }
  return out;
}

/** How long one cover takes to become the next. */
export const FADE_SECONDS = 1.4;

export const eased = (t: number) => t * t * (3 - 2 * t);

/** The part of the way left to the next cover that the step from `before` to `after` (0 to 1) covers. */
export function fadeStep(before: number, after: number): number {
  if (after >= 1) return 1;
  return (eased(after) - eased(before)) / (1 - eased(before));
}

/** The movement every backdrop shares. */
export interface Flow {
  phase: number;
  /** 0 at rest, 1 while music plays. */
  speed: number;
  pulse: number;
  /** The slow average of the bass: a beat stands out from it. */
  usual: number;
}

export const restingFlow = (): Flow => ({
  phase: 0,
  speed: 0,
  pulse: 0,
  usual: 0,
});

/** Seconds in which the movement starts and stops, and the pulse rises, falls and gets used to a level. */
const START = 0.6;
const RISE = 0.09;
const FALL = 0.35;
const USUAL = 2.5;
/** How much faster a strong beat moves everything. */
const PULSE_SPEED = 1.5;
/** Slower than this counts as standing still. */
const STILL = 0.01;

const toward = (from: number, to: number, seconds: number, time: number) =>
  to + (from - to) * Math.exp(-seconds / time);

/** Moves `flow` on by `seconds`; `bass` is 0 to 1. */
export function stepFlow(
  flow: Flow,
  moving: boolean,
  bass: number,
  seconds: number,
): void {
  flow.speed = toward(flow.speed, moving ? 1 : 0, seconds, START);
  if (!moving && flow.speed < STILL) flow.speed = 0;
  flow.usual = toward(flow.usual, bass, seconds, USUAL);
  const beat = Math.min(1, Math.max(0, (bass - flow.usual * 0.8) * 2));
  flow.pulse = toward(
    flow.pulse,
    beat,
    seconds,
    beat > flow.pulse ? RISE : FALL,
  );
  flow.phase += seconds * flow.speed * (1 + PULSE_SPEED * flow.pulse);
}

/** The bands that carry the beat. */
const BASS_BANDS = 12;

/** How strong the bass of a visualizer frame is, 0 to 1; a waveform frame gives its loudness. */
export function bassOf({ levels, wave }: VisualizerFrame): number {
  if (levels.length > 0) {
    const bass = levels.slice(0, BASS_BANDS);
    return bass.reduce((sum, level) => sum + level, 0) / bass.length / 255;
  }
  if (wave.length === 0) return 0;
  const power = wave.reduce((sum, value) => sum + (value / 127) ** 2, 0);
  return Math.min(1, Math.sqrt(power / wave.length) * 1.6);
}

/** The longest side of the drawing, which the page then stretches: the picture has no detail to lose. */
const LONGEST = 960;

/** The drawing's size for a box of CSS pixels. */
export function drawingSize(width: number, height: number): [number, number] {
  const scale = Math.min(0.5, LONGEST / Math.max(width, height, 1));
  return [width, height].map((side) =>
    Math.max(1, Math.round(side * scale)),
  ) as [number, number];
}
