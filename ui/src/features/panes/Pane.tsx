import { useState, type CSSProperties, type DragEvent } from "react";
import { PanelBoundary } from "../../app/PanelBoundary";
import { useSessions } from "../../state/sessions";
import { TerminalView } from "../terminal/TerminalView";
import { closePane, edgeAt, focusPane, focusedOf, movePane, neighbor, treeFor, type Edge } from "./panes";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";

/** Drag payload: the dragged pane's session id. */
export const PANE_MIME = "application/x-hopline-pane";
const MOVES: [Edge, string][] = [
  ["left", "Move left"],
  ["right", "Move right"],
  ["top", "Move up"],
  ["bottom", "Move down"],
];

type Props = {
  tabId: string;
  sessionId: string;
  style: CSSProperties;
  /** The tab has several panes: show the header (drag handle, menu, close) and the focus ring. */
  split: boolean;
  focused: boolean;
  broadcast: boolean;
};

/** One pane: its session's terminal, and in a split tab a header to drag, move or close it. */
export function Pane({ tabId, sessionId, style, split, focused, broadcast }: Props) {
  const title = useSessions((s) => s.sessions[sessionId]?.title ?? "");
  const [drop, setDrop] = useState<Edge | null>(null);
  const isPane = (e: DragEvent) => e.dataTransfer.types.includes(PANE_MIME);
  const edge = (e: DragEvent) => edgeAt(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- focus tracking and drop feedback only; the header's Move menu is the keyboard path
    <div
      role="group"
      aria-label={title}
      className="pane"
      data-pane={sessionId}
      data-split={split || undefined}
      data-focused={(split && focused) || undefined}
      data-broadcast={broadcast || undefined}
      style={style}
      onPointerDownCapture={() => focusPane(tabId, sessionId)}
      onFocusCapture={() => focusPane(tabId, sessionId)}
      onDragOver={(e) => {
        if (!isPane(e)) return;
        // Ours: the document's guard against stray drops must not veto it.
        e.preventDefault();
        e.stopPropagation();
        e.dataTransfer.dropEffect = "move";
        setDrop(edge(e));
      }}
      onDragLeave={() => setDrop(null)}
      onDrop={(e) => {
        if (!isPane(e)) return;
        e.preventDefault();
        e.stopPropagation();
        setDrop(null);
        movePane(tabId, e.dataTransfer.getData(PANE_MIME), sessionId, edge(e));
      }}
    >
      {split && <PaneHead tabId={tabId} sessionId={sessionId} title={title} />}
      <div className="pane-body">
        {/* A crash unmounts the view, which ends its backend session: say so, and Reload reconnects. */}
        <PanelBoundary
          focusId={`tab-${tabId}`}
          onCrash={() =>
            useSessions.getState().fail(sessionId, { kind: "Error", message: "The terminal view hit an error" })
          }
          onReload={() => useSessions.getState().reconnect(sessionId)}
        >
          <TerminalView sessionId={sessionId} />
        </PanelBoundary>
      </div>
      {drop && <div className="pane-drop" data-edge={drop} aria-hidden="true" />}
    </div>
  );
}

function PaneHead({ tabId, sessionId, title }: { tabId: string; sessionId: string; title: string }) {
  const menu = useItemMenu();
  // Read while the menu is open (opening re-renders), so it is current without subscribing every header to the tree.
  // A move with no pane on that side is left out (A-09); a split pane always has a neighbour.
  const t = menu.openFor !== null ? treeFor(tabId) : null;
  const items: MenuItem[] = MOVES.flatMap(([e, label]) => {
    const to = t ? neighbor(t, sessionId, e) : null;
    return to ? [{ id: e, label, onClick: () => movePane(tabId, sessionId, to, e) }] : [];
  });
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the header's right-click is a pointer shortcut for its ⋯ menu; Shift+F10 on its buttons opens it
    <div className="pane-head" onContextMenu={menu.onContextMenu()} onKeyDown={(e) => void menu.onKey("", e)}>
      <span
        className="pane-grip"
        draggable
        title="Drag onto another pane's edge to move this pane"
        onDragStart={(e) => {
          e.dataTransfer.setData(PANE_MIME, sessionId);
          e.dataTransfer.effectAllowed = "move";
        }}
      >
        {title}
      </span>
      <ItemMenu
        m={menu}
        items={items}
        label={`Pane actions for ${title}`}
        variant="card"
        triggerClass="pane-btn"
        collisionPadding={4}
      />
      <button
        className="pane-btn"
        aria-label={`Close pane ${title}`}
        title={`Close pane ${title}`}
        onClick={() => {
          closePane(tabId, sessionId);
          // Focus goes into the pane that takes over (the last pane's close is a tab close, which moves it itself).
          const heir = focusedOf(tabId);
          if (heir && heir !== sessionId) focusPane(tabId, heir, true);
        }}
      >
        <Icon name="close" />
      </button>
    </div>
  );
}
