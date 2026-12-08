import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { VAULT_EVENT, commands, type AddVaultForm, type RecentDeviceDto, type RestoredDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { SignIn, effectiveChoice, isHttps, signInGap, toAuth, type SignInValue } from "../vaults/SignIn";
import { length, MIN } from "../unlock/passphrase";
import { RecentDevices, Restored, Restoring } from "./RestoreSteps";
import "./firstrun.css";
import "../unlock/unlock.css";

type Step =
  | { at: "repo" }
  | { at: "key" }
  | { at: "running"; steps: readonly string[] }
  | { at: "recent"; devices: readonly RecentDeviceDto[] }
  | { at: "done"; r: RestoredDto };

const WORDS: Record<string, string> = {
  WrongRecoveryKey: "That recovery key doesn't open this vault. Check it and try again.",
};

/** Board RestoreFromRepo: the personal vault comes back from its repository with the recovery key. A device that
 * synced recently is offered first (pair from it, nothing lost); the history is replaced only once the person
 * confirms none of them works (owner ruling D). */
export function RestoreFromRepo({
  onRestored,
  onPair,
  onBack,
}: Readonly<{ onRestored: () => void; onPair: () => void; onBack: () => void }>) {
  const [step, setStep] = useState<Step>({ at: "repo" });
  const [url, setUrl] = useState("");
  const [signin, setSignin] = useState<SignInValue>({ choice: "agent", identity: "", token: "" });
  const [key, setKey] = useState("");
  const [device, setDevice] = useState("");
  const [pass, setPass] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const form = useRef<AddVaultForm | null>(null);

  // Progress of the restore in flight: each named step for this repository, in order.
  useEffect(() => {
    const un = listen<unknown>(VAULT_EVENT, ({ payload }) => {
      const p = payload as { url?: unknown; label?: unknown } | null; // narrowed field by field below
      if (typeof p?.label !== "string" || p.url !== form.current?.url) return;
      const label = p.label;
      setStep((s) => (s.at === "running" && !s.steps.includes(label) ? { ...s, steps: [...s.steps, label] } : s));
    }).catch(() => null);
    return () => void un.then((f) => f?.());
  }, []);

  function next(e: FormEvent) {
    e.preventDefault();
    const gap = (url.trim() ? null : "Enter the repository address") ?? signInGap(url, signin);
    if (gap) return setErr(gap);
    const { auth, token } = toAuth(url, signin);
    form.current = { url: url.trim(), auth, ca_pem: null, token };
    setErr(null);
    setStep({ at: "key" });
  }

  async function run(replace: boolean) {
    if (!form.current) return;
    const back = step;
    setErr(null);
    setStep({ at: "running", steps: [] });
    try {
      const out = await commands.restoreFromRepository(pass, device.trim(), key, form.current, replace);
      setStep(out.type === "OtherDevices" ? { at: "recent", devices: out.data } : { at: "done", r: out.data });
    } catch (x) {
      setErr(isAppError(x) ? (WORDS[x.kind] ?? x.message) : "The restore failed.");
      setStep(back.at === "recent" ? back : { at: "key" });
    }
  }

  function restore(e: FormEvent) {
    e.preventDefault();
    if (!key.trim()) return setErr("Enter your recovery key.");
    if (!device.trim()) return setErr("Name this device.");
    if (length(pass) < MIN) return setErr(`Use at least ${MIN} characters for the passphrase.`);
    void run(false);
  }

  const shown = err && (
    <p role="alert" className="err">
      {err}
    </p>
  );
  let body;
  if (step.at === "running") body = <Restoring at={url.trim()} steps={step.steps} />;
  else if (step.at === "done") body = <Restored r={step.r} onContinue={onRestored} />;
  else if (step.at === "recent")
    body = (
      <>
        <RecentDevices devices={step.devices} busy={false} onPair={onPair} onReplace={() => void run(true)} />
        {shown}
      </>
    );
  else if (step.at === "repo")
    body = (
      <form className="card fr-start" onSubmit={next} aria-labelledby="rr-repo-h">
        <div className="fr-head">
          <h1 id="rr-repo-h">Restore from your repository</h1>
          <p className="dim">Hopkeel brings back your personal vault from the repository it backs up to.</p>
        </div>
        <label>
          Repository address
          <input
            type="text"
            className="mono"
            spellCheck={false}
            autoFocus
            value={url}
            onChange={(e) => setUrl(e.target.value)}
          />
        </label>
        <SignIn
          url={url}
          noIdentity
          value={{ ...signin, choice: effectiveChoice(url, signin.choice) }}
          onChange={setSignin}
        />
        {isHttps(url) && <p className="dim small">A private certificate authority isn't supported here yet.</p>}
        {shown}
        <div className="row rec-end">
          <button className="btn" type="button" onClick={onBack}>
            Back
          </button>
          <button className="btn btn-primary" type="submit">
            Next
          </button>
        </div>
      </form>
    );
  else
    body = (
      <form className="card fr-start" onSubmit={restore} aria-labelledby="rr-key-h">
        <h1 id="rr-key-h">Open it with your recovery key</h1>
        <label>
          Recovery key
          <span className="rr-key">
            <input
              type="password"
              className="mono"
              aria-label="Recovery key"
              aria-describedby="rr-key-hint"
              autoComplete="off"
              autoFocus
              value={key}
              onChange={(e) => setKey(e.target.value)}
            />
            <button
              className="btn"
              type="button"
              onClick={() => void navigator.clipboard?.readText?.().then(setKey, () => {})}
            >
              Paste
            </button>
          </span>
          <span id="rr-key-hint" className="dim small">
            The key you saved when you set up Hopkeel. It stays on this computer.
          </span>
        </label>
        <label>
          Name this device
          <input type="text" placeholder="e.g. home-pc" value={device} onChange={(e) => setDevice(e.target.value)} />
        </label>
        <label>
          Passphrase for this computer
          <input type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </label>
        <p className="dim">
          Hopkeel makes a new key for {device.trim() || "this computer"}. Your old devices are cut off from this vault.
          Pair them again if you find them.
        </p>
        {shown}
        <div className="row rec-end">
          <button className="btn" type="button" onClick={() => setStep({ at: "repo" })}>
            Back
          </button>
          <button className="btn btn-primary" type="submit">
            Restore
          </button>
        </div>
      </form>
    );
  return <main className="gate">{body}</main>;
}
