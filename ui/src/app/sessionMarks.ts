// In-memory tab bookkeeping for the tab bar (owner R1): tabs whose session finished while out of sight, and the last
// closed tabs for "Reopen closed tab". Never saved: a quick target can carry a typed user@host, nothing more.
import { create } from "zustand";
import { useSessions, type Session } from "../state/sessions";
import { useUi } from "../state/ui";
import { isOnScreen } from "../features/split/split";
import type { Status } from "./tabInfo";

export const useUnseen = create<{ tabs: readonly string[] }>(() => ({ tabs: [] }));

/** Marks a tab whose session ended cleanly (an exit, not a drop or a failure) while another tab was showing (a long
 * command finishing out of sight marks it too, finished.ts); opening the tab clears it. Returns the unsubscribe (the Shell runs it while unlocked). */
export function watchUnseen() {
  const offSessions = useSessions.subscribe((s, prev) => {
    const ended = Object.entries(s.sessions)
      .filter(([id, x]) => x.state === "closed" && prev.sessions[id]?.state !== "closed" && finished(x))
      .map(([, x]) => x.tab)
      .filter((tab) => !isOnScreen(tab));
    if (ended.length) useUnseen.setState((u) => ({ tabs: [...new Set([...u.tabs, ...ended])] }));
  });
  const offUi = useUi.subscribe((u, prev) => {
    // Showing a tab (or the view it is a pane of) sees it.
    if (u.active !== prev.active && useUnseen.getState().tabs.some(isOnScreen))
      useUnseen.setState((x) => ({ tabs: x.tabs.filter((t) => !isOnScreen(t)) }));
  });
  return () => {
    offSessions();
    offUi();
  };
}
const finished = (x: Session) => !x.dropped && !x.error && !x.progress.some((p) => p.state.type === "Failed");

/** What a full row marks (only when it needs a look) and the words for its status line. */
export type Mark = "needs" | "dropped" | "done" | null;
export const MARK_LABEL = { needs: "Needs you", dropped: "Dropped", done: "Finished, not seen" } as const;
export function rowMark(v: { attention?: boolean; status: Status; dropped: boolean }, unseen: boolean): Mark {
  if (v.attention) return "needs";
  if (v.dropped || v.status === "failed") return "dropped";
  // Unseen: the session ended cleanly, or a long command finished (Task 21), out of sight.
  return unseen ? "done" : null;
}
export function statusWords(v: { attention?: boolean; status: Status; dropped: boolean }): string {
  if (v.attention) return "needs you";
  if (v.dropped && v.status !== "up") return v.status === "connecting" ? "dropped, reconnecting" : "dropped";
  return { up: "connected", connecting: "connecting", idle: "not connected", failed: "failed", closed: "finished" }[
    v.status
  ];
}

/** The tabs closed this run, newest last (kept to 10). */
type Closed = { target: Session["target"]; title: string };
export const useClosedTabs = create<{ tabs: readonly Closed[] }>(() => ({ tabs: [] }));
export function rememberClosed(tab: string) {
  const s =
    useSessions.getState().sessions[tab] ?? Object.values(useSessions.getState().sessions).find((x) => x.tab === tab);
  if (!s) return;
  useClosedTabs.setState((c) => ({ tabs: [...c.tabs, { target: s.target, title: s.title }].slice(-10) }));
}
/** Reopens the last closed tab (idle until it connects, as a new tab does). */
export function reopenClosed() {
  const { tabs } = useClosedTabs.getState();
  const last = tabs[tabs.length - 1];
  if (!last) return;
  useClosedTabs.setState((c) => ({ tabs: c.tabs.slice(0, -1) }));
  const t = last.target;
  const id = useSessions.getState().open(t.local ? { local: true } : { hostId: t.hostId, quick: t.quick }, last.title);
  useUi.setState({ active: id });
}
