// The xterm side of Task 21: prompt marks, progress, Enter and output feed finished.ts; highlight rules become
// decorations behind the matching cells. Terminal text is read in the webview only and never sent anywhere.
import type { IBufferLine, IDecoration, IMarker, Terminal } from "@xterm/xterm";
import { useEffect } from "react";
import { THEMES, type ThemeId } from "../terminal/themes";
import { onOsc133, onOsc9, sessionOutput, setAlt, userEnter } from "./finished";
import { COLOUR_HEX, compileRule, scanLine, tint, useHighlights } from "./highlight";

/** Feeds the session's task from its terminal. */
export function useTaskWatch(sessionId: string, term: Terminal | null) {
  useEffect(() => {
    if (!term) return;
    const alt = () => term.buffer.active.type === "alternate";
    const subs = [
      term.parser.registerOscHandler(133, (d) => onOsc133(sessionId, d)),
      term.parser.registerOscHandler(9, (d) => onOsc9(sessionId, d)),
      term.onWriteParsed(() => sessionOutput(sessionId)),
      term.onData((d) => {
        if (d.includes("\r")) userEnter(sessionId, alt());
      }),
      term.buffer.onBufferChange(() => setAlt(sessionId, alt())),
    ];
    return () => subs.forEach((s) => s.dispose());
  }, [sessionId, term]);
}

/** A buffer row's text and, per UTF-16 unit, its cell column (wide characters take two cells); the last entry is the
 * end of the row. */
function rowText(line: IBufferLine, cols: number): { text: string; col: number[] } {
  let text = "";
  const col: number[] = [];
  for (let x = 0; x < cols; x++) {
    const cell = line.getCell(x);
    if (!cell) break;
    if (cell.getWidth() === 0) continue;
    const ch = cell.getChars() || " ";
    for (let k = 0; k < ch.length; k++) col.push(x);
    text += ch;
  }
  col.push(cols);
  return { text, col };
}

/** Colours the device's highlight rules behind matching text, row by row as output lands (normal screen only:
 * xterm keeps no decorations on the alternate screen). shortcut: a match across a wrapped row is missed; join wrapped
 * rows if owners ask. */
export function useHighlightMarks(term: Terminal | null, themeId: ThemeId) {
  const rules = useHighlights((s) => s.rules);
  useEffect(() => {
    if (!term) return;
    const compiled = rules.map((r) => {
      const c = r.enabled ? compileRule(r.pattern) : null;
      return c?.ok ? c.re : null;
    });
    if (!compiled.some(Boolean)) return;
    const background = THEMES[themeId].xterm.background ?? "#000000";
    const fills = rules.map((r) => tint(COLOUR_HEX[r.colour], background, 0.24));
    type Row = { marker: IMarker; marks: IDecoration[] };
    let live: Row[] = [];
    const drop = (e: Row) => {
      e.marks.forEach((d) => d.dispose());
      e.marker.dispose();
    };
    // The top of the screen at the last scan. Rows on the screen can still be rewritten or cleared, so each scan redoes
    // them all, plus whatever scrolled off since.
    let from: IMarker | null = null;
    let off = false;
    const turnOff = (i: number) => {
      off = true;
      useHighlights.getState().turnOffSlow(i);
    };
    const scan = (start?: number) => {
      const buf = term.buffer.active;
      if (buf.type !== "normal" || off) return;
      const cursor = buf.baseY + buf.cursorY;
      const last = buf.baseY + term.rows - 1;
      const first = Math.min(start ?? buf.baseY, from && !from.isDisposed ? from.line : buf.baseY);
      // Rows seen before are redone from scratch (a clear leaves none behind); trimmed rows' markers are already gone.
      live = live.filter((e) => {
        if (e.marker.isDisposed) return false;
        if (e.marker.line < first) return true;
        drop(e);
        return false;
      });
      for (let y = Math.max(0, first); y <= last; y++) {
        if (off) return; // a rule went slow: the rules change and this effect starts over
        const line = buf.getLine(y);
        if (!line) continue;
        const { text, col } = rowText(line, term.cols);
        const hits = scanLine(compiled, text, turnOff);
        if (!hits.length || off) continue;
        const marker = term.registerMarker(y - cursor);
        const marks = hits.flatMap(([i, at, len]) => {
          const x = col[at] ?? 0;
          const d = term.registerDecoration({
            marker,
            x,
            width: Math.max(1, (col[at + len] ?? term.cols) - x),
            backgroundColor: fills[i],
            layer: "bottom",
          });
          return d ? [d] : [];
        });
        live.push({ marker, marks });
      }
      from?.dispose();
      from = term.registerMarker(buf.baseY - cursor);
    };
    scan(term.buffer.active.viewportY);
    const sub = term.onWriteParsed(() => scan());
    return () => {
      sub.dispose();
      from?.dispose();
      live.forEach(drop);
    };
  }, [term, rules, themeId]);
}
