import { useEffect, useState, type DragEvent } from "react";
import { PanelBoundary } from "../../app/PanelBoundary";
import { Icon } from "../../app/icons";
import { useSessionView } from "../../app/tabView";
import { tabSessions, useSessions } from "../../state/sessions";
import { setActive, useUi } from "../../state/ui";
import { focusedOf, layout, type PaneBox } from "../panes/panes";
import { PaneTree, place } from "../panes/PaneTree";
import { vaultInk } from "../vaults/colours";
import { draggedTab, dropTab, inView, isTabDrag, tabDrag, unview, useSplit, zoneAt, type Zone } from "./split";
import "./split.css";

const WHERE: Readonly<Record<Exclude<Zone, "centre">, string>> = {
  left: "on the left",
  right: "on the right",
  top: "above",
  bottom: "below",
};
const titleOf = (tab: string) => {
  const id = focusedOf(tab);
  return (id && useSessions.getState().sessions[id]?.title) || "";
};

/**
 * Every session tab's panel, mounted for good (R-19). While the active tab is a pane of the view, the view's panels
 * show together, each placed from the view's tree; otherwise only the active one shows. The element and its key never
 * change between the two, so no terminal remounts.
 */
export function SessionPanels({ ids, current }: { ids: readonly string[]; current: string }) {
  const tree = useSplit((s) => s.tree);
  const boxes = tree && inView(tree, current) ? layout(tree).panes : [];
  return ids.map((id) => {
    const i = boxes.findIndex((b) => b.sessionId === id);
    return <SessionPanel key={id} id={id} current={current} box={boxes[i]} n={i + 1} count={boxes.length} />;
  });
}

type PanelProps = { id: string; current: string; box: PaneBox | undefined; n: number; count: number };

function SessionPanel({ id, current, box, n, count }: PanelProps) {
  const v = useSessionView(id, id === current);
  const [drop, setDrop] = useState<{ zone: Zone; words: string } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(null), 4000);
    return () => clearTimeout(t);
  }, [note]);
  const zone = (e: DragEvent) => zoneAt(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
  const inside = !!box;
  const label = v ? `${v.label}, ${v.vaultName}` : "";
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- pane focus tracking and drop feedback; the tabs (pick, click) and the title's close are the keyboard path
    <div
      role="tabpanel"
      id={`panel-${id}`}
      aria-labelledby={inside ? undefined : `tab-${id}`}
      aria-label={inside ? `Pane ${n} of ${count}: ${label}` : undefined}
      className="panel"
      data-view={inside || undefined}
      data-focused={(inside && id === current) || undefined}
      hidden={!inside && current !== id}
      style={box && place(box)}
      onPointerDownCapture={() => inside && id !== current && setActive(id)}
      onFocusCapture={() => inside && id !== current && setActive(id)}
      onDragOver={(e) => {
        const t = draggedTab(e);
        if (!inside || !isTabDrag(e) || !t || t === id) return;
        // Ours: the document's guard against stray drops must not veto it.
        e.preventDefault();
        e.stopPropagation();
        e.dataTransfer.dropEffect = "move";
        const z = zone(e);
        const what = titleOf(t);
        setDrop({
          zone: z,
          words: z === "centre" ? `Drop to swap with ${v?.label ?? ""}` : `Drop to put ${what} ${WHERE[z]}`,
        });
      }}
      onDragLeave={() => setDrop(null)}
      onDrop={(e) => {
        const t = draggedTab(e);
        if (!inside || !isTabDrag(e) || !t) return;
        e.preventDefault();
        e.stopPropagation();
        setDrop(null);
        useSplit.setState({ dragging: null });
        setNote(dropTab(t, id, zone(e)));
      }}
    >
      {inside && v && <ViewHead id={id} title={v.label} vault={v.vaultName} colour={v.colour} />}
      {/* Each pane has its own boundary; this one catches the tab's frame (side pane, rail), which takes every pane down. */}
      <PanelBoundary
        focusId={`tab-${id}`}
        onCrash={() => {
          const st = useSessions.getState();
          for (const s of tabSessions(st.sessions, id))
            st.fail(s, { kind: "Error", message: "The terminal view hit an error" });
        }}
        onReload={() => {
          const st = useSessions.getState();
          for (const s of tabSessions(st.sessions, id)) st.reconnect(s);
        }}
      >
        <PaneTree tabId={id} />
      </PanelBoundary>
      {drop && (
        <div className="view-drop" data-zone={drop.zone} aria-hidden="true">
          <span>{drop.words}</span>
        </div>
      )}
      {note && (
        <p className="view-note" role="alert">
          {note}
        </p>
      )}
    </div>
  );
}

/** The split view's status line (A-05): why a key did nothing in a view. Always mounted, so it is announced. */
export function SplitStatus() {
  const status = useSplit((s) => s.status);
  useEffect(() => {
    if (!status) return;
    const t = setTimeout(() => useSplit.setState({ status: "" }), 4000);
    return () => clearTimeout(t);
  }, [status]);
  return (
    <p className="split-status" role="status" data-empty={!status || undefined}>
      {status}
    </p>
  );
}

/** A view pane's title: host and vault in the vault's colour; drag it onto a pane, or back to the tabs to take it out. */
function ViewHead({ id, title, vault, colour }: { id: string; title: string; vault: string; colour: string }) {
  return (
    <div className="view-head" style={vaultInk(colour)}>
      <span
        className="view-grip"
        title="Drag onto a pane to move it, or onto the tabs to take it out of the view"
        {...tabDrag(id, true)}
      >
        <span className="view-host">{title}</span>
        <span className="view-vault">{vault}</span>
      </span>
      <button
        type="button"
        className="pane-btn"
        aria-label={`Close pane, keep ${title} as a tab`}
        title="Close pane (the session stays in its tab)"
        onClick={() => {
          unview(id);
          // The button goes with the title: focus moves to the tab now showing.
          document.getElementById(`tab-${useUi.getState().active}`)?.focus();
        }}
      >
        <Icon name="close" />
      </button>
    </div>
  );
}
