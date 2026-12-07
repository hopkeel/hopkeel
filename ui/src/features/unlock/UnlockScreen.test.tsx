import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const unlock = vi.fn();
vi.mock("../../bindings", () => ({
  commands: { unlock: (p: string) => unlock(p), listBackups: async () => [], backupRunning: async () => false },
}));
import { UnlockScreen } from "./UnlockScreen";

beforeEach(() => unlock.mockReset());

it("UnlockScreen shows distinct messages for WrongPassphrase and KeyFileDamaged", async () => {
  unlock.mockRejectedValueOnce({ kind: "WrongPassphrase", message: "x", details: null });
  const { unmount } = render(<UnlockScreen onUnlocked={() => {}} />);
  await userEvent.type(screen.getByLabelText(/passphrase/i), "pw");
  await userEvent.click(screen.getByRole("button", { name: /unlock/i }));
  const wrong = (await screen.findByRole("alert")).textContent;
  expect(wrong).toMatch(/passphrase/i);
  unmount();

  unlock.mockRejectedValueOnce({ kind: "KeyFileDamaged", message: "x", details: null });
  render(<UnlockScreen onUnlocked={() => {}} />);
  await userEvent.type(screen.getByLabelText(/passphrase/i), "pw");
  await userEvent.click(screen.getByRole("button", { name: /unlock/i }));
  const damaged = (await screen.findByRole("alert")).textContent;
  expect(damaged).toMatch(/damaged/i);
  expect(damaged).not.toBe(wrong);
});

it("the logo launches on first paint and loops while a slow unlock is pending", async () => {
  let done = () => {};
  unlock.mockReturnValueOnce(new Promise<void>((r) => (done = r)));
  const { container } = render(<UnlockScreen onUnlocked={() => {}} />);
  const mode = () => container.querySelector("svg.lm")?.getAttribute("data-mode");
  expect(mode()).toBe("launch");
  await userEvent.type(screen.getByLabelText(/passphrase/i), "pw");
  await userEvent.click(screen.getByRole("button", { name: /unlock/i }));
  expect(mode()).toBe("launch"); // not yet: a fast unlock never switches
  await waitFor(() => expect(mode()).toBe("working"), { timeout: 1500 });
  done();
});
