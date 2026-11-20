import { expect, it } from "vitest";
import motion from "./motion.css?raw";
import tokens from "./tokens.css?raw";

it("the motion tokens hold the P90 values", () => {
  for (const decl of [
    "--motion-fast: 120ms;",
    "--motion-base: 180ms;",
    "--motion-slow: 240ms;",
    "--ease-out: cubic-bezier(0.2, 0.8, 0.2, 1);",
    "--ease-in: ease-in;",
  ])
    expect(tokens).toContain(decl);
});

it("reduced motion: every token is at most 100 ms, and movement is only declared under no-preference", () => {
  const reduced = motion.slice(motion.indexOf("@media (prefers-reduced-motion: reduce)"));
  for (const t of ["fast", "base", "slow"]) expect(reduced).toContain(`--motion-${t}: 100ms;`);
  expect(reduced).toContain("transition-property: opacity, color, background-color, border-color !important;");
  // Outside the no-preference block, no rule sets a transform (an at-rest or reduced-motion movement).
  const still = motion.replace(/@media \(prefers-reduced-motion: no-preference\) \{[\s\S]*?\n\}/, "");
  expect(still.replace(/@keyframes[\s\S]*?\n\}/g, "")).not.toMatch(/^\s*transform:/m);
});

it("every transition in the app is timed by a token, so reduced motion caps it at 100 ms", () => {
  const sheets = import.meta.glob<string>("../**/*.css", { query: "?raw", import: "default", eager: true });
  const literal = Object.entries(sheets).flatMap(([file, css]) =>
    [...css.matchAll(/transition(?:-duration)?:([^;]*);/g)]
      .filter(([, value]) =>
        [...(value ?? "").matchAll(/(\d*\.?\d+)(ms|s)\b/g)].some(
          ([, n, u]) => Number(n) * (u === "s" ? 1000 : 1) > 100,
        ),
      )
      .map(([decl]) => `${file}: ${decl}`),
  );
  expect(literal).toEqual([]);
});
