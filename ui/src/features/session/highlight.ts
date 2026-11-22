// Keyword highlighting (Task 21, board M3Sessions): rules kept on this device, matched against terminal lines already
// in the webview. Nothing here leaves the webview: no command, no log, no event.
import { create } from "zustand";

export const HIGHLIGHT_COLOURS = ["red", "amber", "teal", "violet"] as const;
export type HighlightColour = (typeof HIGHLIGHT_COLOURS)[number];
export const COLOUR_NAME: Record<HighlightColour, string> = {
  red: "Red",
  amber: "Amber",
  teal: "Teal",
  violet: "Violet",
};
/** The swatch and the tint's source colour (board M3Sessions). */
export const COLOUR_HEX: Record<HighlightColour, string> = {
  red: "#f87171",
  amber: "#f5a524",
  teal: "#5eead4",
  violet: "#c4b5fd",
};
/** `off: "slow"`: turned off by the per-line budget, which the settings row says. */
export type HighlightRule = { pattern: string; colour: HighlightColour; enabled: boolean; off?: "slow" };

export const HIGHLIGHTS_KEY = "hopkeel.highlights.v1";
export const SLOW_NOTE = "Turned off: this pattern took too long on one line.";
/** One rule may spend this long on one line before it is turned off. */
export const LINE_BUDGET_MS = 2;
/** At most this many marks per rule per line. */
const MAX_HITS = 32;
const PATTERN_MAX = 200;

const isColour = (v: unknown): v is HighlightColour => HIGHLIGHT_COLOURS.some((c) => c === v);
const toRule = (v: unknown): HighlightRule | null => {
  if (typeof v !== "object" || v === null) return null;
  const r = v as Record<string, unknown>; // narrowed field by field below
  if (typeof r.pattern !== "string" || !isColour(r.colour) || typeof r.enabled !== "boolean") return null;
  if (!compileRule(r.pattern).ok) return null;
  return { pattern: r.pattern, colour: r.colour, enabled: r.enabled, ...(r.off === "slow" ? { off: "slow" } : {}) };
};

export function readRules(): HighlightRule[] {
  try {
    const p: unknown = JSON.parse(localStorage.getItem(HIGHLIGHTS_KEY) ?? "[]");
    return Array.isArray(p) ? p.map(toRule).filter((r): r is HighlightRule => r !== null) : [];
  } catch {
    return [];
  }
}
function save(rules: HighlightRule[]) {
  useHighlights.setState({ rules });
  try {
    localStorage.setItem(HIGHLIGHTS_KEY, JSON.stringify(rules));
  } catch {
    /* not persisted */
  }
}

type Store = { rules: HighlightRule[]; turnOffSlow: (i: number) => void };
export const useHighlights = create<Store>(() => ({
  rules: readRules(),
  turnOffSlow: (i) => {
    const { rules } = useHighlights.getState();
    if (rules[i]?.enabled) save(rules.map((r, j) => (j === i ? { ...r, enabled: false, off: "slow" } : r)));
  },
}));

const SLASHED = /^\/(.+)\/([imsu]*)$/;
// A repeated group that itself repeats, e.g. (a+)+ or (\w+\s?)*: it can backtrack for longer than any budget, and a
// regex can't be stopped once it runs, so it is refused before it ever does.
const NESTED = /\((?:[^()\\]|\\.)*[+*}](?:[^()\\]|\\.)*\)(?:[+*]|\{\d+,\d*\})/;

/** A word (matched as typed) or a /pattern/ (a regular expression, compiled once). */
export function compileRule(pattern: string): { ok: true; re: RegExp } | { ok: false; reason: string } {
  const p = pattern.trim();
  if (!p) return { ok: false, reason: "Type a word or a /pattern/." };
  if (p.length > PATTERN_MAX) return { ok: false, reason: `Keep it under ${PATTERN_MAX} characters.` };
  const m = SLASHED.exec(p);
  const source = m?.[1] ?? p.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
  if (m && NESTED.test(source))
    return { ok: false, reason: "This pattern could take too long: it repeats something that already repeats." };
  let re: RegExp;
  try {
    re = new RegExp(source, `${m?.[2] ?? ""}g`);
  } catch {
    return { ok: false, reason: "This isn't a valid pattern." };
  }
  if (re.test("")) return { ok: false, reason: "This pattern matches empty text, so it would mark everything." };
  re.lastIndex = 0;
  return { ok: true, re };
}

/** The hits on one line, as [rule index, start, length] in string offsets. A rule (null: off or unusable) that runs
 * past the budget on this line marks nothing and `onSlow` turns it off. */
export function scanLine(
  rules: readonly (RegExp | null)[],
  text: string,
  onSlow?: (i: number) => void,
): [number, number, number][] {
  const hits: [number, number, number][] = [];
  rules.forEach((re, i) => {
    if (!re) return;
    const mine: [number, number, number][] = [];
    const t0 = performance.now();
    re.lastIndex = 0;
    for (let m = re.exec(text); m && mine.length < MAX_HITS; m = re.exec(text)) {
      if (!m[0]) break; // compileRule refuses empty matches; never loop on one
      mine.push([i, m.index, m[0].length]);
    }
    if (performance.now() - t0 > LINE_BUDGET_MS) onSlow?.(i);
    else hits.push(...mine);
  });
  return hits;
}

/** Adds a rule; returns why it was refused, or null. */
export function addRule(pattern: string, colour: HighlightColour): string | null {
  const c = compileRule(pattern);
  if (!c.ok) return c.reason;
  save([...useHighlights.getState().rules, { pattern: pattern.trim(), colour, enabled: true }]);
  return null;
}
export function setRuleOn(i: number, on: boolean) {
  save(
    useHighlights.getState().rules.map((r, j) => (j === i ? { pattern: r.pattern, colour: r.colour, enabled: on } : r)),
  );
}
export const removeRule = (i: number) => save(useHighlights.getState().rules.filter((_, j) => j !== i));

/** `colour` mixed into the terminal background at `amount`, as #rrggbb (xterm decorations take no alpha). */
export function tint(colour: string, background: string, amount: number): string {
  const rgb = (h: string) => {
    const n = /^#[0-9a-f]{6}$/i.test(h) ? parseInt(h.slice(1), 16) : 0;
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  };
  const [a, b] = [rgb(colour), rgb(background)];
  return `#${a
    .map((x, k) =>
      Math.round((b[k] ?? 0) + (x - (b[k] ?? 0)) * amount)
        .toString(16)
        .padStart(2, "0"),
    )
    .join("")}`;
}
