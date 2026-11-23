// The xterm side of Task 21: prompt marks, progress, Enter and output feed finished.ts; highlight rules become
// decorations behind the matching cells. Terminal text is read in the webview only and never sent anywhere (the regex
// worker is this window's own).
import type { Terminal } from "@xterm/xterm";
import { useEffect } from "react";
import { THEMES, type ThemeId } from "../terminal/themes";
import { onOsc133, onOsc9, sessionOutput, setAlt, userEnter } from "./finished";
import { COLOUR_HEX, tint, useHighlights } from "./highlight";
import { attachHighlights } from "./highlightScan";
import { sharedRunner } from "./regexRunner";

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

/** Colours the device's highlight rules behind matching text (normal screen only: xterm keeps no decorations on the
 * alternate screen). shortcut: a match across a wrapped row is missed; join wrapped rows if owners ask. */
export function useHighlightMarks(term: Terminal | null, themeId: ThemeId) {
  const rules = useHighlights((s) => s.rules);
  useEffect(() => {
    if (!term) return;
    const background = THEMES[themeId].xterm.background ?? "#000000";
    const fills = Object.fromEntries(rules.map((r) => [r.id, tint(COLOUR_HEX[r.colour], background, 0.24)]));
    return attachHighlights(
      term,
      rules,
      fills,
      sharedRunner(
        (id) => useHighlights.getState().turnOffSlow(id),
        () => useHighlights.setState({ unavailable: true }),
      ),
    );
  }, [term, rules, themeId]);
}
