import { describe, expect, it } from "vitest";
import type { SettingRow } from "./bindings/SettingRow";
import {
  backdropLook,
  bassOf,
  drawingSize,
  fadeStep,
  LIGHT_LIMIT,
  NO_BACKDROP,
  restingFlow,
  softened,
  stepFlow,
} from "./backdropModel";
import { SAMPLE_SIZE } from "./coverPalette";
import { luminance, toLinear } from "./visualizerModel";

type Pixel = [number, number, number];

const cover = (pixel: (x: number, y: number) => Pixel) =>
  new Uint8ClampedArray(
    Array.from({ length: SAMPLE_SIZE * SAMPLE_SIZE }, (_, at) => [
      ...pixel(at % SAMPLE_SIZE, Math.floor(at / SAMPLE_SIZE)),
      255,
    ]).flat(),
  );

const pixelAt = (pixels: Uint8ClampedArray, x: number, y: number): Pixel => {
  const at = (y * SAMPLE_SIZE + x) * 4;
  return [pixels[at], pixels[at + 1], pixels[at + 2]];
};

const lights = (pixels: Uint8ClampedArray) =>
  Array.from({ length: SAMPLE_SIZE * SAMPLE_SIZE }, (_, at) =>
    luminance(
      [0, 1, 2].map((part) => toLinear(pixels[at * 4 + part])) as Pixel,
    ),
  );

const row = (id: string, value: SettingRow["value"]) =>
  ({ id: `behavior.artwork_background${id}`, value }) as SettingRow;
const choice = (value: string) =>
  row("", { kind: "choice", value, options: [], labels: [] });

describe("backdropLook", () => {
  it("is off without its rows and in Off", () => {
    expect(backdropLook(undefined)).toEqual(NO_BACKDROP);
    expect(backdropLook([choice("Off")])).toEqual(NO_BACKDROP);
  });

  it("reads the mode, the intensity and the audio row", () => {
    expect(
      backdropLook([
        choice("Ambient"),
        row("_intensity", { kind: "number", value: 60 }),
        row("_audio", { kind: "bool", value: true }),
      ]),
    ).toEqual({ mode: "Ambient", intensity: 0.6, audio: true });
  });

  it("has no audio where the row is missing", () => {
    expect(backdropLook([choice("Static")]).audio).toBe(false);
  });
});

describe("softened", () => {
  it.each<[string, Pixel]>([
    ["white", [255, 255, 255]],
    ["yellow", [255, 240, 0]],
    ["neon green", [0, 255, 60]],
    ["pink", [255, 180, 210]],
  ])("keeps a %s cover under the light limit", (_, colour) => {
    const brightest = Math.max(...lights(softened(cover(() => colour))));
    expect(brightest).toBeLessThanOrEqual(LIGHT_LIMIT + 0.002);
  });

  it("lifts a black cover to the panel's darkness", () => {
    const [r, g, b] = pixelAt(softened(cover(() => [0, 0, 0])), 32, 32);
    expect([g, b]).toEqual([r, r]);
    expect(r).toBeGreaterThanOrEqual(16);
    expect(r).toBeLessThanOrEqual(20);
  });

  it("keeps the two sides of a cover apart and leaves no edge between them", () => {
    const soft = softened(
      cover((x) => (x < SAMPLE_SIZE / 2 ? [220, 20, 20] : [20, 40, 220])),
    );
    const [leftRed, , leftBlue] = pixelAt(soft, 4, 32);
    const [rightRed, , rightBlue] = pixelAt(soft, 60, 32);
    expect(leftRed).toBeGreaterThan(leftBlue * 2);
    expect(rightBlue).toBeGreaterThan(rightRed * 2);
    for (let x = 1; x < SAMPLE_SIZE; x++)
      expect(
        Math.abs(pixelAt(soft, x, 32)[0] - pixelAt(soft, x - 1, 32)[0]),
      ).toBeLessThan(30);
  });

  it("lets a small vivid part show in a grey cover", () => {
    const soft = softened(
      cover((x, y) => ((x + y) % 5 === 0 ? [240, 90, 0] : [128, 128, 128])),
    );
    const [r, , b] = pixelAt(soft, 32, 32);
    expect(r).toBeGreaterThan(b * 1.5);
  });
});

describe("fadeStep", () => {
  it("reaches the same mix in many steps as in one", () => {
    let left = 1;
    for (let at = 0; at < 10; at++)
      left *= 1 - fadeStep(at / 20, (at + 1) / 20);
    expect(1 - left).toBeCloseTo(fadeStep(0, 0.5));
    expect(fadeStep(0.9, 1.2)).toBe(1);
  });
});

describe("stepFlow", () => {
  const run = (
    flow: ReturnType<typeof restingFlow>,
    seconds: number,
    moving: boolean,
    bass = 0,
  ) => {
    for (let at = 0; at < seconds * 30; at++)
      stepFlow(flow, moving, bass, 1 / 30);
    return flow;
  };

  it("moves while music plays and comes to a full stop after it", () => {
    const flow = run(restingFlow(), 4, true);
    expect(flow.phase).toBeGreaterThan(3);
    run(flow, 4, false);
    const { phase } = flow;
    expect(flow.speed).toBe(0);
    expect(run(flow, 1, false).phase).toBe(phase);
  });

  it("answers a beat, not a steady loud bass", () => {
    const steady = run(restingFlow(), 12, true, 0.9);
    const quiet = run(restingFlow(), 12, true, 0.2);
    const { pulse } = quiet;
    run(quiet, 0.2, true, 0.9);
    expect(quiet.pulse).toBeGreaterThan(pulse + 0.5);
    expect(quiet.pulse).toBeGreaterThan(steady.pulse);
  });
});

it("bassOf reads the low bands, and the loudness of a waveform", () => {
  const levels = Array.from({ length: 75 }, (_, at) => (at < 12 ? 255 : 0));
  expect(bassOf({ levels, wave: [] })).toBe(1);
  expect(bassOf({ levels: [...levels].reverse(), wave: [] })).toBe(0);
  expect(bassOf({ levels: [], wave: [0, 0, 0] })).toBe(0);
  expect(bassOf({ levels: [], wave: [127, -127] })).toBe(1);
  expect(bassOf({ levels: [], wave: [] })).toBe(0);
});

it("drawingSize halves a panel and caps a full screen", () => {
  expect(drawingSize(348, 760)).toEqual([174, 380]);
  expect(drawingSize(3840, 2160)).toEqual([960, 540]);
  expect(drawingSize(0, 0)).toEqual([1, 1]);
});
