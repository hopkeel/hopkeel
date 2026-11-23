import { useId, useState, type ClipboardEvent } from "react";
import { commands, type EnvOwner } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { type EnvRow, cellPasteNote, copyable, mergePaste, pasteNote, rowError } from "./envRows";
import { envFileText, parseEnvText } from "./envText";
import { copyText } from "../../../app/clipboard";
import { InfoTip } from "../../../app/InfoTip";
import { EnvPasteDialog } from "./EnvPasteDialog";
import { EnvRowView } from "./EnvVarRow";
import { BlockedHint } from "../common";
import type { EnvEditor } from "./useEnvEditor";
import "./env.css";

export type InheritedVar = { name: string; value: string | null; sealed: boolean; from: string };

/**
 * The editors' Environment section (Task E, e1; P94, P100, P101): a Name/Value table, with Paste .env… and Copy as
 * .env (plain values only) for .env text. Inherited
 * variables show dimmed and read-only; adding the same name overrides one. A sealed value stays masked: it is never
 * sent to the webview, the backend copies it (copy_env_value), and the user changes it by typing a new one.
 */
export function EnvSection({
  ed,
  owner,
  inherited,
  where,
  secretWhy = null,
}: Readonly<{
  ed: EnvEditor;
  owner: EnvOwner | null;
  inherited: readonly InheritedVar[];
  where: "host" | "folder";
  /** Why sealed values can't be set, replaced or removed here (the admin-only rule), null when they can. */
  secretWhy?: string | null;
}>) {
  const headId = useId();
  const whyId = useId();
  const { rows, setRows, setNote } = ed;
  const [pasting, setPasting] = useState(false);
  // The note a sealed Copy set: it carries the secret-mark tip while it is still the note shown (P102).
  const [secretNote, setSecretNote] = useState<string | null>(null);
  const own = new Set(rows.map((r) => r.name));
  const inh = inherited.filter((v) => !own.has(v.name));
  const patch = (id: string, p: Partial<EnvRow>) => setRows(rows.map((r) => (r.id === id ? { ...r, ...p } : r)));

  const actions = {
    patch,
    remove: (id: string) => setRows(rows.filter((r) => r.id !== id)),
    copy(r: EnvRow) {
      if (!owner || !copyable(r)) return;
      commands.copyEnvValue(owner, r.name).then(
        () => {
          const note = `Copied ${r.name} · clears in 30 s`;
          setNote(note);
          setSecretNote(note);
        },
        (e: unknown) => setNote(errText(e)),
      );
    },
    seal(r: EnvRow) {
      if (!r.sealed) {
        // Unsealed and sealed again with nothing typed: the stored secret stays.
        patch(r.id, { sealed: true, unseal: false, ...(r.value === "" && r.keep ? { value: null } : {}) });
        if (r.saved !== undefined && !r.keep)
          setNote("Earlier versions in the vault's history still contain the old value.");
        return;
      }
      // A stored sealed value never comes back: unsealing starts an empty plain value to type.
      // `unseal` tells core this is the user's choice; without it core keeps a sealed name sealed.
      patch(r.id, { sealed: false, value: r.value ?? "", unseal: true });
      if (r.value === null) setNote(`Type a plain value for ${r.name}`);
    },
    /** Multi-line text pasted into any cell becomes one row per variable. */
    paste(id: string, e: ClipboardEvent<HTMLInputElement>) {
      const text = e.clipboardData.getData("text");
      if (!/\r?\n/.test(text.trim())) return;
      e.preventDefault();
      const m = mergePaste(rows, parseEnvText(text), id);
      setRows(m.rows);
      setNote(cellPasteNote(m));
    },
  };

  /** Plain variables as .env text; a sealed one only as a comment naming it (P101). */
  function copyAsEnv() {
    const named = rows.filter((r) => r.name);
    const sealed = named.filter((r) => r.sealed).length;
    const plain = named.length - sealed;
    copyText(envFileText(named)).then(
      () =>
        setNote(
          [`Copied ${plain} ${plain === 1 ? "variable" : "variables"}`, sealed && `${sealed} sealed not included`]
            .filter(Boolean)
            .join(" · "),
        ),
      () => setNote("Copy failed."),
    );
  }

  return (
    <section className="env-sec sec-card" aria-labelledby={headId}>
      <div className="env-head sec-head">
        <h3 id={headId}>Environment</h3>
      </div>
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
        {rows.map((r, i) => (
          <EnvRowView
            key={r.id}
            row={r}
            n={i + 1}
            error={rowError(r, rows)}
            act={actions}
            held={secretWhy ? { id: whyId, reason: secretWhy } : undefined}
          />
        ))}
      </div>
      <p role="status" className="env-note">
        {ed.note}
        {ed.note !== "" && ed.note === secretNote && (
          <InfoTip label="Marked as secret">
            Marked as secret so clipboard history skips it. Tools that ignore that mark may still keep a copy.
          </InfoTip>
        )}
      </p>
      <div className="env-foot">
        <div className="env-acts">
          <button type="button" className="btn btn-sm" onClick={ed.add}>
            Add variable
          </button>
          <button type="button" className="btn btn-sm" onClick={() => setPasting(true)}>
            Paste .env…
          </button>
          <button type="button" className="btn btn-sm" onClick={copyAsEnv} disabled={rows.length === 0}>
            Copy as .env
          </button>
        </div>
        <BlockedHint id={whyId} reason={secretWhy} />
        <p className="env-hint">
          {`Sealed values are encrypted in the vault, like passwords. Others are stored with the ${where} as plain text.`}
        </p>
      </div>
      {pasting && (
        <EnvPasteDialog
          rows={rows}
          onAdd={(m) => {
            setRows(m.rows);
            setNote(pasteNote(m));
            setPasting(false);
          }}
          onClose={() => setPasting(false)}
        />
      )}
    </section>
  );
}
