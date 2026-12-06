import { useEffect, useState } from "react";
import { Icon, IconButton } from "../../app/icons";
import { remoteText } from "../../app/remoteText";
import { stopReconnect } from "../../state/reconnect";
import { useSessions, type Session } from "../../state/sessions";
import { openEditor, useUi } from "../../state/ui";
import type { Glyph } from "../os/osShape";
import { closePane, usePanes } from "../panes/panes";
import { ConnectRoute } from "./ConnectRoute";
import type { RouteNode, RunMode } from "./route";
import type { SignInNote } from "../../bindings";
import { CREDENTIAL, sinceText } from "../vaults/members/rotationText";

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

type StillRefused = Extract<SignInNote, { type: "StillRefused" }>;

/** A line of the quiet sign-in retry (M3Rotation); the final refusal is the overlay's own text instead. */
function noteText(n: SignInNote): string | null {
  switch (n.type) {
    case "Refused":
      return `Sign-in was refused with the saved ${CREDENTIAL[n.kind]}.`;
    case "Retried":
      return `It was changed recently, so Hopkeel got the latest from ${n.vault} and tried again.`;
    case "Connected":
      return "Connected.";
    case "StillRefused":
      return null;
  }
}

/** "Couldn't sign in to db": who changed the credential and when, so the user knows whom to ask (M3Rotation). */
export function stillText(n: StillRefused, now: number) {
  return {
    title: `Couldn't sign in to ${n.host}`,
    sub: `${n.by} changed the ${CREDENTIAL[n.kind]} ${sinceText(n.at, now)} and you have that change. The server still refuses it.`,
    note: `Check with ${n.by} that the server was updated.`,
  };
}

/** The retry's lines, and its final refusal once this attempt has failed. */
function signInOf(s: Session) {
  const notes = s.signin ?? [];
  const last = notes[notes.length - 1];
  const still = s.state === "closed" && last?.type === "StillRefused" ? last : null;
  const lines = still ? [] : notes.map(noteText).filter((t): t is string => t !== null);
  return { lines, still };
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
  // When the failure was shown is close enough for "5 minutes ago".
  const [now] = useState(Date.now);
  const signin = signInOf(s);
  const still = signin.still ? stillText(signin.still, now) : null;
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
          <h2 className="co-title">{still?.title ?? text.title}</h2>
          <p className="co-sub">{still?.sub ?? text.sub}</p>
          {still && <p className="co-sub">{still.note}</p>}
          {signin.lines.length > 0 && (
            <ul className="co-signin" aria-live="polite">
              {signin.lines.map((t) => (
                <li key={t} data-ok={t === "Connected." || undefined}>
                  {t}
                </li>
              ))}
            </ul>
          )}
        </div>
        {actions && (
          <div className="co-actions">
            {still ? (
              <>
                <button
                  type="button"
                  className="btn"
                  aria-expanded={s.logOpen}
                  aria-controls={panel}
                  onClick={() => useSessions.getState().setLogOpen(id, !s.logOpen)}
                >
                  Connection log
                </button>
                <button type="button" className="btn btn-primary" onClick={() => useSessions.getState().reconnect(id)}>
                  <Icon name="refresh" />
                  Try again
                </button>
              </>
            ) : (
              <Actions id={id} s={s} mode={mode} panel={panel} />
            )}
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
