import { useEffect, useState } from "react";
import { useShallow } from "zustand/shallow";
import { bytes } from "../tunnels/store";
import { Confirm } from "../hosts/common";
import { ConflictDialog } from "./ConflictDialog";
import {
  CANCEL_NOTE,
  SPEED_WINDOW_MS,
  setFiles,
  speed,
  transferAction,
  useFiles,
  useTabFiles,
  type Row,
} from "./useSftp";
import { remoteText } from "../../app/remoteText";
import { Icon, IconButton, type IconName } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

type Action = Parameters<typeof transferAction>[1];
/** Pause, Resume (or Retry), Cancel (stop: it deletes the partial file) and Dismiss (close). */
const TRANSFER_ICON = {
  Pause: MENU_ICON.pause,
  Resume: MENU_ICON.resume,
  Cancel: MENU_ICON.stop,
  Dismiss: MENU_ICON.close,
} as const;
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
function detail(r: Row, now: number) {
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
    case "Running": {
      const v = speed(r, now);
      return (amount(r) || "running") + (v === null ? "" : ` · ${bytes(Math.round(v))}/s`);
    }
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
const IN_FLIGHT = is("Running", "Paused", "Conflict", "Queued");

/** The time, ticking while `on` (a running row), so a stalled transfer's speed goes away (B-M9). */
function useNow(on: boolean) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!on) return;
    const t = setInterval(() => setNow(Date.now()), SPEED_WINDOW_MS / 3);
    return () => clearInterval(t);
  }, [on]);
  return now;
}

