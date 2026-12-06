import { useEffect, useRef } from "react";
import { Icon } from "../../app/icons";
import { useSessions } from "../../state/sessions";
import { RELEASE_CHORD } from "./capture";
import { enterFullscreen, exitFullscreen } from "./fullscreen";
import { SessionToolbar } from "./SessionToolbar";
import { StatusStrip } from "./StatusStrip";
import { loadServers, signIn, useRemote } from "./store";
import { useRemoteTabs, type RemoteNote } from "./tabState";
import { useCapture } from "./useCapture";
import { useRemoteSession } from "./useRemoteSession";
import "./remote.css";

const NOTES: Record<Exclude<RemoteNote, null>, string> = {
  hint: `Keys typed in the desktop go to the remote. Press ${RELEASE_CHORD} to give them back to Hopkeel.`,
  released: "Keys are back with Hopkeel. Click the desktop to type in it.",
};
/** The hint while the window holds an OS-level grab: only then do the system's own shortcuts reach the desktop. */
const GRABBED_HINT = `Keys go to the remote desktop, the Windows key and Alt+Tab included. Press ${RELEASE_CHORD} to use Hopkeel's shortcuts.`;

/** A remote desktop session's tab (M3b G5): the bar, the display scaled to the tab, and its state over it. */
export function RemoteView({ sessionId }: Readonly<{ sessionId: string }>) {
  const host = useRef<HTMLDivElement>(null);
  const title = useSessions((s) => s.sessions[sessionId]?.title ?? "");
  const state = useSessions((s) => s.sessions[sessionId]?.state);
  const error = useSessions((s) => s.sessions[sessionId]?.error ?? null);
  const reason = useSessions((s) => s.sessions[sessionId]?.reason ?? null);
  const remote = useSessions((s) => s.sessions[sessionId]?.target.remote);
  const reconnecting = useRemoteTabs((s) => s.reconnecting[sessionId] ?? false);
  const osGrab = useRemoteTabs((s) => s.osGrab);
  const { engine, note, remoteText, setRemoteText, desk, visible, box, dpr } = useRemoteSession(sessionId, host, title);
  const up = state === "up";
  const { captured, full, onFocus, onBlur } = useCapture(sessionId, up, visible);
  // Drawn at other than one desktop pixel per device pixel.
  const scale = desk.width && box.w ? Math.min(box.w / desk.width, box.h / desk.height) * dpr : 1;
  const scaled = Math.abs(scale - 1) > 0.01;
  const serverId = remote?.serverId;
  const signInError = useRemote((s) => (serverId ? (s.signInError[serverId] ?? null) : null));
  // Expired, or signed out (a tab restored after a restart): sign in here, then it reopens by itself.
  const expired = state === "closed" && (error?.kind === "SignInNeeded" || error?.kind === "SignedOut");
  const gone = state === "closed" && error?.kind === "ServerGone";
  const unlisted = state === "closed" && error?.kind === "ServerListFailed";
  const rd = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);

  // Ended while its display had focus (or nothing had): the way back (Reconnect, Sign in, Try again) takes it.
  // Which way back the card offers: a new one (expired after ended, say) takes focus again.
  const endedAs = state === "closed" ? (error?.kind ?? "closed") : null;
  useEffect(() => {
    if (!endedAs) return;
    const a = document.activeElement;
    if (a && a !== document.body && !rd.current?.contains(a)) return;
    card.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [endedAs]);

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
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- F11 from the tab's own controls; the display itself sends every key to the desktop
    <div
      className="rd"
      data-state={state}
      data-full={full || undefined}
      ref={rd}
      onKeyDown={(e) => {
        // F11 toggles full screen from anywhere in the tab but the display, which sends it to the desktop.
        if (e.key !== "F11" || (e.target instanceof Element && e.target.closest(".rd-display"))) return;
        e.preventDefault();
        if (full) exitFullscreen(sessionId);
        else if (up) enterFullscreen(sessionId);
      }}
    >
      {/* An ended session's way back is its card; the toolbar has nothing to act on. */}
      {state !== "closed" && (
        <SessionToolbar
          sessionId={sessionId}
          title={title}
          engine={engine}
          captured={captured}
          full={full}
          remoteText={remoteText}
          setRemoteText={setRemoteText}
        />
      )}
      <div className="rd-stage" ref={host} onFocus={onFocus} onBlur={onBlur} />
      {/* Always there outside full screen: a strip that came with the first frame would resize the new desktop. */}
      {!full && (
        <StatusStrip sessionId={sessionId} up={up} engine={engine} captured={captured} desk={desk} scaled={scaled} />
      )}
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
          <div className="rd-card rd-card-col" ref={card}>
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
            ) : unlisted ? (
              <>
                <p role="alert">{error?.message}</p>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void loadServers().then(() => useSessions.getState().reconnect(sessionId))}
                >
                  Try again
                </button>
              </>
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
          {note === "hint" && osGrab ? GRABBED_HINT : NOTES[note]}
        </div>
      )}
    </div>
  );
}
