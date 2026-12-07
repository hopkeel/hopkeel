import { useEffect, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands, type AppStatus } from "../../bindings";
import { clearRestored } from "../settings/backupWhen";
import { GateMark } from "./GateMark";
import { RestoreBackup, RestoredNote } from "./RestoreBackup";
import "./unlock.css";

const MESSAGES: Record<string, string> = {
  WrongPassphrase: "That passphrase is not correct. Try again.",
  KeyFileDamaged:
    "The device key file is damaged and cannot be read. Use your recovery key below to set a new passphrase, or restore the file from a backup.",
  UnlockCodeDamaged:
    "Two-step unlock data is damaged and cannot be read. Use your recovery key below; it turns two-step unlock off.",
};

/** While an unlock runs past a second: whether it is making the day's backup (SS-R3), polled. */
function useBackingUp(busy: boolean): boolean {
  const [on, setOn] = useState(false);
  useEffect(() => {
    if (!busy) return;
    let live = true;
    const ask = () =>
      void commands.backupRunning().then(
        (b) => live && setOn(b),
        () => {},
      );
    let every: ReturnType<typeof setInterval> | undefined;
    const first = setTimeout(() => {
      ask();
      every = setInterval(ask, 500);
    }, 1000);
    return () => {
      live = false;
      clearTimeout(first);
      clearInterval(every);
      setOn(false);
    };
  }, [busy]);
  return on;
}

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
  const backingUp = useBackingUp(busy);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const status = await commands.unlock(pass, -new Date().getTimezoneOffset());
      setPass("");
      clearRestored();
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
        <RestoredNote />
        <h1 id="unlock-h">Unlock Hopkeel</h1>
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
        {backingUp && (
          <p className="dim" role="status">
            Backing up…
          </p>
        )}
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
        <RestoreBackup />
      </form>
    </main>
  );
}
