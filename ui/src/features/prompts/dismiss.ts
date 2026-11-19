import { useUi } from "../../state/ui";

/**
 * Connect attempts the user cancelled (task R): their open prompts close and later ones are dropped, since the backend
 * has already forgotten them. shortcut: one id per cancel is kept until the vault locks; prune if cancels ever run in
 * bulk.
 */
const cancelled = new Set<string>();
// A lock ends every attempt, so none of these ids can come back.
useUi.subscribe((s, p) => s.locks !== p.locks && cancelled.clear());
const listeners = new Set<(attempt: string) => void>();

export function dismissAttempt(attempt: string) {
  cancelled.add(attempt);
  for (const f of listeners) f(attempt);
}

export const isDismissed = (attempt: string | null | undefined) => attempt != null && cancelled.has(attempt);

/** Calls `f` with each attempt cancelled from now on; returns the unsubscribe. */
export function onDismiss(f: (attempt: string) => void) {
  listeners.add(f);
  return () => void listeners.delete(f);
}
