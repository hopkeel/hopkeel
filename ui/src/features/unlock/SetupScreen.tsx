import { useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { commands } from "../../bindings";
import { GateMark } from "./GateMark";
import "./unlock.css";

const MIN = 12;
/** Length plus character classes; 0..4. */
function strength(p: string) {
  const classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/].filter((r) => r.test(p)).length;
  const n = [...p].length;
  return Math.min(4, (n >= MIN ? 1 : 0) + (n >= 16 ? 1 : 0) + (classes >= 3 ? 1 : 0) + (n >= 20 ? 1 : 0));
}
const LABELS = ["Too short", "Weak", "Fair", "Good", "Strong"];
const COLORS = ["var(--danger)", "var(--danger)", "var(--warning)", "var(--accent)", "var(--accent)"];

export function SetupScreen({ onDone }: { onDone: (recoveryKey: string) => void }) {
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  // The OS hostname needs a Tauri plugin we have no permission for; left empty on purpose.
  const [device, setDevice] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const s = strength(pass);

  async function submit(e: FormEvent) {
    e.preventDefault();
    // Code points, as the backend counts them (UTF-16 length would let some emoji through).
    if ([...pass].length < MIN) return setErr(`Use at least ${MIN} characters.`);
    if (pass !== again) return setErr("The passphrases do not match.");
    setErr(null);
    setBusy(true);
    try {
      onDone(await commands.setup(pass, device.trim() || "This device"));
    } catch (x) {
      setErr(isAppError(x) ? x.message : "Setup failed.");
      setBusy(false);
    }
  }

  return (
    <main className="gate">
      <form className="card" onSubmit={submit} aria-labelledby="setup-h">
        <GateMark busy={busy} />
        <h1 id="setup-h">Set up Hopline</h1>
        <p>
          Choose a passphrase. It protects the keys on this device and cannot be recovered without your recovery key.
        </p>
        <label>
          Passphrase
          <input type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </label>
        <div
          role="meter"
          aria-label="Passphrase strength"
          aria-valuemin={0}
          aria-valuemax={4}
          aria-valuenow={s}
          aria-valuetext={pass ? LABELS[s] : "Empty"}
          className="meter"
        >
          <i style={{ transform: `scaleX(${pass ? Math.max(s, 0.1) / 4 : 0})`, background: COLORS[s] }} />
        </div>
        <p aria-hidden="true">{pass ? LABELS[s] : " "}</p>
        <label>
          Confirm passphrase
          <input type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </label>
        <label>
          Device name
          <input
            type="text"
            placeholder="e.g. Work laptop"
            value={device}
            onChange={(e) => setDevice(e.target.value)}
          />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <button className="btn btn-primary" type="submit" disabled={busy}>
          Create vault
        </button>
      </form>
    </main>
  );
}
