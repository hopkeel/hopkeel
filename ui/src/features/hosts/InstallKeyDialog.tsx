import { useState } from "react";
import { commands, type KeySummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { visible } from "../snippets/runs";
import { Modal } from "./common";
import { StepTable, useKeySteps } from "./keySteps";

/** Keys › Install on hosts…: appends the key's public line to `~/.ssh/authorized_keys` on the chosen hosts. */
export function InstallKeyDialog({ k, onClose }: { k: KeySummary; onClose: () => void }) {
  const hosts = useHosts((s) => s.hosts);
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  const { rows, err, running, closable, start, cancel } = useKeySteps();
  const toggle = (id: string) =>
    setChosen((c) => {
      const n = new Set(c);
      if (!n.delete(id)) n.add(id);
      return n;
    });

  return (
    <Modal title={`Install ${k.label} on hosts`} onClose={() => closable && onClose()}>
      {rows === null ? (
        <>
          <p className="dim">Adds the public key to ~/.ssh/authorized_keys on each host you choose.</p>
          <fieldset className="col key-hosts">
            <legend className="dim small">Hosts</legend>
            {hosts.map((h) => (
              <label key={h.id} className="row">
                <input type="checkbox" checked={chosen.has(h.id)} onChange={() => toggle(h.id)} />
                {visible(h.label)} <span className="dim">{visible(h.hostname)}</span>
              </label>
            ))}
            {hosts.length === 0 && <span className="dim">No hosts yet.</span>}
          </fieldset>
        </>
      ) : (
        <StepTable rows={rows} />
      )}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        {running && (
          <button className="btn" onClick={cancel}>
            Cancel
          </button>
        )}
        {closable && (
          <button className="btn" onClick={onClose}>
            {rows === null ? "Cancel" : "Close"}
          </button>
        )}
        {rows === null && (
          <button
            className="btn btn-primary"
            disabled={chosen.size === 0}
            onClick={() => void start((ch) => commands.installKey(k.id, [...chosen], ch))}
          >
            Install
          </button>
        )}
      </div>
    </Modal>
  );
}
