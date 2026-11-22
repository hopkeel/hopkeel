import { useEffect, useId } from "react";
import { useShallow } from "zustand/react/shallow";
import { visible } from "../../app/remoteText";
import { useSnippets } from "../../state/snippets";
import { InheritRow, levelName, type Inherited, type Level } from "./common";

/** The editor's two fields: a snippet, or None (`no_startup_snippet`), or neither to inherit. */
export type RunOnConnect = { startup_snippet: string | null; no_startup_snippet?: boolean };

const NONE = "none";

/** Like core: the nearest folder setting a snippet or None decides; value null means None. */
export function inheritedSnippet(chain: Level[]): Inherited<string | null> {
  for (const l of [...chain].reverse()) {
    // None first: both at one level (a clean merge) means None, as core resolves it.
    if (l.s.no_startup_snippet) return { value: null, from: levelName(l.path) };
    if (l.s.startup_snippet) return { value: l.s.startup_snippet, from: levelName(l.path) };
  }
  return null;
}

/** Run on connect (P96): a snippet written once after the shell opens. Inherit, None, or one of this vault's snippets. */
export function RunOnConnectRow({
  vaultId,
  value,
  chain,
  onChange,
}: Readonly<{ vaultId: string | null; value: RunOnConnect; chain: Level[]; onChange: (v: RunOnConnect) => void }>) {
  const hint = useId();
  const snippets = useSnippets(useShallow((s) => s.snippets.filter((x) => x.vault_id === vaultId)));
  useEffect(() => void useSnippets.getState().refresh(), []);
  const label = (id: string | null) =>
    id === null ? "None" : (snippets.find((s) => s.id === id)?.label ?? "Unknown snippet");
  const inh = inheritedSnippet(chain);
  const inherited = inh && { value: label(inh.value), from: inh.from };
  const own = value.startup_snippet !== null || !!value.no_startup_snippet;
  const choice = value.no_startup_snippet ? NONE : (value.startup_snippet ?? "");
  const chosen = value.no_startup_snippet ? undefined : snippets.find((s) => s.id === value.startup_snippet);
  return (
    <InheritRow
      label="Run on connect"
      own={own}
      inherited={inherited}
      reset={() => onChange({ startup_snippet: null, no_startup_snippet: false })}
    >
      <select
        aria-label="Run on connect"
        aria-describedby={hint}
        value={choice}
        onChange={(e) =>
          onChange({
            startup_snippet: e.target.value && e.target.value !== NONE ? e.target.value : null,
            no_startup_snippet: e.target.value === NONE,
          })
        }
      >
        <option value="">{inherited ? `Inherit: ${inherited.value} (from ${inherited.from})` : "Inherit: none"}</option>
        <option value={NONE}>None</option>
        {snippets.map((s) => (
          <option key={s.id} value={s.id}>
            {s.label}
          </option>
        ))}
      </select>
      <p id={hint} className="hint dim small">
        Runs once after the shell opens. A snippet with blanks asks first.
      </p>
      {/* Choosing a snippet approves it on this device (Task 20 review N4): what it types is shown first,
          blanks as written, control and invisible characters made visible. */}
      {chosen && (
        <pre className="roc-body" aria-label="Command that runs">
          {visible(chosen.body)}
        </pre>
      )}
    </InheritRow>
  );
}
