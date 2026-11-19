import { useEffect, useState } from "react";
import { useHosts } from "../../state/hosts";
import { useSessions, type Session } from "../../state/sessions";
import { openEditor } from "../../state/ui";
import { useReducedMotion } from "../../theme/reducedMotion";
import { useHostOs } from "../os/osCache";
import { osGlyph, type Glyph } from "../os/osGlyph";
import { cancelReconnect } from "../../state/reconnect";
import { MismatchPanel } from "../prompts/HostKeyDialog";
import { ConnectRoute } from "./ConnectRoute";
import { ConnLogPanel } from "./ConnLogPanel";
import { announce, routeNodes, routeText, type RouteNode } from "./route";
import "./connect.css";
import { Icon, IconButton } from "../../app/icons";

const SYMBOL = { idle: "·", connecting: "…", auth: "…", up: "✓", failed: "✗" } as const;
const STEP = { idle: "waiting", connecting: "connecting", auth: "authenticating", up: "connected" } as const;

/** Keeps the overlay up briefly after the destination comes up, so its burst and fade play (never under reduced motion). */
function useLeaving(state: Session["state"] | undefined, reduced: boolean) {
  const [prev, setPrev] = useState(state);
  const [leaving, setLeaving] = useState(false);
  if (prev !== state) {
    setPrev(state);
    setLeaving(prev === "connecting" && state === "up" && !reduced);
  }
  useEffect(() => {
    if (!leaving) return;
    const t = setTimeout(() => setLeaving(false), 800);
    return () => clearTimeout(t);
  }, [leaving]);
  return leaving;
}

/** The closed card's live countdown with Cancel; the seconds sit outside the live region so they are not announced. */
function RetryCountdown({ id, at }: { id: string; at: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, []);
  return (
    <p className="co-retry">
      Reconnecting in {Math.max(0, Math.ceil((at - now) / 1000))} s ·{" "}
      <IconButton icon="stop" label="Cancel reconnect" onClick={() => cancelReconnect(id)} />
    </p>
  );
}

function LogToggle({ id, s, panel }: { id: string; s: Session; panel: string }) {
  return (
    <button
      type="button"
      className="co-btn co-logtoggle"
      aria-expanded={s.logOpen}
      aria-controls={panel}
      onClick={() => useSessions.getState().setLogOpen(id, !s.logOpen)}
    >
      {s.logOpen ? "Hide log" : "Show log"}
    </button>
  );
}

/** The connecting overlay: the drawn route, its text and, on failure, Retry and Edit route. */
function Overlay({
  id,
  s,
  nodes,
  dest,
  glyph,
  leaving,
  reduced,
}: {
  id: string;
  s: Session;
  nodes: readonly RouteNode[];
  dest: string;
  glyph: Glyph | null;
  leaving: boolean;
  reduced: boolean;
}) {
  const failed = nodes.some((x) => x.state === "failed");
  const { title, sub } = routeText(nodes, dest, reduced);
  return (
    <div className="co" data-leaving={leaving || undefined} data-reduced={reduced || undefined}>
      <div className="co-grid" aria-hidden="true" />
      <div className="co-halo" aria-hidden="true" />
      <div className="co-scanwrap" aria-hidden="true">
        <div className="co-scan" />
      </div>
      <LogToggle id={id} s={s} panel={`connlog-${id}`} />
      <div className="co-center">
        <ConnectRoute nodes={nodes} reduced={reduced} glyph={glyph} />
        <div className="co-text">
          <h2 className="co-title">{title}</h2>
          <p className="co-sub">{sub}</p>
        </div>
        {failed && s.state === "closed" && (
          <div className="co-actions">
            {/* An automatic try that failed on a hop lands here, not on the closed card (P10, ui-a I2). */}
            {s.retry && (
              <p className={s.retry.at ? "sr" : undefined}>
                {s.retry.at ? "Reconnecting automatically" : `Gave up after ${s.retry.n} tries`}
              </p>
            )}
            {s.retry?.at ? <RetryCountdown id={id} at={s.retry.at} /> : null}
            <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
              <Icon name="refresh" />
              Retry
            </button>
            {s.hostId && (
              <IconButton icon="edit" label="Edit route" onClick={() => s.hostId && openEditor("host", s.hostId)} />
            )}
          </div>
        )}
      </div>
      {/* The step list: the old hop list's text, kept for screen readers and as the board's summary. */}
      <ol className="co-steps" aria-label="Connection progress">
        {nodes.map((n, i) =>
          n.state === "idle" ? null : (
            <li key={`hop-${i}`} data-state={n.state}>
              {SYMBOL[n.state]} {n.label} {n.state === "failed" ? n.failure : STEP[n.state]}
            </li>
          ),
        )}
      </ol>
    </div>
  );
}

/**
 * Everything over the terminal while it is not a live shell: the connecting overlay (and its failure view), the
 * closed panel, and the connection-log panel, which can stay open over a live shell too.
 */
export function ConnectLayer({ id, s }: { id: string; s: Session }) {
  const reduced = useReducedMotion();
  const leaving = useLeaving(s.state, reduced);
  const mismatch = s.error?.kind === "HostKeyMismatch";
  const routeFailed = s.state === "closed" && !mismatch && s.progress.some((p) => p.state.type === "Failed");
  const panel = `connlog-${id}`;
  // The local terminal has no route to draw and no connection log: no overlay, just its state for screen readers.
  const local = s.target.local === true;
  const host = useHosts((x) => (s.hostId ? x.hosts.find((h) => h.id === s.hostId) : undefined));
  const cached = useHostOs(s.hostId);
  const os = s.os ?? cached ?? null;
  // A saved host's route is known before connecting; a quick connect's single hop is named by the backend.
  const expected = host ? [...host.chain_labels, host.label] : s.progress.length ? [] : [s.title];
  const nodes = routeNodes(expected, s.progress);
  return (
    <>
      {/* Always mounted, so "Connected" is still announced as the overlay leaves. */}
      <div className="sr" role="status" aria-live="polite">
        {local
          ? s.state === "connecting"
            ? "Starting shell"
            : ""
          : s.state === "connecting" || s.state === "up" || routeFailed
            ? announce(nodes)
            : ""}
      </div>
      {!local && (s.state === "connecting" || leaving || routeFailed) && (
        <Overlay
          id={id}
          s={s}
          nodes={nodes}
          dest={host?.label ?? s.title}
          glyph={os ? osGlyph(os) : null}
          leaving={leaving}
          reduced={reduced}
        />
      )}
      {s.state === "closed" && !routeFailed && (
        <div className="tv-closed">
          <div className="tv-closed-status" role="status">
            {mismatch && s.error ? (
              <MismatchPanel error={s.error} />
            ) : (
              <>
                <p>{s.error?.message ?? s.reason ?? "Session closed"}</p>
                {s.retry && (
                  <p className={s.retry.at ? "sr" : undefined}>
                    {s.retry.at ? "Reconnecting automatically" : `Gave up after ${s.retry.n} tries`}
                  </p>
                )}
                <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
                  <Icon name="refresh" />
                  {local ? "Restart shell" : "Reconnect"}
                </button>
              </>
            )}
          </div>
          {s.retry?.at ? <RetryCountdown id={id} at={s.retry.at} /> : null}
          {!local && <LogToggle id={id} s={s} panel={panel} />}
        </div>
      )}
      {s.logOpen && (
        <ConnLogPanel
          id={panel}
          title={s.title}
          log={s.log}
          start={s.logStart}
          onClose={() => useSessions.getState().setLogOpen(id, false)}
        />
      )}
    </>
  );
}
