import { Channel } from "@tauri-apps/api/core";
import { create } from "zustand";
import { commands, type EditEvent, type RemoteEntryDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { setFiles } from "./useSftp";

/** One file being edited in a local app. `editId` is known once the backend has opened it. */
export type EditRow = { tabId: string; name: string; editId: string | null; note: string };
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
  if (o.type === "UploadFailed") return typeof o.data === "string";
  if (o.type !== "Uploaded" || typeof o.data !== "object" || o.data === null) return false;
  return typeof (o.data as { at?: unknown }).at === "number";
}

const clock = (at: number) =>
  new Date(at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });

/** Downloads the file, opens it in the OS default app, and keeps the server's copy in step with it. */
export async function startEdit(tabId: string, sftpId: string, e: RemoteEntryDto) {
  const key = crypto.randomUUID();
  useEdits.setState((s) => ({ rows: { ...s.rows, [key]: { tabId, name: e.name, editId: null, note: "opening…" } } }));
  const ch = new Channel<EditEvent>();
  // Checked all the same: the payload crossed IPC.
  ch.onmessage = (m: unknown) => {
    if (!isEditEvent(m)) return;
    if (m.type === "Stopped") drop(key);
    else patch(key, { note: m.type === "Uploaded" ? `saved ${clock(m.data.at)}` : `upload failed: ${m.data}` });
  };
  try {
    const editId = await commands.sftpEdit(sftpId, e.path, ch);
    // Stopped while it opened: the stop could not name it yet.
    if (useEdits.getState().rows[key]) patch(key, { editId, note: "editing" });
    else void commands.sftpEditStop(editId).catch(() => {});
  } catch (err) {
    drop(key);
    setFiles(tabId, { note: errText(err) });
  }
}

export function stopEdit(key: string) {
  const id = useEdits.getState().rows[key]?.editId;
  drop(key);
  if (id) void commands.sftpEditStop(id).catch(() => {});
}
