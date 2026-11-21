import { useRef, useState } from "react";
import { commands, type ReplaceDevicesPreviewDto } from "../../../bindings";
import { isAppError } from "../../../app/guards";
import { Icon } from "../../../app/icons";
import { errText, useHosts } from "../../../state/hosts";
import { useOsDrop } from "../../files/useOsDrop";
import { BlockedHint, Flyover, pickFile } from "../../hosts/common";
import { bumpMembers } from "./Members";
import "./members.css";

const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;
const SHOWN = 3;
/** replace_devices' refusal when the file or the vault changed since the preview (other Conflicts show as they are). */
const STALE = /changed since it was shown/;

/** Replace devices from key file… (M3Recovery 4b): a person whose devices were lost sends their new key file; the
 * preview shows the new devices and the removed ones to compare out of band. Only the file of the person whose row was
 * opened is accepted. If the vault changed since the preview, a fresh one replaces it and the admin presses again. */
export function ReplaceDevices({
  vaultId,
  person,
  name,
  onClose,
}: Readonly<{ vaultId: string; person: string; name: string; onClose: () => void }>) {
  const vault = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "the vault");
  const [file, setFile] = useState<{ path: string; p: ReplaceDevicesPreviewDto } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [again, setAgain] = useState(false);
  const [busy, setBusy] = useState(false);
  const zone = useRef<HTMLDivElement>(null);

  async function load(path: string) {
    setErr(null);
    setAgain(false);
    try {
      const p = await commands.previewReplaceDevices(vaultId, path);
      if (p.person !== person) {
        setFile(null);
        return setErr(`This key file is ${p.name}'s, not ${name}'s. Ask ${name} for theirs.`);
      }
      setFile({ path, p });
    } catch (e) {
      setFile(null);
      setErr(errText(e));
    }
  }
  useOsDrop(zone, (paths) => void (paths[0] && load(paths[0])));
  async function choose() {
    const path = await pickFile("Choose a key file (.hopkeel-keys)").catch(() => null);
    if (path) await load(path);
  }
  async function replace() {
    if (!file || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.replaceDevices(vaultId, file.path, file.p.digest);
      bumpMembers();
      onClose();
    } catch (e) {
      // The vault changed since the preview: show the new one; the admin compares again and presses again.
      if (isAppError(e) && e.kind === "Conflict" && STALE.test(e.message)) {
        await load(file.path);
        setAgain(true);
      } else setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }
  const p = file?.p;
  const block = !p ? `Choose ${name}'s key file first` : null;
  return (
    <Flyover
      title="Replace devices"
      subtitle={`${name} · ${vault}`}
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={block} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={busy || !!block} onClick={() => void replace()}>
            Replace {name}'s devices
          </button>
        </>
      }
    >
      <div ref={zone} className="m-drop">
        <span className="dim">Drop a .hopkeel-keys file here</span>
        <button type="button" className="btn btn-sm" onClick={() => void choose()}>
          Choose file…
        </button>
        {file && <span className="mono small dim">{baseName(file.path)} · loaded</span>}
      </div>
      {again && (
        <p role="alert" className="v-note warn m-note">
          <Icon name="alert" />
          <span>
            The vault changed since you looked. This is the new preview: compare it again, then press Replace.
          </span>
        </p>
      )}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {p && (
        <>
          <section className="sec-card" aria-label={p.name}>
            <div className="sec-head">
              <h3>{p.name}</h3>
              <span className="v-chip m-match">
                <Icon name="check" />
                Person matches
              </span>
            </div>
            <ul className="m-acc">
              {p.added.map((d) => (
                <li key={d.fingerprint}>
                  <span className="m-dot" data-level="new" aria-hidden="true" />
                  <span>
                    {d.name} <span className="dim">· new</span>
                    <span className="mono m-fp">{d.fingerprint}</span>
                  </span>
                </li>
              ))}
            </ul>
          </section>
          {p.removed.length > 0 && (
            <section className="sec-card" aria-label="Removed">
              <div className="sec-head">
                <h3>Removed</h3>
              </div>
              <ul className="m-acc">
                {p.removed.map((d) => (
                  <li key={d.fingerprint} className="m-gone">
                    <span className="m-dot" data-level="none" aria-hidden="true" />
                    <span>
                      <s>{d.name}</s>
                      <s className="mono m-fp">{d.fingerprint}</s>
                    </span>
                    <span className="m-rm">
                      <Icon name="cross" />
                      removed
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {p.recovery_changed && (
            <p className="v-note v-note-i m-note">
              <Icon name="info" />
              <span>
                The file names a new recovery key: <span className="mono">{p.recovery}</span>
              </span>
            </p>
          )}
          <p className="v-note v-note-i m-note">
            <Icon name="info" />
            <span>Compare these fingerprints with {name} before you save.</span>
          </p>
          {p.rotate.length > 0 && (
            <div className="v-note warn m-note m-rot">
              <Icon name="alert" />
              <div>
                The removed devices keep what they could read until now. Rotate these {p.rotate.length}{" "}
                {p.rotate.length === 1 ? "credential" : "credentials"}:
                <ul>
                  {p.rotate.slice(0, SHOWN).map((r) => (
                    <li key={r.secret} className="mono">
                      {r.label} · {r.kind}
                    </li>
                  ))}
                </ul>
                {p.rotate.length > SHOWN && <span>and {p.rotate.length - SHOWN} more.</span>}
              </div>
            </div>
          )}
        </>
      )}
    </Flyover>
  );
}
