import { useShallow } from "zustand/shallow";
import { bytes } from "../tunnels/store";
import { ConflictDialog } from "./ConflictDialog";
import { setFiles, transferAction, useFiles, useTabFiles, type Row } from "./useSftp";
import { remoteText } from "../../app/remoteText";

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

// Inline stroke glyphs, 14px, currentColor (A-08).
const ICONS: Record<Action, string> = {
  Pause: "M6 4v8M10 4v8",
  Resume: "M5 3.5v9l7-4.5z",
  Cancel: "M4 4l8 8M12 4l-8 8",
  Dismiss: "M4 4l8 8M12 4l-8 8",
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
  const label = `${r.dir === "Up" ? "↑" : "↓"} ${remoteText(r.label)}`;
  const name = remoteText(r.label);
  const p = pct(r);
  // Not started, or waiting on an answer: no amount to report (an indeterminate bar).
  const known = r.state.type !== "Queued" && r.state.type !== "Conflict";
  return (
    <div className="fv-trow">
      <span className="fv-tlabel">{label}</span>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuenow={known ? p : undefined}
        aria-valuemin={0}
        aria-valuemax={100}
        className="fv-bar"
      >
        <div style={{ width: `${p}%` }} data-state={r.state.type} />
      </div>
      <span className="fv-tdetail">{detail(r)}</span>
      <span className="fv-tacts">
        {ACTIONS[r.state.type].map((a) => {
          // A failed row's Resume is shown as Retry (same action); always visible.
          const text = `${a === "Resume" && r.state.type === "Failed" ? "Retry" : a} ${name}`;
          return (
            <button
              key={a}
              className="fv-ibtn"
              aria-label={text}
              title={text}
              onClick={() => void transferAction(r, a)}
            >
              <svg
                width="14"
                height="14"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path
                  d={a === "Resume" && r.state.type === "Failed" ? "M3 8a5 5 0 1 1 1.5 3.5M3 12V8.5h3.5" : ICONS[a]}
                />
              </svg>
            </button>
          );
        })}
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
            {r.state.data.skipped.map((s, i) => (
              // Reasons can repeat; the list never reorders.
              <li key={`${i}:${s}`}>{remoteText(s)}</li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

/** Board 4's transfers block, inside the Files region: shown while this tab has transfers or a refused one. */
/** `ask`: this tab is active and its Files region on screen, so a conflict may ask (P23). */
export function Transfers({ tabId, ask }: { tabId: string; ask: boolean }) {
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
      {ask && conflict && <ConflictDialog key={conflict.id} row={conflict} rows={rows} />}
    </section>
  );
}
