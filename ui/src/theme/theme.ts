export type ThemeChoice = "system" | "light" | "dark";
const KEY = "hopline.theme";

/** Applies the choice (system = follow the OS) and remembers it. */
export function setTheme(t: ThemeChoice) {
  if (t === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.setAttribute("data-theme", t);
  try { localStorage.setItem(KEY, t); } catch { /* private mode: not persisted */ }
}

export function initTheme() {
  let t: string | null = null;
  try { t = localStorage.getItem(KEY); } catch { /* ignore */ }
  setTheme(t === "light" || t === "dark" ? t : "system");
}
