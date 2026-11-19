import { useShallow } from "zustand/shallow";
import { bytes } from "../tunnels/store";
import { ConflictDialog } from "./ConflictDialog";
import { setFiles, transferAction, useFiles, useTabFiles, type Row } from "./useSftp";

type Action = Parameters<typeof transferAction>[1];
const ACTIONS: Record<Row["state"]["type"], Action[]> = {
  Queued: ["Cancel"],
  Running: ["Pause", "Cancel"],
  Paused: ["Resume", "Cancel"],
  Conflict: ["Cancel"],
  Failed: ["Resume", "Cancel"],
  Done: ["Dismiss"],
  Skipped: [],
  Cancelled: [],
};

const pct = (r: Row) =>
  r.state.type === "Done" ? 100 : r.last?.total ? Math.round((r.last.done / r.last.total) * 100) : 0;
function detail(r: Row) {
  switch (r.state.type) {
    case "Queued":
      return "queued";
    case "Conflict":
      return "waiting for an answer";
    case "Done":
      return `${r.state.data.skipped.length} skipped`;
    case "Failed":
      return "failed";
    case "Paused":
    case "Running":
      return r.last ? `${bytes(r.last.done)} / ${bytes(r.last.total)}` : r.state.type.toLowerCase();
    case "Skipped":
    case "Cancelled":
      return "";
  }
}

function TransferRow({ r }: { r: Row }) {
  const label = `${r.dir === "Up" ? "↑" : "↓"} ${r.label}`;
  const p = pct(r);
  return (
    <div className="fv-trow">
      <span className="fv-tlabel">{label}</span>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuenow={p}
        aria-valuemin={0}
        aria-valuemax={100}
        className="fv-bar"
      >
        <div style={{ width: `${p}%` }} data-state={r.state.type} />
      </div>
      <span className="fv-tdetail">{detail(r)}</span>
      <span className="fv-tacts">
        {ACTIONS[r.state.type].map((a) => (
          <button key={a} className="fv-tbtn" aria-label={`${a} ${label}`} onClick={() => void transferAction(r, a)}>
            {a}
          </button>
        ))}
      </span>
      {r.state.type === "Failed" && (
        <p role="alert" className="fv-tmsg err">
          {r.state.data}
        </p>
      )}
      {r.state.type === "Done" && (
        <details className="fv-tmsg">
          <summary>Why</summary>
          <ul>
            {r.state.data.skipped.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

/** Board 4's transfers block, inside the Files region: shown while this tab has transfers or a refused one. */
export function Transfers({ tabId }: { tabId: string }) {
  const rows = useFiles(useShallow((s) => Object.values(s.rows).filter((r) => r.tabId === tabId)));
  const note = useTabFiles(tabId, "note");
  if (!rows.length && !note) return null;
  const count = (...t: Row["state"]["type"][]) => rows.filter((r) => t.includes(r.state.type)).length;
  const failed = count("Failed");
  const conflict = rows.find((r) => r.state.type === "Conflict");
  return (
    <section aria-label="Transfers" className="fv-transfers">
      <div className="fv-thead">
        <h2>Transfers</h2>
        <span className="dim">
          {count("Running", "Paused", "Conflict")} active · {count("Queued")} queued
          {failed > 0 && ` · ${failed} failed`}
        </span>
      </div>
      {note && (
        <p role="alert" className="err fv-note">
          {note}{" "}
          <button className="fv-tbtn" onClick={() => setFiles(tabId, { note: null })}>
            Dismiss
          </button>
        </p>
      )}
      {rows.map((r) => (
        <TransferRow key={r.id} r={r} />
      ))}
      {conflict && <ConflictDialog key={conflict.id} row={conflict} rows={rows} />}
    </section>
  );
}
