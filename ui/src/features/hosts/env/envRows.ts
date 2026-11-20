// The Environment table's rows: loaded from and saved to the form, checked, and merged with parsed .env text.
import type { EnvVar } from "../../../bindings";
import { looksSecret } from "./looksSecret";
import { type EnvEntry, NAME_RE, NAME_RULE, SEALED_MARK, lineName, parseEnvText } from "./envText";

/**
 * `value` null: a stored sealed value (`keep`) not replaced. `saved`: the name it was loaded under (the backend copies
 * a sealed value by it). A `bad` row is a line Source view couldn't read.
 */
export type EnvRow =
  | {
      id: string;
      kind: "var";
      name: string;
      value: string | null;
      sealed: boolean;
      keep: string | null;
      saved?: string;
    }
  | {
      id: string;
      kind: "bad";
      text: string;
      reason: string;
      /** The sealed state of the row this line replaced (same name), carried to the row it is fixed into. */
      was?: { sealed: boolean; keep: string | null };
    };
export type VarRow = Extract<EnvRow, { kind: "var" }>;

let seq = 0;
export const rowId = () => `env-${++seq}`;
export const emptyRow = (): VarRow => ({ id: rowId(), kind: "var", name: "", value: "", sealed: false, keep: null });

export const fromForm = (env: Partial<Record<string, EnvVar>> | null): EnvRow[] =>
  Object.entries(env ?? {}).flatMap(([name, x]) =>
    x ? [{ id: rowId(), kind: "var" as const, name, value: x.value, sealed: x.sealed, keep: x.keep, saved: name }] : [],
  );

/** A sealed row whose stored value the backend can copy: saved, unchanged and under its saved name. */
export const copyable = (r: VarRow) => r.sealed && r.value === null && r.keep !== null && r.saved === r.name;

const blank = (r: VarRow) => r.name === "" && r.value === "" && !r.keep;

/** The rows as the save form; a fully empty row is left out. Call only when no row has an error. */
export function toForm(rows: readonly EnvRow[]): Record<string, EnvVar> {
  const out: Record<string, EnvVar> = {};
  for (const r of rows)
    if (r.kind === "var" && !blank(r)) out[r.name] = { value: r.value, sealed: r.sealed, keep: r.keep };
  return out;
}

/** Why `row` can't be saved, or null. */
export function rowError(row: EnvRow, rows: readonly EnvRow[]): string | null {
  if (row.kind === "bad") return row.reason;
  if (blank(row)) return null;
  if (row.name === "") return "Enter a name";
  if (!NAME_RE.test(row.name)) return NAME_RULE;
  // Sealed with nothing to seal, or unsealed from a stored secret with nothing typed: saving would lose it.
  if (row.value === "" && (row.sealed ? !row.keep : !!row.keep)) return "Enter a value or remove the variable";
  const first = rows.find((r) => r.kind === "var" && r.name === row.name);
  return first && first.id !== row.id ? `${row.name} is already set above` : null;
}

export type Merged = { rows: EnvRow[]; added: number; updated: number; sealed: number };

/**
 * Parsed text into the rows. `into`: a paste (`into` is the id of the row pasted into, filled when empty); rows keep
 * their place, a known name gets the new value. `replace`: Source → Table, the text is the whole list, and a row's
 * state (sealed, kept secret) carries over by name. A new value is sealed when its row was, or it looks secret.
 */
export function mergeParsed(
  rows: readonly EnvRow[],
  entries: readonly EnvEntry[],
  how: { into: string } | { replace: true },
): Merged {
  const old = new Map(rows.flatMap((r) => (r.kind === "var" ? [[r.name, r] as const] : [])));
  const out: EnvRow[] = "replace" in how ? [] : [...rows];
  let added = 0;
  let updated = 0;
  let sealed = 0;
  for (const e of entries) {
    if (e.kind === "bad") {
      const prev = old.get(lineName(e.text) ?? "");
      out.push({ id: rowId(), ...e, ...(prev ? { was: { sealed: prev.sealed, keep: prev.keep } } : {}) });
      continue;
    }
    const prev = old.get(e.name);
    if (e.value === SEALED_MARK) {
      if (prev?.sealed) out.push(prev);
      else out.push({ id: rowId(), kind: "bad", text: `${e.name}=${e.value}`, reason: "No sealed value to keep" });
      continue;
    }
    if (prev && prev.value === e.value) {
      if ("replace" in how) out.push(prev);
      continue;
    }
    const seal = (prev?.sealed ?? false) || looksSecret(e.name, e.value);
    if (seal && !prev?.sealed) sealed++;
    const row: VarRow = {
      id: prev?.id ?? rowId(),
      kind: "var",
      name: e.name,
      value: e.value,
      sealed: seal,
      keep: prev?.keep ?? null,
    };
    if ("replace" in how) {
      out.push(row);
      continue;
    }
    const target = out.findIndex((r) => r.kind === "var" && (prev ? r.id === prev.id : r.id === how.into && blank(r)));
    if (prev) updated++;
    else added++;
    if (target >= 0) out[target] = prev ? row : { ...row, id: how.into };
    else out.push(row);
  }
  return { rows: out, added, updated, sealed };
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

/** An unreadable row edited into `text`: a variable when it now reads as one (sealed when the row it replaced was, or
 * when it looks secret; the mark keeps that row's stored secret), else still unreadable with the new reason. */
export function fixBad(r: Extract<EnvRow, { kind: "bad" }>, text: string): EnvRow {
  const [e, ...more] = parseEnvText(text);
  if (e?.kind !== "var" || more.length > 0)
    return { ...r, text, reason: e?.kind === "bad" ? e.reason : "Not NAME=value" };
  const was = r.was;
  if (e.value === SEALED_MARK)
    return was?.sealed && was.keep
      ? { id: r.id, kind: "var", name: e.name, value: null, sealed: true, keep: was.keep }
      : { ...r, text, reason: "No sealed value to keep" };
  const sealed = (was?.sealed ?? false) || looksSecret(e.name, e.value);
  return { id: r.id, kind: "var", name: e.name, value: e.value, sealed, keep: was?.keep ?? null };
}
