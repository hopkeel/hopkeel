import { useEffect, useId, useRef, useState, type DragEvent, type ReactNode } from "react";
import { PanelBoundary } from "../../app/PanelBoundary";
import { useHosts } from "../../state/hosts";
import { useExtVersion } from "../../extensions/prefs";
import { openExtensionSettings, setCardsOpen, useRailShown, useUi } from "../../state/ui";
import { Icon } from "../../app/icons";
import { Checklist, GripIcon } from "./Checklist";
import type { RailCard, RailCardCtx } from "./cards";
import { runningByHost, useTunnels } from "../tunnels/store";
import { isCollapsed, isHidden, moveBy, moveCard, orderedCards, setCollapsed, setHidden, useRailPrefs } from "./prefs";
// oxlint-disable-next-line import/no-unassigned-import -- registers the built-in rail cards on load
import "./builtin";
import "./rail.css";
import { ItemMenu, useItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";
import { sessionEditItems } from "../../app/editTargets";
import { HostPen, IdentityPen } from "../../app/RouteEdit";
import { MENU_ICON } from "../../app/menuIcons";

const BUILT_IN = "Built into Hopkeel";

type Drag = {
  id: string | null;
  drop: { id: string; after: boolean } | null;
  setId: (id: string | null) => void;
  setDrop: (d: { id: string; after: boolean } | null) => void;
};

/** A card's actions, for its ⋯ menu and its header's context menu alike. */
const cardItems = (card: RailCard, onMove: (dir: -1 | 1) => void): MenuItem[] => [
  { id: "up", label: "Move up", icon: MENU_ICON.none, kbd: "Alt+↑", keys: "Alt+ArrowUp", onClick: () => onMove(-1) },
  {
    id: "down",
    label: "Move down",
    icon: MENU_ICON.none,
    kbd: "Alt+↓",
    keys: "Alt+ArrowDown",
    onClick: () => onMove(1),
  },
  { id: "hide", label: "Hide card", icon: MENU_ICON.hide, onClick: () => setHidden([card.id], true) },
  ...(card.provider
    ? [
        {
          id: "ext",
          label: "Extension settings…",
          icon: MENU_ICON.settings,
          onClick: () => openExtensionSettings(card.id.split(".")[0]),
        },
      ]
    : []),
];

/** What a card about host `hostId` edits (owner, 2026-12-05): the Login card its identity, any other card its host. */
const editItems = (card: RailCard, hostId: string | null): MenuItem[] => {
  const want = card.id === "core.login" ? "edit-identity" : "edit-host";
  return sessionEditItems(hostId).filter((x) => x.id === want);
};

function CardMenu({
  m,
  card,
  hostId,
  onMove,
}: {
  m: ItemMenuState;
  card: RailCard;
  hostId: string | null;
  onMove: (dir: -1 | 1) => void;
}) {
  // Read as the menu opens (opening re-renders it).
  const edits = m.openFor !== null ? editItems(card, hostId) : [];
  const items = cardItems(card, onMove);
  return (
    // 3px under the ⋯ button, right edge 2px inside it, as on the board.
    <ItemMenu
      m={m}
      items={[...edits, ...items.map((x, i) => (i === 0 && edits.length ? { ...x, sep: true } : x))]}
      label={`Actions for ${card.title} card`}
      variant="card"
      triggerClass="rcard-more"
      heading={card.provider ? `Provided by ${card.provider} (extension)` : BUILT_IN}
      alignOffset={2}
    />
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
  const menu = useItemMenu();
  const hostId = ctx.session?.target.local ? null : (ctx.host?.id ?? null);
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
      {/* oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the header's right-click is a pointer shortcut for its ⋯ menu; Shift+F10 on the toggle opens it */}
      <div className="rcard-head" onContextMenu={menu.onContextMenu()} onKeyDown={(e) => void menu.onKey("", e)}>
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
            {summary && (
              <span className="rcard-sum" data-tone={card.summaryTone?.(ctx) ?? undefined}>
                {summary}
              </span>
            )}
          </button>
        </h3>
        {action && <span className="rcard-sum rcard-act">{action}</span>}
        {/* The host's details edit in place (owner, 2026-12-05): the Host card its host, the Login card its identity. */}
        {card.id === "core.host" && <HostPen hostId={hostId} className="rcard-edit" />}
        {card.id === "core.login" && <IdentityPen hostId={hostId} className="rcard-edit" />}
        <CardMenu m={menu} card={card} hostId={hostId} onMove={(dir) => move(dir, false)} />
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
  remote?: RailCardCtx["remote"];
  /** The rail of a remote desktop server's list: only the cards made for a remote connection, here and in Cards…;
   * no saved host's card. */
  forRemote?: boolean;
  /** The foot's primary action (Open for a remote connection); `why` disables it and says why. */
  action?: Readonly<{ label: string; onClick: () => void; why: string | null }> | null;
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

function RailCards({ tabId, hostId, session, remote, forRemote = false, action }: RailProps) {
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
  const ctx = { host, session, remote };
  const all = orderedCards(order).filter((c) => !!c.forRemote === forRemote);
  const on = forRemote ? !!remote : !!(host || session);
  const rendered = on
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
        {on ? (
          rendered.map(({ card, body }) => (
            <CardView key={card.id} card={card} ctx={ctx} body={body} shown={shown} drag={drag} />
          ))
        ) : (
          <p className="dim rail-hint">
            {forRemote ? "Select a connection to see its details" : "Select a host to see its details"}
          </p>
        )}
      </div>
      <footer className="rail-foot">
        {action && (
          <button
            type="button"
            className="btn btn-sm btn-primary rail-action"
            onClick={action.onClick}
            disabled={!!action.why}
            title={action.why ?? undefined}
          >
            <Icon name="play" />
            {action.label}
          </button>
        )}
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
      {cardsOpen && <Checklist anchor={cardsBtn} forRemote={forRemote} />}
    </aside>
  );
}
