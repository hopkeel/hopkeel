import { useSessions } from "../../state/sessions";
import { stopSaving } from "./saveOutput";
import "./terminal.css";

/** Saving board: a quiet strip above the terminal while its output is saved, with Stop. It takes a row from the
 * terminal, whose resize observer refits it. */
export function SaveStrip({ sessionId }: Readonly<{ sessionId: string }>) {
  const path = useSessions((s) => s.sessions[sessionId]?.saving);
  if (!path) return null;
  return (
    <div className="save-strip">
      <span className="save-dot" aria-hidden="true" />
      <span className="save-text">
        Saving output to <b>{path}</b>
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
