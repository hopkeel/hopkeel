// Highlight rules as xterm decorations behind the matching cells (Task 21; review I-1..I-3). Words match on the main
// thread; /patterns/ go to the regex worker. Each write redoes only the screen rows whose text changed, and rows that
// scrolled past unseen are scanned at most BACKLOG_ROWS per frame, the rest on the next frames.
import type { IBufferCell, IBufferLine, IDecoration, IMarker, Terminal } from "@xterm/xterm";
import { compileRule, wordHits, type HighlightRule } from "./highlight";
import type { RegexRunner } from "./regexRunner";

/** Rows behind the screen scanned per frame while catching up after a burst. */
export const BACKLOG_ROWS = 200;
type Entry = { marker: IMarker; text: string; marks: IDecoration[]; waiting: number; dead: boolean };
const ASCII = /^[\x20-\x7e]*$/;

/** Starts marking `term` with the enabled `rules` (fills by rule id); returns the stop, which removes every mark. */
export function attachHighlights(
  term: Terminal,
  rules: readonly HighlightRule[],
  fills: Readonly<Record<string, string>>,
  runner: RegexRunner | null,
  frame: (f: () => void) => void = requestAnimationFrame,
): () => void {
  const words: { id: string; word: string }[] = [];
  const res: { id: string; source: string; flags: string }[] = [];
  for (const r of rules) {
    const c = r.enabled ? compileRule(r.pattern) : null;
    if (!c?.ok) continue;
    if (c.rule.kind === "word") words.push({ id: r.id, word: c.rule.word });
    else if (runner) {
      runner.revive(r.id);
      res.push({ id: r.id, ...c.rule });
    }
  }
  if (!words.length && !res.length) return () => {};

  let cell: IBufferCell | undefined;
  /** Per UTF-16 unit of the row's text, its cell column (wide characters take two cells); one cell object reused. */
  const columns = (line: IBufferLine, text: string): number[] => {
    if (ASCII.test(text)) return Array.from({ length: text.length + 1 }, (_, i) => i);
    cell ??= term.buffer.active.getNullCell();
    const col: number[] = [];
    for (let x = 0; x < term.cols; x++) {
      const c = line.getCell(x, cell);
      if (!c) break;
      if (c.getWidth() === 0) continue;
      const ch = c.getChars() || " ";
      for (let k = 0; k < ch.length; k++) col.push(x);
    }
    col.push(term.cols);
    return col;
  };
  const decorate = (e: Entry, hits: readonly [number, number][], fill: string | undefined) => {
    if (e.dead || e.marker.isDisposed || !hits.length) return;
    const line = term.buffer.active.getLine(e.marker.line);
    if (!line) return;
    const col = columns(line, e.text);
    for (const [at, len] of hits) {
      const x = col[at] ?? 0;
      const d = term.registerDecoration({
        marker: e.marker,
        x,
        width: Math.max(1, (col[at + len] ?? term.cols) - x),
        backgroundColor: fill,
        layer: "bottom",
      });
      if (d) e.marks.push(d);
    }
  };
  const drop = (e: Entry) => {
    e.dead = true;
    e.marks.forEach((d) => d.dispose());
    e.marker.dispose();
  };
  /** Off the screen: kept while it has marks (or answers to come), else let go. */
  let old: Entry[] = [];
  const retire = (e: Entry) => {
    if (e.marks.length || e.waiting) {
      old.push(e);
      if (old.length > 4096) old = old.filter((x) => !x.marker.isDisposed);
    } else drop(e);
  };

  let screen: Entry[] = [];
  /** The first row behind the screen not scanned yet while catching up; else the screen's last row at the last scan
   * (rows after it that are now behind the screen scrolled past unseen). */
  let next: IMarker | null = null;
  let seen: IMarker | null = null;
  let queued = false;
  let stopped = false;

  const scan = (from?: number) => {
    if (stopped) return;
    const buf = term.buffer.active;
    if (buf.type !== "normal") return;
    const base = buf.baseY;
    const cursor = base + buf.cursorY;
    const make = (y: number, text: string): Entry => {
      const e: Entry = { marker: term.registerMarker(y - cursor), text, marks: [], waiting: res.length, dead: false };
      for (const w of words) decorate(e, wordHits(w.word, text), fills[w.id]);
      return e;
    };
    const fresh: Entry[] = [];
    // Behind the screen: what scrolled past since the last scan, capped per frame.
    const after = (m: IMarker | null, d: number) => (m ? (m.isDisposed ? 0 : m.line + d) : base);
    const start = from ?? (next ? after(next, 0) : after(seen, 1));
    next?.dispose();
    next = null;
    const end = Math.min(base, start + BACKLOG_ROWS);
    for (let y = start; y < end; y++) {
      const text = buf.getLine(y)?.translateToString(true) ?? "";
      if (!text.trim()) continue;
      const e = make(y, text);
      fresh.push(e);
      retire(e);
    }
    if (end < base) {
      next = term.registerMarker(end - cursor);
      if (!queued) {
        queued = true;
        frame(() => {
          queued = false;
          scan();
        });
      }
    }
    // The screen: rows whose text changed are redone (a clear leaves no mark behind).
    screen = screen.filter((e) => {
      if (e.marker.isDisposed) return false;
      if (e.marker.line >= base) return true;
      retire(e);
      return false;
    });
    const byLine = new Map(screen.map((e) => [e.marker.line, e]));
    for (let y = base; y < base + term.rows; y++) {
      const text = buf.getLine(y)?.translateToString(true) ?? "";
      const was = byLine.get(y);
      if (was?.text === text) continue;
      if (was) {
        drop(was);
        screen = screen.filter((e) => e !== was);
      }
      if (!text.trim()) continue;
      const e = make(y, text);
      screen.push(e);
      fresh.push(e);
    }
    seen?.dispose();
    seen = term.registerMarker(base + term.rows - 1 - cursor);
    if (!runner) return;
    // The screen's rows and the backlog's go as separate batches, so a burst's backlog can be dropped first.
    const onScreen = fresh.filter((e) => screen.includes(e));
    ask(onScreen, "screen");
    ask(
      fresh.filter((e) => !onScreen.includes(e)),
      "backlog",
    );
  };
  /** Each regex rule over `entries`, as this attachment's jobs (cancelled when it stops). */
  const ask = (entries: Entry[], kind: "screen" | "backlog") => {
    if (!entries.length || !runner) return;
    const rows = entries.map((e) => e.text);
    for (const r of res)
      runner.run({
        owner,
        rule: r.id,
        source: r.source,
        flags: r.flags,
        rows,
        kind,
        alive: () => !stopped && entries.some((e) => !e.dead && !e.marker.isDisposed),
        rowAlive: (i) => !entries[i]?.dead && !entries[i]?.marker.isDisposed,
        done: (i, hits) => {
          const e = entries[i];
          if (!e || stopped) return;
          e.waiting--;
          decorate(e, hits, fills[r.id]);
          // A row behind the screen with nothing to mark lets its marker go.
          if (!e.waiting && !e.marks.length && !screen.includes(e)) drop(e);
        },
      });
  };
  /** This attachment's token for the runner. */
  const owner = {};

  // First, what is in view (scrolled up, the rows above the screen too).
  scan(term.buffer.active.viewportY);
  const sub = term.onWriteParsed(() => scan());
  return () => {
    stopped = true;
    runner?.cancel(owner);
    sub.dispose();
    next?.dispose();
    seen?.dispose();
    screen.forEach(drop);
    old.forEach(drop);
  };
}
