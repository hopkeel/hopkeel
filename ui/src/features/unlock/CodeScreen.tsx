import { useEffect, useRef, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { CODE_LEN, CodeBoxes } from "./CodeBoxes";
import { GateMark } from "./GateMark";
import "./unlock.css";

/**
 * Two-step unlock: the passphrase was accepted and the backend waits for the one-time code (`NeedsCode`). The sixth
 * digit submits. `onStartOver` returns to the passphrase screen with an optional notice (too many wrong codes, the key
 * store is gone, or the user chose a different passphrase).
 */
export function CodeScreen({
  onUnlocked,
  onStartOver,
  onRecover,
}: {
  readonly onUnlocked: () => void;
  readonly onStartOver: (notice: string | null) => void;
  readonly onRecover: () => void;
}) {
  const [code, setCode] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Lockout seconds left, counted down once a second.
  const [left, setLeft] = useState(0);
  const locked = left > 0;
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (left <= 0) return;
    const t = setTimeout(() => {
      setLeft(left - 1);
      if (left === 1) setErr(null); // "Too many wrong codes." goes with the countdown
    }, 1000);
    return () => clearTimeout(t);
  }, [left]);
  // The input was disabled during the lockout: give focus back when it ends.
  useEffect(() => {
    if (left === 0) input.current?.focus();
  }, [left]);

  async function submit(value: string) {
    if (busy || locked || value.length !== CODE_LEN) return;
    setBusy(true);
    setErr(null);
    try {
      const r = await commands.submitUnlockCode(value);
      switch (r.type) {
        case "Unlocked":
          return onUnlocked();
        case "StartOver":
          return onStartOver("Too many wrong codes. Enter your passphrase again.");
        case "Wrong":
          setErr("That code is not correct. Try again.");
          break;
        case "LockedOut":
          setErr("Too many wrong codes.");
          setLeft(r.data);
          break;
        default: {
          const never: never = r;
          return never;
        }
      }
    } catch (x) {
      if (isAppError(x) && x.kind === "Locked") return onStartOver("Enter your passphrase again.");
      setErr(isAppError(x) ? x.message : "Could not check the code.");
    }
    setCode("");
    setBusy(false);
    // Focus returns after the re-render that re-enables the input.
    setTimeout(() => input.current?.focus(), 0);
  }

  // Drops the key store waiting for a code, so the passphrase screen starts clean.
  async function otherPassphrase() {
    setBusy(true);
    try {
      await commands.lock();
      return onStartOver(null);
    } catch (x) {
      setErr(isAppError(x) ? x.message : "Could not lock.");
    }
    setBusy(false);
  }

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    void submit(code);
  };

  return (
    <main className="gate">
      <form className="card code-card" onSubmit={onSubmit} aria-labelledby="code-h">
        <GateMark busy={busy} />
        <h1 id="code-h">Enter your one-time code</h1>
        <p>Passphrase accepted. Open your authenticator app and enter the 6-digit code for Hopkeel.</p>
        <CodeBoxes
          inputRef={input}
          label="One-time code"
          autoFocus
          value={code}
          disabled={busy || locked}
          invalid={err !== null && !locked}
          describedBy={err ? "code-err" : undefined}
          onChange={(c) => {
            setCode(c);
            if (c.length === CODE_LEN) void submit(c);
          }}
        />
        {err && (
          <p id="code-err" role="alert" className="err">
            {err}
          </p>
        )}
        {locked && <p className="code-wait">{`Try again in ${left} s.`}</p>}
        <button className="btn btn-primary" type="submit" disabled={busy || locked || code.length !== CODE_LEN}>
          Unlock
        </button>
        <p className="code-lost">
          Lost your phone?{" "}
          <button type="button" className="link" onClick={onRecover}>
            Use your recovery key
          </button>
        </p>
        <p className="code-lost">
          <button type="button" className="link" disabled={busy} onClick={() => void otherPassphrase()}>
            Use a different passphrase
          </button>
        </p>
      </form>
    </main>
  );
}
