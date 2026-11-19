import { expect, it } from "vitest";
import { fillTemplate, parseTemplate } from "./template";

it("parseTemplate lists vars once with defaults", () => {
  const { vars } = parseTemplate("tail -n {{n:50}} {{file}} {{n}} {{{{skip}} {{_x1:a b}}");
  expect(vars).toEqual([
    { name: "n", def: "50" },
    { name: "file", def: null },
    { name: "_x1", def: "a b" },
  ]);
});

it("fillTemplate replaces and keeps {{{{ literal", () => {
  expect(fillTemplate("echo {{a:x}} {{b}} {{c:d}} {{{{e}}", { a: "1", c: "" })).toBe("echo 1   {{e}}");
  expect(fillTemplate("{{a:x}}", {})).toBe("x");
});
