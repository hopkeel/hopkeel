import { useRef, useSyncExternalStore, type KeyboardEvent } from "react";
import { setSetting, useSettings } from "../../state/tabs";
import { onTheme, resolvedTheme } from "../../theme/theme";
import { THEMES, THEME_IDS, type TermThemeSetting, type ThemeId } from "../terminal/themes";

const ORDER: readonly TermThemeSetting[] = ["follow", ...THEME_IDS];
const STEP: Partial<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

/** Settings › General › Terminal theme: a radio card per option, each previewing its real palette. */
export function TermThemePicker({ labelledBy }: Readonly<{ labelledBy: string }>) {
  const value = useSettings((s) => s.termTheme);
  const app = useSyncExternalStore(onTheme, resolvedTheme);
  const cards = useRef<(HTMLButtonElement | null)[]>([]);
  // Radio-group keys: arrows move and select (wrapping), Home/End jump; focus follows the selection.
  const pick = (i: number) => {
    const n = (i + ORDER.length) % ORDER.length;
    const id = ORDER[n];
    if (!id) return;
    setSetting({ termTheme: id });
    cards.current[n]?.focus();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const at = ORDER.indexOf(value);
    const step = STEP[e.key];
    const to = step !== undefined ? at + step : e.key === "Home" ? 0 : e.key === "End" ? ORDER.length - 1 : null;
    if (to === null) return;
    e.preventDefault();
    pick(to);
  };
  return (
    <div role="radiogroup" aria-labelledby={labelledBy} className="set-tt-grid">
      {ORDER.map((id, i) => {
        const shown = id === "follow" ? app : id;
        return (
          <button
            key={id}
            ref={(el) => {
              cards.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={value === id}
            tabIndex={value === id ? 0 : -1}
            className="set-tt"
            onClick={() => pick(i)}
            onKeyDown={onKeyDown}
          >
            <Preview id={shown} />
            <span className="set-tt-label">
              <span className="set-tt-name">{id === "follow" ? "Follow app theme" : THEMES[id].name}</span>
              <span className="set-tt-note">{id === "follow" ? "Dark ↔ Light" : THEMES[id].note}</span>
            </span>
          </button>
        );
      })}
    </div>
  );
}

function Preview({ id }: Readonly<{ id: ThemeId }>) {
  const { xterm: x, scheme, frame } = THEMES[id];
  return (
    <span
      className="set-tt-prev"
      aria-hidden="true"
      style={{
        background: x.background,
        color: x.foreground,
        // A light preview needs an edge on a light page.
        boxShadow: scheme === "light" ? `inset 0 0 0 1px ${frame.line}` : undefined,
      }}
    >
      <span style={{ color: x.green }}>deploy@prod-db</span>:<span style={{ color: x.blue }}>~</span>$ ls{"\n"}
      <span style={{ color: x.blue }}>releases</span>
      {"  "}
      <span style={{ color: x.green }}>deploy.sh</span>
      {"  "}
      <span style={{ color: x.red }}>core.err</span>
      {"\n"}$ <span style={{ background: x.cursor }}> </span>
    </span>
  );
}
