import { useState } from "react";
import { commands, type KeySummary, type KeyType } from "../../bindings";
import { notify } from "../notify/store";
import { useHosts } from "../../state/hosts";
import { Confirm, Modal, isKeyType } from "./common";
import { StepTable, useKeySteps } from "./keySteps";
import { recheckEditorKey } from "./IdentityEditor";

const hostCount = (n: number) => `${n} host${n === 1 ? "" : "s"}`;

/** Keys › Rotate…: a new key, installed and proven on every host using this one before any identity switches;
 * then the old key's line is removed from those hosts. */
export function RotateKeyDialog({ k, onClose }: { k: KeySummary; onClose: () => void }) {
  const [label, setLabel] = useState(() => `${k.label}-${new Date().getFullYear()}`);
  const [type, setType] = useState<KeyType>("ed25519");
  const [passphrase, setPassphrase] = useState("");
  const [confirm, setConfirm] = useState(false);
  // Keys and identities change when the rotation switches; reload them once every host has ended, and an identity
  // editor left open over the switch with them (A-I3).
  const { rows, err, running, closable, start, cancel } = useKeySteps(() => {
    void useHosts.getState().refresh();
    void recheckEditorKey();
    notify.post({
      kind: "notice",
      title: `Rotate ${k.label} finished`,
      source: "Keychain",
      glyph: "key",
      link: { tab: "tool:keychain" },
      place: "Keychain › Rotate result",
      actions: [],
    });
  });

  return (
    <Modal title={`Rotate ${k.label}`} onClose={() => closable && onClose()}>
      {rows === null ? (
        <form
          className="editor"
          onSubmit={(e) => {
            e.preventDefault();
            setConfirm(true);
          }}
        >
          <p className="dim">
            Hopkeel makes a new key and installs it on the {hostCount(k.hosts)} that use {k.label}. Identities switch
            only after every host accepts the new key; then the old key is removed from them.
          </p>
          <label>
            New key name
            <input required value={label} onChange={(e) => setLabel(e.target.value)} />
          </label>
          <label>
            Key type
            <select value={type} onChange={(e) => isKeyType(e.target.value) && setType(e.target.value)}>
              <option value="ed25519">Ed25519 (recommended)</option>
              <option value="rsa4096">RSA 4096</option>
              <option value="ecdsa256">ECDSA P-256</option>
            </select>
          </label>
          <label>
            Passphrase (optional)
            <input
              type="password"
              autoComplete="new-password"
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
            />
          </label>
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
          <div className="dlg-actions">
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={!label.trim()}>
              Rotate…
            </button>
          </div>
        </form>
      ) : (
        <>
          <StepTable rows={rows} rotation />
          <div className="dlg-actions">
            {running && (
              <button className="btn" onClick={cancel}>
                Cancel
              </button>
            )}
            {closable && (
              <button className="btn" onClick={onClose}>
                Close
              </button>
            )}
          </div>
        </>
      )}
      {confirm && (
        <Confirm
          title={`Rotate ${k.label}?`}
          body={`A new key replaces ${k.label} on ${hostCount(k.hosts)}. The old key keeps working until every host has accepted the new one, then it is removed from them.`}
          action="Rotate key"
          onClose={() => setConfirm(false)}
          onConfirm={async () => {
            const p = passphrase || null;
            // Cleared only once the run is accepted: a refused start returns to the form with it intact, so a
            // retry never makes an unencrypted key by accident (ui-b I1).
            void start((ch) =>
              commands.rotateKey(k.id, { label: label.trim(), key_type: type, passphrase: p }, null, ch),
            ).then((ok) => ok && setPassphrase(""));
            return null;
          }}
        />
      )}
    </Modal>
  );
}
