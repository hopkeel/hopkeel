import { useState } from "react";
import { commands, type ConflictChoice } from "../../bindings";
import { remoteText } from "../../app/remoteText";
import { errText } from "../../state/hosts";
import { Modal } from "../hosts/common";
import { bytes } from "../tunnels/store";
import { modified } from "./FileList";
import { transferAction, type Row } from "./useSftp";

const CHOICES: [ConflictChoice, string][] = [
  ["Replace", "Replace"],
  ["Skip", "Skip"],
  ["KeepBoth", "Keep both"],
];
/** The full path that exists: on the server for an upload, on this device for a download. */
const target = (r: Row, name: string) => {
  if (!r.target) return name;
  const sep = r.dir === "Down" && r.target.includes("\\") ? "\\" : "/";
  return r.target.endsWith(sep) ? r.target + name : `${r.target}${sep}${name}`;
};
const OPEN = new Set<Row["state"]["type"]>(["Queued", "Running", "Paused", "Conflict"]);

/** A transfer whose target exists: Replace, Skip or Keep both; optionally for the rest of its batch. */
export function ConflictDialog({ row, rows }: { row: Row; rows: readonly Row[] }) {
  const [all, setAll] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  if (row.state.type !== "Conflict") return null;
  const c = row.state.data;
  // The others of the same upload or download that are still to finish: apply-to-all answers theirs too.
  const remaining = rows.filter((r) => r.batch === row.batch && r.id !== row.id && OPEN.has(r.state.type)).length;
  const answer = async (choice: ConflictChoice) => {
    try {
      await commands.transferResolve(row.id, choice, all && remaining > 0);
    } catch (e) {
      setErr(errText(e));
    }
  };
  return (
    // Esc does not answer for the user: the transfer waits until a choice is made.
    <Modal title={`${row.who}: ${remoteText(target(row, c.name))} already exists`} onClose={() => {}}>
      <p>
        The one there is {bytes(c.existing_size)}, modified {modified(c.existing_mtime)}.
      </p>
      {remaining > 0 && (
        <label className="fv-check">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
          Do this for the remaining {remaining}
        </label>
      )}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions fv-dlg-actions">
        <button className="btn" onClick={() => void transferAction(row, "Cancel")}>
          Cancel transfer
        </button>
        {CHOICES.map(([choice, label]) => (
          <button
            key={choice}
            className={choice === "KeepBoth" ? "btn btn-primary" : "btn"}
            onClick={() => void answer(choice)}
          >
            {label}
          </button>
        ))}
      </div>
    </Modal>
  );
}
