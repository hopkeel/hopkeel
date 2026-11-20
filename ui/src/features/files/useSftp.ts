import { Channel } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { create } from "zustand";
import { commands, type RemoteEntryDto, type RouteTarget, type SftpOpened, type TransferEvent } from "../../bindings";
import { isAppError } from "../../app/guards";
import { remoteText } from "../../app/remoteText";
import { errText } from "../../state/hosts";
import { tabIds, useSessions } from "../../state/sessions";

export const FILES_VIEW = "core.files";

/** Per tab, so closing and reopening the pane (P16) or a reconnect keeps where the view was. `host` is the saved
 * host the path belongs to: another host on the same tab starts at its own home. */
export type TabFiles = {
  path: string | null;
  host: string | null;
  filter: string;
  hidden: boolean;
  rev: number;
  note: string | null;
};
/** A transfer as last reported; `batch` is the upload or download call it came from (apply-to-all scope) and
 * `target` the folder it writes into. */
export type Row = TransferEvent & {
  tabId: string;
  /** Where the conflicting file lives, as the dialog names it: the host for an upload, "this device" for a download.
   * Recorded at start, so a split tab's conflict never names the other pane's host (ui-a I4). */
  who: string;
  batch: string;
  target: string;
  last: { done: number; total: number } | null;
  /** Running progress samples over about the last 3 s, oldest first: the speed's moving average (P74). */
  samples: readonly Sample[];
};
type Sample = { readonly t: number; readonly done: number };
export const SPEED_WINDOW_MS = 3000;
/** What cancelling does to partial files (src-tauri transfers.rs `discard_part`): a single file's `.part` is deleted;
 * a folder transfer keeps the files it finished and its in-flight file's `.part` (P76). */
export const CANCEL_NOTE =
  "Partial files are deleted. A folder keeps the files already copied and the .part of the one in progress.";

/** Bytes per second over the sample window; null until there are two samples a moment apart, and null again once
 * the last sample is older than the window at `now` (a stalled transfer). */
export function speed(r: Row, now: number): number | null {
  const a = r.samples[0];
  const b = r.samples[r.samples.length - 1];
  if (!a || !b || now - b.t > SPEED_WINDOW_MS) return null;
  return b.t > a.t ? ((b.done - a.done) * 1000) / (b.t - a.t) : null;
}
function addSample(prev: readonly Sample[], done: number): Sample[] {
  const t = Date.now();
  const next = [...prev, { t, done }];
  // Keep two samples at least, so slow event streams still show a speed.
  while (next.length > 2 && (next[0]?.t ?? t) < t - SPEED_WINDOW_MS) next.shift();
  return next;
}
/** `closing`: a tab whose close waits on "stop its transfers?" (P24). */
type Store = { tabs: Record<string, TabFiles>; rows: Record<string, Row>; closing: string | null };

export const useFiles = create<Store>(() => ({ tabs: {}, rows: {}, closing: null }));
const FRESH: TabFiles = { path: null, host: null, filter: "", hidden: false, rev: 0, note: null };
export const useTabFiles = <K extends keyof TabFiles>(tabId: string, k: K): TabFiles[K] =>
  useFiles((s) => (s.tabs[tabId] ?? FRESH)[k]);
export const setFiles = (tabId: string, patch: Partial<TabFiles>) =>
  useFiles.setState((s) => ({ tabs: { ...s.tabs, [tabId]: { ...(s.tabs[tabId] ?? FRESH), ...patch } } }));
/** Lists the current folder again: after the view's own operations, never on a timer. */
export const refresh = (tabId: string) => setFiles(tabId, { rev: (useFiles.getState().tabs[tabId]?.rev ?? 0) + 1 });

export const parentOf = (p: string) => (p === "/" ? "/" : p.slice(0, p.lastIndexOf("/")) || "/");
export const joinPath = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

/** Transfers that closing their tab would stop: not yet finished, or failed and still resumable. */
const LIVE = new Set<Row["state"]["type"]>(["Queued", "Running", "Paused", "Failed", "Conflict"]);
export const liveTransfers = (rows: Store["rows"], tabId: string) =>
  Object.values(rows).filter((r) => r.tabId === tabId && LIVE.has(r.state.type));
