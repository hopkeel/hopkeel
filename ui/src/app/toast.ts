import { create } from "zustand";
import { errText } from "../state/hosts";
import { isAppError } from "./guards";

/** A save's outcome, bottom right (board UsabilitySaveFeedback). Never a notice: the bell and panel never see it. */
export type Toast = { readonly id: number; readonly text: string; readonly failed: boolean };

export const useToasts = create<{ list: readonly Toast[] }>(() => ({ list: [] }));

/** A success leaves after this, or at the next edit; a failure stays longer, until this or dismissed. */
export const OK_MS = 4000;
export const FAIL_MS = 8000;
/** Older toasts give way past this many. */
const MAX = 3;
/** A reason past this is cut: the inline error keeps it whole. */
const SHORT = 120;

let next = 0;

export function toast(text: string, failed = false): void {
  const t: Toast = { id: ++next, text, failed };
  useToasts.setState((s) => ({ list: [...s.list, t].slice(-MAX) }));
}

export const dismissToast = (id: number) => useToasts.setState((s) => ({ list: s.list.filter((t) => t.id !== id) }));

/** The next edit: successes go, failures stay until their time or a dismiss. */
export function clearSaved(): void {
  if (useToasts.getState().list.some((t) => !t.failed))
    useToasts.setState((s) => ({ list: s.list.filter((t) => t.failed) }));
}

/** An error's first line, cut short. */
export function oneLine(text: string): string {
  const line = (text.split("\n")[0] ?? "").trim();
  return line.length > SHORT ? `${line.slice(0, SHORT - 1)}…` : line;
}

/** A failed save: toasts "<fail>: <reason>" unless the core refused a field's value (InvalidInput stays inline only).
 * Returns the whole error text for the inline error. */
export function toastFailed(fail: string, e: unknown): string {
  const text = errText(e);
  if (!(isAppError(e) && e.kind === "InvalidInput")) toast(`${fail}: ${oneLine(text)}`, true);
  return text;
}

/** `attempt`'s result as a toast: `ok` on success, else `toastFailed`. Returns null, or the inline error text. */
export function outcome(r: { readonly error: unknown } | null, ok: string, fail: string): string | null {
  if (!r) {
    toast(ok);
    return null;
  }
  return toastFailed(fail, r.error);
}
