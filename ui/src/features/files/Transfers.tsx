import { useState } from "react";
import { useShallow } from "zustand/shallow";
import { bytes } from "../tunnels/store";
import { Confirm } from "../hosts/common";
import { ConflictDialog } from "./ConflictDialog";
import { setFiles, transferAction, useFiles, useTabFiles, type Row } from "./useSftp";
import { remoteText } from "../../app/remoteText";
import { Icon, IconButton, type IconName } from "../../app/icons";

type Action = Parameters<typeof transferAction>[1];
type State = Row["state"]["type"];
const ACTIONS: Record<State, Action[]> = {
  Queued: ["Cancel"],
  Running: ["Pause", "Cancel"],
  Paused: ["Resume", "Cancel"],
  Conflict: ["Cancel"],
  Failed: ["Resume", "Cancel"],
  Done: ["Dismiss"],
  Skipped: [],
  Cancelled: [],
};

// A-08 table: Cancel is "stop a running task" (filled square).
const ICONS: Record<Action, IconName> = { Pause: "pause", Resume: "play", Cancel: "stop", Dismiss: "close" };

const pct = (r: Row) =>
  r.state.type === "Done" ? 100 : r.last?.total ? Math.round((r.last.done / r.last.total) * 100) : 0;
const amount = (r: Row) => (r.last ? `${bytes(r.last.done)} / ${bytes(r.last.total)}` : "");
function detail(r: Row) {
  switch (r.state.type) {
    case "Queued":
      return "queued";
    case "Conflict":
      return "waiting for an answer";
    case "Done":
      return r.state.data.skipped.length ? `${r.state.data.skipped.length} skipped` : "done";
    case "Failed":
      return r.state.data;
    case "Paused":
      return r.last ? `${amount(r)} · paused` : "paused";
    case "Running":
      return amount(r) || "running";
    case "Skipped":
    case "Cancelled":
      return "";
  }
}

const is =
  (...t: State[]) =>
  (r: Row) =>
    t.includes(r.state.type);
const ACTIVE = is("Running", "Paused", "Conflict");
const CANCELLABLE = is("Running", "Paused", "Conflict", "Queued");

