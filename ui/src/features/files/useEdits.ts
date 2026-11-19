import { Channel } from "@tauri-apps/api/core";
import { create } from "zustand";
import { commands, type EditEvent, type RemoteEntryDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { useSidePane } from "../sidepane/useSidePane";
import { FILES_VIEW, setFiles } from "./useSftp";

/** One file being edited in a local app. `editId` is known once the backend has opened it. */
export type EditRow = { tabId: string; name: string; editId: string | null; note: string; stopping: boolean };
export const useEdits = create<{ rows: Record<string, EditRow> }>(() => ({ rows: {} }));

const patch = (key: string, p: Partial<EditRow>) =>
  useEdits.setState((s) => (s.rows[key] ? { rows: { ...s.rows, [key]: { ...s.rows[key], ...p } } } : s));
const drop = (key: string) =>
  useEdits.setState((s) => {
    const { [key]: _, ...rows } = s.rows;
    return { rows };
  });

/** An edit channel payload (TS-10). */
export function isEditEvent(x: unknown): x is EditEvent {
  if (typeof x !== "object" || x === null) return false;
  const o = x as { type?: unknown; data?: unknown };
  if (o.type === "Stopped") return true;
  if (o.type === "UploadFailed" || o.type === "Warning") return typeof o.data === "string";
  if (o.type !== "Uploaded" || typeof o.data !== "object" || o.data === null) return false;
  return typeof (o.data as { at?: unknown }).at === "number";
}

const clock = (at: number) =>
  new Date(at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });

/** Downloads the file, opens it in the OS default app, and keeps the server's copy in step with it. */
export async function startEdit(tabId: string, sftpId: string, e: RemoteEntryDto) {
  const key = crypto.randomUUID();
  useEdits.setState((s) => ({
    rows: { ...s.rows, [key]: { tabId, name: e.name, editId: null, note: "opening…", stopping: false } },
  }));
  const ch = new Channel<EditEvent>();
  // Checked all the same: the payload crossed IPC.
  ch.onmessage = (m: unknown) => {
    if (!isEditEvent(m)) return;
    if (m.type === "Stopped") drop(key);
    else if (m.type === "Warning") patch(key, { note: m.data });
    else patch(key, { note: m.type === "Uploaded" ? `saved ${clock(m.data.at)}` : `upload failed: ${m.data}` });
  };
  try {
    const { id, target } = await commands.sftpEdit(sftpId, e.path, ch);
    // Stopped while it opened: the stop could not name it yet.
    if (useEdits.getState().rows[key]) patch(key, { editId: id, note: `editing ${target}` });
    else void commands.sftpEditStop(id, true).catch(() => {});
  } catch (err) {
    drop(key);
    setFiles(tabId, { note: errText(err) });
  }
}

/** The tab's edits, as [row key, row]. */
export const tabEdits = (tabId: string) =>
  Object.entries(useEdits.getState().rows).filter(([, r]) => r.tabId === tabId);

/** Forgets a closed tab's rows. */
export const pruneEdits = (tabId: string) =>
  useEdits.setState((s) => ({ rows: Object.fromEntries(Object.entries(s.rows).filter(([, r]) => r.tabId !== tabId)) }));

/** Saves what changed, then ends the edit and deletes its copy. "unsaved": the final upload failed and the edit keeps
 * running (P27); stop again with `discard` to drop the changes. Any other string is an error, also shown on the row. */
export async function stopEdit(key: string, discard = false): Promise<"ok" | "unsaved" | string> {
  const id = useEdits.getState().rows[key]?.editId;
  // Still opening: dropping the row makes `startEdit` stop it as soon as the backend answers.
  if (!id) {
    drop(key);
    return "ok";
  }
  patch(key, { stopping: true });
  try {
    await commands.sftpEditStop(id, discard);
  } catch (err) {
    // Gone already (a lock took it): nothing left to keep.
    if (isAppError(err) && err.kind === "NotFound") {
      drop(key);
      return "ok";
    }
    if (isAppError(err) && err.kind === "Unsaved") {
      patch(key, { note: err.message, stopping: false });
      return "unsaved";
    }
    const msg = errText(err);
    patch(key, { note: msg, stopping: false });
    return msg;
  }
  drop(key);
  return "ok";
}

/** Files is part of the tab's open pane: what Close view, Close all and Views off end. Focus moves and maximizing
 * another view leave it so. */
const filesOn = (p: { open: boolean; regions: readonly { viewId: string }[] } | undefined) =>
  !!p && p.open && p.regions.some((r) => r.viewId === FILES_VIEW);

/** Ruling P52: an edit ends only on an explicit action, never because the view unmounted (it does so whenever focus
 * moves to a pane Files cannot serve). Closing the Files view, closing all views or turning Views off stops the tab's
 * edits; one whose changes could not be saved keeps its row for when Files opens again. */
useSidePane.subscribe((s, prev) => {
  for (const tabId of Object.keys(prev.tabs))
    if (filesOn(prev.tabs[tabId]) && !filesOn(s.tabs[tabId])) for (const [k] of tabEdits(tabId)) void stopEdit(k);
});
