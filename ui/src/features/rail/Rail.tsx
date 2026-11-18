import * as Menu from "@radix-ui/react-dropdown-menu";
import { useRef, useState, type DragEvent, type ReactNode } from "react";
import { useHosts } from "../../state/hosts";
import { setCardsOpen, useUi } from "../../state/ui";
import { Checklist } from "./Checklist";
import type { RailCard, RailCardCtx } from "./cards";
import { isCollapsed, moveBy, moveCard, orderedCards, setCollapsed, setHidden, useRailPrefs } from "./prefs";
import "./builtin";
import "./rail.css";

const BUILT_IN = "Built into Hopline";

type Drag = {
  id: string | null; drop: { id: string; after: boolean } | null;
  setId: (id: string | null) => void; setDrop: (d: { id: string; after: boolean } | null) => void;
};

function CardMenu({ card, onMove }: { card: RailCard; onMove: (dir: -1 | 1) => void }) {
  return (
    <Menu.Root>
      <Menu.Trigger className="rcard-more" aria-label={`Actions for ${card.title} card`}>⋯</Menu.Trigger>
      <Menu.Portal>
        <Menu.Content className="menu" align="end" sideOffset={4}>
          <Menu.Label className="menu-label">{card.provider ? `Provided by ${card.provider} (extension)` : BUILT_IN}</Menu.Label>
          <Menu.Separator className="menu-sep" />
          <Menu.Item className="menu-item rcard-mi" onSelect={() => onMove(-1)}>Move up<kbd>Alt+↑</kbd></Menu.Item>
          <Menu.Item className="menu-item rcard-mi" onSelect={() => onMove(1)}>Move down<kbd>Alt+↓</kbd></Menu.Item>
          <Menu.Item className="menu-item" onSelect={() => setHidden([card.id], true)}>Hide card</Menu.Item>
          {card.provider && <Menu.Item className="menu-item" onSelect={() => { /* extension settings arrive with extension loading (M2) */ }}>Extension settings…</Menu.Item>}
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}

function CardView({ card, ctx, body, shown, drag }: { card: RailCard; ctx: RailCardCtx; body: ReactNode; shown: string[]; drag: Drag }) {
  const collapsed = useRailPrefs((p) => isCollapsed(p.collapsed, card));
  const { id: dragId, drop, setId: setDragId, setDrop } = drag;
  const ref = useRef<HTMLElement>(null);
  const summary = card.summary?.(ctx);
  const move = (dir: -1 | 1) => { moveBy(card.id, dir, shown); requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>(".rcard-toggle")?.focus()); };
  const over = (e: DragEvent) => {
    if (!dragId) return;
    e.preventDefault();
    const r = e.currentTarget.getBoundingClientRect();
    setDrop({ id: card.id, after: e.clientY > r.top + r.height / 2 });
  };
  return (
    <section ref={ref} className="rcard" aria-labelledby={`rcard-t-${card.id}`}
      data-dragging={dragId === card.id} data-drop={drop?.id === card.id ? (drop.after ? "after" : "before") : undefined}
      onDragOver={over} onDragLeave={() => setDrop(null)}
      onDrop={(e) => { e.preventDefault(); if (dragId && drop) moveCard(dragId, drop.id, drop.after); setDrop(null); setDragId(null); }}>
      <span className="rcard-grip" draggable aria-hidden="true" title="Drag to reorder"
        onDragStart={(e) => { setDragId(card.id); if (ref.current) e.dataTransfer?.setDragImage?.(ref.current, 0, 0); if (e.dataTransfer) e.dataTransfer.effectAllowed = "move"; }}
        onDragEnd={() => { setDragId(null); setDrop(null); }}>⠿</span>
      <div className="rcard-head">
        <h3 id={`rcard-t-${card.id}`}>
          <button className="rcard-toggle" aria-expanded={!collapsed} aria-controls={`rcard-b-${card.id}`}
            onClick={() => setCollapsed(card, !collapsed)}
            onKeyDown={(e) => { if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) { e.preventDefault(); move(e.key === "ArrowUp" ? -1 : 1); } }}>
            <svg className="rcard-chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4 2.5 7.5 6 4 9.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" /></svg>
            <span className="rcard-title">{card.title}</span>
            {summary && <span className="rcard-sum">{summary}</span>}
          </button>
        </h3>
        <CardMenu card={card} onMove={move} />
      </div>
      <div id={`rcard-b-${card.id}`} className="rcard-body" hidden={collapsed}>{body}</div>
    </section>
  );
}

/** The right-hand rail: collapsible, reorderable cards for one host. Open state is shared by every place it appears. */
export function Rail({ hostId, session }: { hostId: string | null; session?: RailCardCtx["session"] }) {
  const open = useUi((s) => s.railOpen);
  const cardsOpen = useUi((s) => s.cardsOpen);
  const hiddenMap = useRailPrefs((p) => p.hidden);
  const order = useRailPrefs((p) => p.order);
  const host = useHosts((s) => s.hosts.find((h) => h.id === hostId)) ?? null;
  const [drop, setDrop] = useState<{ id: string; after: boolean } | null>(null);
  const [dragId, setDragId] = useState<string | null>(null);
  const drag: Drag = { id: dragId, drop, setId: setDragId, setDrop };
  if (!open) return null;
  const ctx = { host, session };
  const all = orderedCards(order);
  const rendered = host || session
    ? all.filter((c) => !hiddenMap[c.id]).map((card) => ({ card, body: card.render(ctx) })).filter((r) => r.body != null && r.body !== false)
    : [];
  const shown = rendered.map((r) => r.card.id);
  const hidden = all.filter((c) => hiddenMap[c.id]).length;
  return (
    <aside aria-label="Rail" className="rail" data-open>
      <div className="rail-cards">
        {host || session ? rendered.map(({ card, body }) => (
          <CardView key={card.id} card={card} ctx={ctx} body={body} shown={shown} drag={drag} />
        )) : <p className="dim rail-hint">Select a host to see its details</p>}
      </div>
      <footer className="rail-foot">
        <span>{hidden ? `${hidden} hidden ${hidden === 1 ? "card" : "cards"}` : ""}</span>
        <CardsButton open={cardsOpen} />
      </footer>
      {cardsOpen && <Checklist />}
    </aside>
  );
}

function CardsButton({ open }: { open: boolean }) {
  return <button id="rail-cards-btn" className="link-btn" aria-haspopup="dialog" aria-expanded={open} onClick={() => setCardsOpen(!open)}>Cards…</button>;
}
