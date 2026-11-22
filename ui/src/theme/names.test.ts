import { expect, it } from "vitest";
import tokens from "./tokens.css?raw";

// Inter's contextual alternates turn an "x" between digits into "×": a host named "MI300x1" showed as "MI300×1".
// Typed names show everywhere (rows, tree, tabs, rail, flyovers, palette, dialogs, Keychain, vaults), so it is off
// once, on body (font-feature-settings inherits, into fields too).
it("names render as typed everywhere: no contextual alternates, set once on body", () => {
  const body = /\nbody \{[^}]*\}/.exec(tokens)?.[0] ?? "";
  expect(body).toContain('font-feature-settings: "calt" 0;');
  expect(tokens.match(/"calt" 0/g)).toHaveLength(1);
});
