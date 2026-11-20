// The Environment table's rows: loaded from and saved to the form, checked, and merged with pasted .env text.
import type { EnvVar } from "../../../bindings";
import { looksSecret } from "./looksSecret";
import { type EnvEntry, NAME_RE, NAME_RULE } from "./envText";

/**
 * One variable. `value` null: a stored sealed value (`keep`) not replaced. `saved`: the name it was loaded under (the
 * backend copies a sealed value by it). `unseal`: set only by the Unseal toggle, so core lets it turn plain (P100).
 */
export type EnvRow = {
  id: string;
  name: string;
  value: string | null;
  sealed: boolean;
  keep: string | null;
  saved?: string;
  unseal?: boolean;
};

let seq = 0;
export const rowId = () => `env-${++seq}`;
export const emptyRow = (): EnvRow => ({ id: rowId(), name: "", value: "", sealed: false, keep: null });

export const fromForm = (env: Partial<Record<string, EnvVar>> | null): EnvRow[] =>
  Object.entries(env ?? {}).flatMap(([name, x]) =>
    x ? [{ id: rowId(), name, value: x.value, sealed: x.sealed, keep: x.keep, saved: name }] : [],
  );

/** A sealed row whose stored value the backend can copy: saved, unchanged and under its saved name. */
export const copyable = (r: EnvRow) => r.sealed && r.value === null && r.keep !== null && r.saved === r.name;

const blank = (r: EnvRow) => r.name === "" && r.value === "" && !r.keep;

/** The rows as the save form; a fully empty row is left out. Call only when no row has an error. */
export function toForm(rows: readonly EnvRow[]): Record<string, EnvVar> {
  const out: Record<string, EnvVar> = {};
  for (const r of rows)
    if (!blank(r))
      out[r.name] = { value: r.value, sealed: r.sealed, keep: r.keep, unseal: !r.sealed && r.unseal === true };
  return out;
}

/** Why `row` can't be saved, or null. */
export function rowError(row: EnvRow, rows: readonly EnvRow[]): string | null {
  if (blank(row)) return null;
  if (row.name === "") return "Enter a name";
  if (!NAME_RE.test(row.name)) return NAME_RULE;
  // Sealed with nothing to seal, or unsealed from a stored secret with nothing typed: saving would lose it.
  if (row.value === "" && (row.sealed ? !row.keep : !!row.keep)) return "Enter a value or remove the variable";
  const first = rows.find((r) => r.name === row.name);
  return first && first.id !== row.id ? `${row.name} is already set above` : null;
}

export type BadLine = { line: number; text: string; reason: string };
export type Merged = { rows: EnvRow[]; added: number; updated: number; sealed: number; bad: BadLine[] };

/**
 * Pasted .env text into the rows. A known name gets the new value in place; a new one fills the empty row `into` (a
 * paste into a blank cell) or is appended. A new value is sealed when its row was, or it looks secret. Unreadable
 * lines are not added; they come back in `bad`.
 */
export function mergePaste(rows: readonly EnvRow[], entries: readonly EnvEntry[], into?: string): Merged {
  const out: EnvRow[] = [...rows];
  const m: Merged = { rows: out, added: 0, updated: 0, sealed: 0, bad: [] };
  for (const e of entries) {
    if (e.kind === "bad") {
      m.bad.push({ line: e.line, text: e.text, reason: e.reason });
      continue;
    }
    const at = out.findIndex((r) => r.name === e.name);
    const prev = out[at];
    if (prev && prev.value === e.value) continue;
    const seal = (prev?.sealed ?? false) || looksSecret(e.name, e.value);
    if (seal && !prev?.sealed) m.sealed++;
    if (prev) {
      out[at] = { ...prev, value: e.value, sealed: seal, unseal: seal ? false : prev.unseal };
      m.updated++;
      continue;
    }
    const row: EnvRow = { id: rowId(), name: e.name, value: e.value, sealed: seal, keep: null };
    const empty = out.findIndex((r) => r.id === into && blank(r));
    if (empty >= 0) out[empty] = { ...row, id: into ?? row.id };
    else out.push(row);
    m.added++;
  }
  return m;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
export const sealedNote = (n: number) =>
  n ? `Sealed ${plural(n, "value that looks", "values that look")} secret` : "";

/** "Added 4 variables from pasted text · Updated 1 · Sealed 1 value that looks secret". */
export const pasteNote = (m: Merged) =>
  [
    m.added && `Added ${plural(m.added, "variable", "variables")} from pasted text`,
    m.updated && `Updated ${m.updated}`,
    sealedNote(m.sealed),
  ]
    .filter(Boolean)
    .join(" · ");

/** A paste into a cell shows no list, so its note counts the unreadable lines (P101: none dropped silently). */
export const cellPasteNote = (m: Merged) =>
  [pasteNote(m), m.bad.length && `${plural(m.bad.length, "line", "lines")} not read (Paste .env… lists them)`]
    .filter(Boolean)
    .join(" · ");

/** The Paste .env… dialog's preview: "Adds 5 · updates 1 · seals 2". */
export const previewText = (m: Merged) =>
  [m.added && `Adds ${m.added}`, m.updated && `updates ${m.updated}`, m.sealed && `seals ${m.sealed}`]
    .filter(Boolean)
    .join(" · ") || "Nothing to add yet";
