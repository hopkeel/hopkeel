import { useId, useState, type ClipboardEvent } from "react";
import { commands, type EnvOwner } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { errText } from "../../../state/hosts";
import { type EnvRow, type VarRow, mergeParsed, pasteNote, rowError } from "./envRows";
import { parseEnvText } from "./envText";
import { BadRow, VarRowView } from "./EnvVarRow";
import type { EnvEditor } from "./useEnvEditor";
import "./env.css";

export type InheritedVar = { name: string; value: string | null; sealed: boolean; from: string };
const CLEAR_AFTER_MS = 30_000;

/**
 * The editors' Environment section (Task E, e1; P94): a Name/Value table or .env Source text. Inherited variables
 * show dimmed and read-only; adding the same name overrides one. A sealed value is masked, revealed and copied
 * through core, and never sent back unless the user typed a new one.
 */
export function EnvSection({
  ed,
  owner,
  inherited,
  where,
}: Readonly<{ ed: EnvEditor; owner: EnvOwner | null; inherited: readonly InheritedVar[]; where: "host" | "folder" }>) {
  const headId = useId();
  // Plain text fetched for a stored sealed value (shown while revealed), by row id; never saved from here.
  const [plain, setPlain] = useState<Record<string, string>>({});
  const [shown, setShown] = useState<ReadonlySet<string>>(new Set());
  const { rows, setRows, setNote } = ed;
  const own = new Set(rows.flatMap((r) => (r.kind === "var" ? [r.name] : [])));
  const inh = inherited.filter((v) => !own.has(v.name));
  const patch = (id: string, p: Partial<VarRow>) =>
    setRows(rows.map((r) => (r.id === id && r.kind === "var" ? { ...r, ...p } : r)));

  /** The row's value: typed, or fetched from core for a stored sealed one. */
  async function valueOf(r: VarRow): Promise<string | null> {
    const v = r.value ?? plain[r.id];
    if (v !== undefined) return v;
    if (!owner || !r.keep) return null;
    try {
      const got = await commands.revealEnvValue(owner, r.keep);
      setPlain((p) => ({ ...p, [r.id]: got }));
      return got;
    } catch (e) {
      setNote(errText(e));
      return null;
    }
  }
  const actions = {
    patch,
    remove: (id: string) => setRows(rows.filter((r) => r.id !== id)),
    async reveal(r: VarRow) {
      if (shown.has(r.id)) return setShown(new Set([...shown].filter((x) => x !== r.id)));
      if ((await valueOf(r)) !== null) setShown(new Set([...shown, r.id]));
    },
    async copy(r: VarRow) {
      const v = await valueOf(r);
      if (v === null) return;
      copyText(v, CLEAR_AFTER_MS).then(
        () => setNote(`Copied ${r.name} · clears in 30 s`),
        () => setNote("Copy failed."),
      );
    },
    async seal(r: VarRow) {
      if (!r.sealed) return patch(r.id, { sealed: true });
      const v = await valueOf(r);
      if (v !== null) patch(r.id, { sealed: false, value: v });
    },
    /** Multi-line text pasted into any cell becomes one row per variable. */
    paste(id: string, e: ClipboardEvent<HTMLInputElement>) {
      const text = e.clipboardData.getData("text");
      if (!/\r?\n/.test(text.trim())) return;
      e.preventDefault();
      const m = mergeParsed(rows, parseEnvText(text), { into: id });
      setRows(m.rows);
      setNote(pasteNote(m));
    },
  };

  return (
    <section className="env-sec" aria-labelledby={headId}>
      <div className="env-head">
        <h3 id={headId}>Environment</h3>
        <div className="seg" role="group" aria-label="Show variables as">
          {(["table", "source"] as const).map((m) => (
            <button key={m} type="button" aria-pressed={ed.mode === m} onClick={() => ed.setMode(m)}>
              {m === "table" ? "Table" : "Source"}
            </button>
          ))}
        </div>
      </div>
      {ed.mode === "table" ? (
        <div role="table" aria-label="Environment variables" className="env-table">
          <div role="row" className="env-row env-th">
            <span />
            <span role="columnheader">Name</span>
            <span role="columnheader">Value</span>
          </div>
          {inh.map((v) => (
            <div role="row" key={v.name} className="env-row env-inh">
              <span className="env-dot" data-inh="true" aria-hidden="true" />
              <span role="cell" className="env-text">
                {v.name}
              </span>
              <span role="cell" className="env-text">
                {v.sealed ? "••••" : v.value}
              </span>
              <span role="cell" className="env-from">
                from {v.from}
              </span>
            </div>
          ))}
          {rows.map((r: EnvRow, i) =>
            r.kind === "bad" ? (
              <BadRow key={r.id} row={r} n={i + 1} rows={rows} setRows={setRows} remove={actions.remove} />
            ) : (
              <VarRowView
                key={r.id}
                row={r}
                n={i + 1}
                error={rowError(r, rows)}
                shown={shown.has(r.id) ? (r.value ?? plain[r.id] ?? "") : null}
                act={actions}
              />
            ),
          )}
        </div>
      ) : (
        <div className="env-src">
          {inh.length > 0 && (
            <p className="env-hint">
              Inherited from {[...new Set(inh.map((v) => v.from))].join(", ")}, not part of this text:{" "}
              {inh.map((v) => v.name).join(", ")}
            </p>
          )}
          <textarea
            className="mono"
            aria-label="Environment variables as .env text"
            spellCheck={false}
            value={ed.source}
            onChange={(e) => ed.setSource(e.target.value)}
          />
          <p className="env-hint">
            One NAME=value per line, as in a .env file. Comments, blank lines, <code>export</code> and quotes are
            accepted; switching to Table keeps a line it can't read and marks it.
          </p>
        </div>
      )}
      <p role="status" className="env-note">
        {ed.note}
      </p>
      <div className="env-foot">
        <button type="button" className="btn btn-sm" onClick={ed.add} disabled={ed.mode === "source"}>
          Add variable
        </button>
        <span className="env-hint">
          Sealed values are encrypted in the vault, like passwords. Others are stored with the {where} as plain text.
        </span>
      </div>
    </section>
  );
}
