import { useEffect, useState } from "react";
import { useShallow } from "zustand/shallow";
import { useHosts } from "../../state/hosts";
import { openEditor } from "../../state/ui";
import { Modal } from "../hosts/common";
import "./tunnels.css";
import { StartStop, startStopItem, stateText } from "./StartStop";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { tunnelEditItems } from "../../app/editTargets";
import { bytes, isLive, KIND_LABEL, rowKey, specText, useTunnels } from "./store";
import type { TunnelDto } from "../../bindings";
import { remoteText } from "../../app/remoteText";
import { Icon } from "../../app/icons";

type Filter = "all" | "running" | "errors";
const KEEP: Record<Filter, (r: TunnelDto) => boolean> = {
  all: () => true,
  running: (r) => isLive(r.state),
  errors: (r) => r.state === "error",
};

/** The Tunnels tool tab: every tunnel through every host, with Start / Stop / Retry. */
export function TunnelsTab() {
  // Folder tunnels with no host below have nowhere to run, so they only show in their folder's settings.
  const rows = useTunnels(useShallow((s) => s.rows.filter((r) => r.host_id)));
  const failed = useTunnels((s) => s.failed);
  const listErr = useTunnels((s) => s.error);
  const [filter, setFilter] = useState<Filter>("all");
  const [picking, setPicking] = useState(false);
  useEffect(() => void useTunnels.getState().refresh(), []);
  const count = (f: Filter) => rows.filter(KEEP[f]).length;
  const FILTERS = { all: "All", running: "Running", errors: "Errors" } as const;
  return (
    <main className="tunnels-tab">
      <div className="tun-head">
        <h1>Tunnels</h1>
        <div role="group" aria-label="Show" className="tun-filter">
          {/* why: Object.keys widens to string[]; FILTERS has exactly the Filter keys. */}
          {(Object.keys(FILTERS) as Filter[]).map((f) => (
            <button key={f} aria-pressed={filter === f} onClick={() => setFilter(f)}>
              {FILTERS[f]} {count(f)}
            </button>
          ))}
        </div>
        <button className="btn btn-sm btn-primary" onClick={() => setPicking(true)}>
          <Icon name="add" />
          New tunnel
        </button>
      </div>
      {listErr && (
        <p role="alert" className="err">
          Tunnels could not be loaded: {listErr}
        </p>
      )}
      <div className="tun-table-wrap">
        <table className="tun-table">
          <thead>
            <tr>
              <th>State</th>
              <th>Tunnel</th>
              <th>Through</th>
              <th>Traffic</th>
              <th>
                <span className="sr">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.filter(KEEP[filter]).map((r) => (
              <TunnelRow key={rowKey(r)} r={r} failed={failed[rowKey(r)]} />
            ))}
          </tbody>
        </table>
      </div>
      <p className="dim tun-foot">
        Starting a tunnel connects its host quietly in the background, no terminal tab needed. Edit a tunnel from its
        host's settings.
      </p>
      {picking && <HostPicker onClose={() => setPicking(false)} />}
    </main>
  );
}

function TunnelRow({ r, failed }: { r: TunnelDto; failed?: string }) {
  const chain = useHosts((s) => s.hosts.find((h) => h.id === r.host_id)?.chain_labels.join(" › "));
  // While up, `error` is a warning (a forward that failed, a host key not saved): shown all the same.
  const raw = failed ?? r.error;
  const err = raw ? remoteText(raw) : null;
  const note = err ?? `${r.label} · ${r.auto_start ? `auto with ${r.through_host ?? ""}` : "manual"}`;
  const moving = r.state === "up" || r.up + r.down > 0;
  // The row's button as its context menu (A-09); Shift+F10 from the button opens it.
  const menu = useItemMenu();
  return (
    <tr onContextMenu={menu.onContextMenu()} onKeyDown={(e) => void menu.onKey("", e)}>
      <td>
        <span className="tun-state" data-state={r.state}>
          <span className="tun-dot" data-dot={r.state} aria-hidden="true" />
          {stateText(r)}
        </span>
      </td>
      <td>
        <div className="tun-spec">
          <span className="tun-kind">{KIND_LABEL[r.kind]}</span>
          <span className="mono">{specText(r)}</span>
        </div>
        <div className={err ? "tun-note warn-text" : "tun-note dim"}>{note}</div>
      </td>
      <td>
        <div>{r.through_host}</div>
        <div className="mono dim tun-route">{chain || "direct"}</div>
      </td>
      <td className="dim tun-traffic">{moving ? `↓ ${bytes(r.down)} ↑ ${bytes(r.up)}` : "—"}</td>
      <td className="tun-act">
        <StartStop r={r} row />
        <ItemMenu
          m={menu}
          items={[startStopItem(r), ...(menu.openFor !== null ? tunnelEditItems(r) : [])]}
          menuLabel={`Actions for tunnel ${r.label}`}
        />
      </td>
    </tr>
  );
}

/** "New tunnel": pick the host, then its settings open at Tunnels. */
function HostPicker({ onClose }: { onClose: () => void }) {
  const hosts = useHosts((s) => s.hosts);
  const [id, setId] = useState(hosts[0]?.id ?? "");
  return (
    <Modal title="New tunnel" onClose={onClose}>
      <form
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          onClose();
          openEditor("tunnels", id);
        }}
      >
        <label>
          Through host
          <select value={id} onChange={(e) => setId(e.target.value)} required>
            {hosts.map((h) => (
              <option key={h.id} value={h.id}>
                {[...h.folder, h.label].join("/")}
              </option>
            ))}
          </select>
        </label>
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={!id}>
            Continue
          </button>
        </div>
      </form>
    </Modal>
  );
}
