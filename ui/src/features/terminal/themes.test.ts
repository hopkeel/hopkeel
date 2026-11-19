import { describe, expect, it } from "vitest";
import { THEMES, THEME_IDS, isThemeSetting, resolveTermTheme, type ThemeId } from "./themes";

// WCAG 2 relative luminance and contrast ratio.
const channel = (hex: string, i: number) => {
  const v = parseInt(hex.slice(i, i + 2), 16) / 255;
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
};
const lum = (hex: string) => 0.2126 * channel(hex, 1) + 0.7152 * channel(hex, 3) + 0.0722 * channel(hex, 5);
const contrast = (a: string, b: string) => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);

const ANSI = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

// Entries that coincide with the background family: on a dark ground "black" is a near-background fill, on a light
// ground "white"/"brightWhite" are; programs use them as backgrounds (reverse video, status bars), not as text.
const EXEMPT: Record<ThemeId, readonly string[]> = {
  dark: ["black"],
  dim: ["black"],
  "hc-dark": ["black"],
  light: ["white", "brightWhite"],
  "hc-light": ["white", "brightWhite"],
};
const FG_MIN: Record<ThemeId, number> = { dark: 7, light: 7, dim: 4.5, "hc-dark": 7, "hc-light": 7 };
const ANSI_MIN: Record<ThemeId, number> = { dark: 3, light: 3, dim: 3, "hc-dark": 7, "hc-light": 7 };

describe.each(THEME_IDS)("theme %s", (id) => {
  const t = THEMES[id];
  const bg = t.xterm.background ?? "";

  it("defines every ANSI colour, the cursor pair and the sliders", () => {
    for (const k of [
      ...ANSI,
      "background",
      "foreground",
      "cursor",
      "cursorAccent",
      "selectionBackground",
      "scrollbarSliderBackground",
      "scrollbarSliderHoverBackground",
      "scrollbarSliderActiveBackground",
    ] as const)
      expect(t.xterm[k], k).toMatch(/^#[0-9a-f]{6}$/);
  });

  it(`foreground on background >= ${FG_MIN[id]}:1`, () => {
    expect(contrast(t.xterm.foreground ?? "", bg)).toBeGreaterThanOrEqual(FG_MIN[id]);
  });

  it(`every non-exempt ANSI colour >= ${ANSI_MIN[id]}:1 on the background`, () => {
    const low = ANSI.filter((k) => !EXEMPT[id].includes(k))
      .map((k) => [k, +contrast(t.xterm[k] ?? "", bg).toFixed(2)] as const)
      .filter(([, c]) => c < ANSI_MIN[id]);
    expect(low).toEqual([]);
  });

  it("frame text >= 4.5:1 on the frame background and surface; the frame background is the terminal's", () => {
    const f = t.frame;
    expect(f.bg).toBe(bg);
    for (const fg of [f.fg, f.dim])
      for (const ground of [f.bg, f.surface]) expect(contrast(fg, ground)).toBeGreaterThanOrEqual(4.5);
  });
});

it("resolveTermTheme: host pin, then the Settings default, then the app theme; unknown ids count as unset", () => {
  const rows: [unknown, unknown, "dark" | "light", ThemeId][] = [
    [null, "follow", "dark", "dark"],
    [null, "follow", "light", "light"],
    [null, null, "light", "light"],
    [null, "dim", "light", "dim"],
    ["hc-light", "dim", "dark", "hc-light"],
    ["light", "follow", "dark", "light"],
    ["nope", "hc-dark", "light", "hc-dark"],
    ["default", "follow", "light", "light"], // the pre-Task-26 id is unknown now
    ["toString", "constructor", "dark", "dark"],
    [42, "follow", "light", "light"],
  ];
  for (const [host, def, app, want] of rows) expect(resolveTermTheme(host, def, app), String(host)).toBe(want);
});

it("isThemeSetting accepts follow and the five themes only", () => {
  expect(["follow", ...THEME_IDS].every(isThemeSetting)).toBe(true);
  expect(isThemeSetting("default")).toBe(false);
  expect(isThemeSetting("toString")).toBe(false);
});
