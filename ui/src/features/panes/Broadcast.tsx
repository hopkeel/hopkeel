import { useState } from "react";
import { useShallow } from "zustand/shallow";
import { useSessions } from "../../state/sessions";
import { Modal } from "../hosts/common";
import { focusPane, focusedOf, leaves, usePanes } from "./panes";
import { Icon } from "../../app/icons";

const NONE: readonly string[] = [];
/** The tab's broadcast targets; empty while it is off. */
export const useBroadcast = (tab: string) => usePanes((s) => s.broadcast[tab] ?? NONE);

/** The bar at the top of a broadcasting tab. */
export function BroadcastBar({ tabId }: { tabId: string }) {
  const n = useBroadcast(tabId).length;
  return (
    // Always mounted, so turning broadcast on is announced.
    <div role="status" className="bc-live">
      {n > 0 && (
        <div className="bc-bar">
          Typing goes to {n} {n === 1 ? "pane" : "panes"} ·{" "}
          <button
            className="bc-stop"
            onClick={() => {
              usePanes.getState().setBroadcast(tabId, []);
              const f = focusedOf(tabId);
              if (f) focusPane(tabId, f, true);
            }}
          >
            <Icon name="stop" />
            Stop
          </button>
        </div>
      )}
    </div>
  );
}

/** "Broadcast…": a checklist of the open tab's panes. Mounted once in the shell. */
export function BroadcastDialog() {
  const tab = usePanes((s) => s.picking);
  return tab ? <Checklist key={tab} tab={tab} /> : null;
}

function Checklist({ tab }: { tab: string }) {
  // Offered on split tabs only, which always have a tree.
  const ids = usePanes(useShallow((s) => (s.trees[tab] ? leaves(s.trees[tab]) : NONE)));
  const titles = useSessions(useShallow((s) => ids.map((id) => s.sessions[id]?.title ?? "")));
  const [chosen, setChosen] = useState<readonly string[]>(() => usePanes.getState().broadcast[tab] ?? []);
  const close = () => usePanes.setState({ picking: null });
  const toggle = (id: string, on: boolean) => setChosen((c) => (on ? [...c, id] : c.filter((x) => x !== id)));
  return (
    <Modal title="Broadcast typing to" onClose={close}>
      <p>Keystrokes in any checked pane go to every checked pane that is connected.</p>
      <p className="bc-warn">Everything you type goes to every selected pane, including passwords.</p>
      <ul className="bc-list">
        {ids.map((id, i) => (
          <li key={id}>
            <label>
              <input type="checkbox" checked={chosen.includes(id)} onChange={(e) => toggle(id, e.target.checked)} />
              Pane {i + 1} · {titles[i]}
            </label>
          </li>
        ))}
      </ul>
      <div className="dlg-actions">
        <button className="btn" onClick={close}>
          Cancel
        </button>
        <button
          className="btn btn-primary"
          disabled={chosen.length < 2}
          onClick={() => {
            // Kept in the tree's order, so the bar and outlines read the same way as the panes.
            usePanes.getState().setBroadcast(
              tab,
              ids.filter((id) => chosen.includes(id)),
            );
            close();
          }}
        >
          Start
        </button>
      </div>
    </Modal>
  );
}
