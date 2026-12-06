import { useEffect, useState } from "react";
import { useHosts } from "../../state/hosts";
import { useSessions, type Session } from "../../state/sessions";
import { useReducedMotion } from "../../theme/reducedMotion";
import { useHostOs } from "../os/osCache";
import { osGlyph } from "../os/osShape";
import { DELAYS } from "../../state/reconnect";
import { MismatchPanel } from "../prompts/HostKeyDialog";
import { ConnLogPanel } from "./ConnLogPanel";
import { LogToggle, Overlay } from "./ConnectOverlay";
import { announce, lostRoute, routeNodes, routeText, runText, type RunMode } from "./route";
import "./connect.css";
import { Icon } from "../../app/icons";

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

/**
 * A dropped session's view (task R): lost (counting down, or stopped), a try dialing, or gave up after the last try.
 * A try that comes up keeps its view through the overlay's fade, though the run (and `retry`) has already ended.
 */
function useRunMode(s: Session, off: boolean, leaving: boolean): RunMode | null {
  let live: RunMode | null = null;
  if (!off) {
    if (s.state === "connecting" && s.retry) live = "reconnecting";
    else if (s.state === "closed" && s.retry && !s.retry.at) live = "gaveup";
    else if (s.state === "closed" && (s.retry || s.lost)) live = "lost";
  }
  const [held, setHeld] = useState(live);
  const next = live ?? (s.state === "up" ? held : null);
  if (next !== held) setHeld(next);
  return live ?? (leaving ? next : null);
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
  const drawn = routeNodes(expected, s.progress);
  const dest = host?.label ?? s.title;
  const mode = useRunMode(s, local || mismatch, leaving);
  // What broke when no hop of the last try failed: that try's error, else the close reason when no hop is to blame
  // (a hop's reason only repeats its name).
  const why = s.error?.message ?? (s.lost?.hop == null ? s.reason : null) ?? "connection lost";
  const broken = mode === "lost" || mode === "gaveup" ? lostRoute(drawn, s.lost?.hop ?? null, why) : null;
  const nodes = broken?.nodes ?? drawn;
  const text = mode
    ? runText(mode, nodes, broken?.at ?? -1, dest, reduced, s.retry, DELAYS.length)
    : routeText(nodes, dest, reduced);
  return (
    <>
      {/* Always mounted, so "Connected" is still announced as the overlay leaves. */}
      <div className="sr" role="status" aria-live="polite">
        {local
          ? s.state === "connecting"
            ? "Starting shell"
            : ""
          : mode
            ? [text.title, text.sub, mode === "reconnecting" && announce(nodes)].filter(Boolean).join(". ")
            : s.state === "connecting" || s.state === "up" || routeFailed
              ? announce(nodes)
              : ""}
      </div>
      {!local && (s.state === "connecting" || leaving || routeFailed || mode) && (
        <Overlay
          id={id}
          s={s}
          nodes={nodes}
          text={text}
          mode={mode}
          glyph={os ? osGlyph(os) : null}
          leaving={leaving}
          reduced={reduced}
        />
      )}
      {s.state === "closed" && !routeFailed && !mode && (
        <div className="tv-closed">
          <div className="tv-closed-status" role="status">
            {mismatch && s.error ? (
              <MismatchPanel error={s.error} />
            ) : (
              <>
                <p>{s.error?.message ?? s.reason ?? "Session closed"}</p>
                <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
                  <Icon name="refresh" />
                  {local ? "Restart shell" : "Reconnect"}
                </button>
              </>
            )}
          </div>
          {!local && <LogToggle id={id} s={s} panel={panel} className="co-btn co-logtoggle" />}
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
