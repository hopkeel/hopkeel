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

/** The core refused a field's value (a name, a taken name, a key's text, a current passphrase, a jump route): inline
 * only, never a toast.
 * Conflict is not here: it is also "the vault changed meanwhile", a failure. Core gives a taken name its own kind,
 * NameTaken, so this never reads the message. */
const FIELD_KINDS: ReadonlySet<string> = new Set([
  "InvalidInput",
  "InvalidKey",
  "JumpCycle",
  "NameTaken",
  "WrongPassphrase",
]);

/** At most this many names in a toast; past it, "and <n> more" takes the last place. */
const NAMED = 3;

/** "a", "a and b", "a, b and c", "a, b and 10 more". */
export function names(list: readonly string[]): string {
  const shown = list.length > NAMED ? [...list.slice(0, NAMED - 1), `${list.length - (NAMED - 1)} more`] : [...list];
  const last = shown.pop() ?? "";
  return shown.length ? `${shown.join(", ")} and ${last}` : last;
}

/** A bulk run where `failed` (names) of `total` failed: "Moved 3 of 5; couldn't move web-2 and web-4: <reason>", or
 * "Couldn't move web-1 and web-2: <reason>" when none went through. */
export function partly(done: string, verb: string, total: number, failed: readonly string[], reason: unknown): string {
  const went = total - failed.length;
  const head = went ? `${done} ${went} of ${total}; couldn't` : "Couldn't";
  return `${head} ${verb} ${names(failed)}: ${oneLine(errText(reason))}`;
}

/** A failed save: toasts "<fail>: <reason>" unless the core refused a field's value. Returns the whole error text for
 * the inline error. */
export function toastFailed(fail: string, e: unknown): string {
  const text = errText(e);
  if (!(isAppError(e) && FIELD_KINDS.has(e.kind))) toast(`${fail}: ${oneLine(text)}`, true);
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
