import { Channel } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { commands, type HostStep, type KeyEvent, type KeyStep } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { visible } from "../snippets/runs";

const BARE = new Set([
  "Queued",
  "Connecting",
  "Installing",
  "Verifying",
  "Verified",
  "Removing",
  "Added",
  "AlreadyPresent",
]);
const WITH_TEXT = new Set(["NotSwitched", "RemoveFailed", "Failed"]);

/** A channel payload (TS-10). */
export function isKeyEvent(x: unknown): x is KeyEvent {
  if (typeof x !== "object" || x === null) return false;
  const o: Record<string, unknown> = { ...x };
  return o.type === "Finished" || (o.type === "Step" && isHostStep(o.data));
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
    case "Failed":
      return true;
  }
}

const isFailed = (s: KeyStep) => s.type === "Failed" || s.type === "RemoveFailed";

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
  const runId = useRef<string | null>(null);
  const cancelWanted = useRef(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const sendCancel = (id: string) => {
    // why: a run that already ended has nothing to cancel; its steps still arrive and say how it ended.
    void commands.cancelRun(id).catch(() => {});
  };

  async function start(run: (ch: Channel<KeyEvent>) => Promise<string>) {
    const steps = new Map<string, KeyStep>();
    runId.current = null;
    cancelWanted.current = false;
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
      steps.set(e.data.host_id, e.data.step);
      setRows([...steps].map(([hostId, step]) => ({ hostId, step })));
    };
    try {
      const id = await run(ch);
      runId.current = id;
      if (cancelWanted.current) sendCancel(id);
    } catch (e) {
      if (alive.current) {
        setErr(errText(e));
        setRows(null);
      }
    }
  }
  const running = rows !== null && !finished;
  const cancel = () => {
    if (runId.current) sendCancel(runId.current);
    else cancelWanted.current = true;
  };
  return { rows, err, running, start, cancel };
}

export function StepTable({ rows }: { rows: readonly Row[] }) {
  const hosts = useHosts((s) => s.hosts);
  const label = new Map(hosts.map((h) => [h.id, h.label]));
  const ended = rows.filter((r) => isEnded(r.step)).length;
  const failed = rows.filter((r) => isFailed(r.step)).length;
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
              <td className={isFailed(r.step) ? "err" : r.step.type === "NotSwitched" ? "warn-text" : undefined}>
                {stepText(r.step)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p role="status" className="dim small">
        {ended} of {rows.length} finished{failed ? ` · ${failed} failed` : ""}
      </p>
    </>
  );
}
