import { Menu } from "@base-ui/react/menu";
import { useEffect, useId, useRef, useState, type DragEvent, type ReactNode } from "react";
import { PanelBoundary } from "../../app/PanelBoundary";
import { useHosts } from "../../state/hosts";
import { useExtVersion } from "../../extensions/prefs";
import { openExtensionSettings, setCardsOpen, useRailShown, useUi } from "../../state/ui";
import { Checklist, GripIcon } from "./Checklist";
import type { RailCard, RailCardCtx } from "./cards";
import { runningByHost, useTunnels } from "../tunnels/store";
import { isCollapsed, isHidden, moveBy, moveCard, orderedCards, setCollapsed, setHidden, useRailPrefs } from "./prefs";
import { Icon } from "../../app/icons";
// oxlint-disable-next-line import/no-unassigned-import -- registers the built-in rail cards on load
import "./builtin";
import "./rail.css";
import { useMenu } from "../../app/menus";

const BUILT_IN = "Built into Hopline";

type Drag = {
  id: string | null;
  drop: { id: string; after: boolean } | null;
  setId: (id: string | null) => void;
  setDrop: (d: { id: string; after: boolean } | null) => void;
};

function CardMenu({ card, onMove }: { card: RailCard; onMove: (dir: -1 | 1) => void }) {
  const menu = useMenu();
  return (
    <Menu.Root {...menu.root}>
      <Menu.Trigger
        className="rcard-more"
        aria-label={`Actions for ${card.title} card`}
        title={`Actions for ${card.title} card`}
      >
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        {/* 3px under the ⋯ button, right edge 2px inside it, as on the board. */}
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={3} alignOffset={2} collisionPadding={0}>
          <Menu.Popup finalFocus={menu.finalFocus} className="rcard-menu">
            <div className="rcard-menu-label">
              {card.provider ? `Provided by ${card.provider} (extension)` : BUILT_IN}
            </div>
            <Menu.Separator className="rcard-menu-sep" />
            <Menu.Item className="rcard-mi" onClick={() => onMove(-1)}>
              Move up<kbd>Alt+↑</kbd>
            </Menu.Item>
            <Menu.Item className="rcard-mi" onClick={() => onMove(1)}>
              Move down<kbd>Alt+↓</kbd>
            </Menu.Item>
            <Menu.Item className="rcard-mi" onClick={() => setHidden([card.id], true)}>
              Hide card
            </Menu.Item>
            {card.provider && (
              <Menu.Item className="rcard-mi" onClick={() => openExtensionSettings(card.id.split(".")[0])}>
                Extension settings…
              </Menu.Item>
            )}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

const hasBody = (b: ReactNode) => b != null && b !== false;

function CardView({
  card,
  ctx,
  body,
  shown,
  drag,
}: {
  card: RailCard;
  ctx: RailCardCtx;
  body: ReactNode;
  shown: string[];
  drag: Drag;
}) {
  const collapsed = useRailPrefs((p) => isCollapsed(p.collapsed, card));
  const { id: dragId, drop, setId: setDragId, setDrop } = drag;
  const ref = useRef<HTMLElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const raf = useRef(0);
  const uid = useId();
  // A card with only a summary to show (a direct route) is just its header.
  const empty = !hasBody(body);
  const sum = card.summaryWhenCollapsed && !collapsed && !empty ? null : card.summary?.(ctx);
  // Text sits in the toggle; a node (an extension's Allow · Not here) has buttons, so it sits beside the
  // header instead, and only while the body that would repeat it is out of sight.
  const summary = typeof sum === "string" ? sum : null;
  const action = summary === null && hasBody(sum) && (collapsed || empty) ? sum : null;
  useEffect(() => () => cancelAnimationFrame(raf.current), []);
  // Moving the node can drop focus, so the keyboard path refocuses; the menu path leaves focus to Base UI.
  const move = (dir: -1 | 1, refocus: boolean) => {
    moveBy(card.id, dir, shown);
    if (refocus) raf.current = requestAnimationFrame(() => toggle.current?.focus());
  };
  const over = (e: DragEvent) => {
    if (!dragId) return;
    e.preventDefault();
    const r = e.currentTarget.getBoundingClientRect();
    setDrop({ id: card.id, after: e.clientY > r.top + r.height / 2 });
  };
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- pointer drop target; the keyboard reorders with Alt+Arrow on the card toggle
    <section
      ref={ref}
      className="rcard"
      data-empty={empty || undefined}
      aria-labelledby={`${uid}-t`}
      data-dragging={dragId === card.id}
      data-drop={drop?.id === card.id ? (drop.after ? "after" : "before") : undefined}
      onDragOver={over}
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) setDrop(null);
      }}
      onDrop={(e) => {
        e.preventDefault();
        if (dragId && drop) moveCard(dragId, drop.id, drop.after);
        setDrop(null);
        setDragId(null);
      }}
    >
      <div className="rcard-head">
        <span
          className="rcard-grip"
          draggable
          aria-hidden="true"
          title="Drag to reorder (or Alt+↑/↓ on the header)"
          onDragStart={(e) => {
            setDragId(card.id);
            if (ref.current) e.dataTransfer?.setDragImage?.(ref.current, 0, 0);
            if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
          }}
          onDragEnd={() => {
            setDragId(null);
            setDrop(null);
          }}
        >
          <GripIcon />
        </span>
        <h3 id={`${uid}-t`}>
          <button
            ref={toggle}
            className="rcard-toggle"
            aria-expanded={empty ? undefined : !collapsed}
            aria-controls={empty ? undefined : `${uid}-b`}
            onClick={() => !empty && setCollapsed(card, !collapsed)}
            onKeyDown={(e) => {
              if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
                e.preventDefault();
                move(e.key === "ArrowUp" ? -1 : 1, true);
              }
            }}
          >
            <svg className="rcard-chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
              <path
                d="M4 2.5 7.5 6 4 9.5"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.6"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            <span className="rcard-title">{card.title}</span>
            {summary && <span className="rcard-sum">{summary}</span>}
          </button>
        </h3>
        {action && <span className="rcard-sum rcard-act">{action}</span>}
        <CardMenu card={card} onMove={(dir) => move(dir, false)} />
      </div>
      {!empty && (
        <div id={`${uid}-b`} className="rcard-body" hidden={collapsed}>
          {body}
        </div>
      )}
    </section>
  );
}

