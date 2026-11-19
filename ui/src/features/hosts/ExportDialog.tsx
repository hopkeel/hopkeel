import { useState } from "react";
import { commands, type ExportReportDto } from "../../bindings";
import { tracked } from "../../state/busy";
import { errText } from "../../state/hosts";
import { Modal, saveFile } from "./common";

function Pairs({ title, rows }: { title: string; rows: readonly (readonly [string, string])[] }) {
  if (rows.length === 0) return null;
  return (
    <>
      <h4>{title}</h4>
      <ul>
        {rows.map(([s, why], i) => (
          <li key={i}>
            <span className="mono">{s}</span> — {why}
          </li>
        ))}
      </ul>
    </>
  );
}

/** Write the chosen hosts to an ssh_config file picked in the native save dialog. */
export function ExportDialog({ ids, onClose }: { ids: readonly string[]; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<ExportReportDto | null>(null);
  const [err, setErr] = useState<string | null>(null);

  async function run() {
    setBusy(true);
    setErr(null);
    try {
      const path = await saveFile("Export to ssh_config", "config");
      if (path) setReport(await tracked(() => commands.exportSshConfig([...ids], path)));
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  }

  return (
    <Modal title="Export to ssh_config" onClose={onClose}>
      {report ? (
        <div className="report" role="status">
          <p>
            Wrote {report.written} {report.written === 1 ? "host" : "hosts"}.
          </p>
          <Pairs title="Skipped" rows={report.skipped} />
          <Pairs title="Warnings" rows={report.warnings} />
        </div>
      ) : (
        <p>
          Writes {ids.length} {ids.length === 1 ? "host" : "hosts"}, and any jump hosts they need, as an OpenSSH config.
          Private keys and passwords are never written.
        </p>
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
        {!report && (
          <button className="btn btn-primary" disabled={busy} onClick={run}>
            {busy ? "Exporting…" : "Choose file…"}
          </button>
        )}
      </div>
    </Modal>
  );
}
