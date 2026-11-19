export type ThemeChoice = "system" | "light" | "dark";
const KEY = "hopline.theme";
const dark = typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: dark)") : null;
let choice: ThemeChoice = "system";

function apply() {
  const resolved = choice === "system" ? (dark && !dark.matches ? "light" : "dark") : choice;
  document.documentElement.setAttribute("data-theme", resolved);
}
dark?.addEventListener?.("change", apply);

export const getTheme = () => choice;
const listeners = new Set<() => void>();
/** Subscribes to theme changes (for useSyncExternalStore); returns the unsubscribe. */
export const onTheme = (f: () => void) => {
  listeners.add(f);
  return () => void listeners.delete(f);
};

/** Applies the choice (system = follow the OS) and remembers it. */
export function setTheme(t: ThemeChoice) {
  choice = t;
  apply();
  listeners.forEach((f) => f());
  try {
    localStorage.setItem(KEY, t);
  } catch {
    /* private mode: not persisted */
  }
}

export function initTheme() {
  let t: string | null = null;
  try {
    t = localStorage.getItem(KEY);
  } catch {
    /* ignore */
  }
  setTheme(t === "light" || t === "dark" ? t : "system");
}
