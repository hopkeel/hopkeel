import { useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { GateMark } from "./GateMark";
import { length, MIN } from "./passphrase";
import "./unlock.css";

const MESSAGES: Record<string, string> = {
  WrongRecoveryKey: "That recovery key is not correct for this device. Check it and try again.",
};

/** Forgotten passphrase: the recovery key sets a new one and unlocks. */
export function RecoverScreen({ onUnlocked, onCancel }: { onUnlocked: () => void; onCancel: () => void }) {
  const [twoStepOff, setTwoStepOff] = useState<{ cleanupFailed: boolean } | null>(null);
  const [key, setKey] = useState("");
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    // Code points, as the backend counts them (UTF-16 length would let some emoji through).
    if (length(pass) < MIN) return setErr(`Use at least ${MIN} characters.`);
    if (pass !== again) return setErr("The passphrases do not match.");
    setErr(null);
    setBusy(true);
    const args = [key, pass] as const;
    // Secrets leave component state as soon as they are sent, whatever the outcome.
    setKey("");
    setPass("");
    setAgain("");
    try {
      // The other-devices question (Task 15u) is not asked yet: refused with OtherDevices when one is listed.
      const r = await commands.recover(...args, "", false);
      // Recovery replaced the device key, so the two-step key sealed to the old one was removed: say so first.
      if (r.two_step_turned_off) setTwoStepOff({ cleanupFailed: r.two_step_cleanup_failed });
      else onUnlocked();
    } catch (x) {
      setErr(isAppError(x) ? (MESSAGES[x.kind] ?? x.message) : "Recovery failed.");
      setBusy(false);
    }
  }

  if (twoStepOff)
    return (
      <main className="gate">
        <section className="card" aria-labelledby="recover-done-h">
          <GateMark busy={false} />
          <h1 id="recover-done-h">Passphrase reset</h1>
          <p role="status">Two-step unlock was turned off by recovery. Turn it on again in Settings.</p>
          {twoStepOff.cleanupFailed && (
            <p role="alert" className="err">
              Hopkeel could not remove the old two-step data. If the next unlock reports it as damaged, use your
              recovery key again.
            </p>
          )}
          <button className="btn btn-primary" autoFocus onClick={onUnlocked}>
            Continue
          </button>
        </section>
      </main>
    );

  return (
    <main className="gate">
      <form className="card" onSubmit={submit} aria-labelledby="recover-h">
        <GateMark busy={busy} />
        <h1 id="recover-h">Reset your passphrase</h1>
        <p>
          Paste the recovery key you saved at setup. It sets a new passphrase for this device; your hosts, keys and
          passwords are kept.
        </p>
        <label>
          Recovery key
          <textarea
            className="key"
            rows={3}
            spellCheck={false}
            autoComplete="off"
            autoFocus
            value={key}
            onChange={(e) => setKey(e.target.value)}
          />
        </label>
        <label>
          New passphrase
          <input type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </label>
        <label>
          Confirm new passphrase
          <input type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="row">
          <button className="btn btn-primary" type="submit" disabled={busy || !key.trim()}>
            Reset passphrase
          </button>
          <button className="btn" type="button" onClick={onCancel}>
            Back
          </button>
        </div>
      </form>
    </main>
  );
}
