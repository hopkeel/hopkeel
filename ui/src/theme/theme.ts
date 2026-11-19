export type ThemeChoice = "system" | "light" | "dark";
const KEY = "hopline.theme";
const dark = typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: dark)") : null;
let choice: ThemeChoice = "system";

/** The theme in effect: the choice, or for System the OS's current scheme. */
export const resolvedTheme = (): "light" | "dark" =>
  choice === "system" ? (dark && !dark.matches ? "light" : "dark") : choice;
function apply() {
  document.documentElement.setAttribute("data-theme", resolvedTheme());
}
// An OS flip under System changes the resolved theme, so subscribers (terminals following it) hear about it too.
dark?.addEventListener?.("change", () => {
  apply();
  listeners.forEach((f) => f());
});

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
