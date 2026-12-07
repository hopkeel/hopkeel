import { useEffect, useRef, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands, type DeviceDto, type Recovered } from "../../bindings";
import { AskOtherDevice, ConfirmReplace, RecoverDone, UseOtherDevice } from "./RecoverSteps";
import { GateMark } from "./GateMark";
import { LABELS, length, MIN, StrengthMeter, strength } from "./passphrase";
import "./unlock.css";

const MESSAGES: Record<string, string> = {
  WrongRecoveryKey: "That recovery key is not correct for this device. Check it and try again.",
};

type Step =
  | { s: "ask"; devices: DeviceDto[] }
  | { s: "other"; devices: DeviceDto[] }
  | { s: "confirm"; devices: DeviceDto[] }
  | { s: "done"; r: Recovered };

/** Forgotten passphrase or lost devices (M3Recovery 1, 2): the recovery key sets a new passphrase and the personal
 * vault starts again on this computer. Once the key is accepted it asks whether another device still works (pair from
 * it instead: nothing is lost), then confirms replacing the vault's history. The key and passphrase are held only while
 * those questions are open, and dropped on any answer, error, Back or unmount. */
export function RecoverScreen({ onUnlocked, onCancel }: { onUnlocked: () => void; onCancel: () => void }) {
  const [key, setKey] = useState("");
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<Step | null>(null);
  const held = useRef<readonly [string, string] | null>(null);
  useEffect(
    () => () => {
      held.current = null;
    },
    [],
  );
  const fail = (x: unknown) => {
    held.current = null;
    setStep(null);
    setErr(isAppError(x) ? (MESSAGES[x.kind] ?? x.message) : "Recovery failed.");
    setBusy(false);
  };
  const finish = (r: Recovered) => {
    held.current = null;
    setBusy(false);
    setStep({ s: "done", r });
  };

  async function submit(e: FormEvent) {
    e.preventDefault();
    // Code points, as the backend counts them (UTF-16 length would let some emoji through).
    if (length(pass) < MIN) return setErr(`Use at least ${MIN} characters.`);
    if (pass !== again) return setErr("The passphrases do not match.");
    setErr(null);
    setBusy(true);
    // The key shown in groups may be typed with spaces; the key itself has none.
    held.current = [key.replace(/\s+/g, ""), pass];
    // Secrets leave the fields as soon as they are sent, whatever the outcome.
    setKey("");
    setPass("");
    setAgain("");
    let devices: DeviceDto[];
    try {
      devices = await commands.recoveryDevices();
    } catch (x) {
      // Without the list the other-devices question can't be asked: stop; nothing was sent.
      return fail(x);
    }
    if (devices.length === 0) {
      setBusy(false);
      return setStep({ s: "confirm", devices });
    }
    try {
      // Checks the key first; with another device listed it stops before changing anything (OtherDevices).
      finish(await commands.recover(...held.current, "", false));
    } catch (x) {
      if (isAppError(x) && x.kind === "OtherDevices") {
        setBusy(false);
        setStep({ s: "ask", devices });
      } else fail(x);
    }
  }
  async function replace() {
    const args = held.current;
    if (!args) return setStep(null);
    setBusy(true);
    try {
      finish(await commands.recover(...args, "", true));
    } catch (x) {
      fail(x);
    }
  }
  const back = () => {
    held.current = null;
    setStep(null);
  };

  if (step)
    return (
      <main className="gate">
        {step.s === "ask" ? (
          <AskOtherDevice
            devices={step.devices}
            onPair={() => {
              held.current = null;
              setStep({ s: "other", devices: step.devices });
            }}
            onNone={() => setStep({ s: "confirm", devices: step.devices })}
          />
        ) : step.s === "other" ? (
          <UseOtherDevice devices={step.devices} onBack={onCancel} />
        ) : step.s === "confirm" ? (
          <ConfirmReplace
            devices={step.devices}
            offline={!navigator.onLine}
            busy={busy}
            err={null}
            onCancel={back}
            onReplace={() => void replace()}
          />
        ) : (
          <RecoverDone r={step.r} onContinue={onUnlocked} />
        )}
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
        <StrengthMeter value={pass} />
        <p aria-hidden="true">{pass ? LABELS[strength(pass)] : " "}</p>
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
