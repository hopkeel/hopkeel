import { listen } from "@tauri-apps/api/event";
import { useEffect, useState, type FormEvent } from "react";
import { isAppError } from "../../app/guards";
import { LINK_EVENT, commands, type DeepLinkDto } from "../../bindings";
import { PairThisDevice } from "../onboarding/PairThisDevice";
import { RestoreFromRepo } from "../onboarding/RestoreFromRepo";
import { Choice } from "../onboarding/RouteIcons";
import "../onboarding/firstrun.css";
import { GateMark } from "./GateMark";
import { UndoReset } from "./UndoReset";
import { LABELS, length, MIN, StrengthMeter, strength } from "./passphrase";
import "./unlock.css";

type PairLink = { url: string; ca: string | null } | null;
type Screen = "start" | "new" | "restore";

/** The start screen (boards FirstRunStart, RestoreFromRepo 1): new to Hopkeel, pair with the Hopkeel on another
 * device, or restore from the repository. A `hopkeel://pair` link opens Pair this device prefilled behind it (nothing
 * starts until the person presses Start pairing). */
export function SetupScreen({ onDone, onPaired }: { onDone: (recoveryKey: string) => void; onPaired: () => void }) {
  const [pair, setPair] = useState<{ link: PairLink } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [screen, setScreen] = useState<Screen>("start");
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
  if (screen === "new") return <Setup onDone={onDone} onBack={() => setScreen("start")} />;
  if (screen === "restore")
    return (
      <RestoreFromRepo onRestored={onPaired} onPair={() => setPair({ link: null })} onBack={() => setScreen("start")} />
    );
  return (
    <Start
      note={note}
      onNew={() => setScreen("new")}
      onPair={() => setPair({ link: null })}
      onRestore={() => setScreen("restore")}
    />
  );
}

function Start({
  note,
  onNew,
  onPair,
  onRestore,
}: Readonly<{ note: string | null; onNew: () => void; onPair: () => void; onRestore: () => void }>) {
  return (
    <main className="gate">
      <section className="card fr-start" aria-labelledby="fr-h">
        <UndoReset />
        <GateMark busy={false} />
        <div className="fr-head">
          <h1 id="fr-h">Welcome to Hopkeel</h1>
          <p>Is this the first computer you're setting up, or do you already use Hopkeel on another one?</p>
        </div>
        <div className="fr-choices">
          <Choice icon="plus" title="I'm new to Hopkeel" onClick={onNew}>
            Make a new vault on this computer. You'll choose a passphrase and get a recovery key to keep safe.
          </Choice>
          <Choice icon="devices" title="I already use Hopkeel" onClick={onPair}>
            Add this computer to your vault. You approve it on your other device, and your hosts, keys and team vaults
            come across.
          </Choice>
          <Choice icon="restore" title="Restore from my repository" onClick={onRestore}>
            None of your other devices can approve this one. Bring your personal vault back from its repository with
            your recovery key.
          </Choice>
        </div>
        {note && (
          <p role="status" className="err">
            {note}
          </p>
        )}
        <p className="fr-small">
          Joining a team for the first time? Start with <b>I'm new to Hopkeel</b>, then use the invite code your admin
          sent you.
        </p>
      </section>
    </main>
  );
}

function Setup({ onDone, onBack }: Readonly<{ onDone: (recoveryKey: string) => void; onBack: () => void }>) {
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
        <div className="row">
          <button className="btn btn-primary" type="submit" disabled={busy}>
            Create vault
          </button>
          <button className="btn" type="button" disabled={busy} onClick={onBack}>
            Back
          </button>
        </div>
      </form>
    </main>
  );
}
