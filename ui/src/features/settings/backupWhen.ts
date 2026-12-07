// Plan 0.2 T3: how a backup's time reads (boards SafetyBackups, SafetyRestoreLocked), and the note a restore leaves
// for the lock screen across the page reload that follows it.

const DAY_MS = 24 * 60 * 60 * 1000;
const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();

/** "Today, 7 Dec", "Yesterday, 6 Dec", "Friday, 5 Dec". */
export function backupDay(at: number, now: Date = new Date()): string {
  const d = new Date(at * 1000);
  const date = d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
  const ago = Math.round((midnight(now) - midnight(d)) / DAY_MS);
  const name = ago === 0 ? "Today" : ago === 1 ? "Yesterday" : d.toLocaleDateString(undefined, { weekday: "long" });
  return `${name}, ${date}`;
}

/** The first backup dated after today (a clock that was wrong when it was made), if any. */
export function datedAhead(list: readonly { at: number }[], now: Date = new Date()): number | null {
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();
  return list.find((b) => b.at * 1000 >= tomorrow)?.at ?? null;
}

/** "5 Dec 2027": with the year, for a date that may be far off. */
export const backupFullDate = (at: number): string =>
  new Date(at * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });

/** "09:14". */
export const backupTime = (at: number): string =>
  new Date(at * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

/** "5 Dec". */
export const backupDate = (at: number): string =>
  new Date(at * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" });

const RESTORED = "hopkeel-restored";

/** After a restore, before the reload: the lock screen says which backup is back. Session storage, so a new window
 * doesn't repeat it. */
export function markRestored(at: number): void {
  try {
    sessionStorage.setItem(RESTORED, String(at));
  } catch {
    // Storage refused: the lock screen just doesn't say it.
  }
}

/** The restored backup's time, until `clearRestored` (a successful unlock). */
export function restoredNote(): number | null {
  try {
    const v = sessionStorage.getItem(RESTORED);
    const n = Number(v);
    return v !== null && Number.isInteger(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}

export function clearRestored(): void {
  try {
    sessionStorage.removeItem(RESTORED);
  } catch {
    // Nothing to clear.
  }
}
