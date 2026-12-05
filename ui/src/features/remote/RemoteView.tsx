import { useEffect, useRef } from "react";
import { Icon } from "../../app/icons";
import { useSessions } from "../../state/sessions";
import { RemoteBar } from "./RemoteBar";
import { signIn, useRemote } from "./store";
import { useRemoteTabs } from "./tabState";
import { useRemoteSession, type RemoteNote } from "./useRemoteSession";
import "./remote.css";

const NOTES: Record<Exclude<RemoteNote, null>, string> = {
  hint: "Keys go to the remote desktop. Hold Esc to use Hopkeel's shortcuts.",
  released: "Keys are back with Hopkeel. Click the desktop to type in it.",
};

/** A remote desktop session's tab (M3b G5): the bar, the display scaled to the tab, and its state over it. */
export function RemoteView({ sessionId }: Readonly<{ sessionId: string }>) {
  const host = useRef<HTMLDivElement>(null);
  const title = useSessions((s) => s.sessions[sessionId]?.title ?? "");
  const state = useSessions((s) => s.sessions[sessionId]?.state);
  const error = useSessions((s) => s.sessions[sessionId]?.error ?? null);
  const reason = useSessions((s) => s.sessions[sessionId]?.reason ?? null);
  const remote = useSessions((s) => s.sessions[sessionId]?.target.remote);
  const reconnecting = useRemoteTabs((s) => s.reconnecting[sessionId] ?? false);
  const { engine, note } = useRemoteSession(sessionId, host, title);
  const serverId = remote?.serverId;
  const signInError = useRemote((s) => (serverId ? (s.signInError[serverId] ?? null) : null));
  // Expired, or signed out (a tab restored after a restart): sign in here, then it reopens by itself.
  const expired = state === "closed" && (error?.kind === "SignInNeeded" || error?.kind === "SignedOut");
  const gone = state === "closed" && error?.kind === "ServerGone";

  // Signed in again (here, from Hosts or Settings) while this tab waits on it: the session reopens by itself.
  useEffect(() => {
    if (!expired || !serverId) return;
    return useRemote.subscribe((s, prev) => {
      const now = s.servers.find((x) => x.id === serverId)?.state.kind;
      const was = prev.servers.find((x) => x.id === serverId)?.state.kind;
      if (now === "SignedIn" && was !== "SignedIn") useSessions.getState().reconnect(sessionId);
    });
  }, [expired, serverId, sessionId]);

  return (
    <div className="rd" data-state={state}>
      <RemoteBar sessionId={sessionId} title={title} engine={engine} />
      <div className="rd-stage" ref={host} />
      {state === "connecting" && (
        <div className="rd-over">
          <div className="rd-card" role="status">
            <Icon name="spinner" className="spin" />
            <span>{reconnecting ? `Reconnecting to ${title}…` : `Connecting to ${title}…`}</span>
          </div>
        </div>
      )}
      {state === "closed" && (
        <div className="rd-over rd-over-dim">
          <div className="rd-card rd-card-col">
            {expired && remote ? (
              <>
                <p>{error?.message}</p>
                {signInError && (
                  <p role="alert" className="err">
                    {signInError}
                  </p>
                )}
                <button type="button" className="btn btn-primary" onClick={() => void signIn(remote.serverId)}>
                  {error?.kind === "SignedOut" ? "Sign in" : `Sign in again to ${remote.serverName}`}
                </button>
              </>
            ) : gone ? (
              <p role="status">{error?.message}</p>
            ) : (
              <>
                <p role="status">{error?.message ?? reason ?? "The session ended."}</p>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => useSessions.getState().reconnect(sessionId)}
                >
                  <Icon name="refresh" />
                  Reconnect
                </button>
              </>
            )}
          </div>
        </div>
      )}
      {note && state === "up" && (
        <div className="rd-note" role="status">
          {NOTES[note]}
        </div>
      )}
    </div>
  );
}
