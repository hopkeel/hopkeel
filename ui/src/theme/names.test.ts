import { expect, it } from "vitest";
import tokens from "./tokens.css?raw";

// Inter's contextual alternates turn an "x" between digits into "×": a host named "MI300x1" showed as "MI300×1".
it("user-entered names (host rows, tree, tab titles, breadcrumb, fields) render as typed: no contextual alternates", () => {
  const rule = /([^{}]+)\{\s*font-feature-settings:\s*"calt" 0;\s*\}/.exec(tokens);
  expect(rule).not.toBeNull();
  for (const sel of [".ht-name", ".ti-label", ".tab-name", ".crumbs", ".rn-t", "input", "textarea"])
    expect(rule?.[1]).toContain(sel);
});
