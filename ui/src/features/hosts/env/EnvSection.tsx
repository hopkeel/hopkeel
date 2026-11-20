import { useId, type ClipboardEvent } from "react";
import { commands, type EnvOwner } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { type EnvRow, type VarRow, copyable, mergeParsed, pasteNote, rowError } from "./envRows";
import { parseEnvText } from "./envText";
import { BadRow, VarRowView } from "./EnvVarRow";
import type { EnvEditor } from "./useEnvEditor";
import "./env.css";

export type InheritedVar = { name: string; value: string | null; sealed: boolean; from: string };

/**
 * The editors' Environment section (Task E, e1; P94, P100): a Name/Value table or .env Source text. Inherited
 * variables show dimmed and read-only; adding the same name overrides one. A sealed value stays masked: it is never
 * sent to the webview, the backend copies it (copy_env_value), and the user changes it by typing a new one.
 */
export function EnvSection({
  ed,
  owner,
  inherited,
  where,
}: Readonly<{ ed: EnvEditor; owner: EnvOwner | null; inherited: readonly InheritedVar[]; where: "host" | "folder" }>) {
  const headId = useId();
  const { rows, setRows, setNote } = ed;
  const own = new Set(rows.flatMap((r) => (r.kind === "var" ? [r.name] : [])));
  const inh = inherited.filter((v) => !own.has(v.name));
  const patch = (id: string, p: Partial<VarRow>) =>
    setRows(rows.map((r) => (r.id === id && r.kind === "var" ? { ...r, ...p } : r)));

  const actions = {
    patch,
    remove: (id: string) => setRows(rows.filter((r) => r.id !== id)),
    copy(r: VarRow) {
      if (!owner || !copyable(r)) return;
      commands.copyEnvValue(owner, r.name).then(
        () => setNote(`Copied ${r.name} · clears in 30 s`),
        (e: unknown) => setNote(errText(e)),
      );
    },
    seal(r: VarRow) {
      if (!r.sealed) {
        // Unsealed and sealed again with nothing typed: the stored secret stays.
        patch(r.id, { sealed: true, ...(r.value === "" && r.keep ? { value: null } : {}) });
        if (r.saved !== undefined && !r.keep)
          setNote("Earlier versions in the vault's history still contain the old value.");
        return;
      }
      // A stored sealed value never comes back: unsealing starts an empty plain value to type.
      patch(r.id, { sealed: false, value: r.value ?? "" });
      if (r.value === null) setNote(`Type a plain value for ${r.name}`);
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
    <section className="env-sec sec-card" aria-labelledby={headId}>
      <div className="env-head sec-head">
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
              <VarRowView key={r.id} row={r} n={i + 1} error={rowError(r, rows)} act={actions} />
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
          {`Sealed values are encrypted in the vault, like passwords. Others are stored with the ${where} as plain text.`}
        </span>
      </div>
    </section>
  );
}
