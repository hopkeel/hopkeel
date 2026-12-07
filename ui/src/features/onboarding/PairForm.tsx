import { useState, type FormEvent } from "react";
import type { AddVaultForm } from "../../bindings";
import { SignIn, effectiveChoice, isHttps, signInGap, toAuth, type SignInValue } from "../vaults/SignIn";
import { length, MIN } from "../unlock/passphrase";

/** What starting a pairing needs: this device's passphrase and name, and where the personal vault's remote is. */
export type PairStart = {
  passphrase: string;
  deviceName: string;
  form: AddVaultForm;
  /** "Also look on this network": this pairing only (M3-R21); nothing is saved from it. */
  nearby: boolean;
};

/** `SHA256:<base64, no padding>` of the PEM's first certificate (the pair link's `ca`); null when it isn't one. */
export async function caFingerprint(pem: string): Promise<string | null> {
  const b64 = pem.match(/-----BEGIN CERTIFICATE-----([\s\S]+?)-----END CERTIFICATE-----/)?.[1]?.replace(/\s+/g, "");
  if (!b64) return null;
  try {
    const der = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const sum = new Uint8Array(await crypto.subtle.digest("SHA-256", der));
    return `SHA256:${btoa(String.fromCharCode(...sum)).replace(/=+$/, "")}`;
  } catch {
    return null;
  }
}

/** Pair this device's first step (M3Pairing, new device): the personal vault's remote and how to sign in to it (an ssh
 * host key is confirmed in the same prompt as Add team vault's first sync), then this device's passphrase and name. A
 * pair link fills the remote; nothing starts until the person presses Start pairing. */
export function PairForm({
  link,
  busy,
  err,
  onStart,
  onBack,
}: Readonly<{
  link: { url: string; ca: string | null } | null;
  busy: boolean;
  err: string | null;
  onStart: (s: PairStart) => void;
  onBack: () => void;
}>) {
  const [url, setUrl] = useState(link?.url ?? "");
  const [signin, setSignin] = useState<SignInValue>({ choice: "agent", identity: "", token: "" });
  const [pem, setPem] = useState<{ text: string; fp: string | null } | null>(null);
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [device, setDevice] = useState("");
  const [nearby, setNearby] = useState(false);
  const [gapErr, setGapErr] = useState<string | null>(null);
  const caWanted = link?.ca ?? null;
  const gap =
    (!url.trim() ? "Enter your personal vault's repository address" : null) ??
    signInGap(url, signin) ??
    (caWanted && !pem ? "Choose the server's certificate the link names" : null) ??
    (caWanted && pem?.fp !== caWanted ? "That certificate isn't the one the link names" : null) ??
    (!device.trim() ? "Name this device" : null);

  function submit(e: FormEvent) {
    e.preventDefault();
    if (gap) return setGapErr(gap);
    if (length(pass) < MIN) return setGapErr(`Use at least ${MIN} characters for the passphrase.`);
    if (pass !== again) return setGapErr("The passphrases do not match.");
    setGapErr(null);
    const { auth, token } = toAuth(url, signin);
    onStart({
      passphrase: pass,
      deviceName: device.trim(),
      form: { url: url.trim(), auth, ca_pem: isHttps(url) ? (pem?.text ?? null) : null, token },
      nearby,
    });
  }
  const shown = gapErr ?? err;
  return (
    <form className="card pair-card" onSubmit={submit} aria-labelledby="pair-h">
      <h1 id="pair-h">Pair this device</h1>
      <p>
        Add this computer to the Hopkeel you use on another device. It joins through your personal vault's repository;
        that device approves it.
      </p>
      <label>
        Personal vault repository address
        <input
          type="text"
          className="mono"
          spellCheck={false}
          value={url}
          autoFocus={!link}
          onChange={(e) => setUrl(e.target.value)}
        />
      </label>
      <SignIn
        url={url}
        noIdentity
        value={{ ...signin, choice: effectiveChoice(url, signin.choice) }}
        onChange={setSignin}
      />
      {isHttps(url) && (
        <label>
          Server certificate {caWanted ? "(the link names one)" : "(optional, for a private authority)"}
          <input
            type="file"
            accept=".pem,.crt,.cer"
            onChange={(e) => {
              const f = e.target.files?.[0];
              if (!f) return setPem(null);
              void f.text().then(async (text) => setPem({ text, fp: await caFingerprint(text) }));
            }}
          />
          {pem && <span className="mono small dim">{pem.fp ?? "Not a PEM certificate"}</span>}
        </label>
      )}
      <label>
        Passphrase for this device
        <input
          type="password"
          autoComplete="new-password"
          autoFocus={!!link}
          value={pass}
          onChange={(e) => setPass(e.target.value)}
        />
      </label>
      <label>
        Confirm passphrase
        <input type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
      </label>
      <label>
        Device name
        <input type="text" placeholder="e.g. Studio PC" value={device} onChange={(e) => setDevice(e.target.value)} />
      </label>
      <label className="check">
        <input type="checkbox" checked={nearby} onChange={(e) => setNearby(e.target.checked)} />
        Also look on this network
      </label>
      {shown && (
        <p role="alert" className="err">
          {shown}
        </p>
      )}
      <div className="row">
        <button className="btn btn-primary" type="submit" disabled={busy}>
          {busy ? "Reaching your repository…" : "Start pairing"}
        </button>
        <button className="btn" type="button" disabled={busy} onClick={onBack}>
          Back
        </button>
      </div>
    </form>
  );
}
