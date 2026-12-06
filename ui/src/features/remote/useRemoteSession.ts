// A remote desktop tab's session: one client per attempt, mounted in the tab, fitted to it, resized with it, and its
// end turned into the tab's state (one automatic retry after a real drop, M3b G5 and its review's I1).
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { useSessions, type RemoteTarget } from "../../state/sessions";
import { HINT_KEY } from "./capture";
import { deviceSize, remoteIpc } from "./ipc";
import type { DisplaySize } from "./tunnel";
import { createRemote, toRemote, type Remote } from "./remoteClient";
import { isSignedIn, onGuacEvent, serverOf, useRemote } from "./store";
import { captureOf, mutedOf, noteOf, setNote, setReconnecting, setRetriedAt, useRemoteTabs } from "./tabState";
import type { TunnelEnd } from "./tunnel";

/** Wait after the tab's last size change before asking the desktop to match it. */
export const RESIZE_MS = 400;
/** How long the capture hint and the "keys are back" note stay. */
const NOTE_MS = 6000;
/** A drop is retried once; the next drop gets its own try only after this long since that retry (or a Reconnect). */
export const STABLE_MS = 60_000;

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

/** Why a tab can't open on its server now: the list didn't load, the server was removed, or it isn't signed in. */
function serverBlock(remote: RemoteTarget): { kind: string; message: string } | null {
  const server = serverOf(remote.serverId);
  if (!server && useRemote.getState().error)
    return { kind: "ServerListFailed", message: "Couldn't load your remote desktop servers." };
  if (!server)
    return { kind: "ServerGone", message: `${remote.serverName} is no longer in Settings › Remote desktop.` };
  if (!isSignedIn(server.state)) return { kind: "SignedOut", message: `Sign in to ${server.name} to reconnect.` };
  return null;
}

/** Whether focus may move to a display that just came up: nothing visible is being typed in or asked. */
function focusFree(): boolean {
  const a = document.activeElement;
  if (!a || a === document.body || !a.isConnected) return true;
  // Left on a row of a panel that is now hidden (opened from Hosts, say): nothing to keep.
  if (a.closest("[hidden], [inert]")) return true;
  return !(a.matches("input, textarea, select, [contenteditable='true']") || a.closest("[role='dialog']"));
}

/** The device pixel ratio, followed as the window moves between screens (ResizeObserver doesn't see it change). */
function useDpr() {
  const [dpr, setDpr] = useState(() => window.devicePixelRatio || 1);
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const mq = window.matchMedia(`(resolution: ${dpr}dppx)`);
    const on = () => setDpr(window.devicePixelRatio || 1);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [dpr]);
  return dpr;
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
  const dpr = useDpr();
  /** The size the desktop has now, in device pixels: what it opened with, then each size sent. */
  const sent = useRef<DisplaySize | null>(null);
  // Read once per attempt: a renamed tab must not reopen its session.
  const titleNow = useRef(title);
  const note = useRemoteTabs((s) => noteOf(s, id));
  /** The desktop's last copied text, while it may come here (the clipboard panel's; component state only). */
  const [remoteText, setRemoteText] = useState("");
  /** The desktop's own size, in its pixels. */
  const [desk, setDesk] = useState({ width: 0, height: 0 });

  useEffect(() => {
    boxNow.current = box;
  }, [box]);
  useEffect(() => {
    titleNow.current = title;
    engine.current?.stage.setAttribute("aria-label", `Remote desktop: ${title}`);
  }, [title]);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(id, null), NOTE_MS);
    return () => clearTimeout(t);
  }, [note, id]);

  // Esc Esc: the keys go back to the app, and focus to the tab's keyboard control (the way back in).
  const release = useCallback(() => {
    engine.current?.releaseKeys();
    const back = host.current?.closest(".rd")?.querySelector<HTMLElement>("[data-release-target]");
    if (back) back.focus();
    else engine.current?.stage.blur();
    setNote(id, "released");
  }, [host, id]);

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
    // An attempt the user started (not the automatic one) gives the next drop its try back.
    if (!tabs.reconnecting[id]) setRetriedAt(id, null);
    // Read live, as the core's filter is: the switch can change while the session is open.
    const sharing = () => serverOf(remote.serverId)?.clipboard ?? "Off";
    let wasUp = false;
    const ended = (e: TunnelEnd) => {
      const st = useSessions.getState();
      const now = useRemoteTabs.getState();
      const retrying = now.reconnecting[id] ?? false;
      setReconnecting(id, false);
      const last = now.retriedAt[id];
      const armed = last === undefined || Date.now() - last >= STABLE_MS;
      if (e.kind === "Dropped" && wasUp && !retrying && armed) {
        // A real drop, nobody chose it: one automatic try. Its own success doesn't re-arm it (review I1).
        setReconnecting(id, true);
        setRetriedAt(id, Date.now());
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
        data: { reason: e.kind === "Ended" || e.kind === "Dropped" ? e.message : "The session ended.", hop: null },
      });
    };
    const r = createRemote({
      ipc: remoteIpc(remote),
      size: () => {
        const d = deviceSize(boxNow.current.w, boxNow.current.h);
        sent.current = d;
        return d;
      },
      clipboard: sharing,
      visible: () => boxNow.current.w > 0 && boxNow.current.h > 0,
      onState: () => {
        wasUp = true;
        setReconnecting(id, false);
        useSessions.getState().markUp(id, null);
        // The open tab's display takes the keys; a tab in the background leaves focus where it is.
        if (boxNow.current.w > 0 && boxNow.current.h > 0 && focusFree()) r.stage.focus();
      },
      onEnd: ended,
      onRelease: release,
      captures: () => captureOf(useRemoteTabs.getState(), id),
      onClipboardText: setRemoteText,
      onDisplaySize: (width, height) => setDesk({ width, height }),
    });
    r.stage.setAttribute("role", "application");
    r.stage.setAttribute("aria-label", `Remote desktop: ${titleNow.current}`);
    r.stage.setAttribute("aria-roledescription", "remote desktop");
    if (captureOf(tabs, id)) r.stage.dataset.keys = "captured";
    r.setMuted(mutedOf(tabs, id));
    let lastClip = "";
    const pull = () => {
      // Only while text may go to the remote, only inside a user gesture (TB-09): this device's text to the desktop.
      if (!toRemote(sharing())) return;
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
    r.stage.addEventListener("pointerdown", pull);
    r.stage.addEventListener("focus", () => {
      if (!captureOf(useRemoteTabs.getState(), id)) return;
      try {
        if (localStorage.getItem(HINT_KEY)) return;
        localStorage.setItem(HINT_KEY, "1");
      } catch {
        /* a preference only */
      }
      setNote(id, "hint");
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
    const d = deviceSize(box.w, box.h, dpr);
    const had = sent.current;
    // A new pixel ratio (the window moved to another screen) sends the new device-pixel size and the display rescales
    // here; the new dpi, which only a handshake carries, waits for the next connect. A live session is never dropped
    // for it (lead, N3).
    // A size the desktop already has is not sent again (each display update can make it flash).
    if (had?.width === d.width && had.height === d.height) return;
    const t = setTimeout(() => {
      r.resize(d.width, d.height);
      sent.current = d;
    }, RESIZE_MS);
    return () => clearTimeout(t);
  }, [box.w, box.h, visible, up, protocol, dpr]);

  return { engine, note, remoteText, setRemoteText, desk, visible, box, dpr };
}