/** How many of the tab's transfers wait on a conflict answer (P23). */
export const conflictCount = (rows: Store["rows"], tabId: string) =>
  Object.values(rows).filter((r) => r.tabId === tabId && r.state.type === "Conflict").length;

const STATES = {
  Queued: true,
  Running: true,
  Paused: true,
  Conflict: true,
  Done: true,
  Skipped: true,
  Failed: true,
  Cancelled: true,
} as const satisfies Record<TransferEvent["state"]["type"], true>;
type Obj = Record<string, unknown>;
const isObj = (x: unknown): x is Obj => typeof x === "object" && x !== null && !Array.isArray(x);
const isNum = (x: unknown) => typeof x === "number" && Number.isFinite(x);
const isStr = (x: unknown): x is string => typeof x === "string";

/** A transfer channel payload (TS-10). */
export function isTransferEvent(x: unknown): x is TransferEvent {
  if (!isObj(x) || !isStr(x.id) || !isStr(x.label) || (x.dir !== "Up" && x.dir !== "Down")) return false;
  const st = x.state;
  if (!isObj(st) || !isStr(st.type) || !Object.prototype.hasOwnProperty.call(STATES, st.type)) return false;
  const d = st.data;
  if (st.type === "Running") return isObj(d) && isNum(d.done) && isNum(d.total);
  if (st.type === "Conflict")
    return (
      isObj(d) && isStr(d.name) && isNum(d.existing_size) && (d.existing_mtime === null || isNum(d.existing_mtime))
    );
  if (st.type === "Done") return isObj(d) && Array.isArray(d.skipped) && d.skipped.every(isStr);
  if (st.type === "Failed") return isStr(d);
  return true;
}

const drop = (id: string) =>
  useFiles.setState((s) => {
    const { [id]: _, ...rows } = s.rows;
    return { rows };
  });

/** Tabs that closed: their transfers' late events are dropped, not shown again. */
const closed = new Set<string>();
// A closed tab takes its Files state with it; closing one of its split panes does not (transfers belong to the tab).
useSessions.subscribe((st, prev) => {
  if (st.sessions === prev.sessions) return;
  const now = new Set(tabIds(st.sessions));
  const gone = tabIds(prev.sessions).filter((id) => !now.has(id));
  if (!gone.length) return;
  gone.forEach((id) => closed.add(id));
  useFiles.setState((s) => ({
    tabs: Object.fromEntries(Object.entries(s.tabs).filter(([id]) => !gone.includes(id))),
    rows: Object.fromEntries(Object.entries(s.rows).filter(([, r]) => !gone.includes(r.tabId))),
  }));
});

/** Folds a channel event in. Cancelled and Skipped leave the strip; a Done waits in its Done group (P72). */
export function applyTransfer(tabId: string, batch: string, ev: TransferEvent, target = "", who = "") {
  if (closed.has(tabId)) return;
  const t = ev.state.type;
  // Only an upload changes the folder shown.
  if (t === "Done" && ev.dir === "Up") refresh(tabId);
  if (t === "Cancelled" || t === "Skipped") return drop(ev.id);
  // Paused and Failed carry no progress: the bar keeps the last Running numbers. Speed restarts after any
  // non-Running state (pause, resume, conflict).
  useFiles.setState((s) => {
    const old = s.rows[ev.id];
    const running = ev.state.type === "Running" ? ev.state.data : null;
    const last = running ?? old?.last ?? null;
    const samples = running ? addSample(old?.state.type === "Running" ? old.samples : [], running.done) : [];
    return { rows: { ...s.rows, [ev.id]: { ...ev, tabId, batch, target, who, last, samples } } };
  });
}

/** Starts an upload (local paths into `target`) or a download (remote paths into local folder `target`). `host`
 * names the server side ("deploy@prod-db"). */
