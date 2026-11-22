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
/** `off: "slow"`: a /pattern/ its worker had to stop, which the settings row says. `id`: stable across edits. */
export type HighlightRule = {
  id: string;
  pattern: string;
  colour: HighlightColour;
  enabled: boolean;
  off?: "slow";
};
/** A rule as it runs: a word (main thread, never timed) or a regex's source and flags (the worker). */
export type Compiled = { kind: "word"; word: string } | { kind: "re"; source: string; flags: string };

export const HIGHLIGHTS_KEY = "hopkeel.highlights.v1";
export const SLOW_NOTE = "Turned off: this pattern took too long on one line.";
/** At most this many marks per rule per row. */
const MAX_HITS = 32;
const PATTERN_MAX = 200;

const isColour = (v: unknown): v is HighlightColour => HIGHLIGHT_COLOURS.some((c) => c === v);
const toRule = (v: unknown): HighlightRule | null => {
  if (typeof v !== "object" || v === null) return null;
  const r = v as Record<string, unknown>; // narrowed field by field below
  if (typeof r.pattern !== "string" || !isColour(r.colour) || typeof r.enabled !== "boolean") return null;
  if (!compileRule(r.pattern).ok) return null;
  return {
    id: typeof r.id === "string" && r.id ? r.id : crypto.randomUUID(),
    pattern: r.pattern,
    colour: r.colour,
    enabled: r.enabled,
    ...(r.off === "slow" ? { off: "slow" } : {}),
  };
};
const same = (a: string, b: string) => a.trim() === b.trim();

