import { Dialog } from "@base-ui/react/dialog";
import { useRef, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { DIALOG_MODAL } from "../prompts/dialog";
import { LABELS, length, MIN, StrengthMeter, strength } from "../unlock/passphrase";
import "../prompts/prompts.css";

/**
 * Settings › Security › Change passphrase. Rendered only while open, so closing (Cancel, Esc, success) unmounts it and
 * the typed passphrases go with it. Closing is ignored while the change runs.
 */
export function ChangePassphraseDialog({ onClose, onChanged }: { onClose: () => void; onChanged: () => void }) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const [wrong, setWrong] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const currentRef = useRef<HTMLInputElement>(null);
  const same = next !== "" && next === current;
  const ok = current !== "" && length(next) >= MIN && !same && next === again;
  const close = () => !busy && onClose();

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!ok || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.changePassphrase(current, next);
      onChanged();
    } catch (x) {
      setBusy(false);
      if (isAppError(x) && x.kind === "WrongPassphrase") {
        setWrong(true);
        // Back to the field to retype; the submit button that had focus was disabled while busy.
        currentRef.current?.focus();
        currentRef.current?.select();
      } else setErr(isAppError(x) ? x.message : "The passphrase could not be changed.");
    }
  }

  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg cp-dlg">
          <Dialog.Title>Change passphrase</Dialog.Title>
          <form onSubmit={submit} style={{ display: "contents" }}>
            <div className="cp-fld">
              <label>
                Current passphrase
                <input
                  type="password"
                  ref={currentRef}
                  autoFocus
                  autoComplete="current-password"
                  value={current}
                  aria-invalid={wrong || undefined}
                  aria-describedby={wrong ? "cp-wrong" : undefined}
                  onChange={(e) => {
                    setCurrent(e.target.value);
                    setWrong(false);
                  }}
                />
              </label>
              {wrong && (
                <span id="cp-wrong" role="alert" className="cp-err">
                  Current passphrase is incorrect
                </span>
              )}
            </div>
            <div className="cp-fld">
              <label>
                New passphrase
                <input
                  type="password"
                  autoComplete="new-password"
                  value={next}
                  aria-describedby="cp-hint"
                  onChange={(e) => setNext(e.target.value)}
                />
              </label>
              <StrengthMeter value={next} />
              <span id="cp-hint" className={same ? "cp-err" : "cp-hint"}>
                {same
                  ? "Use a passphrase different from the current one"
                  : `${next ? `${LABELS[strength(next)]} · ` : ""}4 words or 16+ characters recommended`}
              </span>
            </div>
            <div className="cp-fld">
              <label>
                Repeat new passphrase
                <input
                  type="password"
                  autoComplete="new-password"
                  value={again}
                  aria-describedby="cp-match"
                  onChange={(e) => setAgain(e.target.value)}
                />
              </label>
              <span id="cp-match" className={again === next ? "cp-ok" : "cp-err"}>
                {again === "" ? "" : again === next ? "✓ Matches" : "Does not match"}
              </span>
            </div>
            <Dialog.Description>Your recovery key does not change. Open sessions stay connected.</Dialog.Description>
            {err && (
              <p role="alert" className="cp-err">
                {err}
              </p>
            )}
            <div className="dlg-actions">
              <button type="button" className="btn" disabled={busy} onClick={close}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={!ok || busy}>
                Change passphrase
              </button>
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
