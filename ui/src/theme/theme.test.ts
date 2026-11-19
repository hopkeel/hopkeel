import { expect, it, vi } from "vitest";

it("resolvedTheme follows the OS under System, and an OS flip notifies subscribers", async () => {
  let osDark = true;
  let flip = () => {};
  vi.stubGlobal("matchMedia", () => ({
    get matches() {
      return osDark;
    },
    addEventListener: (_: string, f: () => void) => (flip = f),
  }));
  vi.resetModules();
  const t = await import("./theme");
  t.setTheme("system");
  expect(t.resolvedTheme()).toBe("dark");
  const heard = vi.fn();
  const off = t.onTheme(heard);
  osDark = false;
  flip();
  expect(t.resolvedTheme()).toBe("light");
  expect(document.documentElement.dataset.theme).toBe("light");
  expect(heard).toHaveBeenCalledTimes(1);
  t.setTheme("dark");
  expect(t.resolvedTheme()).toBe("dark");
  off();
  vi.unstubAllGlobals();
});
