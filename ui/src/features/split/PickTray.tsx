import { useEffect } from "react";
import { useShallow } from "zustand/shallow";
import { tabSessions, useSessions } from "../../state/sessions";
import { IS_MAC } from "../../app/platform";
import { layout, type PaneNode } from "../panes/panes";
import { OPEN_DIALOG } from "../prompts/dialog";
import { MAX_PANES, TOO_MANY, clearPicks, layoutsFor, openLayout, startSketch, useSplit } from "./split";
import "./split.css";

/** A layout's thumbnail: its panes as filled blocks. */
export function LayoutThumb({ shape }: { shape: PaneNode }) {
  return (
    <svg className="tray-thumb" width="28" height="20" viewBox="0 0 28 20" aria-hidden="true">
      {layout(shape).panes.map((p) => (
        <rect
          key={p.sessionId}
          x={p.x * 28 + 1}
          y={p.y * 20 + 1}
          width={Math.max(1, p.w * 28 - 2)}
          height={Math.max(1, p.h * 20 - 2)}
          rx="1.5"
        />
      ))}
    </svg>
  );
}

/**
 * The picks' tray (top: drops from the tab strip; left: the bottom of the bar): the layouts for the count, the usual
 * first, then this device's saved ones, then Sketch, and Clear. Esc unpicks (never from a terminal, a dialog or a menu).
 */
export function PickTray({ place }: { place: "top" | "left" }) {
  const pickedTabs = useSplit(useShallow((s) => s.picked));
  const tabs = pickedTabs.length;
  // The four is of sessions: a picked tab already split counts each of its panes.
  const picked = useSessions((st) =>
    pickedTabs.reduce((n, t) => n + Math.max(1, tabSessions(st.sessions, t).length), 0),
  );
  const refused = useSplit((s) => s.refused);
  const saved = useSplit((s) => s.saved);
  const sketching = useSplit((s) => s.sketching);
  const shown = tabs > 0 && !sketching;
  useEffect(() => {
    if (!shown) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      // Only from the tabs or the tray: Esc elsewhere is another control's (a search box clears its text).
      if (!(e.target instanceof Element) || !e.target.closest('[role="tablist"], .pick-tray')) return;
      if (document.querySelector(`${OPEN_DIALOG}, [role="menu"][data-open]`)) return;
      clearPicks();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [shown]);
  if (!shown) return null;
  const layouts = layoutsFor(tabs, saved);
  return (
    <section className="pick-tray" data-place={place} aria-label="Split the screen">
      <span className="tray-count">
        {picked} picked, up to {MAX_PANES}
      </span>
      {tabs < 2 && <span className="tray-hint">{IS_MAC ? "⌘" : "Ctrl"}-click another to split the screen</span>}
      {layouts.map((l) => (
        <button key={l.name} type="button" className="tray-btn" onClick={() => openLayout(l.shape)}>
          <LayoutThumb shape={l.shape} />
          <span>{l.name}</span>
        </button>
      ))}
      {tabs >= 2 && (
        <button type="button" className="tray-btn" aria-label="Sketch your own layout" onClick={startSketch}>
          <svg className="tray-thumb" width="28" height="20" viewBox="0 0 28 20" aria-hidden="true">
            <path d="M5 15 15 5l3 3L8 18H5z" />
          </svg>
          <span>Sketch</span>
        </button>
      )}
      <button type="button" className="tray-btn tray-clear" onClick={clearPicks}>
        Clear
      </button>
      {refused && (
        <p className="tray-note" role="alert">
          {TOO_MANY}
        </p>
      )}
    </section>
  );
}
