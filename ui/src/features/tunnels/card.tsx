import { useShallow } from "zustand/shallow";
import type { RailCard } from "../rail/cards";
import "./tunnels.css";
import { isLive, runningByHost, startTunnel, stopTunnel, useTunnels } from "./store";
import { remoteText } from "../../app/remoteText";
import { IconButton } from "../../app/icons";
import { stateText } from "./StartStop";

const LETTER = { local: "L", remote: "R", dynamic: "D" } as const;

/** The active host's tunnels: kind and port, where they lead, state, and Start/Stop. */
function TunnelsCard({ hostId }: { hostId: string }) {
  const rows = useTunnels(useShallow((s) => s.rows.filter((r) => r.host_id === hostId)));
  if (rows.length === 0) return <p className="dim">No tunnels. Add one in the host's settings.</p>;
  return (
    <dl className="kvs">
      {rows.map((r) => {
        const live = isLive(r.state);
        return (
          <div className="kv" key={r.id}>
            <dt className="mono">
              {LETTER[r.kind]} {r.bound_port ?? r.bind_port}
            </dt>
            <dd className="rail-tun">
              <span className="tun-state" data-state={r.state}>
                <span className="tun-dot" data-dot={r.state} aria-hidden="true" />
                {stateText(r)}
              </span>
              <span className="mono">
                {r.kind === "dynamic" ? "SOCKS" : `→ ${r.target_host ?? ""}:${r.target_port ?? ""}`}
              </span>
              {live ? (
                <button
                  type="button"
                  className="link-btn"
                  aria-label={`Stop ${r.label}`}
                  onClick={() => void stopTunnel(r)}
                >
                  Stop
                </button>
              ) : (
                // A-08: Start is a per-row icon (rule 5); Stop disconnects, so it stays text (rule 2).
                <IconButton icon="play" label={`Start ${r.label}`} onClick={() => void startTunnel(r)} />
              )}
              {r.error && <span className="warn-text tun-note rail-tun-err">{remoteText(r.error)}</span>}
            </dd>
          </div>
        );
      })}
    </dl>
  );
}

/** Running tunnels through `hostId`; the rail re-renders when it changes (see Rail). */
export const runningFor = (hostId: string | undefined) =>
  hostId ? (runningByHost(useTunnels.getState().rows)[hostId] ?? 0) : 0;

export const tunnelsCard: RailCard = {
  id: "core.tunnels",
  title: "Tunnels",
  order: 50,
  defaultCollapsed: true,
  summary: ({ host }) => {
    const n = runningFor(host?.id);
    return n ? String(n) : null;
  },
  // SSH only, like Route and Login (which have nothing to show without a saved host).
  render: ({ host, session }) => (session?.target.local || !host ? null : <TunnelsCard hostId={host.id} />),
};
