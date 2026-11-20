import { expect, it, vi } from "vitest";
import { claimMenu, menuReplaced } from "./menus";

it("closes the menu opened before, never the one opening", () => {
  const a = vi.fn();
  const b = vi.fn();
  claimMenu(a);
  expect(a).not.toHaveBeenCalled();
  claimMenu(b);
  expect(a).toHaveBeenCalledTimes(1);
  claimMenu(b);
  expect(b).not.toHaveBeenCalled();
});

it("reports a replaced menu while it closes, so its focus is not sent back", async () => {
  claimMenu(() => {});
  expect(menuReplaced()).toBe(true);
  await new Promise((r) => setTimeout(r));
  expect(menuReplaced()).toBe(false);
});
