import { IS_MAC } from "./platform";

type Keys = Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">;

/** ⌘ on macOS, Ctrl elsewhere, with Shift exactly as asked and no Alt. */
const primary = (e: Keys, shift: boolean) =>
  (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && e.shiftKey === shift && !e.altKey;

// A-06: these take Shift (or a key no shell binds), so plain Ctrl+N and Ctrl+E still reach the terminal.
/** Ctrl+Shift+N (⌘⇧N): New host. */
export const isNewHostShortcut = (e: Keys) => e.key.toLowerCase() === "n" && primary(e, true);
/** Ctrl+, (⌘,): Settings. */
export const isSettingsShortcut = (e: Keys) => e.key === "," && primary(e, false);
/** Ctrl+Shift+E (⌘⇧E): Browse files for this host. */
export const isBrowseFilesShortcut = (e: Keys) => e.key.toLowerCase() === "e" && primary(e, true);

/** Ctrl+Shift+B (⌘⇧B): collapse or expand the left tab bar (plain Ctrl+B still reaches the shell, tmux's prefix). */
export const isBarShortcut = (e: Keys) => e.key.toLowerCase() === "b" && primary(e, true);

/** Every app shortcut as [action, Windows and Linux, macOS]: Settings › General lists them, the palette shows one. */
export const SHORTCUTS = [
  ["Search or connect", "Ctrl+K", "⌘K"],
  ["New host", "Ctrl+Shift+N", "⌘⇧N"],
  ["Settings", "Ctrl+,", "⌘,"],
  ["Browse files for this host", "Ctrl+Shift+E", "⌘⇧E"],
  ["Close tab", "Ctrl+W", "⌘W"],
  ["Show Hosts", "Ctrl+1", "⌘1"],
  ["Next tab", "Ctrl+Tab", "Ctrl+Tab"],
  ["Toggle rail", "Ctrl+Alt+I", "⌘I"],
  ["Collapse or expand the tab bar", "Ctrl+Shift+B", "⌘⇧B"],
  ["Find in terminal", "Ctrl+Shift+F", "⌘F"],
  ["Focus the editor", "F6", "F6"],
  ["Focus next pane", "Alt+←↑→↓", "Alt+←↑→↓"],
] as const;

type Action = (typeof SHORTCUTS)[number][0];
/** The action's shortcut on this platform. */
export const keyOf = (action: Action) => {
  const row = SHORTCUTS.find((r) => r[0] === action);
  return row ? row[IS_MAC ? 2 : 1] : "";
};
