import { useId, type ClipboardEvent } from "react";
import { Icon, IconButton } from "../../../app/icons";
import type { EnvRow, VarRow } from "./envRows";
import { parseEnvText } from "./envText";

type Act = {
  patch: (id: string, p: Partial<VarRow>) => void;
  remove: (id: string) => void;
  reveal: (r: VarRow) => void;
  copy: (r: VarRow) => void;
  seal: (r: VarRow) => void;
  paste: (id: string, e: ClipboardEvent<HTMLInputElement>) => void;
};

function RowError({ id, text }: Readonly<{ id: string; text: string | null }>) {
  if (!text) return null;
  return (
    <p id={id} className="env-err">
      <Icon name="alert" />
      {text}
    </p>
  );
}

/** One own variable: Name, Value (masked while sealed), Seal toggle, Remove. */
export function VarRowView({
  row: r,
  n,
  error,
  shown,
  act,
}: Readonly<{ row: VarRow; n: number; error: string | null; shown: string | null; act: Act }>) {
  const errId = useId();
  const who = r.name || `row ${n}`;
  const valueLabel = r.name ? `Value of ${r.name}` : `Value, row ${n}`;
  const valueInput = (value: string) => (
    <input
      className="mono"
      aria-label={valueLabel}
      spellCheck={false}
      autoComplete="off"
      value={value}
      onChange={(e) => act.patch(r.id, { value: e.target.value })}
      onPaste={(e) => act.paste(r.id, e)}
    />
  );
  return (
    <>
      <div role="row" className="env-row">
        <span className="env-dot" aria-hidden="true" />
        <span role="cell">
          <input
            className="mono"
            aria-label={`Name, row ${n}`}
            spellCheck={false}
            autoComplete="off"
            value={r.name}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? errId : undefined}
            onChange={(e) => act.patch(r.id, { name: e.target.value })}
            onPaste={(e) => act.paste(r.id, e)}
          />
        </span>
        <span role="cell" className={r.sealed ? "env-sv" : undefined}>
          {!r.sealed ? (
            valueInput(r.value ?? "")
          ) : shown !== null ? (
            valueInput(shown)
          ) : (
            <span className="env-mask" role="img" aria-label={`${valueLabel}, sealed`}>
              ••••••••
            </span>
          )}
          {r.sealed && (
            <>
              <IconButton
                icon="eye"
                label={`Reveal ${who}`}
                aria-pressed={shown !== null}
                onClick={() => act.reveal(r)}
              />
              <IconButton icon="copy" label={`Copy ${who}`} onClick={() => act.copy(r)} />
            </>
          )}
        </span>
        <span role="cell">
          <IconButton
            icon={r.sealed ? "lock" : "unlock"}
            label={`${r.sealed ? "Unseal" : "Seal"} ${who}`}
            aria-pressed={r.sealed}
            className="env-lock"
            onClick={() => act.seal(r)}
          />
        </span>
        <span role="cell">
          <IconButton icon="remove" label={`Remove ${who}`} onClick={() => act.remove(r.id)} />
        </span>
      </div>
      <RowError id={errId} text={error} />
    </>
  );
}

/** A line Source view couldn't read: kept and marked until fixed or removed. */
export function BadRow({
  row: r,
  n,
  rows,
  setRows,
  remove,
}: Readonly<{
  row: Extract<EnvRow, { kind: "bad" }>;
  n: number;
  rows: readonly EnvRow[];
  setRows: (r: EnvRow[]) => void;
  remove: (id: string) => void;
}>) {
  const errId = useId();
  function edit(text: string) {
    const [e, ...more] = parseEnvText(text);
    const next: EnvRow =
      e?.kind === "var" && more.length === 0
        ? { id: r.id, kind: "var", name: e.name, value: e.value, sealed: false, keep: null }
        : { ...r, text, reason: e?.kind === "bad" ? e.reason : "Not NAME=value" };
    setRows(rows.map((x) => (x.id === r.id ? next : x)));
  }
  return (
    <>
      <div role="row" className="env-row env-bad">
        <span className="env-dot" aria-hidden="true" />
        <span role="cell" className="env-span">
          <input
            className="mono"
            aria-label={`Unreadable line ${n}`}
            spellCheck={false}
            value={r.text}
            aria-invalid="true"
            aria-describedby={errId}
            onChange={(e) => edit(e.target.value)}
          />
        </span>
        <span role="cell">
          <IconButton icon="remove" label={`Remove line ${n}`} onClick={() => remove(r.id)} />
        </span>
      </div>
      <RowError id={errId} text={r.reason} />
    </>
  );
}
