import { useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands, type AppStatus } from "../../bindings";
import { GateMark } from "./GateMark";
import "./unlock.css";

const MESSAGES: Record<string, string> = {
  WrongPassphrase: "That passphrase is not correct. Try again.",
  KeyFileDamaged:
    "The device key file is damaged and cannot be read. Use your recovery key below to set a new passphrase, or restore the file from a backup.",
  UnlockCodeDamaged:
    "Two-step unlock data is damaged and cannot be read. Use your recovery key below; it turns two-step unlock off.",
};

/** `onUnlocked` gets `Unlocked`, or `NeedsCode` when two-step unlock asks for a code next. `notice` is shown first. */
export function UnlockScreen({
  onUnlocked,
  onRecover,
  notice,
}: {
  onUnlocked: (status: AppStatus) => void;
  onRecover?: () => void;
  notice?: string | null;
}) {
  const [pass, setPass] = useState("");
  const [err, setErr] = useState<string | null>(notice ?? null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const status = await commands.unlock(pass);
      setPass("");
      onUnlocked(status);
    } catch (x) {
      setErr(isAppError(x) ? (MESSAGES[x.kind] ?? x.message) : "Could not unlock.");
      setBusy(false);
    }
  }

  return (
    <main className="gate">
      <form className="card" onSubmit={submit} aria-labelledby="unlock-h">
        <GateMark busy={busy} />
        <h1 id="unlock-h">Unlock Hopline</h1>
        <label>
          Passphrase
          <input
            type="password"
            autoFocus
            autoComplete="current-password"
            value={pass}
            onChange={(e) => setPass(e.target.value)}
          />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <button className="btn btn-primary" type="submit" disabled={busy || !pass}>
          Unlock
        </button>
        {onRecover && (
          <button className="btn" type="button" onClick={onRecover}>
            Use recovery key
          </button>
        )}
      </form>
    </main>
  );
}
