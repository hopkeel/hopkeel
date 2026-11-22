import { toAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { saveFile } from "../hosts/common";
import { useSessions } from "../../state/sessions";

/** A file name from the tab's title and today's date: `prod-db-2026-11-22.txt`. */
const defaultName = (title: string) => {
  const d = new Date();
  const day = [d.getFullYear(), d.getMonth() + 1, d.getDate()].map((n) => String(n).padStart(2, "0")).join("-");
  return `${title.replace(/[^\w.-]+/g, "-").replace(/^-+|-+$/g, "") || "session"}-${day}.txt`;
};

/** Save output… (P96): asks where, then the backend writes this session's output there as plain text. */
export async function saveOutput(sessionId: string) {
  const s = useSessions.getState().sessions[sessionId];
  if (!s?.backendId) return;
  const backendId = s.backendId;
  const path = await saveFile("Save output", defaultName(s.title));
  if (!path) return;
  try {
    await commands.startOutputSave(backendId, path);
    // The session may have ended or reconnected while the file was opening; its save ended with it.
    if (useSessions.getState().sessions[sessionId]?.backendId === backendId)
      useSessions.getState().setSaving(sessionId, path);
  } catch (e) {
    useSessions
      .getState()
      .applyEvent(sessionId, { type: "Warning", data: `Could not save output: ${toAppError(e).message}` });
  }
}

/** Stop: the backend writes what it has and closes the file. */
export async function stopSaving(sessionId: string) {
  const s = useSessions.getState().sessions[sessionId];
  useSessions.getState().setSaving(sessionId, null);
  if (s?.backendId) await commands.stopOutputSave(s.backendId).catch(() => {});
}
