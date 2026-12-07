import { useEffect, useRef, useState, type RefObject } from "react";
import { useExtVersion } from "../../extensions/prefs";
import { openExtensionSettings, setCardsOpen } from "../../state/ui";
import { listRailCards, type RailCard } from "./cards";
import { isHidden, orderedCards, resetCards, setHidden, useRailPrefs } from "./prefs";
import { Segmented } from "../../app/Segmented";

/** Six-dot drag handle, shared with the Cards… checklist rows. */
export const GripIcon = () => (
  <svg width="10" height="14" viewBox="0 0 10 14" aria-hidden="true">
    <g fill="currentColor">
      <circle cx="3" cy="3" r="1.2" />
      <circle cx="7" cy="3" r="1.2" />
      <circle cx="3" cy="7" r="1.2" />
      <circle cx="7" cy="7" r="1.2" />
      <circle cx="3" cy="11" r="1.2" />
      <circle cx="7" cy="11" r="1.2" />
    </g>
  </svg>
);

const BUILT_IN = "Built into Hopkeel";
const SEGS = [
  ["all", "All"],
  ["core", "Built-in"],
  ["ext", "Extensions"],
] as const;

function GroupBox({ on, total, ...p }: { on: number; total: number; name: string; onChange: () => void }) {
  const ref = useRef<HTMLInputElement>(null);
  const mixed = on > 0 && on < total;
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = mixed;
  }, [mixed]);
  return (
    <label className="ck grp">
      <input ref={ref} type="checkbox" checked={on === total} onChange={p.onChange} aria-label={p.name} />
      <span className="ck-name">{p.name}</span>
      <span className="ck-count">
        {on} of {total}
      </span>
    </label>
  );
}

/** Popover over the rail footer: show, hide and reset cards, grouped by provider. */
export function Checklist({
  anchor,
  forRemote = false,
}: {
  anchor: RefObject<HTMLButtonElement | null>;
  /** List the remote connection cards rather than a host's. */
  forRemote?: boolean;
}) {
  const hiddenMap = useRailPrefs((p) => p.hidden);
  const order = useRailPrefs((p) => p.order);
  // Turning an extension on or off changes the card registry: follow it.
  useExtVersion((s) => s.version);
  const [q, setQ] = useState("");
  const [seg, setSeg] = useState<(typeof SEGS)[number][0]>("all");
  const root = useRef<HTMLDivElement>(null);
  const close = () => {
    setCardsOpen(null);
    anchor.current?.focus();
  };
  useEffect(() => {
    const away = (e: PointerEvent) => {
      const t = e.target;
      if (t instanceof Node && !root.current?.contains(t) && !anchor.current?.contains(t)) setCardsOpen(null);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [anchor]);

  const cards = orderedCards(order).filter((c) => !!c.forRemote === forRemote);
  const groups = new Map<string, RailCard[]>();
  for (const c of cards) groups.set(c.provider ?? BUILT_IN, [...(groups.get(c.provider ?? BUILT_IN) ?? []), c]);
  const names = [...groups.keys()].sort((a, b) => (a === BUILT_IN ? -1 : b === BUILT_IN ? 1 : a.localeCompare(b)));
  const ql = q.trim().toLowerCase();
  const rows = names
    .filter((n) => seg === "all" || (seg === "core") === (n === BUILT_IN))
    .map((n) => {
      const all = groups.get(n) ?? [];
      return {
        name: n,
        all,
        list: all.filter((c) => !ql || c.title.toLowerCase().includes(ql) || n.toLowerCase().includes(ql)),
      };
    })
    .filter((g) => g.list.length);
  const total = listRailCards().length;
  const hiddenN = cards.filter((c) => isHidden(hiddenMap, c)).length;

  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- Escape closes the dialog from anywhere inside it
    <div
      ref={root}
      className="rail-pop"
      role="dialog"
      aria-label="Cards in the rail"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          close();
        }
      }}
    >
      <div className="pop-head">
        <span className="pop-title">Cards</span>
        <span className="pop-count">
          {total - hiddenN} of {total} shown
        </span>
      </div>
      <input
        className="pop-q"
        type="search"
        autoFocus
        aria-label="Filter cards"
        placeholder="Filter cards"
        value={q}
        onChange={(e) => setQ(e.target.value)}
      />
      <Segmented
        mode="pressed"
        className="pop-seg"
        aria-label="Show"
        options={SEGS.map(([value, label]) => ({ value, label }))}
        value={seg}
        onChange={setSeg}
      />
      <div className="pop-list">
        {rows.map((g) => {
          const on = g.all.filter((c) => !isHidden(hiddenMap, c)).length;
          return (
            <div key={g.name} role="group" aria-label={g.name} className="pop-group">
              <GroupBox
                name={g.name}
                on={on}
                total={g.all.length}
                onChange={() =>
                  setHidden(
                    g.all.map((c) => c.id),
                    on === g.all.length,
                  )
                }
              />
              {g.list.map((c) => (
                <label key={c.id} className="ck ck-card">
                  <input
                    type="checkbox"
                    checked={!isHidden(hiddenMap, c)}
                    onChange={() => setHidden([c.id], !isHidden(hiddenMap, c))}
                  />
                  <span className="ck-name" data-off={isHidden(hiddenMap, c)}>
                    {c.title}
                  </span>
                  {/* Decorative, as on the board: cards reorder in the rail itself (grip or Alt+↑/↓). */}
                  <span className="ck-grip">
                    <GripIcon />
                  </span>
                </label>
              ))}
            </div>
          );
        })}
        {rows.length === 0 && <span className="dim pop-none">No cards match.</span>}
      </div>
      <div className="pop-foot">
        <button
          className="link-btn"
          onClick={() => {
            resetCards();
            setQ("");
            setSeg("all");
          }}
        >
          Reset order and visibility
        </button>
        <button className="link-btn" onClick={() => openExtensionSettings()}>
          Extensions…
        </button>
      </div>
    </div>
  );
}
