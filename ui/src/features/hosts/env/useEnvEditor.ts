import { useCallback, useState } from "react";
import type { EnvVar } from "../../../bindings";
import { type EnvRow, emptyRow, fromForm, mergeParsed, rowError, sealedNote, toForm } from "./envRows";
import { formatEnvText, parseEnvText } from "./envText";

export type EnvMode = "table" | "source";
type Saved = { env: Record<string, EnvVar> } | { error: string };

const text = (rows: readonly EnvRow[]) =>
  [
    formatEnvText(rows.flatMap((r) => (r.kind === "var" && r.name ? [r] : []))),
    ...rows.flatMap((r) => (r.kind === "bad" ? [r.text] : [])),
  ]
    .filter(Boolean)
    .join("\n");
const comparable = (rows: readonly EnvRow[]) => JSON.stringify(rows.map(({ id: _id, ...r }) => r));
export const ENV_ERROR = "Fix the variables marked in Environment, or remove them.";

/** The Environment section's state: rows, Table or Source view, and the last status note. */
export function useEnvEditor() {
  const [rows, setRows] = useState<EnvRow[]>([]);
  const [initial, setInitial] = useState("[]");
  const [mode, setModeState] = useState<EnvMode>("table");
  const [source, setSource] = useState("");
  const [note, setNote] = useState("");
  // What Source view would show for the rows: unedited text means nothing to merge back.
  const fromSource = () => mergeParsed(rows, parseEnvText(source), { replace: true });
  // Stable: the editors call it from their load effect.
  const reset = useCallback((env: Partial<Record<string, EnvVar>> | null) => {
    const r = fromForm(env);
    setRows(r);
    setInitial(comparable(r));
    setModeState("table");
    setNote("");
  }, []);
  const current = () => (mode === "source" && source !== text(rows) ? fromSource().rows : rows);

  return {
    rows,
    setRows,
    mode,
    source,
    setSource,
    note,
    setNote,
    dirty: comparable(current()) !== initial,
    reset,
    setMode(m: EnvMode) {
      if (m === mode) return;
      if (m === "source") setSource(text(rows));
      else if (source !== text(rows)) {
        const merged = fromSource();
        setRows(merged.rows);
        setNote(sealedNote(merged.sealed));
      }
      setModeState(m);
    },
    add: () => setRows([...rows, emptyRow()]),
    /** The variables to save, or why they can't be. */
    saved(): Saved {
      const r = current();
      if (!r.some((x) => rowError(x, r))) return { env: toForm(r) };
      // The marks are in Table view.
      setRows(r);
      setModeState("table");
      return { error: ENV_ERROR };
    },
  };
}
export type EnvEditor = ReturnType<typeof useEnvEditor>;
