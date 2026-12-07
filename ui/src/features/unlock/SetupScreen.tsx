import { listen } from "@tauri-apps/api/event";
import { useEffect, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { LINK_EVENT, commands, type DeepLinkDto } from "../../bindings";
import { PairThisDevice } from "../onboarding/PairThisDevice";
import { GateMark } from "./GateMark";
import { UndoReset } from "./UndoReset";
import { LABELS, length, MIN, StrengthMeter, strength } from "./passphrase";
import "./unlock.css";

type PairLink = { url: string; ca: string | null } | null;

/** The start screen: set up Hopkeel here, or pair this device with the Hopkeel on another one. A `hopkeel://pair` link
 * opens Pair this device prefilled behind it (nothing starts until the person presses Start pairing). */
export function SetupScreen({ onDone, onPaired }: { onDone: (recoveryKey: string) => void; onPaired: () => void }) {
  const [pair, setPair] = useState<{ link: PairLink } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    const show = (l: DeepLinkDto | null) => {
      if (l?.type === "Pair") setPair({ link: { url: l.url, ca: l.ca } });
    };
    // Other links wait behind setup (the backend keeps them); only a pair link is taken here.
    const take = () => void commands.pendingDeepLink().then(show, () => {});
    take();
    const un = listen<unknown>(LINK_EVENT, take).catch(() => null);
    return () => void un.then((f) => f?.());
  }, []);
  if (pair)
    return (
      <PairThisDevice
        link={pair.link}
        onPaired={onPaired}
        onExit={(n) => {
          setPair(null);
          setNote(n);
        }}
      />
    );
  return <Setup onDone={onDone} note={note} onPair={() => setPair({ link: null })} />;
}

function Setup({
  onDone,
  note,
  onPair,
}: {
  onDone: (recoveryKey: string) => void;
  note: string | null;
  onPair: () => void;
}) {
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  // The OS hostname needs a Tauri plugin we have no permission for; left empty on purpose.
  const [device, setDevice] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const s = strength(pass);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (length(pass) < MIN) return setErr(`Use at least ${MIN} characters.`);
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
        <UndoReset />
        <GateMark busy={busy} />
        <h1 id="setup-h">Set up Hopkeel</h1>
        <p>
          Choose a passphrase. It protects the keys on this device and cannot be recovered without your recovery key.
        </p>
        <label>
          Passphrase
          <input type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </label>
        <StrengthMeter value={pass} />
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
        {note && (
          <p role="status" className="err">
            {note}
          </p>
        )}
        <p className="pair-link">
          Already use Hopkeel on another device?{" "}
          <button type="button" className="link-btn" onClick={onPair}>
            Pair this device
          </button>
        </p>
      </form>
    </main>
  );
}
