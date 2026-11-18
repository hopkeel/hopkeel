import { Fragment } from "react";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { hopStatus, hopText, routeLine } from "./tabInfo";

/** Hover/focus card for a session tab: status line, hop line and one row per hop, all from the session's progress. */
export function RouteCard({ id, sessionId, top, left }: { id: string; sessionId: string; top: number; left: number }) {
  const s = useSessions((st) => st.sessions[sessionId]);
  const hostId = s?.hostId;
  // Chain length (jumps + 1) of a saved host, so "hop 2 of 3" can count hops not reached yet.
  const hops = useHosts((h) => {
    const host = hostId ? h.hosts.find((x) => x.id === hostId) : undefined;
    return host ? host.chain_labels.length + 1 : 0;
  });
  if (!s) return null;
  return (
    <div role="tooltip" id={id} className="route-card" style={{ top, left }} data-tauri-drag-region="false">
      <span className="route-status">{routeLine(s, hops)}</span>
      {s.progress.length > 0 && (
        <span className="route-line" aria-hidden="true">
          {s.progress.map((p, i) => (
            <Fragment key={p.hop_index}>
              {i > 0 && <i className="route-seg" data-state={hopStatus(p)} />}
              <i className="node" data-state={hopStatus(p)} />
            </Fragment>
          ))}
        </span>
      )}
      {s.progress.map((p) => (
        <div key={p.hop_index} className="route-hop">
          <i className="node" data-state={hopStatus(p)} aria-hidden="true" />
          <span className="route-name">{p.label}</span>
          <span className="route-note" data-state={hopStatus(p)}>
            {hopText(p)}
          </span>
        </div>
      ))}
    </div>
  );
}
