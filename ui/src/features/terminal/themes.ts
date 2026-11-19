import type { ITheme } from "@xterm/xterm";
import type { CSSProperties } from "react";

/** Hopline's own terminal themes (no third-party schemes). `follow` is a setting, not a theme. */
export type ThemeId = "dark" | "light" | "dim" | "hc-dark" | "hc-light";
export type TermThemeSetting = ThemeId | "follow";
export type AppScheme = "dark" | "light";

type Frame = { bg: string; fg: string; dim: string; line: string; surface: string; accent: string };
export type TermTheme = {
  readonly name: string;
  readonly note: string;
  /** The app token set (status colours, borders, `color-scheme`) the frame takes on (`data-term-scheme`). */
  readonly scheme: AppScheme;
  readonly xterm: Readonly<ITheme>;
  /** `--term-*` custom properties for the terminal's frame and its active tab. */
  readonly frame: Readonly<Frame>;
};

export const THEMES: Readonly<Record<ThemeId, TermTheme>> = {
  // Today's terminal: background, foreground, cursor and sliders kept; frame tokens equal the dark app tokens it used.
  dark: {
    name: "Hopline Dark",
    note: "",
    scheme: "dark",
    xterm: {
      background: "#0b0d10",
      foreground: "#d7dce3",
      cursor: "#5eead4",
      cursorAccent: "#0b0d10",
      selectionBackground: "#2c4a7a",
      black: "#1c2027",
      red: "#f87171",
      green: "#4ade80",
      yellow: "#facc15",
      blue: "#60a5fa",
      magenta: "#e879f9",
      cyan: "#22d3ee",
      white: "#d7dce3",
      brightBlack: "#6b7480",
      brightRed: "#fca5a5",
      brightGreen: "#86efac",
      brightYellow: "#fde047",
      brightBlue: "#93c5fd",
      brightMagenta: "#f0abfc",
      brightCyan: "#67e8f9",
      brightWhite: "#f5f7fa",
      scrollbarSliderBackground: "#626b79",
      scrollbarSliderHoverBackground: "#7d8696",
      scrollbarSliderActiveBackground: "#7d8696",
    },
    frame: { bg: "#0b0d10", fg: "#e6e8ec", dim: "#a3acba", line: "#232831", surface: "#161a20", accent: "#5eead4" },
  },
  light: {
    name: "Hopline Light",
    note: "",
    scheme: "light",
    xterm: {
      background: "#fbfcfd",
      foreground: "#1f2937",
      cursor: "#0f766e",
      cursorAccent: "#fbfcfd",
      selectionBackground: "#c9ddf5",
      black: "#1f2937",
      red: "#b91c1c",
      green: "#15803d",
      yellow: "#8f5200",
      blue: "#1d4ed8",
      magenta: "#a21caf",
      cyan: "#0e7490",
      white: "#d5dae2",
      brightBlack: "#5b6472",
      brightRed: "#dc2626",
      brightGreen: "#16833f",
      brightYellow: "#a15c00",
      brightBlue: "#2563eb",
      brightMagenta: "#c026d3",
      brightCyan: "#0b7f9e",
      brightWhite: "#ffffff",
      scrollbarSliderBackground: "#848d9b",
      scrollbarSliderHoverBackground: "#6b7380",
      scrollbarSliderActiveBackground: "#6b7380",
    },
    frame: { bg: "#fbfcfd", fg: "#161a20", dim: "#4b5563", line: "#d5dae2", surface: "#ffffff", accent: "#0f766e" },
  },
  dim: {
    name: "Dim",
    note: "low contrast",
    scheme: "dark",
    xterm: {
      background: "#1c2027",
      foreground: "#b8c0cc",
      cursor: "#7fc8bd",
      cursorAccent: "#1c2027",
      selectionBackground: "#34405a",
      black: "#2a2f38",
      red: "#d98c8c",
      green: "#8fbf9a",
      yellow: "#d4b46a",
      blue: "#8aa9d6",
      magenta: "#c79ad6",
      cyan: "#7fbfc8",
      white: "#b8c0cc",
      brightBlack: "#7a8291",
      brightRed: "#e6a3a3",
      brightGreen: "#a6d1b0",
      brightYellow: "#e0c789",
      brightBlue: "#a3bde3",
      brightMagenta: "#d6b0e2",
      brightCyan: "#9cd0d7",
      brightWhite: "#d5dbe3",
      scrollbarSliderBackground: "#5a6270",
      scrollbarSliderHoverBackground: "#727b8a",
      scrollbarSliderActiveBackground: "#727b8a",
    },
    frame: { bg: "#1c2027", fg: "#c9d0da", dim: "#98a1ae", line: "#2c323c", surface: "#232831", accent: "#7fc8bd" },
  },
  "hc-dark": {
    name: "High contrast dark",
    note: "",
    scheme: "dark",
    xterm: {
      background: "#000000",
      foreground: "#ffffff",
      cursor: "#ffffff",
      cursorAccent: "#000000",
      selectionBackground: "#1f4f99",
      selectionForeground: "#ffffff",
      black: "#000000",
      red: "#ff6b6b",
      green: "#5bff8f",
      yellow: "#ffe14d",
      blue: "#6cb6ff",
      magenta: "#ff8cff",
      cyan: "#4ff0ff",
      white: "#e6e6e6",
      brightBlack: "#a0a0a0",
      brightRed: "#ff9a9a",
      brightGreen: "#9dffbc",
      brightYellow: "#fff08a",
      brightBlue: "#a8d4ff",
      brightMagenta: "#ffb8ff",
      brightCyan: "#a0f8ff",
      brightWhite: "#ffffff",
      scrollbarSliderBackground: "#a0a0a0",
      scrollbarSliderHoverBackground: "#d0d0d0",
      scrollbarSliderActiveBackground: "#d0d0d0",
    },
    frame: { bg: "#000000", fg: "#ffffff", dim: "#c8c8c8", line: "#5a5a5a", surface: "#111111", accent: "#5eead4" },
  },
  "hc-light": {
    name: "High contrast light",
    note: "",
    scheme: "light",
    xterm: {
      background: "#ffffff",
      foreground: "#000000",
      cursor: "#000000",
      cursorAccent: "#ffffff",
      selectionBackground: "#b3d1ff",
      selectionForeground: "#000000",
      black: "#000000",
      red: "#a10000",
      green: "#005c1a",
      yellow: "#5c4000",
      blue: "#0033b3",
      magenta: "#7a007a",
      cyan: "#00525c",
      white: "#c0c0c0",
      brightBlack: "#4d4d4d",
      brightRed: "#8a0000",
      brightGreen: "#004d16",
      brightYellow: "#4d3500",
      brightBlue: "#002a94",
      brightMagenta: "#660066",
      brightCyan: "#00434b",
      brightWhite: "#ffffff",
      scrollbarSliderBackground: "#6b6b6b",
      scrollbarSliderHoverBackground: "#404040",
      scrollbarSliderActiveBackground: "#404040",
    },
    frame: { bg: "#ffffff", fg: "#000000", dim: "#333333", line: "#8a8a8a", surface: "#f2f2f2", accent: "#0f6b62" },
  },
};
// why: Object.keys widens to string[]; THEMES is a Record<ThemeId, …> literal with exactly these keys.
export const THEME_IDS = Object.keys(THEMES) as readonly ThemeId[];

export const isThemeId = (id: unknown): id is ThemeId =>
  typeof id === "string" && Object.prototype.hasOwnProperty.call(THEMES, id);
export const isThemeSetting = (id: unknown): id is TermThemeSetting => id === "follow" || isThemeId(id);

/**
 * The theme a terminal shows: the host/folder pin, else the Settings default, else follow the app theme.
 * An unknown id at either level counts as unset, so it falls through to the next.
 */
export function resolveTermTheme(hostPref: unknown, settingDefault: unknown, app: AppScheme): ThemeId {
  if (isThemeId(hostPref)) return hostPref;
  if (isThemeId(settingDefault)) return settingDefault;
  return app;
}

/** The frame tokens as inline custom properties. */
export function termFrame(id: ThemeId): CSSProperties {
  const f = THEMES[id].frame;
  // why: React passes custom properties through, but CSSProperties does not declare them.
  return {
    "--term-bg": f.bg,
    "--term-fg": f.fg,
    "--term-dim": f.dim,
    "--term-line": f.line,
    "--term-surface": f.surface,
    "--term-accent": f.accent,
  } as CSSProperties;
}
