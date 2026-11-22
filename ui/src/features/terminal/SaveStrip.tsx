import { useLocalInfo } from "../local/local";
import { useSessions } from "../../state/sessions";
import { stopSaving } from "./saveOutput";
import "./terminal.css";

/** `path` with this device's home folder shown as `~` (display only). */
export const tildePath = (path: string, home: string | null | undefined) =>
  home && (path === home || path.startsWith(`${home}/`)) ? `~${path.slice(home.length)}` : path;

/** Saving board: a quiet strip above the terminal while its output is saved, with Stop. It takes a row from the
 * terminal, whose resize observer refits it. A status, so starting a save is announced. */
export function SaveStrip({ sessionId }: Readonly<{ sessionId: string }>) {
  const path = useSessions((s) => s.sessions[sessionId]?.saving);
  const home = useLocalInfo((s) => s.info?.home);
  if (!path) return null;
  return (
    <div className="save-strip" role="status">
      <span className="save-dot" aria-hidden="true" />
      <span className="save-text" title={path}>
        Saving output to <b>{tildePath(path, home)}</b>
      </span>
      <button
        type="button"
        className="btn btn-sm save-stop"
        aria-label="Stop saving output"
        onClick={() => void stopSaving(sessionId)}
      >
        Stop
      </button>
    </div>
  );
}
