import { Dialog } from "@base-ui/react/dialog";
import { useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { DIALOG_MODAL } from "../prompts/dialog";
import { CODE_LEN, CodeBoxes } from "../unlock/CodeBoxes";
import "../prompts/prompts.css";

/**
 * Turning two-step unlock off needs a current code, or the passphrase for someone who no longer has the app. Rendered
 * only while open, so closing drops what was typed. Closing is ignored while the request runs.
 */
export function TurnOffTwoStepDialog({ onClose, onOff }: { readonly onClose: () => void; readonly onOff: () => void }) {
  const [usePass, setUsePass] = useState(false);
  const [code, setCode] = useState("");
  const [pass, setPass] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ok = usePass ? pass !== "" : code.length === CODE_LEN;
  const close = () => !busy && onClose();

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!ok || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.turnOffTwoStep(usePass ? { type: "Passphrase", value: pass } : { type: "Code", value: code });
      onOff();
    } catch (x) {
      setBusy(false);
      setCode("");
      setPass("");
      const kind = isAppError(x) ? x.kind : "";
      setErr(
        kind === "WrongCode"
          ? "That code is not correct. Try again."
          : kind === "WrongPassphrase"
            ? "That passphrase is not correct."
            : isAppError(x)
              ? x.message
              : "Two-step unlock could not be turned off.",
      );
    }
  }

  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg cp-dlg">
          <Dialog.Title>Turn off two-step unlock</Dialog.Title>
          <form onSubmit={submit} style={{ display: "contents" }}>
            <Dialog.Description>
              {usePass
                ? "Enter your passphrase to turn off two-step unlock."
                : "Enter the current code from your authenticator app."}
            </Dialog.Description>
            {usePass ? (
              <label>
                Passphrase
                <input
                  type="password"
                  autoFocus
                  autoComplete="current-password"
                  value={pass}
                  aria-invalid={err !== null || undefined}
                  aria-describedby={err ? "to-err" : undefined}
                  onChange={(e) => setPass(e.target.value)}
                />
              </label>
            ) : (
              <CodeBoxes
                label="Current code"
                autoFocus
                value={code}
                disabled={busy}
                invalid={err !== null}
                describedBy={err ? "to-err" : undefined}
                onChange={setCode}
              />
            )}
            {err && (
              <p id="to-err" role="alert" className="cp-err">
                {err}
              </p>
            )}
            <button
              type="button"
              className="ts-switch-proof"
              disabled={busy}
              onClick={() => {
                setUsePass(!usePass);
                setErr(null);
                setCode("");
                setPass("");
              }}
            >
              {usePass ? "Use a code instead" : "No longer have the app? Use your passphrase"}
            </button>
            <div className="dlg-actions">
              <button type="button" className="btn" disabled={busy} onClick={close}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={!ok || busy}>
                Turn off
              </button>
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