type RailProps = Readonly<{
  tabId: string;
  hostId: string | null;
  session?: RailCardCtx["session"];
}>;

/** The right-hand rail: collapsible, reorderable cards for one host. Open state is shared by every place it appears.
 * It has its own error boundary, so a card that fails to render never takes the terminal (and its session) with it. */
export function Rail(props: RailProps) {
  return (
    <PanelBoundary>
      <RailCards {...props} />
    </PanelBoundary>
  );
}

function RailCards({ tabId, hostId, session }: RailProps) {
  // Closed by the user: unmounted (no card polls). Hidden by the editor flyover: kept mounted and hidden, so the cards
  // keep their state and do not poll again when it closes (B-M8).
  const userOpen = useUi((s) => s.railOpen);
  const open = useRailShown();
  const cardsOpen = useUi((s) => s.cardsOpen === tabId);
  const cardsBtn = useRef<HTMLButtonElement>(null);
  const hiddenMap = useRailPrefs((p) => p.hidden);
  const order = useRailPrefs((p) => p.order);
  const host = useHosts((s) => s.hosts.find((h) => h.id === hostId)) ?? null;
  // Card summaries are plain functions; the Tunnels card's count lives in the tunnels store, so follow it here.
  useTunnels((s) => (hostId ? (runningByHost(s.rows)[hostId] ?? 0) : 0));
  // Extension cards come and go with on/off, and show by "where it runs": follow their prefs too.
  useExtVersion((s) => s.version);
  const [drop, setDrop] = useState<{ id: string; after: boolean } | null>(null);
  const [dragId, setDragId] = useState<string | null>(null);
  const drag: Drag = { id: dragId, drop, setId: setDragId, setDrop };
  if (!userOpen) return null;
  const ctx = { host, session };
  const all = orderedCards(order);
  const rendered =
    host || session
      ? all
          .filter((c) => !isHidden(hiddenMap, c))
          .map((card) => ({ card, body: card.render(ctx) }))
          .filter((r) => hasBody(r.body) || r.card.summary?.(ctx))
      : [];
  const shown = rendered.map((r) => r.card.id);
  const hidden = all.filter((c) => isHidden(hiddenMap, c)).length;
  return (
    <aside aria-label="Rail" className="rail" hidden={!open}>
      <div className="rail-cards">
        {host || session ? (
          rendered.map(({ card, body }) => (
            <CardView key={card.id} card={card} ctx={ctx} body={body} shown={shown} drag={drag} />
          ))
        ) : (
          <p className="dim rail-hint">Select a host to see its details</p>
        )}
      </div>
      <footer className="rail-foot">
        <span>{hidden ? `${hidden} hidden ${hidden === 1 ? "card" : "cards"}` : ""}</span>
        <button
          ref={cardsBtn}
          className="link-btn"
          aria-haspopup="dialog"
          aria-expanded={cardsOpen}
          onClick={() => setCardsOpen(cardsOpen ? null : tabId)}
        >
          Cards…
        </button>
      </footer>
      {cardsOpen && <Checklist anchor={cardsBtn} />}
    </aside>
  );
}
