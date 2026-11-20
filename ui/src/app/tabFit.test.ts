import { expect, it } from "vitest";
import { fitTabs } from "./tabFit";

const ids = ["hosts", "a", "b", "c", "d", "e"];
const w = Object.fromEntries(ids.map((id) => [id, 100]));

it("everything fits: nothing hidden", () => {
  expect(fitTabs(ids, w, 600, 40, "a")).toEqual([]);
});

it("too narrow: the right tabs collapse, leaving room for +N", () => {
  // 400 - 40 for +N = 360: hosts, a, b fit.
  expect(fitTabs(ids, w, 400, 40, "a")).toEqual(["c", "d", "e"]);
});

it("the active tab is never hidden: it takes the last visible slot", () => {
  expect(fitTabs(ids, w, 400, 40, "e")).toEqual(["b", "c", "d"]);
});

it("a wide active tab pushes out as many as it needs; Hosts always stays", () => {
  expect(fitTabs(ids, { ...w, e: 250 }, 400, 40, "e")).toEqual(["a", "b", "c", "d"]);
  expect(fitTabs(ids, { ...w, e: 900 }, 400, 40, "e")).toEqual(["a", "b", "c", "d"]);
});

it("stops at the first tab that does not fit, never skipping ahead to a narrower one", () => {
  expect(fitTabs(ids, { ...w, b: 300 }, 400, 40, "a")).toEqual(["b", "c", "d", "e"]);
});

it("unmeasured (no room, or no width at all) shows everything", () => {
  expect(fitTabs(ids, w, 0, 40, "a")).toEqual([]);
  expect(fitTabs(ids, {}, 400, 40, "a")).toEqual([]);
});

it("a tab opened this frame (not measured yet) counts as the widest tab: the strip stays collapsed", () => {
  const { e: _, ...unmeasured } = w;
  // 400 - 40 = 360: e (224, active) leaves room for Hosts alone.
  expect(fitTabs(ids, unmeasured, 400, 40, "e")).toEqual(["a", "b", "c", "d"]);
  expect(fitTabs(ids, unmeasured, 400, 40, "a")).toEqual(["c", "d", "e"]);
});
