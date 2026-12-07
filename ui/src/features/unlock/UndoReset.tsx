import { useEffect, useState } from "react";
import { commands, type ResetDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { restorePagePrefs } from "../../state/pagePrefs";

const when = (secs: number) =>
  new Date(secs * 1000).toLocaleString(undefined, {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
const day = (secs: number) => new Date(secs * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" });

/** First screen after Reset this computer (board SafetyResetUndo): Undo puts the old data back, for 7 days. */
export function UndoReset() {
  const [r, setR] = useState<ResetDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.lastReset().then(
      (x) => live && setR(x),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  if (!r) return null;
  return (
    <div className="undo-reset" role="status">
      <span>
        <b>
          Hopkeel was reset on <span className="nowrap">{when(r.at)}</span>
        </b>
        <span>Your old vaults, keys and settings are kept until {day(r.until)}. Undo puts them back as they were.</span>
        {err && (
          <span role="alert" className="err">
            {err}
          </span>
        )}
      </span>
      <button
        type="button"
        className="btn btn-primary"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          commands.undoReset().then(
            // The old data is back: its page settings too, then start afresh at the unlock screen.
            (saved) => {
              restorePagePrefs(saved);
              window.location.reload();
            },
            (e: unknown) => {
              setErr(errText(e));
              setBusy(false);
            },
          );
        }}
      >
        Undo reset
      </button>
    </div>
  );
}
