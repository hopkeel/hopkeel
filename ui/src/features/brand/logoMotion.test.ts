import { describe, expect, it } from "vitest";
import {
  LAUNCH,
  LINE_LENGTH,
  LOGO_POINTS,
  SMALL,
  WORKING,
  absorbAt,
  absorbViolations,
  landedAt,
  logoFrames,
  svgList,
  type Mode,
} from "./logoMotion";

const last = <T>(xs: readonly T[]) => xs[xs.length - 1];
const MODES: Mode[] = ["launch", "working"];

describe("logo motion keyframes", () => {
  it.each(MODES)("%s ends on the logo: the big dots on its points, the line drawn, small dots gone", (mode) => {
    const f = logoFrames(mode);
    f.big.forEach((b, i) => {
      expect(last(b.cx)).toBeCloseTo(LOGO_POINTS[i]?.[0] ?? NaN, 9);
      expect(last(b.cy)).toBeCloseTo(LOGO_POINTS[i]?.[1] ?? NaN, 9);
    });
    expect(last(f.line.dashoffset)).toBe(0);
    expect(last(f.line.opacity)).toBe(1);
    for (const s of f.small) expect(last(s.opacity)).toBe(0);
  });

  it("launch plays once for 4.5 s and hollows the middle dot as the line finishes", () => {
    const f = logoFrames("launch");
    expect([f.dur, f.loop, f.hollowAt]).toEqual([4.5, false, LAUNCH.de]);
    expect(f.line.dashoffset[0]).toBe(LINE_LENGTH);
    expect([f.big[0]?.cx[0], f.big[0]?.cy[0]]).toEqual([36, 44]);
  });

  it("working loops every 6 s without a seam: its first frame is its last", () => {
    const f = logoFrames("working");
    expect([f.dur, f.loop, f.hollowAt]).toEqual([6, true, null]);
    const tracks = [f.line.dashoffset, f.line.opacity, ...f.big.flatMap((b) => [b.cx, b.cy])];
    for (const t of tracks) expect(t[0]).toBeCloseTo(last(t) ?? NaN, 9);
    // Small dots are invisible at the seam (absorbed at the end, not yet gathered at the start).
    for (const s of f.small) expect([s.opacity[0], last(s.opacity)]).toEqual([0, 0]);
  });

  // Values the motion spec script printed into the approved board (rounded there to 0.1).
  it("matches the script at sampled frames", () => {
    const l = logoFrames("launch");
    expect(
      svgList([l.big[1]?.cx[40] ?? 0, l.big[1]?.cy[40] ?? 0, l.big[1]?.cx[80] ?? 0, l.big[1]?.cy[80] ?? 0], 1),
    ).toBe("94.8;113.1;45.1;103.8");
    const s3 = l.small[3];
    expect(svgList([s3?.cx[60] ?? 0, s3?.cy[60] ?? 0], 1)).toBe("95.7;70.8");
    expect(svgList([s3?.opacity[60] ?? 0, s3?.r[60] ?? 0], 2)).toBe("0.85;4.00");
    const w = logoFrames("working");
    expect(svgList([w.line.dashoffset[30] ?? 0, w.line.dashoffset[110] ?? 0], 1)).toBe("173.0;0.0");
    expect(svgList([w.big[2]?.cx[70] ?? 0, w.big[2]?.cy[70] ?? 0], 1)).toBe("66.3;139.1");
    expect(l.keyTimes).toHaveLength(121);
    expect(svgList(l.keyTimes, 4).startsWith("0.0000;0.0083;")).toBe(true);
  });

  // The script's assert, ported.
  it.each([
    ["launch", LAUNCH],
    ["working", WORKING],
  ] as const)("%s never absorbs a small dot before both its big dots have landed", (_, p) => {
    expect(absorbViolations(p)).toEqual([]);
  });

  it("the absorb check catches a line drawn too early", () => {
    expect(absorbViolations({ ...LAUNCH, ds: 2.9, de: 3.5 }).length).toBeGreaterThan(0);
  });

  it.each(MODES)("%s: each small dot fades only once the line reaches it, after its big dots land", (mode) => {
    const f = logoFrames(mode);
    const p = mode === "launch" ? LAUNCH : WORKING;
    SMALL.forEach(([g, fr], j) => {
      const op = f.small[j]?.opacity ?? [];
      // The first frame, after the dot has fully appeared, where absorption has visibly begun.
      const peak = op.findIndex((o) => o >= 0.85 - 1e-9);
      const fading = op.findIndex((o, n) => n > peak && o < 0.8);
      const t = (fading * f.dur) / (op.length - 1);
      expect(t).toBeGreaterThanOrEqual(absorbAt(p, g, fr) - 0.04);
      expect(t).toBeGreaterThanOrEqual(landedAt(p, g + 1) - 0.05);
    });
  });
});
