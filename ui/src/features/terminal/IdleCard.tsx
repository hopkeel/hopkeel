import { useEffect, useRef, useState } from "react";
import { cancelReconnect } from "../../state/reconnect";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";

/** A restored tab that is shown but not connecting: Connect (or Enter, which lands on it) starts it. */
export function IdleCard({ sessionId }: { sessionId: string }) {
  const s = useSessions((x) => x.sessions[sessionId]);
  const local = s?.target.local === true;
  const route = useHosts((h) => {
    const host = s?.hostId ? h.hosts.find((x) => x.id === s.hostId) : undefined;
    return host?.chain_labels.length ? `via ${host.chain_labels.join(" → ")}` : "direct";
  });
  const shown = useUi((u) => u.active === sessionId);
  const connect = useRef<HTMLButtonElement>(null);
  // Focus lands on Connect when the card comes on screen, so Enter connects (autoFocus cannot: the panel may be hidden),
  // except while the user is moving through the tab strip: focus stays there, and Enter on the tab connects.
  useEffect(() => {
    if (shown && !document.activeElement?.closest('[role="tablist"]')) connect.current?.focus();
  }, [shown]);
  if (!s) return null;
  return (
    <div className="tv-idle" role="status">
      <div className="tv-idle-card">
        <div className="tv-idle-title">
          <span className="dot" data-state="idle" aria-hidden="true" />
          <span>{s.title}</span>
        </div>
        <span className="dim">
          {local
            ? "Not started. This tab was restored from your last session; the shell starts when you ask."
            : "Not connected. This tab was restored from your last session; it connects when you ask."}
        </span>
        <span className="tv-idle-route">{local ? "local shell" : route}</span>
        <div className="tv-idle-actions">
          <button ref={connect} className="btn btn-primary" onClick={() => useSessions.getState().reconnect(sessionId)}>
            {local ? "Start shell" : "Connect"} <kbd>Enter</kbd>
          </button>
          {!s.pinned && (
            <button className="btn" onClick={() => useUi.getState().closeTab(sessionId)}>
              Close tab
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** Auto-reconnect status under the closed card's reason: a live countdown with Cancel, or the give-up line. */
export function RetryNotice({ id, retry }: { id: string; retry: { n: number; at: number } }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!retry.at) return;
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, [retry.at]);
  return (
    <div className="tv-retry" role="status">
      {retry.at ? (
        <>
          <span>Reconnecting in {Math.max(0, Math.ceil((retry.at - now) / 1000))} s ·</span>
          <button type="button" className="btn" onClick={() => cancelReconnect(id)}>
            Cancel
          </button>
        </>
      ) : (
        <>
          <span>Gave up after {retry.n} tries ·</span>
          <button type="button" className="btn" onClick={() => useSessions.getState().reconnect(id)}>
            Reconnect
          </button>
        </>
      )}
    </div>
  );
}
