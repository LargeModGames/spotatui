import { describe, expect, it } from "vitest";
import { nextProgress } from "./usePosition";

describe("seek slider timing", () => {
  it("wakes for the next clock second or rounded percentage, whichever comes first", () => {
    expect(nextProgress(0, 100_000)).toBe(500);
    expect(nextProgress(501, 100_000)).toBe(1_000);
    expect(nextProgress(999, 300_000)).toBe(1_000);
    expect(nextProgress(10_000, 10_148)).toBeLessThan(10_148);
  });

  it("stops at the end but keeps a clock for a live item of unknown length", () => {
    expect(nextProgress(10_145, 10_148)).toBe(10_148);
    expect(nextProgress(10_148, 10_148)).toBeUndefined();
    expect(nextProgress(20_000, 10_148)).toBeUndefined();
    expect(nextProgress(12_300, 0)).toBe(13_000);
  });

  it("does not schedule the same instant again at a floating-point boundary", () => {
    expect(nextProgress(14_500, 100_000)).toBeGreaterThan(14_500);
  });
});
