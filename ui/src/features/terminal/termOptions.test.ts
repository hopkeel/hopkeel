import { expect, it } from "vitest";
import type { TerminalForm } from "../../bindings";
import { DEFAULT_FONT, THEMES, termOptions } from "./termOptions";

const form = (p: Partial<TerminalForm>): TerminalForm => ({
  theme: null,
  font_family: null,
  font_size: null,
  encoding: null,
  term: null,
  ...p,
});

it("uses the defaults when nothing is set", () => {
  expect(termOptions(null)).toEqual({ fontFamily: DEFAULT_FONT, fontSize: 14, theme: THEMES.default });
  expect(termOptions(form({}))).toEqual(termOptions(null));
});

it("puts the chosen font first and keeps the default as fallback", () => {
  expect(termOptions(form({ font_family: "Fira Code" })).fontFamily).toBe(`Fira Code, ${DEFAULT_FONT}`);
  expect(termOptions(form({ font_family: "   " })).fontFamily).toBe(DEFAULT_FONT);
});

it("clamps the font size to 8..32 and ignores a non-finite one", () => {
  expect(termOptions(form({ font_size: 3 })).fontSize).toBe(8);
  expect(termOptions(form({ font_size: 99 })).fontSize).toBe(32);
  expect(termOptions(form({ font_size: 16 })).fontSize).toBe(16);
  expect(termOptions(form({ font_size: Number.NaN })).fontSize).toBe(14);
});

it("falls back to the default theme for an unknown id", () => {
  expect(termOptions(form({ theme: "default" })).theme).toBe(THEMES.default);
  expect(termOptions(form({ theme: "solarized" })).theme).toBe(THEMES.default);
  expect(termOptions(form({ theme: "toString" })).theme).toBe(THEMES.default);
});
