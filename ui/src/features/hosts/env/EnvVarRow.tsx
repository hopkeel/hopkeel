import { useId, type ClipboardEvent } from "react";
import { Icon, IconButton } from "../../../app/icons";
import { type EnvRow, copyable } from "./envRows";

type Act = {
  patch: (id: string, p: Partial<EnvRow>) => void;
  remove: (id: string) => void;
  copy: (r: EnvRow) => void;
  seal: (r: EnvRow) => void;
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

/** One own variable: Name, Value (masked while sealed: type a new one to replace it), Seal toggle, Remove. */
export function EnvRowView({
  row: r,
  n,
  error,
  act,
  held,
}: Readonly<{ row: EnvRow; n: number; error: string | null; act: Act; held?: { id: string; reason: string } }>) {
  const errId = useId();
  const sealId = useId();
  // A new value that sealed itself (its name looks secret): saving it would add one, so the reason shows here.
  const selfSealed = !!held && r.sealed && !r.keep;
  // The admin-only rule (`held`: its hint's id): no sealed value set, replaced, unsealed or removed.
  const locked = held && r.keep ? held.id : undefined;
  const why = held ? held.id : undefined;
  const who = r.name || `row ${n}`;
  const valueLabel = r.name ? `Value of ${r.name}` : `Value, row ${n}`;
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
          <input
            className="mono"
            type={r.sealed ? "password" : "text"}
            aria-label={r.sealed ? `${valueLabel}, sealed` : valueLabel}
            // A stored sealed value never reaches the webview: the field is empty, and typing replaces it.
            placeholder={r.sealed && r.value === null ? "••••" : undefined}
            spellCheck={false}
            autoComplete={r.sealed ? "new-password" : "off"}
            value={r.value ?? ""}
            disabled={!!locked && r.sealed}
            aria-describedby={locked && r.sealed ? locked : selfSealed ? sealId : undefined}
            onChange={(e) =>
              act.patch(r.id, { value: e.target.value === "" && r.keep && r.sealed ? null : e.target.value })
            }
            onPaste={(e) => act.paste(r.id, e)}
          />
          {copyable(r) && <IconButton icon="copy" label={`Copy ${who}`} onClick={() => act.copy(r)} />}
        </span>
        <span role="cell">
          <IconButton
            icon={r.sealed ? "lock" : "unlock"}
            label={`${r.sealed ? "Unseal" : "Seal"} ${who}`}
            aria-pressed={r.sealed}
            className="env-lock"
            disabled={!!why}
            aria-describedby={why}
            onClick={() => act.seal(r)}
          />
        </span>
        <span role="cell">
          <IconButton
            icon="remove"
            label={`Remove ${who}`}
            disabled={!!locked}
            aria-describedby={locked}
            onClick={() => act.remove(r.id)}
          />
        </span>
      </div>
      <RowError id={errId} text={error} />
      <RowError id={sealId} text={selfSealed ? (held?.reason ?? null) : null} />
    </>
  );
}
