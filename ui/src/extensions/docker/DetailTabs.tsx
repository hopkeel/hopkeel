import { useRef, type KeyboardEvent } from "react";

export const TABS = [
  ["overview", "Overview"],
  ["logs", "Logs"],
  ["env", "Environment"],
  ["inspect", "Inspect"],
] as const;
export type Tab = (typeof TABS)[number][0];
const MOVE: Record<string, (i: number, n: number) => number> = {
  ArrowRight: (i, n) => (i + 1) % n,
  ArrowLeft: (i, n) => (i - 1 + n) % n,
  Home: () => 0,
  End: (_i, n) => n - 1,
};

/** The container's detail tabs (A-03, as Keychain's): roving tabIndex, arrows, Home and End; `base` prefixes the ids. */
export function DetailTabs({ tab, onTab, base }: { tab: Tab; onTab: (t: Tab) => void; base: string }) {
  const list = useRef<HTMLDivElement>(null);
  const onKey = (e: KeyboardEvent) => {
    const move = MOVE[e.key];
    if (!move) return;
    e.preventDefault();
    const i = move(
      TABS.findIndex(([id]) => id === tab),
      TABS.length,
    );
    const next = TABS[i]?.[0];
    if (!next) return;
    onTab(next);
    list.current?.querySelectorAll<HTMLElement>('[role="tab"]')[i]?.focus();
  };
  return (
    // oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs)
    <div role="tablist" aria-label="Container detail" className="dk-tabs" ref={list} onKeyDown={onKey}>
      {TABS.map(([id, label]) => (
        <button
          key={id}
          id={`${base}-tab-${id}`}
          className="dk-tab"
          role="tab"
          aria-selected={tab === id}
          aria-controls={`${base}-panel`}
          tabIndex={tab === id ? 0 : -1}
          onClick={() => onTab(id)}
        >
          {label}
        </button>
      ))}
    </div>
  );
}
