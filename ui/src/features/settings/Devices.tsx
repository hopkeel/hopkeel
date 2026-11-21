import { useEffect, useState } from "react";
import { commands, type KeyBundleDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import "../vaults/members/members.css";

/** Settings › Devices: this person's devices and their key fingerprints, and Share my keys… (M3Invite 1). Adding and
 * removing devices come with pairing. */
export function Devices() {
  const [mine, setMine] = useState<KeyBundleDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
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
  return (
    <section aria-label="Devices settings" className="set-page">
      <div className="set-head">
        <h2>Devices</h2>
        <button type="button" className="btn btn-sm" onClick={() => requestEditor({ kind: "share" })}>
          Share my keys…
        </button>
      </div>
      <p className="set-note">
        Each device has its own keys; private keys never leave it. Share my keys… saves the public ones for an admin who
        adds you to a team vault.
      </p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {mine && (
        <table className="m-t" aria-label="Devices">
          <thead>
            <tr>
              <th>Device</th>
              <th>Key fingerprint</th>
            </tr>
          </thead>
          <tbody>
            {mine.devices.map((d, i) => (
              <tr key={d.fingerprint}>
                <td>
                  {d.name}
                  {i === 0 && <span className="v-tag set-this">This device</span>}
                </td>
                <td className="mono">{d.fingerprint}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
