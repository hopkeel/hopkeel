// The "A + C · Swarm, orbit and land" logo motion, ported from the motion spec script
// (mockup-ui2/gen/logo_hybrid.py): the same phase times, easing, orbit model, per-dot lag and
// the rule that the line absorbs each small dot. Pure: it returns SVG <animate> values sampled
// at N + 1 key times, which the browser plays with no per-frame script.

export type Point = readonly [number, number];

/** Phase times in seconds: gather start, orbit start, land start, land stagger and duration, line draw. */
export type MotionParams = {
  readonly gs: number;
  readonly os: number;
  readonly ls: number;
  readonly stag: number;
  readonly land: number;
  readonly ds: number;
  readonly de: number;
  readonly turns: number;
};

/** The logo's three points, left to right (200-unit viewBox). */
export const LOGO_POINTS: readonly Point[] = [
  [30, 150],
  [100, 90],
  [170, 50],
];
/** The logo's line, and its length (the dash that draws it). */
export const LOGO_PATH = "M30 150 L100 90 L170 50";
export const LINE_LENGTH = 173;

export const LAUNCH: MotionParams = { gs: -1, os: 1.2, ls: 3.0, stag: 0.15, land: 0.4, ds: 3.45, de: 4.1, turns: 1.25 };
export const WORKING: MotionParams = {
  gs: 1.4,
  os: 2.2,
  ls: 4.3,
  stag: 0.15,
  land: 0.4,
  ds: 4.75,
  de: 5.4,
  turns: 1.0,
};
export const LAUNCH_DUR = 4.5;
export const WORKING_DUR = 6;
/** Samples per cycle. */
const N = 120;

const CENTER: Point = [100, 100];
const REST = [144, 264, 24].map((d) => (d * Math.PI) / 180);
/** Small dots: two per segment, at a quarter, half and three quarters along it. */
const FR = [0.25, 0.5, 0.75];
export const SMALL: readonly (readonly [number, number])[] = [0, 1].flatMap((g) => FR.map((fr) => [g, fr] as const));
const BIG_START: readonly Point[] = [
  [36, 44],
  [164, 168],
  [172, 28],
];
const SMALL_START: readonly Point[] = [
  [20, 30],
  [62, 14],
  [118, 22],
  [184, 104],
  [150, 186],
  [26, 120],
];

