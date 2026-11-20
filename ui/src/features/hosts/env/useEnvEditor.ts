import { useCallback, useState } from "react";
import type { EnvVar } from "../../../bindings";
import { type EnvRow, emptyRow, fromForm, rowError, toForm } from "./envRows";

type Saved = { env: Record<string, EnvVar> } | { error: string };

const comparable = (rows: readonly EnvRow[]) => JSON.stringify(rows.map(({ id: _id, ...r }) => r));
export const ENV_ERROR = "Fix the variables marked in Environment, or remove them.";

/** The Environment section's state: the rows (each carries its own sealed state) and the last status note. */
export function useEnvEditor() {
  const [rows, setRows] = useState<EnvRow[]>([]);
  const [initial, setInitial] = useState("[]");
  const [note, setNote] = useState("");
  // Stable: the editors call it from their load effect.
  const reset = useCallback((env: Partial<Record<string, EnvVar>> | null) => {
    const r = fromForm(env);
    setRows(r);
    setInitial(comparable(r));
    setNote("");
  }, []);

  return {
    rows,
    setRows,
    note,
    setNote,
    dirty: comparable(rows) !== initial,
    reset,
    add: () => setRows([...rows, emptyRow()]),
    /** The variables to save, or why they can't be. */
    saved(): Saved {
      return rows.some((x) => rowError(x, rows)) ? { error: ENV_ERROR } : { env: toForm(rows) };
    },
  };
}
export type EnvEditor = ReturnType<typeof useEnvEditor>;
