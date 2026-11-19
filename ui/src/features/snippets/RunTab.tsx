import { useState } from "react";
import { copyText } from "../../app/clipboard";
import {
  allText,
  cancelRun,
  isEnded,
  isFailed,
  rerunFailed,
  statusText,
  useRuns,
  visible,
  type HostRun,
  type Run,
} from "./runs";
import "./run.css";

/** The Run tool tab: each multi-host run, newest first, with every host's status, exit code and output. */
export function RunTab() {
  const runs = useRuns((s) => s.runs);
  return (
    <main className="run-tab">
      <h1>Run</h1>
      {runs.length === 0 ? (
        <p className="dim">Nothing has run yet. Select hosts in the Hosts tab, then choose Run snippet….</p>
      ) : (
        runs.map((r) => <RunCard key={r.key} r={r} />)
      )}
    </main>
  );
}

function RunCard({ r }: { r: Run }) {
  const [copied, setCopied] = useState<"yes" | "no" | null>(null);
  const live = r.hosts.some((h) => !isEnded(h.state));
  const failed = r.hosts.filter((h) => isFailed(h.state)).length;
  const done = r.hosts.length - r.hosts.filter((h) => !isEnded(h.state)).length;
  return (
    <section className="run-card" aria-label={`Run: ${r.command}`}>
      <div className="run-head">
        <pre className="run-cmd mono" title={visible(r.command)}>
          {visible(r.command)}
        </pre>
        <span className="dim run-count" role="status">
          {done} of {r.hosts.length} finished{failed ? ` · ${failed} failed` : ""}
        </span>
        {live && r.runId && (
          <button className="btn btn-sm" onClick={() => cancelRun(r)}>
            Cancel
          </button>
        )}
        <button
          className="btn btn-sm"
          onClick={() =>
            copyText(allText(r)).then(
              () => setCopied("yes"),
              () => setCopied("no"),
            )
          }
        >
          {copied === "yes" ? "Copied" : copied === "no" ? "Could not copy" : "Copy all"}
        </button>
        <button className="btn btn-sm" disabled={live || failed === 0} onClick={() => rerunFailed(r)}>
          Re-run failed
        </button>
      </div>
      {r.error && (
        <p role="alert" className="err">
          The run could not start: {r.error}
        </p>
      )}
      <div className="run-table-wrap">
        <table className="run-table">
          <thead>
            <tr>
              <th>Host</th>
              <th>Status</th>
              <th>Output</th>
            </tr>
          </thead>
          <tbody>
            {r.hosts.map((h) => (
              <HostRow key={h.hostId} h={h} />
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

function HostRow({ h }: { h: HostRun }) {
  const s = h.state;
  const out = s.type === "Done" ? s.data.output : null;
  return (
    <tr>
      <td className="run-host">{h.label}</td>
      <td>
        <span className="run-state" data-state={isFailed(s) ? "failed" : s.type === "Done" ? "ok" : "live"}>
          {visible(statusText(s))}
        </span>
        {h.warning && <div className="warn-text run-note">{visible(h.warning)}</div>}
      </td>
      <td className="run-out-cell">
        {out === null ? (
          <span className="dim">—</span>
        ) : out === "" ? (
          <span className="dim">No output</span>
        ) : (
          <details>
            <summary>
              {out.length.toLocaleString()} characters{s.type === "Done" && s.data.truncated ? " (cut at 1 MiB)" : ""}
            </summary>
            <pre className="run-out mono">{out}</pre>
          </details>
        )}
      </td>
    </tr>
  );
}
