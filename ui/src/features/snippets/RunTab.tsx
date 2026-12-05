import { useState } from "react";
import { copyText } from "../../app/clipboard";
import {
  allText,
  cancelRun,
  clearFinished,
  endedBadly,
  isEnded,
  isFailed,
  openRunDialog,
  rerunFailed,
  statusText,
  useRuns,
  visible,
  type HostRun,
  type Run,
} from "./runs";
import { Icon, IconButton } from "../../app/icons";
import { StatusCell } from "../../app/StatusCell";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { sessionEditItems } from "../../app/editTargets";
import { useHosts } from "../../state/hosts";
import "./run.css";

/** The Run tool tab: each multi-host run, newest first, with every host's status, exit code and output. */
export function RunTab() {
  const runs = useRuns((s) => s.runs);
  const finished = runs.some((r) => r.hosts.every((h) => isEnded(h.state)));
  return (
    <main className="run-tab">
      <div className="run-title">
        <h1>Run</h1>
        <button className="btn btn-sm" disabled={!finished} onClick={clearFinished}>
          Clear finished
        </button>
      </div>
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
        {/* Always mounted so the copy result is announced; only its text changes. */}
        <span className="dim" role="status">
          {copied === "yes" ? "Copied" : copied === "no" ? "Could not copy" : ""}
        </span>
        {live && r.runId && (
          <IconButton icon="stop" label={`Cancel run ${visible(r.command)}`} onClick={() => cancelRun(r)} />
        )}
        <IconButton
          icon="copy"
          label={`Copy all output of ${visible(r.command)}`}
          onClick={() =>
            copyText(allText(r)).then(
              () => setCopied("yes"),
              () => setCopied("no"),
            )
          }
        />
        <button className="btn btn-sm" disabled={live || failed === 0} onClick={() => rerunFailed(r)}>
          Re-run failed
        </button>
        <button
          className="btn btn-sm btn-primary"
          onClick={() =>
            openRunDialog(
              r.hosts.map((h) => h.hostId),
              r.command,
            )
          }
        >
          <Icon name="refresh" />
          Run again…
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
  // The output's <pre> exists only while its row is open (up to 1 MiB per host).
  const [open, setOpen] = useState(false);
  const state = isFailed(s) || endedBadly(s) ? "failed" : s.type === "Done" ? "ok" : "live";
  // A host that still exists and may be edited: its row's ⋯ and context menu have Edit host… (owner, 2026-12-05).
  const menu = useItemMenu();
  useHosts((x) => x.hosts);
  useHosts((x) => x.vaults);
  const items = sessionEditItems(h.hostId).filter((x) => x.id === "edit-host");
  const has = items.length > 0;
  return (
    <tr
      onContextMenu={has ? menu.onContextMenu() : undefined}
      onKeyDown={has ? (e) => void menu.onKey("", e) : undefined}
    >
      <td className="run-host">
        {visible(h.label)}
        {has && <ItemMenu m={menu} items={items} label={`Actions for ${visible(h.label)}`} />}
      </td>
      <td>
        <StatusCell state={state}>{visible(statusText(s))}</StatusCell>
        {h.warning && <div className="warn-text run-note">{visible(h.warning)}</div>}
      </td>
      <td className="run-out-cell">
        {out === null ? (
          <span className="dim">—</span>
        ) : out === "" ? (
          <span className="dim">No output</span>
        ) : (
          <details open={open} onToggle={(e) => setOpen(e.currentTarget.open)}>
            <summary>
              {out.length.toLocaleString()} characters{s.type === "Done" && s.data.truncated ? " (cut at 1 MiB)" : ""}
            </summary>
            {open && <pre className="run-out mono">{out}</pre>}
          </details>
        )}
      </td>
    </tr>
  );
}
