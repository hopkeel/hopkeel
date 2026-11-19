import { Channel } from "@tauri-apps/api/core";
import { useEffect } from "react";
import type { Terminal } from "@xterm/xterm";
import { toAppError } from "../../app/guards";
import { commands, type SessionEvent } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { rememberOs } from "../os/osCache";
import { createFrameBatcher } from "./frameBatcher";

/** Connects `tabId` once `term` exists (unless it is idle), and again on each reconnect (attempt change). */
export function useSession(tabId: string, term: Terminal | null) {
  const attempt = useSessions((s) => s.sessions[tabId]?.attempt);
  useEffect(() => {
    if (!term) return;
    const session = useSessions.getState().sessions[tabId];
    // A restored tab waits for reconnect() (select, Connect, or the after-unlock pass), which bumps `attempt`.
    if (!session || session.state === "idle") return;
    const { target } = session;
    term.reset();
    let backendId: string | null = null;
    let disposed = false;
    // Written bytes are acked so the backend keeps sending; output can arrive before the
    // session id does, so acks wait for it.
    let unacked = 0;
    const ack = (n: number) => {
      unacked += n;
      if (!backendId || !unacked) return;
      void commands.sessionAck(backendId, unacked).catch(() => {});
      unacked = 0;
    };
    const batcher = createFrameBatcher((c, done) => term.write(c, done), undefined, ack);
    const onData = new Channel<ArrayBuffer>();
    onData.onmessage = (buf) => {
      if (!disposed) batcher.push(new Uint8Array(buf));
    };
    const onEvent = new Channel<SessionEvent>();
    onEvent.onmessage = (ev) => {
      if (disposed) return;
      useSessions.getState().applyEvent(tabId, ev, attempt);
      // Quick-connect targets are not cached.
      if (ev.type === "OsDetected" && target.hostId) rememberOs(target.hostId, ev.data);
    };

    const enc = new TextEncoder();
    // One promise chain per session keeps keystroke order.
    let chain: Promise<unknown> = Promise.resolve();
    const send = (bytes: number[]) => {
      chain = chain.then(() => (backendId ? commands.sessionWrite(backendId, bytes) : undefined)).catch(() => {});
    };
    const subs = [
      term.onData((d) => send(Array.from(enc.encode(d)))),
      term.onBinary((d) => send(Array.from(d, (c) => c.charCodeAt(0)))),
    ];
    let timer: ReturnType<typeof setTimeout> | undefined;
    subs.push(
      term.onResize(({ cols, rows }) => {
        clearTimeout(timer);
        timer = setTimeout(() => backendId && void commands.sessionResize(backendId, cols, rows).catch(() => {}), 50);
      }),
    );

    const [c0, r0] = [term.cols, term.rows];
    // The local terminal starts with this device's settings; the backend re-validates them.
    const { local, detectOs } = useSettings.getState();
    const start = target.local
      ? commands.openLocalSession(c0, r0, local.shell || null, [...local.args], local.cwd || null, onData, onEvent)
      : commands.connect(target.hostId, target.quick, c0, r0, detectOs, onData, onEvent);
    start.then(
      (id) => {
        if (disposed) return void commands.sessionClose(id).catch(() => {});
        backendId = id;
        ack(0);
        useSessions.getState().markUp(tabId, id);
        // The size may have changed while connecting; the debounced resize was dropped then.
        if (term.cols !== c0 || term.rows !== r0) void commands.sessionResize(id, term.cols, term.rows).catch(() => {});
      },
      (e: unknown) => !disposed && useSessions.getState().fail(tabId, toAppError(e)),
    );

    return () => {
      disposed = true;
      clearTimeout(timer);
      subs.forEach((s) => s.dispose());
      batcher.dispose();
      if (backendId) void commands.sessionClose(backendId).catch(() => {});
    };
  }, [tabId, term, attempt]);
}
