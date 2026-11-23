import { Channel } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { commands, type HostStep, type KeyEvent, type KeyStep } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { visible } from "../snippets/runs";
import { StatusCell, type CellState } from "../../app/StatusCell";

const BARE = new Set([
  "Queued",
  "Connecting",
  "Installing",
  "Verifying",
  "Verified",
  "Removing",
  "Added",
  "AlreadyPresent",
  "Switched",
]);
const WITH_TEXT = new Set(["NotSwitched", "RemoveFailed", "Failed"]);

/** A channel payload (TS-10). */
export function isKeyEvent(x: unknown): x is KeyEvent {
  if (typeof x !== "object" || x === null) return false;
  const o: Record<string, unknown> = { ...x };
  return (
    o.type === "Finished" ||
    (o.type === "Failed" && typeof o.data === "string") ||
    (o.type === "Step" && isHostStep(o.data))
  );
}

export function isHostStep(x: unknown): x is HostStep {
  if (typeof x !== "object" || x === null) return false;
  const o: Record<string, unknown> = { ...x };
  if (typeof o.host_id !== "string" || typeof o.step !== "object" || o.step === null) return false;
  const s: Record<string, unknown> = { ...o.step };
  if (typeof s.type !== "string") return false;
  if (BARE.has(s.type)) return true;
  if (WITH_TEXT.has(s.type)) return typeof s.data === "string";
  if (s.type !== "Rotated" || typeof s.data !== "object" || s.data === null) return false;
  const d: Record<string, unknown> = { ...s.data };
  return typeof d.old_removed === "boolean";
}

export function isEnded(s: KeyStep): boolean {
  switch (s.type) {
    case "Queued":
    case "Connecting":
    case "Installing":
    case "Verifying":
    case "Verified":
    case "Removing":
      return false;
    case "Added":
    case "AlreadyPresent":
    case "Rotated":
    case "NotSwitched":
    case "RemoveFailed":
    case "Switched":
    case "Failed":
      return true;
  }
}

const isFailed = (s: KeyStep) => s.type === "Failed" || s.type === "RemoveFailed";
// "Not switched" carries a reason like a failure does, so it gets the cross too.
const cellState = (s: KeyStep): CellState =>
  !isEnded(s) ? "live" : isFailed(s) || s.type === "NotSwitched" ? "failed" : "ok";

/** Reasons can carry remote text; they are shown neutralised. */
export function stepText(s: KeyStep): string {
  switch (s.type) {
    case "Queued":
      return "Waiting";
    case "Connecting":
      return "Connecting…";
    case "Installing":
      return "Adding the key…";
    case "Verifying":
      return "Signing in with the new key…";
    case "Verified":
      return "New key works · waiting for the others";
    case "Removing":
      return "Removing the old key…";
    case "Added":
      return "Added";
    case "AlreadyPresent":
      return "Already installed";
    case "Rotated":
      return s.data.old_removed ? "Rotated" : "Rotated · no old key line found";
    case "NotSwitched":
      return `Not switched: ${visible(s.data)}`;
    case "RemoveFailed":
      return `Switched; old key not removed: ${visible(s.data)}`;
    case "Switched":
      return "Switched · the old key still works here until it's removed";
    case "Failed":
      return visible(s.data);
  }
}

type Row = { readonly hostId: string; readonly step: KeyStep };

/** One install or rotation run: start it, follow each host's steps, cancel it. It runs until the backend sends
 * `Finished` (also with no hosts at all); `onDone` runs then. A cancel before the run id arrives is applied when
 * it does. Events arriving after unmount are dropped. */
export function useKeySteps(onDone?: () => void) {
  const [rows, setRows] = useState<readonly Row[] | null>(null);
  const [finished, setFinished] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // Set when a cancel was refused or 10 s passed without `Finished`: the dialog may close anyway (T18).
  const [stuck, setStuck] = useState(false);
  const runId = useRef<string | null>(null);
  const cancelWanted = useRef(false);
  const alive = useRef(true);
  const stuckTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      if (stuckTimer.current) clearTimeout(stuckTimer.current);
    };
  }, []);

  const sendCancel = (id: string) => {
    // A run that already ended has nothing to cancel; one that never sends `Finished` must not trap the dialog.
    void commands.cancelRun(id).catch(() => alive.current && setStuck(true));
  };

  /** Resolves true once the backend accepted the run (its id arrived), false when it refused it. */
  async function start(run: (ch: Channel<KeyEvent>) => Promise<string>): Promise<boolean> {
    const steps = new Map<string, KeyStep>();
    runId.current = null;
    cancelWanted.current = false;
    if (stuckTimer.current) clearTimeout(stuckTimer.current);
    stuckTimer.current = null;
    setStuck(false);
    setErr(null);
    setFinished(false);
    setRows([]);
    const ch = new Channel<KeyEvent>();
    ch.onmessage = (e: unknown) => {
      if (!alive.current || !isKeyEvent(e)) return;
      if (e.type === "Finished") {
        setFinished(true);
        onDone?.();
        return;
      }
      if (e.type === "Failed") {
        setErr(visible(e.data));
        return;
      }
      steps.set(e.data.host_id, e.data.step);
      setRows([...steps].map(([hostId, step]) => ({ hostId, step })));
    };
    try {
      const id = await run(ch);
      runId.current = id;
      if (cancelWanted.current) sendCancel(id);
      return true;
    } catch (e) {
      if (alive.current) {
        setErr(errText(e));
        setRows(null);
      }
      return false;
    }
  }
  const running = rows !== null && !finished;
  const cancel = () => {
    if (runId.current) sendCancel(runId.current);
    else cancelWanted.current = true;
    stuckTimer.current ??= setTimeout(() => alive.current && setStuck(true), 10_000);
  };
  return { rows, err, running, closable: !running || stuck, start, cancel };
}

/** `rotation`: once every host has ended, say plainly when no identity switched (ui-b M3). */
export function StepTable({ rows, rotation = false }: { rows: readonly Row[]; rotation?: boolean }) {
  const hosts = useHosts((s) => s.hosts);
  const label = new Map(hosts.map((h) => [h.id, h.label]));
  const ended = rows.filter((r) => isEnded(r.step)).length;
  const failed = rows.filter((r) => isFailed(r.step)).length;
  const switched = rows.some((r) => ["Rotated", "RemoveFailed", "Switched"].includes(r.step.type));
  const verdict = rotation && rows.length > 0 && ended === rows.length && !switched ? " · No identity switched" : "";
  return (
    <>
      <table className="ht-list key-steps" aria-label="Hosts">
        <thead>
          <tr>
            <th>Host</th>
            <th>Step</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <tr key={r.hostId}>
              <td>{visible(label.get(r.hostId) ?? r.hostId)}</td>
              <td>
                <StatusCell state={cellState(r.step)}>{stepText(r.step)}</StatusCell>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p role="status" className="dim small">
        {ended} of {rows.length} finished{failed ? ` · ${failed} failed` : ""}
        {verdict}
      </p>
    </>
  );
}
