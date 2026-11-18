import { Channel } from "@tauri-apps/api/core";
import { useEffect } from "react";
import type { Terminal } from "@xterm/xterm";
import { commands, type AppError, type SessionEvent } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { createFrameBatcher } from "./frameBatcher";

/** Connects `tabId` once `term` exists, and again on each reconnect (attempt change). */
export function useSession(tabId: string, term: Terminal | null) {
  const attempt = useSessions((s) => s.sessions[tabId]?.attempt);
  useEffect(() => {
    if (!term) return;
    const { target } = useSessions.getState().sessions[tabId];
    term.reset();
    const batcher = createFrameBatcher((c) => term.write(c));
    const onData = new Channel<ArrayBuffer>();
    onData.onmessage = (buf) => batcher.push(new Uint8Array(buf));
    const onEvent = new Channel<SessionEvent>();
    onEvent.onmessage = (ev) => useSessions.getState().applyEvent(tabId, ev);

    let backendId: string | null = null;
    let disposed = false;
    const enc = new TextEncoder();
    const subs = [
      term.onData((d) => backendId && void commands.sessionWrite(backendId, Array.from(enc.encode(d))).catch(() => {})),
      term.onBinary((d) => backendId && void commands.sessionWrite(backendId, Array.from(d, (c) => c.charCodeAt(0))).catch(() => {})),
    ];
    let timer: ReturnType<typeof setTimeout> | undefined;
    subs.push(term.onResize(({ cols, rows }) => {
      clearTimeout(timer);
      timer = setTimeout(() => backendId && void commands.sessionResize(backendId, cols, rows).catch(() => {}), 50);
    }));

    commands.connect(target.hostId, target.quick, term.cols, term.rows, onData, onEvent).then(
      (id) => {
        if (disposed) void commands.sessionClose(id).catch(() => {});
        else backendId = id;
      },
      (e: AppError) => !disposed && useSessions.getState().fail(tabId, { kind: e?.kind ?? "Error", message: e?.message ?? String(e) }),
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
