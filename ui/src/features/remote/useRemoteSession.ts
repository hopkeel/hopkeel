// A remote desktop tab's session: one client per attempt, mounted in the tab, fitted to it, resized with it, and its
// end turned into the tab's state (one automatic retry after a drop, M3b G5).
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { useSessions, type RemoteTarget } from "../../state/sessions";
import { HINT_KEY } from "./capture";
import { deviceSize, remoteIpc } from "./ipc";
import { createRemote, type Remote } from "./remoteClient";
import { isSignedIn, onGuacEvent, serverOf, useRemote } from "./store";
import { captureOf, mutedOf, setReconnecting, useRemoteTabs } from "./tabState";
import type { TunnelEnd } from "./tunnel";

/** Wait after the tab's last size change before asking the desktop to match it. */
export const RESIZE_MS = 400;
/** How long the capture hint and the "keys are back" note stay. */
const NOTE_MS = 6000;

/** The element's content box in CSS pixels (0 × 0 while hidden). */
function useBox(ref: RefObject<HTMLElement | null>) {
  const [box, setBox] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => {
      if (!e) return;
      const w = Math.round(e.contentRect.width);
      const h = Math.round(e.contentRect.height);
      setBox((b) => (b.w === w && b.h === h ? b : { w, h }));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref]);
  return box;
}

export type RemoteNote = "hint" | "released" | null;

/** Why a tab can't open on its server now: the server was removed, or isn't signed in. */
function serverBlock(remote: RemoteTarget): { kind: string; message: string } | null {
  const server = serverOf(remote.serverId);
  if (!server)
    return { kind: "ServerGone", message: `${remote.serverName} is no longer in Settings › Remote desktop.` };
  if (!isSignedIn(server.state)) return { kind: "SignedOut", message: `Sign in to ${server.name} to reconnect.` };
  return null;
}

