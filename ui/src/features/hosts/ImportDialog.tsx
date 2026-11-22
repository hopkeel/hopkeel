import { useState } from "react";
import { commands, type ImportReportDto } from "../../bindings";
import { tracked } from "../../state/busy";
import { errText, personalVaultId, useCreateTarget, useHosts } from "../../state/hosts";
import { useFirstSecret } from "../vaults/FirstSecret";
import { Modal, SavedIn, pickFile } from "./common";

export function ReportView({ r }: { r: ImportReportDto }) {
  const counts = [
    ["hosts", r.hosts_added],
    ["identities", r.identities_added],
    ["keys", r.keys_added],
    ["tunnels", r.tunnels_added],
  ] as const;
  return (
    <div className="report" role="status">
      <p>Added {counts.map(([n, c]) => `${c} ${n}`).join(", ")}.</p>
      {r.skipped.length > 0 && (
        <>
          <h4>Skipped</h4>
          <ul>
            {r.skipped.map(([s, why], i) => (
              <li key={i}>
                <span className="mono">{s}</span> — {why}
              </li>
            ))}
          </ul>
        </>
      )}
      {r.notes.length > 0 && (
        <>
          <h4>Notes</h4>
          <ul>
            {r.notes.map(([s, n], i) => (
              <li key={i}>
                <span className="mono">{s}</span> — {n}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** Import an ssh_config: the default `~/.ssh/config` or a chosen file. */
export function ImportDialog({ onClose }: { onClose: () => void }) {
  const [path, setPath] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<ImportReportDto | null>(null);
  const [err, setErr] = useState<string | null>(null);

  // Taken when the dialog opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const { id: createIn, block } = useCreateTarget();

  const first = useFirstSecret();

  async function run() {
    const vaultId = createIn;
    if (!vaultId) return setErr("Choose a vault");
    setErr(null);
    try {
      // Keys it finds go into the vault: asked once per import (owner R2 F5).
      const answer = await first.ask({ vaultId, name: "the keys and passwords from this SSH config" });
      if (answer === "cancel") return;
      setBusy(true);
      const into = answer === "personal" ? personalVaultId() : vaultId;
      setReport(await tracked(() => commands.importSshConfig(into, path)));
      first.confirmed(vaultId);
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
    await useHosts.getState().refresh();
  }

  return (
    <Modal title="Import SSH config" onClose={onClose}>
      {first.dialog}
      {report ? (
        <ReportView r={report} />
      ) : (
        <>
          <p>Hosts, identities and keys from an SSH config file are added to your vault in one step.</p>
          <div className="row">
            <span className="mono">{path ?? "~/.ssh/config"}</span>
            <button
              className="btn btn-sm"
              onClick={async () => {
                const p = await pickFile("Choose an ssh config file").catch(() => null);
                if (p) setPath(p);
              }}
            >
              Choose another file…
            </button>
          </div>
        </>
      )}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        <button className="btn" onClick={onClose}>
          {report ? "Close" : "Cancel"}
        </button>
        {!report && <SavedIn id={createIn} />}
        {!report && (
          <button className="btn btn-primary" disabled={busy || !!block} title={block ?? undefined} onClick={run}>
            {busy ? "Importing…" : "Import"}
          </button>
        )}
      </div>
    </Modal>
  );
}