const ss = (u: number) => {
  const v = Math.max(0, Math.min(1, u));
  return v * v * (3 - 2 * v);
};
const lerp = (a: Point, b: Point, u: number): Point => [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
const pol = (r: number, a: number): Point => [CENTER[0] + r * Math.cos(a), CENTER[1] + r * Math.sin(a)];
const dist = (a: Point, b: Point) => Math.hypot(b[0] - a[0], b[1] - a[1]);
// why: LOGO_POINTS is a fixed three-element literal.
const [P0, P1, P2] = LOGO_POINTS as readonly [Point, Point, Point];
const L1 = dist(P0, P1);
const L2 = dist(P1, P2);
/** How far along the whole line (0..1) small dot (g, fr) sits. */
const along = (g: number, fr: number) => (g === 0 ? L1 * fr : L1 + L2 * fr) / (L1 + L2);
const at = <T>(xs: readonly T[], i: number): T => {
  const v = xs[i];
  if (v === undefined) throw new RangeError(`index ${i}`);
  return v;
};

/** When the line reaches small dot (g, fr), which absorbs it. */
export const absorbAt = (p: MotionParams, g: number, fr: number) => p.ds + (p.de - p.ds) * along(g, fr);
/** When big dot `i` has finished landing. */
export const landedAt = (p: MotionParams, i: number) => p.ls + p.stag * i + p.land;

/**
 * The script's assert: the line never reaches a small dot before both its big dots have
 * (nearly, 50 ms) landed. Returns the violations; empty means the motion is valid.
 */
export function absorbViolations(p: MotionParams) {
  return SMALL.flatMap(([g, fr]) => {
    const when = absorbAt(p, g, fr);
    const landed = landedAt(p, g + 1);
    return when >= landed - 0.05 ? [] : [{ g, fr, when, landed }];
  });
}

function motion(p: MotionParams) {
  const sweep = 2 * Math.PI * p.turns;
  const w = (1.6 * sweep) / (p.ls - p.os);
  const tau = 0.22;
  const extra = w * tau;
  const theta = (t: number, i: number) => {
    const end = at(REST, i) - extra;
    if (t <= p.ls) return end - sweep + sweep * Math.max(0, (t - p.os) / (p.ls - p.os)) ** 1.6;
    return end + w * tau * (1 - Math.exp(-(t - p.ls) / tau));
  };
  const radius = (t: number) => 8 + 47 * ss(Math.min(1, Math.max(0, (t - p.os) / (p.ls - p.os)) * 1.35));
  const big = (t: number, i: number): Point => {
    const o = pol(radius(t), theta(t, i));
    const u = (t - p.ls - p.stag * i) / p.land;
    return u > 0 ? lerp(o, at(LOGO_POINTS, i), ss(u)) : o;
  };
  return { theta, big };
}

export type Mode = "launch" | "working";
export type Track = { readonly cx: readonly number[]; readonly cy: readonly number[] };
export type SmallTrack = Track & { readonly opacity: readonly number[]; readonly r: readonly number[] };
export type LogoFrames = {
  readonly dur: number;
  readonly loop: boolean;
  /** N + 1 key times, 0..1. */
  readonly keyTimes: readonly number[];
  readonly line: { readonly dashoffset: readonly number[]; readonly opacity: readonly number[] };
  readonly small: readonly SmallTrack[];
  readonly big: readonly Track[];
  /** Launch only: when (s) the middle dot turns hollow, over 0.25 s. Working keeps it hollow. */
  readonly hollowAt: number | null;
};

/** Samples the motion: `launch` plays once (4.5 s), `working` loops (6 s). */
export function logoFrames(mode: Mode): LogoFrames {
  const launch = mode === "launch";
  const p = launch ? LAUNCH : WORKING;
  const dur = launch ? LAUNCH_DUR : WORKING_DUR;
  const m = motion(p);
  const ts = Array.from({ length: N + 1 }, (_, n) => (dur * n) / N);

  const lineDraw = (t: number) => LINE_LENGTH * (1 - ss((t - p.ds) / (p.de - p.ds)));
  const dashoffset: number[] = [];
  const lineOpacity: number[] = [];
  for (const t of ts) {
    if (launch) {
      dashoffset.push(lineDraw(t));
      lineOpacity.push(1);
    } else if (t < p.gs - 0.45) {
      dashoffset.push(0);
      lineOpacity.push(1);
    } else if (t < p.gs) {
      dashoffset.push(0);
      lineOpacity.push(1 - ss((t - (p.gs - 0.45)) / 0.45));
    } else {
      dashoffset.push(lineDraw(t));
      lineOpacity.push(1);
    }
  }

  const bigPos = (t: number, i: number): Point => {
    if (t >= p.os) return m.big(t, i);
    const ring = pol(8, m.theta(p.os, i));
    if (launch) {
      const b = 0.08 * i;
      return lerp(at(BIG_START, i), ring, ss((t - b) / (p.os - 0.15 - b)));
    }
    return t >= p.gs ? lerp(at(LOGO_POINTS, i), ring, ss((t - p.gs) / (p.os - p.gs))) : at(LOGO_POINTS, i);
  };
  const chainPos = (t: number, g: number, fr: number) => lerp(bigPos(t, g), bigPos(t, g + 1), fr);

  const small = SMALL.map(([g, fr], j): SmallTrack => {
    // Nearer the leading big dot (g + 1) lags least: a trail behind it.
    const lag = 0.03 + 0.12 * (1 - fr);
    const when = absorbAt(p, g, fr);
    const cx: number[] = [];
    const cy: number[] = [];
    const opacity: number[] = [];
    const r: number[] = [];
    for (const t of ts) {
      let pt: Point;
      let o: number;
      let rr: number;
      if (launch && t < p.os) {
        const b = 0.04 * j;
        const u = ss((t - b) / (p.os - b));
        pt = lerp(at(SMALL_START, j), chainPos(p.os, g, fr), u);
        o = 0.35 + 0.5 * u;
        rr = 2 + 2 * u;
      } else {
        pt = chainPos(Math.max(launch ? p.os : 0, t - lag), g, fr);
        o = 0.85;
        rr = 4;
        if (!launch && t < p.gs) o = 0.85 * ss((t - (p.gs - 0.45)) / 0.45);
      }
      // The line absorbs the dot as it passes.
      const k = ss((t - (when - 0.04)) / 0.22);
      cx.push(pt[0]);
      cy.push(pt[1]);
      opacity.push(o * (1 - k));
      r.push(rr * (1 - 0.5 * k));
    }
    return { cx, cy, opacity, r };
  });

  const big = [0, 1, 2].map((i): Track => {
    const pts = ts.map((t) => bigPos(t, i));
    return { cx: pts.map((q) => q[0]), cy: pts.map((q) => q[1]) };
  });

  return {
    dur,
    loop: !launch,
    keyTimes: ts.map((_, n) => n / N),
    line: { dashoffset, opacity: lineOpacity },
    small,
    big,
    hollowAt: launch ? p.de : null,
  };
}

/** An SVG `values` / `keyTimes` list, with the script's precision. */
export const svgList = (xs: readonly number[], digits: number) => xs.map((x) => x.toFixed(digits)).join(";");