export async function startTransfer(
  tabId: string,
  sftpId: string,
  dir: "Up" | "Down",
  paths: string[],
  target: string,
  host: string,
) {
  const who = dir === "Up" ? host : "this device";
  const batch = crypto.randomUUID();
  const ch = new Channel<TransferEvent>();
  // Checked all the same: the payload crossed IPC.
  ch.onmessage = (m: unknown) => void (isTransferEvent(m) && applyTransfer(tabId, batch, m, target, who));
  setFiles(tabId, { note: null });
  try {
    await (dir === "Up"
      ? commands.sftpUpload(sftpId, paths, target, ch)
      : commands.sftpDownload(sftpId, paths, target, ch));
  } catch (e) {
    // A refused second transfer to the same target lands here: shown in the strip, not a dialog.
    setFiles(tabId, { note: errText(e) });
  }
}

const ACTIONS = { Pause: commands.transferPause, Resume: commands.transferResume, Cancel: commands.transferCancel };
export async function transferAction(r: Row, a: keyof typeof ACTIONS | "Dismiss") {
  if (a === "Dismiss") return drop(r.id);
  try {
    await ACTIONS[a](r.id);
  } catch (e) {
    // Gone from the backend (a cancel that ended Failed, say): the row can only be dismissed, so drop it, unless it
    // finished meanwhile: its Done (and skip report) stays until dismissed.
    if (isAppError(e) && e.kind === "NotFound") {
      if (useFiles.getState().rows[r.id]?.state.type !== "Done") drop(r.id);
      return;
    }
    setFiles(r.tabId, { note: errText(e) });
  }
}

type Problem = { error: string; help: boolean };
/** SftpUnavailable says why SFTP can't work and what to do: help text, with any quoted server text made visible. */
const problem = (e: unknown): Problem =>
  isAppError(e) && e.kind === "SftpUnavailable"
    ? { error: remoteText(e.message), help: true }
    : { error: errText(e), help: false };

type Session = { key: string; opened: SftpOpened | null; error: string | null; help?: boolean };
/** The view's SFTP session: opened per route, closed on unmount or when the route changes (a reconnect reopens). */
export function useSftpSession(tabId: string, hostId: string | null, route: RouteTarget | null) {
  const s = route?.Session ?? null;
  const h = route?.Host ?? null;
  const key = `${s ?? ""}|${h ?? ""}`;
  const [st, setSt] = useState<Session>({ key: "", opened: null, error: null });
  useEffect(() => {
    const r: RouteTarget | null = s ? { Session: s } : h ? { Host: h } : null;
    if (!r) return;
    let live = true;
    let id: string | null = null;
    const close = (x: string) => void commands.sftpClose(x).catch(() => {});
    commands.sftpOpen(r).then(
      (o) => {
        // Unmounted (or StrictMode's rehearsal) before it opened: close what arrived late.
        if (!live) return close(o.id);
        id = o.id;
        const was = useFiles.getState().tabs[tabId];
        if (!was?.path || was.host !== hostId) setFiles(tabId, { path: o.home, host: hostId, filter: "" });
        setSt({ key: `${s ?? ""}|${h ?? ""}`, opened: o, error: null });
      },
      (e: unknown) => live && setSt({ key: `${s ?? ""}|${h ?? ""}`, opened: null, ...problem(e) }),
    );
    return () => {
      live = false;
      if (id) close(id);
    };
  }, [tabId, hostId, s, h]);
  return st.key === key ? st : { key, opened: null, error: null };
}

type Listing = { id: string; path: string; rev: number; entries: RemoteEntryDto[] | null; error: string | null };
/** The folder's entries; a result for an older path, session or revision is dropped (R-07). A refresh keeps the
 * last entries of the same folder on screen until the new ones arrive; another folder starts empty. */
export function useListing(id: string | null, path: string | null, rev: number) {
  const [st, setSt] = useState<Listing | null>(null);
  useEffect(() => {
    if (!id || !path) return;
    let live = true;
    commands.sftpList(id, path).then(
      (entries) => live && setSt({ id, path, rev, entries, error: null }),
      (e: unknown) => live && setSt({ id, path, rev, entries: null, error: problem(e).error }),
    );
    return () => void (live = false);
  }, [id, path, rev]);
  return st && st.id === id && st.path === path ? st : null;
}
