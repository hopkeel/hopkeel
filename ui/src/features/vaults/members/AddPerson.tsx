import { Fragment, useState } from "react";
import { commands, type AccessRuleDto, type KeyBundleDto } from "../../../bindings";
import { Icon } from "../../../app/icons";
import { errText, useHosts } from "../../../state/hosts";
import { BlockedHint, Flyover, pickFile } from "../../hosts/common";
import { bumpMembers } from "./Members";
import { PlanNote, RulesCard, granted, usePreview } from "./rules";
import "./members.css";

const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** Add person… from a key bundle (M3Members C): the file holds public keys only; its name, devices and fingerprints
 * show to compare before anyone is added. Rust reads the file again on Add; the webview only passes its path. */
export function AddPerson({ vaultId, onClose }: Readonly<{ vaultId: string; onClose: () => void }>) {
  const vault = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "the vault");
  const [file, setFile] = useState<{ path: string; b: KeyBundleDto } | null>(null);
  const [rules, setRules] = useState<AccessRuleDto[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const plan = usePreview(vaultId, null, "member", rules);
  const block = !file ? "Choose their key file first" : plan?.why ? "Fix the folder rules first" : null;

  async function choose() {
    setErr(null);
    const path = await pickFile("Choose a key bundle (.hopkeel-keys)").catch(() => null);
    if (!path) return;
    try {
      setFile({ path, b: await commands.readKeyBundle(path) });
    } catch (e) {
      setFile(null);
      setErr(errText(e));
    }
  }
  async function add() {
    if (!file || block || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.addPerson(vaultId, file.path, "member", granted(rules));
      bumpMembers();
      onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  }
  const name = file?.b.name;
  return (
    <Flyover
      title="Add person"
      subtitle={`to ${vault}`}
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={block} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !!block}
            title={block ?? undefined}
            onClick={() => void add()}
          >
            {name ? `Add ${name}` : "Add"}
          </button>
        </>
      }
    >
      <p className="dim">
        Ask them for their key bundle: Hopkeel makes one under Settings › Devices › Share my keys…. It holds public keys
        only.
      </p>
      <section className="sec-card" aria-labelledby="ap-kb">
        <div className="sec-head">
          <h3 id="ap-kb">Key bundle</h3>
          <button type="button" className="btn btn-sm" onClick={() => void choose()}>
            Choose file…
          </button>
        </div>
        {err && (
          <p role="alert" className="err small m-why">
            {err}
          </p>
        )}
        {file && (
          <div className="sec-body">
            <span className="m-file">
              <Icon name="folder" />
              <span className="mono">{baseName(file.path)}</span>
            </span>
            <dl className="m-kv">
              <dt>Name</dt>
              <dd>{file.b.name}</dd>
              {file.b.devices.map((d) => (
                <Fragment key={d.fingerprint}>
                  <dt>Device</dt>
                  <dd>
                    {d.name}
                    <span className="mono m-fp">{d.fingerprint}</span>
                  </dd>
                </Fragment>
              ))}
              <dt>Recovery key</dt>
              <dd className="mono">{file.b.recovery}</dd>
            </dl>
            <span className="dim small">Compare the fingerprint with {file.b.name} before you add them.</span>
          </div>
        )}
      </section>
      <RulesCard title="Access" rules={rules} onChange={setRules} why={plan?.why ?? null} />
      {file && <PlanNote plan={plan} verb="Adding" who={`${file.b.name}'s devices`} />}
    </Flyover>
  );
}