function TransferRow({ r }: { r: Row }) {
  const label = `${r.dir === "Up" ? "↑" : "↓"} ${remoteText(r.label)}`;
  const name = remoteText(r.label);
  const p = pct(r);
  // Not started, or waiting on an answer: no amount to report (an indeterminate bar).
  const known = r.state.type !== "Queued" && r.state.type !== "Conflict";
  const failed = r.state.type === "Failed";
  const text = failed ? remoteText(detail(r)) : detail(r);
  return (
    <div className="fv-trow" data-row={r.id}>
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
      <span className="fv-tacts">
        {ACTIONS[r.state.type].map((a) => {
          // A failed row's Resume is shown as Retry (same action); always visible.
          const retry = a === "Resume" && failed;
          return (
            <IconButton
              key={a}
              icon={retry ? "refresh" : ICONS[a]}
              label={`${retry ? "Retry" : a} ${name}`}
              onClick={() => void transferAction(r, a)}
            />
          );
        })}
      </span>
      <span className={failed ? "fv-tdetail err" : "fv-tdetail"} role={failed ? "alert" : undefined} title={text}>
        {text}
      </span>
      {r.state.type === "Done" && r.state.data.skipped.length > 0 && (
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

/** Counts, the aggregate bar and the bulk actions; they act on this tab's rows only (P72). */
function Head({ rows }: { rows: readonly Row[] }) {
  const [confirm, setConfirm] = useState(false);
  const live = rows.filter((r) => r.state.type !== "Done");
  const running = rows.filter(is("Running"));
  const paused = rows.filter(is("Paused"));
  const cancellable = rows.filter(CANCELLABLE);
  // Rows with a known total; a transfer that never reported one adds nothing.
  const sized = live.filter((r) => r.last?.total);
  const done = sized.reduce((n, r) => n + (r.last?.done ?? 0), 0);
  const total = sized.reduce((n, r) => n + (r.last?.total ?? 0), 0);
  const agg = total ? Math.round((done / total) * 100) : null;
  const all = (rs: readonly Row[], a: Action) => Promise.all(rs.map((r) => transferAction(r, a)));
  return (
    <>
      <div className="fv-thead">
        <h2>Transfers</h2>
        <span className="dim">
          {rows.filter(ACTIVE).length} active · {rows.filter(is("Queued")).length} queued ·{" "}
          {rows.filter(is("Failed")).length} failed
        </span>
        <span className="fv-tfill" />
        <IconButton
          icon="pause"
          label="Pause all transfers"
          disabled={!running.length}
          onClick={() => void all(running, "Pause")}
        />
        <IconButton
          icon="play"
          label="Resume all transfers"
          disabled={!paused.length}
          onClick={() => void all(paused, "Resume")}
        />
        <button className="btn btn-sm" disabled={!cancellable.length} onClick={() => setConfirm(true)}>
          Cancel all…
        </button>
      </div>
      {live.length > 0 && (
        <div className="fv-agg">
          <div
            role="progressbar"
            aria-label="All transfers"
            aria-valuenow={agg ?? undefined}
            aria-valuemin={0}
            aria-valuemax={100}
            className="fv-bar fv-bar-thin"
          >
            <div style={{ width: `${agg ?? 0}%` }} />
          </div>
          {agg !== null && (
            <span className="dim">
              {agg}% · {bytes(done)} of {bytes(total)}
            </span>
          )}
        </div>
      )}
      {confirm && (
        <Confirm
          title={`Cancel ${cancellable.length} transfers?`}
          body="Partial files are kept."
          cancel="Keep transferring"
          action="Cancel transfers"
          actionsClass="fv-dlg-actions"
          onClose={() => setConfirm(false)}
          onConfirm={async () => {
            await all(cancellable, "Cancel");
            return null;
          }}
        />
      )}
    </>
  );
}

/** Finished rows, collapsed under a disclosure at the bottom (P72). */
function DoneGroup({ rows }: { rows: readonly Row[] }) {
  const [open, setOpen] = useState(false);
  if (!rows.length) return null;
  return (
    <>
      <div className="fv-done">
        <button className="fv-disc" aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name="chevron" className="fv-disc-i" />
          Done ({rows.length})
        </button>
        <IconButton
          icon="close"
          label="Dismiss finished transfers"
          onClick={() => void Promise.all(rows.map((r) => transferAction(r, "Dismiss")))}
        />
      </div>
      {open && (
        <div className="fv-tlist">
          {rows.map((r) => (
            <TransferRow key={r.id} r={r} />
          ))}
        </div>
      )}
    </>
  );
}

/** Board 4's transfers block, inside the Files region: shown while this tab has transfers or a refused one. */
/** `ask`: this tab is active and its Files region on screen, so a conflict may ask (P23). */
export function Transfers({ tabId, ask }: { tabId: string; ask: boolean }) {
  const rows = useFiles(useShallow((s) => Object.values(s.rows).filter((r) => r.tabId === tabId)));
  const note = useTabFiles(tabId, "note");
  if (!rows.length && !note) return null;
  const conflict = rows.find((r) => r.state.type === "Conflict");
  const live = rows.filter((r) => r.state.type !== "Done");
  return (
    <section aria-label="Transfers" className="fv-transfers">
      <Head rows={rows} />
      {note && (
        <p role="alert" className="err fv-note">
          {note} <IconButton icon="close" label="Dismiss" onClick={() => setFiles(tabId, { note: null })} />
        </p>
      )}
      {live.length > 0 && (
        // A keyboard user scrolls the list once it holds more than about six rows.
        // oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- a scroll container must be focusable
        <div className="fv-tlist" role="group" aria-label="Transfer list" tabIndex={0}>
          {live.map((r) => (
            <TransferRow key={r.id} r={r} />
          ))}
        </div>
      )}
      <DoneGroup rows={rows.filter((r) => r.state.type === "Done")} />
      {ask && conflict && <ConflictDialog key={conflict.id} row={conflict} rows={rows} />}
    </section>
  );
}
