import { useEffect, useState } from "react";
import { commands } from "../../bindings";
import { Callout } from "../../app/Callout";
import { errText } from "../../state/hosts";
import { saveFile } from "../hosts/common";
import { baseName, clock } from "../onboarding/PairByFile";

/** Not approved (board PairByFile 7, F10): why the approval didn't reach the new device, and the routes still open. */
export function Unreached({
  name,
  onRetry,
  onBackUp,
  onSave,
}: Readonly<{ name: string; onRetry: () => void; onBackUp: () => void; onSave: () => void }>) {
  return (
    <>
      <Callout as="div" tone="warn" icon="alert" role="alert">
        <span className="dv-stack">
          <b>{name} isn't approved yet</b>
          <span>
            Your approval couldn't reach {name}. It isn't on this network, and Personal has no repository. Nothing was
            sent.
          </span>
        </span>
      </Callout>
      <p>Pick another way:</p>
      <ul className="dv-routes" aria-label="Other ways">
        <li>
          <span className="dv-stack">
            <b>Nearby</b>
            <span className="dim small">Put both computers on the same network, then approve again.</span>
          </span>
          <button type="button" className="btn btn-sm" onClick={onRetry}>
            Try again
          </button>
        </li>
        <li>
          <span className="dv-stack">
            <b>Through your repository</b>
            <span className="dim small">
              Personal has no repository yet. Back up to a repository first, then paste {name}'s long code.
            </span>
          </span>
          <button type="button" className="btn btn-sm" onClick={onBackUp}>
            Back up to a repository…
          </button>
        </li>
        <li>
          <span className="dv-stack">
            <b>Pairing file</b>
            <span className="dim small">
              Save a file and carry it to {name}. Works with no network and no repository.
            </span>
          </span>
          <button type="button" className="btn btn-sm btn-primary" onClick={onSave}>
            Save pairing file…
          </button>
        </li>
      </ul>
    </>
  );
}

/** "14:42 today, 30 minutes from now". */
function validUntil(until: number, now: number): string {
  const min = Math.max(0, Math.round((until * 1000 - now) / 60_000));
  return `${clock(until)} today, ${min} ${min === 1 ? "minute" : "minutes"} from now`;
}

/** This device's own name, as Settings › Devices lists it; null until known. */
function useThisDevice(): string | null {
  const [me, setMe] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.listDevices().then(
      (ds) => live && setMe(ds.find((d) => d.this)?.name ?? null),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  return me;
}

/** Save a pairing file (board PairByFile 4): what it holds, where it opens, until when; then the save dialog. */
export function SaveFile({
  name,
  digest,
  until,
  onSaved,
}: Readonly<{ name: string; digest: string; until: number; onSaved: (file: string) => void }>) {
  const me = useThisDevice();
  // When the panel opened: "N minutes from now" is said from then.
  const [opened] = useState(Date.now);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function save() {
    const path = await saveFile("Save pairing file", `${name}-pairing.hopkeel`).catch(() => null);
    if (!path) return;
    setBusy(true);
    try {
      await commands.savePairingFile(digest, path);
      onSaved(baseName(path));
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="dv-save" aria-labelledby="dv-save-h">
      <h3 id="dv-save-h">Save a pairing file for {name}</h3>
      <p>
        {name} isn't on this network, and Personal has no repository. Save a pairing file, carry it to {name}, and open
        it there.
      </p>
      <dl className="dv-facts">
        <dt>Holds</dt>
        <dd>Your approval, signed by {me ?? "this computer"}, and a first copy of Personal.</dd>
        <dt>Opens on</dt>
        <dd>{`${name} only. It's encrypted to the key in ${name}'s request.`}</dd>
        <dt>Valid until</dt>
        <dd>{validUntil(until, opened)}</dd>
      </dl>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <span>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>
          {busy ? "Saving…" : "Save pairing file…"}
        </button>
      </span>
    </section>
  );
}