/** The saved rules; anything malformed, refused or repeated is dropped entry by entry. */
export function readRules(): HighlightRule[] {
  try {
    const p: unknown = JSON.parse(localStorage.getItem(HIGHLIGHTS_KEY) ?? "[]");
    if (!Array.isArray(p)) return [];
    return p
      .map(toRule)
      .filter((r): r is HighlightRule => r !== null)
      .filter((r, i, all) => all.findIndex((x) => same(x.pattern, r.pattern) || x.id === r.id) === i);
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

/** `unavailable`: this window's regex worker never loaded (or failed); /patterns/ mark nothing until a restart. */
type Store = { rules: HighlightRule[]; unavailable?: boolean; turnOffSlow: (id: string) => void };
export const UNAVAILABLE_NOTE = "Pattern highlighting isn't available in this window.";
export const useHighlights = create<Store>(() => ({
  rules: readRules(),
  // Only a /pattern/ can be too slow: words run in linear time and are never turned off.
  turnOffSlow: (id) => {
    const { rules } = useHighlights.getState();
    const r = rules.find((x) => x.id === id);
    const c = r && compileRule(r.pattern);
    if (!r?.enabled || !c?.ok || c.rule.kind !== "re") return;
    save(rules.map((x) => (x.id === id ? { ...x, enabled: false, off: "slow" } : x)));
  },
}));

const SLASHED = /^\/(.+)\/([imsu]*)$/;
// Shapes that can backtrack for a very long time are refused before they ever run (the worker's limit is the
// backstop): a repeated group holding a repeat or a count, e.g. (a+)+, (\w+\s?)*, (a{2})+ ...
const NESTED = /\((?:[^()\\]|\\.)*[+*}](?:[^()\\]|\\.)*\)(?:[+*]|\{\d+,\d*\})/;
// ... a repeated group with alternatives, e.g. (a|aa)+ ...
const ALT_REPEAT = /\((?:[^()\\]|\\.)*\|(?:[^()\\]|\\.)*\)(?:[+*]|\{\d+,\d*\})/;
// ... and two unbounded repeats side by side over the same characters, e.g. \s*\s* or .*.* (a dot overlaps all).
const ATOM = String.raw`(\\.|\[(?:[^\]\\]|\\.)*\]|[^\\()[\]|])`;
const PAIR = new RegExp(String.raw`${ATOM}[*+]\??(?=${ATOM}[*+])`, "g");
const stacked = (source: string) => [...source.matchAll(PAIR)].some(([, a, b]) => a === b || a === "." || b === ".");

/** A word (matched as typed) or a /pattern/ (a regular expression). */
export function compileRule(pattern: string): { ok: true; rule: Compiled } | { ok: false; reason: string } {
  const p = pattern.trim();
  if (!p) return { ok: false, reason: "Type a word or a /pattern/." };
  if (p.length > PATTERN_MAX) return { ok: false, reason: `Keep it under ${PATTERN_MAX} characters.` };
  const m = SLASHED.exec(p);
  if (!m) return { ok: true, rule: { kind: "word", word: p } };
  const source = m[1] ?? "";
  const flags = m[2] ?? "";
  if (NESTED.test(source) || ALT_REPEAT.test(source) || stacked(source))
    return {
      ok: false,
      reason: "This pattern could take too long: it repeats something that already repeats or has alternatives.",
    };
  let re: RegExp;
  try {
    re = new RegExp(source, flags);
  } catch {
    return { ok: false, reason: "This isn't a valid pattern." };
  }
  if (re.test("")) return { ok: false, reason: "This pattern matches empty text, so it would mark everything." };
  return { ok: true, rule: { kind: "re", source, flags } };
}

const WORD_CHAR = /^[\p{L}\p{N}_]$/u;
/** Lookbehind needs WebKitGTK 2.40 / Safari 16.4; older engines get the neighbour check below (detected once). */
const HAS_LOOKBEHIND = (() => {
  try {
    return new RegExp("(?<!a)b", "u").test("b");
  } catch {
    return false;
  }
})();
const words = new Map<string, { re: RegExp; start: boolean; end: boolean }>();
/** A word as a whole-word, any-case pattern (owner 2026-11-22): the escaped text, with a word-boundary check only on
 * a side where the word starts or ends with a letter, digit or underscore (so "[ERR]" matches anywhere). An escaped
 * literal with fixed-width checks runs in linear time: it stays on the main thread, never timed. */
function wordPattern(word: string, lookbehind: boolean) {
  const key = `${lookbehind ? 1 : 0}${word}`;
  let w = words.get(key);
  if (!w) {
    const chars = [...word];
    const edge = (c: string | undefined) => c !== undefined && WORD_CHAR.test(c);
    const start = edge(chars[0]);
    const end = edge(chars[chars.length - 1]);
    const body = word.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
    const before = lookbehind && start ? "(?<![\\p{L}\\p{N}_])" : "";
    const after = lookbehind && end ? "(?![\\p{L}\\p{N}_])" : "";
    w = { re: new RegExp(`${before}${body}${after}`, "giu"), start, end };
    words.set(key, w);
  }
  return w;
}
/** The code point just before `i` (a surrogate pair read whole), or "". */
function charBefore(text: string, i: number): string {
  if (i <= 0) return "";
  const c = text.charCodeAt(i - 1);
  const pair = c >= 0xdc00 && c <= 0xdfff && i >= 2;
  return String.fromCodePoint(text.codePointAt(pair ? i - 2 : i - 1) ?? 0);
}
const charAt = (text: string, i: number) => (i < text.length ? String.fromCodePoint(text.codePointAt(i) ?? 0) : "");

/** A word's places in a row, as [start, length] string offsets: whole words, any case. `lookbehind` is for tests. */
export function wordHits(word: string, text: string, lookbehind = HAS_LOOKBEHIND): [number, number][] {
  const { re, start, end } = wordPattern(word, lookbehind);
  const hits: [number, number][] = [];
  re.lastIndex = 0;
  for (let m = re.exec(text); m && hits.length < MAX_HITS; m = re.exec(text)) {
    const at = m.index;
    const len = m[0].length;
    // Without lookbehind: the neighbours are checked here; a miss moves on by one character.
    if (
      !lookbehind &&
      ((start && WORD_CHAR.test(charBefore(text, at))) || (end && WORD_CHAR.test(charAt(text, at + len))))
    ) {
      // A whole code point on: under the u flag an index inside a surrogate pair is moved back to its start.
      re.lastIndex = at + ((text.codePointAt(at) ?? 0) > 0xffff ? 2 : 1);
      continue;
    }
    hits.push([at, len]);
  }
  return hits;
}
/** The line under the add field. */
export const WORD_NOTE = "Words match whole words, any case. Use /pattern/ for anything else.";

/** Adds a rule; returns why it was refused, or null. */
export function addRule(pattern: string, colour: HighlightColour): string | null {
  const c = compileRule(pattern);
  if (!c.ok) return c.reason;
  const { rules } = useHighlights.getState();
  if (rules.some((r) => same(r.pattern, pattern))) return "This one is already in the list.";
  save([...rules, { id: crypto.randomUUID(), pattern: pattern.trim(), colour, enabled: true }]);
  return null;
}
export function setRuleOn(id: string, on: boolean) {
  save(
    useHighlights
      .getState()
      .rules.map((r) => (r.id === id ? { id: r.id, pattern: r.pattern, colour: r.colour, enabled: on } : r)),
  );
}
export const removeRule = (id: string) => save(useHighlights.getState().rules.filter((r) => r.id !== id));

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
