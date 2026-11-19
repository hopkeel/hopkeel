import { afterEach, expect, it } from "vitest";
import { listSideViews, registerSideView, unregisterSideView } from "./views";

afterEach(() => ["b", "a"].forEach(unregisterSideView));

it("lists views by order and replaces a re-registered id", () => {
  registerSideView({ id: "b", title: "B", order: 2, render: () => null });
  registerSideView({ id: "a", title: "A", order: 1, render: () => null });
  expect(listSideViews().map((v) => v.id)).toEqual(["a", "b"]);
  registerSideView({ id: "a", title: "A2", order: 3, render: () => null });
  expect(listSideViews().map((v) => v.title)).toEqual(["B", "A2"]);
  unregisterSideView("a");
  expect(listSideViews().map((v) => v.id)).toEqual(["b"]);
});
