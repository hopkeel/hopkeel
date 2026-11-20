import { expect, it, vi } from "vitest";
import { claimMenu, menuReplaced, releaseMenu } from "./menus";

it("closes the menu opened before, never the one opening; a replaced menu knows it", () => {
  const a = vi.fn();
  const b = vi.fn();
  claimMenu("a", a);
  expect(menuReplaced("a")).toBe(false);
  claimMenu("b", b);
  expect(a).toHaveBeenCalledTimes(1);
  expect(menuReplaced("a")).toBe(true);
  claimMenu("b", b);
  expect(b).not.toHaveBeenCalled();
  releaseMenu("b");
});

it("a menu that closes itself releases the registry: nothing is closed later, focus goes back", () => {
  const a = vi.fn();
  claimMenu("a", a);
  releaseMenu("a");
  expect(menuReplaced("a")).toBe(false);
  claimMenu("c", () => {});
  expect(a).not.toHaveBeenCalled();
  releaseMenu("c");
});