export function useRemoteSession(id: string, host: RefObject<HTMLDivElement | null>, title: string) {
  const attempt = useSessions((s) => s.sessions[id]?.attempt ?? 0);
  const up = useSessions((s) => s.sessions[id]?.state === "up");
  const remote = useSessions((s) => s.sessions[id]?.target.remote);
  // Whether the server list has loaded: until then a tab can't tell whether its server is signed in.
  const listed = useRemote((r) => r.loaded);
  const capture = useRemoteTabs((s) => captureOf(s, id));
  const muted = useRemoteTabs((s) => mutedOf(s, id));
  const box = useBox(host);
  const visible = box.w > 0 && box.h > 0;
  // A tab opened hidden waits until it is first shown: a 0 × 0 display can't be opened (adjusted during render).
  const [shown, setShown] = useState(visible);
  if (visible && !shown) setShown(true);
  const engine = useRef<Remote | null>(null);
  const boxNow = useRef(box);
  // Read once per attempt: a renamed tab must not reopen its session.
  const titleNow = useRef(title);
  const [note, setNote] = useState<RemoteNote>(null);

  useEffect(() => {
    boxNow.current = box;
  }, [box]);
  useEffect(() => {
    titleNow.current = title;
    engine.current?.stage.setAttribute("aria-label", `Remote desktop: ${title}`);
  }, [title]);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(null), NOTE_MS);
    return () => clearTimeout(t);
  }, [note]);

  // Escape held: the keys go back to the app, and focus to the tab's own controls.
  const release = useCallback(() => {
    engine.current?.releaseKeys();
    const bar = host.current?.closest(".rd")?.querySelector<HTMLElement>(".rd-bar button");
    if (bar) bar.focus();
    else engine.current?.stage.blur();
    setNote("released");
  }, [host]);

  useEffect(() => {
    const el = host.current;
    const s = useSessions.getState().sessions[id];
    // Only the attempt this render saw: a newer one has its own run.
    if (!shown || !remote || !el || s?.state !== "connecting" || s.attempt !== attempt) return;
    if (!listed) return;
    // A tab restored after a restart, or a server signed out meanwhile: sign in first, then it connects.
    const blocked = serverBlock(remote);
    if (blocked) return useSessions.getState().fail(id, blocked);
    const tabs = useRemoteTabs.getState();
    const clipboard = !!serverOf(remote.serverId)?.share_clipboard;
    let wasUp = false;
    const ended = (e: TunnelEnd) => {
      const st = useSessions.getState();
      const retrying = useRemoteTabs.getState().reconnecting[id] ?? false;
      setReconnecting(id, false);
      if (e.kind === "Ended" && wasUp && !retrying) {
        // A drop: one automatic try (M3b G5); a second end stays ended.
        setReconnecting(id, true);
        return st.reconnect(id);
      }
      const expired =
        e.kind === "SignInNeeded" || (e.kind === "Failed" && isAppError(e.error) && e.error.kind === "SignInNeeded");
      if (expired) {
        onGuacEvent({ server_id: remote.serverId, state: { kind: "SignInNeeded" } });
        return st.fail(id, { kind: "SignInNeeded", message: `The sign-in to ${remote.serverName} expired.` });
      }
      if (e.kind === "Failed")
        return st.fail(id, { kind: isAppError(e.error) ? e.error.kind : "Error", message: errText(e.error) });
      // Closed by sign-out or by removing the server (its state is announced before the relay ends the tunnel).
      const gone = e.kind === "Closed" ? serverBlock(remote) : null;
      if (gone) return st.fail(id, gone);
      // Ended in the server's words (or closed): a closed tab, not a failed one, as an SSH session that ends.
      st.applyEvent(id, {
        type: "Closed",
        data: { reason: e.kind === "Ended" ? e.message : "The session ended.", hop: null },
      });
    };
    const r = createRemote({
      ipc: remoteIpc(remote),
      size: () => deviceSize(boxNow.current.w, boxNow.current.h),
      clipboard,
      onState: () => {
        wasUp = true;
        setReconnecting(id, false);
        useSessions.getState().markUp(id, null);
        // The open tab's display takes the keys; a tab in the background leaves focus where it is.
        if (el.offsetParent !== null && (document.activeElement === document.body || !document.activeElement))
          r.stage.focus();
      },
      onEnd: ended,
      onRelease: release,
    });
    r.stage.setAttribute("role", "application");
    r.stage.setAttribute("aria-label", `Remote desktop: ${titleNow.current}`);
    r.stage.setAttribute("aria-roledescription", "remote desktop");
    if (captureOf(tabs, id)) r.stage.dataset.keys = "captured";
    r.setMuted(mutedOf(tabs, id));
    let lastClip = "";
    const pull = () => {
      // Only with the clipboard shared, only inside a user gesture (TB-09): this device's text to the desktop.
      if (!clipboard) return;
      void navigator.clipboard
        ?.readText?.()
        .then((t) => {
          if (t && t !== lastClip) {
            lastClip = t;
            r.pushClipboard(t);
          }
        })
        .catch(() => {});
    };
    if (clipboard) r.stage.addEventListener("pointerdown", pull);
    r.stage.addEventListener("focus", () => {
      if (!captureOf(useRemoteTabs.getState(), id)) return;
      try {
        if (localStorage.getItem(HINT_KEY)) return;
        localStorage.setItem(HINT_KEY, "1");
      } catch {
        /* a preference only */
      }
      setNote("hint");
    });
    el.append(r.stage);
    engine.current = r;
    r.fit(boxNow.current.w, boxNow.current.h);
    r.connect();
    return () => {
      r.disconnect();
      r.stage.remove();
      if (engine.current === r) engine.current = null;
    };
  }, [id, attempt, shown, remote, host, release, listed]);

  useEffect(() => {
    const r = engine.current;
    if (!r) return;
    if (capture) r.stage.dataset.keys = "captured";
    else delete r.stage.dataset.keys;
    // A new attempt's engine reads both when it is made.
  }, [capture]);
  useEffect(() => engine.current?.setMuted(muted), [muted]);

  // Fit on every size change; RDP and SSH also ask the desktop for the new size once the tab rests (VNC letterboxes).
  const protocol = remote?.protocol;
  useEffect(() => {
    const r = engine.current;
    if (!r || !visible) return;
    r.fit(box.w, box.h);
    if (!up || protocol === "vnc") return;
    const t = setTimeout(() => {
      const d = deviceSize(box.w, box.h);
      r.resize(d.width, d.height);
    }, RESIZE_MS);
    return () => clearTimeout(t);
  }, [box.w, box.h, visible, up, protocol]);

  return { engine, note, setNote };
}
