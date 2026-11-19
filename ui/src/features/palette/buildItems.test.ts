import { expect, it, vi } from "vitest";
vi.mock("../../bindings", () => ({ commands: {} }));
import { buildItems } from "./CommandPalette";

const hosts = Array.from({ length: 45 }, (_, i) => ({
  id: `h${i}`,
  label: `host${i}`,
  folder: [],
  hostname: `h${i}.example`,
})) as never;
const snippets = ["a", "b", "c"].map((l) => ({ id: l, label: `snip-${l}`, body: "x" })) as never;

it("an empty query still lists snippets after 45 hosts", () => {
  const items = buildItems("", hosts, snippets);
  expect(items.length).toBeLessThanOrEqual(50);
  expect(items.filter((i) => i.id.startsWith("snippet:"))).toHaveLength(3);
});

it("a query merges all results by score before capping", () => {
  const items = buildItems("snip-b", hosts, snippets);
  expect(items.find((i) => i.id !== "quick")?.id).toBe("snippet:b");
});
