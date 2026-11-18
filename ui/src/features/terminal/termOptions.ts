import type { ITheme } from "@xterm/xterm";
import type { TerminalForm } from "../../bindings";

export const DEFAULT_FONT = "JetBrains Mono, monospace";
const DEFAULT_SIZE = 14;
const [MIN_SIZE, MAX_SIZE] = [8, 32];

/**
 * Named terminal themes. Only `default` for now: a light xterm would sit inside the dark terminal frame
 * (`.tv`, its padding and the connecting/closed overlays all use `--terminal-bg`).
 */
export const THEMES = {
  // The terminal is dark in both app themes, so its own scrollbar slider uses the dark --scroll-thumb values.
  default: {
    background: "#0B0D10",
    foreground: "#D7DCE3",
    cursor: "#5EEAD4",
    scrollbarSliderBackground: "#626b79",
    scrollbarSliderHoverBackground: "#7d8696",
    scrollbarSliderActiveBackground: "#7d8696",
  },
} as const satisfies Record<string, ITheme>;
type ThemeId = keyof typeof THEMES;
export const THEME_IDS = Object.keys(THEMES);

const isThemeId = (id: string): id is ThemeId => Object.prototype.hasOwnProperty.call(THEMES, id);

/** xterm options from a host's resolved terminal settings; anything unset or invalid gets the default. */
export function termOptions(p: Readonly<TerminalForm> | null) {
  const family = p?.font_family?.trim();
  const size = p?.font_size;
  const theme = p?.theme;
  return {
    fontFamily: family ? `${family}, ${DEFAULT_FONT}` : DEFAULT_FONT,
    fontSize: size != null && Number.isFinite(size) ? Math.min(MAX_SIZE, Math.max(MIN_SIZE, size)) : DEFAULT_SIZE,
    theme: theme && isThemeId(theme) ? THEMES[theme] : THEMES.default,
  };
}