function TransferRow({ r }: { r: Row }) {
  const running = r.state.type === "Running";
  // A progress event re-renders the row too: the newest sample is never newer than the clock read here.
  const now = Math.max(useNow(running), r.samples[r.samples.length - 1]?.t ?? 0);
  const label = `${r.dir === "Up" ? "↑" : "↓"} ${remoteText(r.label)}`;
  const name = remoteText(r.label);
  const p = pct(r);
  // Not started, or waiting on an answer: no amount to report (an indeterminate bar).
  const known = r.state.type !== "Queued" && r.state.type !== "Conflict";
  const failed = r.state.type === "Failed";
  const text = failed ? remoteText(detail(r, now)) : detail(r, now);
  // A failed row's Resume is shown as Retry (same action).
  const verb = (a: Action) => (a === "Resume" && failed ? "Retry" : a);
  // The row's buttons, as its context menu (A-09); a row with none (skipped, cancelled) has no menu.
  const menu = useItemMenu();
  // Cancel deletes the partial file (P76): destructive, so last, after a separator (A-09).
  const items: MenuItem[] = ACTIONS[r.state.type].map((a, i) => ({
    id: a,
    label: verb(a),
    icon: TRANSFER_ICON[a],
    onClick: () => void transferAction(r, a),
    danger: a === "Cancel",
    sep: a === "Cancel" && i > 0,
  }));
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the right-click is a pointer shortcut for the row's own buttons, which take Shift+F10
    <div
      className="fv-trow"
      data-row={r.id}
      onContextMenu={items.length ? menu.onContextMenu() : undefined}
      onKeyDown={items.length ? (e) => void menu.onKey("", e) : undefined}
    >
      <span className="fv-tlabel">{label}</span>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuenow={known ? p : undefined}
        aria-valuemin={0}
        aria-valuemax={100}
        className="fv-bar"
        data-ind={!known}
      >
        <div style={{ width: `${known ? p : 100}%` }} data-state={r.state.type} />
      </div>
      <span className="fv-tacts">
        {/* Retry stays visible on a failed row. */}
        {ACTIONS[r.state.type].map((a) => (
          <IconButton
            key={a}
            icon={verb(a) === "Retry" ? "refresh" : ICONS[a]}
            label={`${verb(a)} ${name}`}
            onClick={() => void transferAction(r, a)}
          />
        ))}
      </span>
      {items.length > 0 && <ItemMenu m={menu} items={items} menuLabel={`Actions for ${label}`} variant="card" />}
      {/* A failure mounts a new alert node (keyed), so it is announced; a role flip often is not (B-M6). */}
      {failed ? (
        <span key="failed" className="fv-tdetail err" role="alert" title={text}>
          {text}
        </span>
      ) : (
        <span key="detail" className="fv-tdetail" title={text}>
          {text}
        </span>
      )}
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
  // The rows Cancel all… will cancel, frozen when its confirm opens.
  const [confirm, setConfirm] = useState<readonly Row[] | null>(null);
  const running = rows.filter(is("Running"));
  const paused = rows.filter(is("Paused"));
  // Still to finish: Failed and Done rows are not in flight and add nothing to the aggregate.
  const inFlight = rows.filter(IN_FLIGHT);
  const sized = inFlight.filter((r) => r.last?.total);
  const sizing = inFlight.length - sized.length;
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
        <button className="btn btn-sm" disabled={!inFlight.length} onClick={() => setConfirm(inFlight)}>
          Cancel all…
        </button>
      </div>
      {inFlight.length > 0 && (
        <div className="fv-agg">
          <div
            role="progressbar"
            aria-label="All transfers"
            aria-valuenow={agg ?? undefined}
            aria-valuemin={0}
            aria-valuemax={100}
            className="fv-bar fv-bar-thin"
            data-ind={agg === null}
          >
            <div style={{ width: `${agg ?? 100}%` }} />
          </div>
          <span className="dim">
            {agg === null
              ? `${sizing} sizing…`
              : `${agg}%${sizing ? " of known" : ""} · ${bytes(done)} of ${bytes(total)}${sizing ? ` · ${sizing} sizing…` : ""}`}
          </span>
        </div>
      )}
      {confirm && (
        <Confirm
          title={`Cancel ${confirm.length} transfer${confirm.length === 1 ? "" : "s"}?`}
          body={CANCEL_NOTE}
          cancel="Keep transferring"
          action="Cancel transfers"
          actionsClass="fv-dlg-actions"
          onClose={() => setConfirm(null)}
          onConfirm={async () => {
            // The title's N stays frozen, but a row that finished while this was open is not cancelled (B-I2).
            const current = useFiles.getState().rows;
            await all(
              confirm.flatMap((r) => {
                const now = current[r.id];
                return now && IN_FLIGHT(now) ? [now] : [];
              }),
              "Cancel",
            );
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
  const skips = rows.filter((r) => r.state.type === "Done" && r.state.data.skipped.length > 0).length;
  // A row with skips opens the group (once per arrival, during render), so a skip report is never hidden (B-I3); it
  // stays open after that row is dismissed, and the user may still close it.
  const [seenSkips, setSeenSkips] = useState(0);
  if (skips !== seenSkips) {
    setSeenSkips(skips);
    if (skips > seenSkips) setOpen(true);
  }
  if (!rows.length) return null;
  return (
    <>
      <div className="fv-done">
        <button className="fv-disc" aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name="chevron" className="fv-disc-i" />
          Done ({rows.length}
          {skips > 0 && ` · ${skips} with skips`})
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

/** Board 4's transfers block, inside the Files region: shown while this tab has transfers or a refused one.
 * `ask`: this tab is active and its Files region on screen, so a conflict may ask (P23). */
export function Transfers({ tabId, ask }: { tabId: string; ask: boolean }) {
  const rows = useFiles(useShallow((s) => Object.values(s.rows).filter((r) => r.tabId === tabId)));
  const note = useTabFiles(tabId, "note");
  if (!rows.length && !note) return null;
  const conflict = rows.find((r) => r.state.type === "Conflict");
  const unfinished = rows.filter((r) => r.state.type !== "Done");
  return (
    <section aria-label="Transfers" className="fv-transfers">
      <Head rows={rows} />
      {note && (
        <p role="alert" className="err fv-note">
          {note}{" "}
          <IconButton icon="close" label="Dismiss transfer error" onClick={() => setFiles(tabId, { note: null })} />
        </p>
      )}
      {unfinished.length > 0 && (
        // A keyboard user scrolls the list once it holds more than about six rows.
        // oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- a scroll container must be focusable
        <div className="fv-tlist" role="group" aria-label="Transfer list" tabIndex={0}>
          {unfinished.map((r) => (
            <TransferRow key={r.id} r={r} />
          ))}
        </div>
      )}
      <DoneGroup rows={rows.filter((r) => r.state.type === "Done")} />
      {ask && conflict && <ConflictDialog key={conflict.id} row={conflict} rows={rows} />}
    </section>
  );
}
