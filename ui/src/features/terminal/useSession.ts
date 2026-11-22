import { Channel } from "@tauri-apps/api/core";
import { useEffect } from "react";
import type { Terminal } from "@xterm/xterm";
import { toAppError } from "../../app/guards";
import { commands, type SessionEvent } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { useHosts } from "../../state/hosts";
import { rememberOs } from "../os/osCache";
import { isUserInput, registerWriter, sendInput } from "../panes/panes";
import { asking, dropAsk, runStartup, writeText } from "../snippets/run";
import { dismissAttempt } from "../prompts/dismiss";
import { createFrameBatcher } from "./frameBatcher";

/** Connects `tabId` once `term` exists (unless it is idle), and again on each reconnect (attempt change). */
export function useSession(tabId: string, term: Terminal | null) {
  const attempt = useSessions((s) => s.sessions[tabId]?.attempt);
  useEffect(() => {
    if (!term) return;
    const session = useSessions.getState().sessions[tabId];
    // A restored tab waits for reconnect() (select, Connect, or the after-unlock pass), which bumps `attempt`; an
    // abandoned attempt (Cancel while dialing) bumps it too and leaves the session closed: neither dials.
    if (!session || session.state === "idle" || session.state === "closed") return;
    const { target } = session;
    // The last output stays (dimmed behind the reconnecting overlay) until this attempt has output or is up.
    let fresh = false;
    const clear = () => {
      if (fresh) return;
      fresh = true;
      term.reset();
    };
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
    // Open shell's command (ruling P2) is written once, then dropped from the session. It replaces the startup snippet
    // for that attempt: a snippet without a newline (or one waiting on its fill dialog) would land in the same line or
    // inside the container's shell.
    const initial = session.initialInput;
    // The host's Run on connect snippet (resolved: its own, else the nearest folder's) runs once per attempt, after the
    // shell's first output (quick and local have none).
    const startup =
      target.hostId && !initial ? useHosts.getState().hosts.find((h) => h.id === target.hostId)?.startup_snippet : null;
    let sawOutput = false;
    let started = false;
    const maybeStartup = () => {
      if ((!startup && !initial) || started || !sawOutput || !backendId || disposed) return;
      started = true;
      const id = backendId;
      const live = () => !disposed;
      void (async () => {
        if (startup && target.hostId) await runStartup(target.hostId, id, tabId, live);
        if (!initial || !live()) return;
        useSessions.getState().clearInitialInput(tabId);
        await writeText(id, initial);
      })();
    };
    const onData = new Channel<ArrayBuffer>();
    onData.onmessage = (buf) => {
      if (disposed) return;
      clear();
      batcher.push(new Uint8Array(buf));
      sawOutput = true;
      maybeStartup();
    };
    const onEvent = new Channel<SessionEvent>();
    onEvent.onmessage = (ev) => {
      if (disposed) return;
      useSessions.getState().applyEvent(tabId, ev, attempt);
      // A Run on connect still asking goes with the session.
      if (ev.type === "Closed" || ev.type === "Exit") dropAsk(tabId);
      // Quick-connect targets are not cached.
      if (ev.type === "OsDetected" && target.hostId) rememberOs(target.hostId, ev.data);
    };

    const enc = new TextEncoder();
    // One promise chain per session keeps keystroke order.
    let chain: Promise<unknown> = Promise.resolve();
    const send = (bytes: number[]) => {
      chain = chain.then(() => (backendId ? commands.sessionWrite(backendId, bytes) : undefined)).catch(() => {});
    };
    // Input goes through sendInput, which fans what the user typed out to the tab's broadcast targets (each on its own
    // chain); the terminal's own replies (reports) stay with this session.
    // While Run on connect asks, nothing is typed into the shell (the user's keys, another pane's broadcast): the line
    // must be empty when it runs. The terminal's own replies still go out.
    const unregister = registerWriter(tabId, (bytes) => void (asking(tabId) || send(bytes)));
    const subs = [
      term.onData((d) => {
        const user = isUserInput(tabId, d);
        if (!asking(tabId)) return sendInput(tabId, Array.from(enc.encode(d)), user);
        if (!user) send(Array.from(enc.encode(d)));
      }),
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
    // Names this dial so the cleanup can stop it (Cancel, tab or pane close, lock) and close its prompts.
    const attemptId = crypto.randomUUID();
    let settled = false;
    const start = target.local
      ? commands.openLocalSession(c0, r0, local.shell || null, [...local.args], local.cwd || null, onData, onEvent)
      : commands.connect(target.hostId, target.quick, c0, r0, detectOs, onData, onEvent, attemptId);
    start.then(
      (id) => {
        settled = true;
        if (disposed) return void commands.sessionClose(id).catch(() => {});
        backendId = id;
        clear();
        ack(0);
        useSessions.getState().markUp(tabId, id);
        maybeStartup();
        // The size may have changed while connecting; the debounced resize was dropped then.
        if (term.cols !== c0 || term.rows !== r0) void commands.sessionResize(id, term.cols, term.rows).catch(() => {});
      },
      (e: unknown) => {
        settled = true;
        if (!disposed) useSessions.getState().fail(tabId, toAppError(e));
      },
    );

    return () => {
      disposed = true;
      // A Run on connect still asking belongs to this attempt.
      dropAsk(tabId);
      unregister();
      clearTimeout(timer);
      subs.forEach((s) => s.dispose());
      batcher.dispose();
      if (backendId) void commands.sessionClose(backendId).catch(() => {});
      else if (!settled && !target.local) {
        void commands.cancelConnect(attemptId).catch(() => {});
        dismissAttempt(attemptId);
      }
    };
  }, [tabId, term, attempt]);
}
