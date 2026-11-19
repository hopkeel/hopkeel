import { useEffect, useState } from "react";
import { Icon, IconButton } from "../../app/icons";
import { remoteText } from "../../app/remoteText";
import { stopReconnect } from "../../state/reconnect";
import { useSessions, type Session } from "../../state/sessions";
import { openEditor, useUi } from "../../state/ui";
import type { Glyph } from "../os/osGlyph";
import { closePane, usePanes } from "../panes/panes";
import { ConnectRoute } from "./ConnectRoute";
import type { RouteNode, RunMode } from "./route";

const SYMBOL = { idle: "·", connecting: "…", auth: "…", up: "✓", failed: "✗" } as const;
const STEP = { idle: "waiting", connecting: "connecting", auth: "authenticating", up: "connected" } as const;

/** The live countdown with Cancel; the seconds sit outside the live region so they are not announced. */
function RetryCountdown({ id, at }: { id: string; at: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, []);
  return (
    <p className="co-retry">
      Reconnecting in {Math.max(0, Math.ceil((at - now) / 1000))} s ·{" "}
      <IconButton icon="stop" label="Cancel reconnect" onClick={() => stopReconnect(id)} />
    </p>
  );
}

export function LogToggle({ id, s, panel, className }: { id: string; s: Session; panel: string; className: string }) {
  return (
    <button
      type="button"
      className={className}
      aria-expanded={s.logOpen}
      aria-controls={panel}
      onClick={() => useSessions.getState().setLogOpen(id, !s.logOpen)}
    >
      {s.logOpen ? "Hide log" : "Show log"}
    </button>
  );
}

function ReconnectButton({ id }: { id: string }) {
  return (
    <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
      <Icon name="refresh" />
      Reconnect
    </button>
  );
}

/**
 * Text (A-08 rule 2: it ends a session). In a split tab it closes this pane only, so a sibling's live shell is never
 * killed without asking (P75); in a single-pane tab it closes the tab (P70, P78), which a pinned tab never offers.
 */
export function ClosePaneOrTab({ id, s }: { id: string; s: Session }) {
  const split = usePanes((p) => p.trees[s.tab]?.kind === "split");
  if (split)
    return (
      <button type="button" className="btn" onClick={() => closePane(s.tab, id)}>
        Close pane
      </button>
    );
  if (s.pinned) return null;
  return (
    <button type="button" className="btn" onClick={() => useUi.getState().closeTab(s.tab)}>
      Close tab
    </button>
  );
}

/** The actions under the route: a first connect's failure (Retry, Edit route), or a dropped session's (task R). */
function Actions({ id, s, mode, panel }: { id: string; s: Session; mode: RunMode | null; panel: string }) {
  switch (mode) {
    case "reconnecting":
      return <IconButton icon="stop" label="Cancel reconnect" onClick={() => stopReconnect(id)} />;
    case "lost":
      return (
        <>
          <ReconnectButton id={id} />
          {s.retry?.at ? <RetryCountdown id={id} at={s.retry.at} /> : null}
        </>
      );
    case "gaveup":
      return (
        <>
          <ReconnectButton id={id} />
          <LogToggle id={id} s={s} panel={panel} className="btn" />
          <ClosePaneOrTab id={id} s={s} />
        </>
      );
    case null:
      return (
        <>
          <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
            <Icon name="refresh" />
            Retry
          </button>
          {s.hostId && (
            <IconButton icon="edit" label="Edit route" onClick={() => s.hostId && openEditor("host", s.hostId)} />
          )}
        </>
      );
  }
}

/**
 * The connecting overlay: the drawn route and its text, and the actions of a failed first connect or of a dropped
 * session (lost, reconnecting, gave up), which reuse it over the dimmed terminal output (task R, owner 2026-11-19).
 */
export function Overlay({
  id,
  s,
  nodes,
  text,
  mode,
  glyph,
  leaving,
  reduced,
}: {
  id: string;
  s: Session;
  nodes: readonly RouteNode[];
  text: { title: string; sub: string; note?: string };
  mode: RunMode | null;
  glyph: Glyph | null;
  leaving: boolean;
  reduced: boolean;
}) {
  const failed = nodes.find((x) => x.state === "failed");
  const panel = `connlog-${id}`;
  // Reconnecting's Cancel is gone once the try is up (the overlay is only fading out).
  const actions = mode === "reconnecting" ? s.state === "connecting" : s.state === "closed" && (failed || mode);
  return (
    <div
      className="co"
      data-leaving={leaving || undefined}
      data-reduced={reduced || undefined}
      data-mode={mode ?? undefined}
    >
      <div className="co-grid" aria-hidden="true" />
      <div className="co-halo" aria-hidden="true" />
      <div className="co-scanwrap" aria-hidden="true">
        <div className="co-scan" />
      </div>
      {mode !== "gaveup" && <LogToggle id={id} s={s} panel={panel} className="co-btn co-logtoggle" />}
      <div className="co-center">
        <ConnectRoute
          nodes={nodes}
          reduced={reduced}
          glyph={glyph}
          note={text.note}
          dropped={mode === "lost" || mode === "gaveup" || undefined}
        />
        <div className="co-text">
          <h2 className="co-title">{text.title}</h2>
          <p className="co-sub">{text.sub}</p>
        </div>
        {actions && (
          <div className="co-actions">
            <Actions id={id} s={s} mode={mode} panel={panel} />
          </div>
        )}
      </div>
      {/* The step list: the old hop list's text, kept for screen readers and as the board's summary. */}
      <ol className="co-steps" aria-label="Connection progress">
        {nodes.map((n, i) =>
          n.state === "idle" ? null : (
            <li key={`hop-${i}`} data-state={n.state}>
              {SYMBOL[n.state]} {n.label} {n.state === "failed" ? remoteText(n.failure ?? "") : STEP[n.state]}
            </li>
          ),
        )}
      </ol>
    </div>
  );
}
