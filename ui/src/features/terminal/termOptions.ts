import type { TerminalForm } from "../../bindings";

export const DEFAULT_FONT = "JetBrains Mono, monospace";
const DEFAULT_SIZE = 14;
const [MIN_SIZE, MAX_SIZE] = [8, 32];

/** Font options from a host's resolved terminal settings; anything unset or invalid gets the default. The theme is
 * resolved separately (`useTermTheme`): unlike these, it follows the app and Settings live. */
export function termOptions(p: Readonly<TerminalForm> | null) {
  const family = p?.font_family?.trim();
  const size = p?.font_size;
  return {
    fontFamily: family ? `${family}, ${DEFAULT_FONT}` : DEFAULT_FONT,
    fontSize: size != null && Number.isFinite(size) ? Math.min(MAX_SIZE, Math.max(MIN_SIZE, size)) : DEFAULT_SIZE,
  };
}
