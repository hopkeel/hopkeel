import { useEffect, useState } from "react";
import { commands, type KeyBundleDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { errText } from "../../state/hosts";
import { Flyover, SecCard, saveFile } from "../hosts/common";
import "../vaults/members/members.css";

/** The key file's name: the person's name, safe as a file name. */
const fileName = (name: string) => `${name.trim().replace(/[^\w.-]+/g, "-") || "my"}.hopkeel-keys`;

/** Settings › Devices › Share my keys… (M3Invite 1, M3-R18): saves this person's public keys as a `.hopkeel-keys`
 * file for an admin's Add person. Nothing secret is in it. */
export function ShareKeys({ onClose }: Readonly<{ onClose: () => void }>) {
  const [mine, setMine] = useState<KeyBundleDto | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    commands.myKeys().then(
      (b) => live && setMine(b),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, []);
  const shown = name ?? mine?.name ?? "";
  async function save() {
    if (busy || !shown.trim()) return;
    setErr(null);
    const path = await saveFile("Save your key file", fileName(shown)).catch(() => null);
    if (!path) return;
    setBusy(true);
    try {
      await commands.exportMyKeys(path, shown.trim());
      onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  }
  return (
    <Flyover
      title="Share my keys"
      subtitle="public keys only"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !mine || !shown.trim()}
            onClick={() => void save()}
          >
            Save key file…
          </button>
        </>
      }
    >
      {err && (
        <p role="alert" className="banner v-fail">
          {err}
        </p>
      )}
      <p className="dim">
        This file holds your public keys only. Send it to an admin who will add you to a team vault.
      </p>
      <SecCard title="Who it is for">
        <label>
          Your name
          <input value={shown} onChange={(e) => setName(e.target.value)} />
        </label>
        <span className="dim small">The admin sees this name when they add you.</span>
      </SecCard>
      <section className="sec-card" aria-labelledby="share-devs">
        <div className="sec-head">
          <h3 id="share-devs">Devices in the file</h3>
        </div>
        <ul className="m-acc sk-devs">
          {mine?.devices.map((d, i) => (
            <li key={d.fingerprint}>
              <span className="m-dot" aria-hidden="true" />
              <span>
                {d.name}
                {i === 0 && <span className="dim"> · this device</span>}
                <span className="mono m-fp">{d.fingerprint}</span>
              </span>
            </li>
          ))}
        </ul>
      </section>
      <p className="v-note m-note">
        <Icon name="info" />
        <span>Read the fingerprints to the admin when you send the file, so they can check it is yours.</span>
      </p>
    </Flyover>
  );
}
