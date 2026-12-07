// The page's own settings (`localStorage`, every key Hopkeel writes starts "hopkeel."): a reset keeps them with the
// data it sets aside, and Undo puts them back (owner SS-R2).
const OURS = "hopkeel.";

/** Every Hopkeel key as one JSON object, for `resetComputer`. */
export function takePagePrefs(): string {
  const out: Record<string, string> = {};
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i);
    const v = k?.startsWith(OURS) ? localStorage.getItem(k) : null;
    if (k && v !== null) out[k] = v;
  }
  return JSON.stringify(out);
}

/** After a reset: the page starts as if newly installed. */
export function clearPagePrefs(): void {
  const keys: string[] = [];
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i);
    if (k?.startsWith(OURS)) keys.push(k);
  }
  for (const k of keys) localStorage.removeItem(k);
}

/** After Undo: what `takePagePrefs` saved. Anything but a Hopkeel key with a string value is skipped. */
export function restorePagePrefs(saved: string | null): void {
  if (!saved) return;
  let parsed: unknown;
  try {
    parsed = JSON.parse(saved);
  } catch {
    return;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
  clearPagePrefs();
  for (const [k, v] of Object.entries(parsed))
    if (k.startsWith(OURS) && typeof v === "string") localStorage.setItem(k, v);
}
