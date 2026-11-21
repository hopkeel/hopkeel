import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const recover = vi.fn();
vi.mock("../../bindings", () => ({ commands: { recover: (...a: unknown[]) => recover(...a) } }));
import { RecoverScreen } from "./RecoverScreen";

beforeEach(() => recover.mockReset());

async function fill() {
  await userEvent.type(screen.getByLabelText("Recovery key"), "AGE-SECRET-KEY-1WRONG");
  await userEvent.type(screen.getByLabelText("New passphrase"), "a long new passphrase");
  await userEvent.type(screen.getByLabelText("Confirm new passphrase"), "a long new passphrase");
  await userEvent.click(screen.getByRole("button", { name: "Reset passphrase" }));
}

it("a wrong recovery key shows the error and clears every field", async () => {
  recover.mockRejectedValueOnce({ kind: "WrongRecoveryKey", message: "x", details: null });
  const onUnlocked = vi.fn();
  render(<RecoverScreen onUnlocked={onUnlocked} onCancel={() => {}} />);
  await fill();
  expect(await screen.findByRole("alert")).toHaveTextContent(/recovery key is not correct/i);
  expect(recover).toHaveBeenCalledWith("AGE-SECRET-KEY-1WRONG", "a long new passphrase", "", false);
  expect(screen.getByLabelText("Recovery key")).toHaveValue("");
  expect(screen.getByLabelText("New passphrase")).toHaveValue("");
  expect(screen.getByLabelText("Confirm new passphrase")).toHaveValue("");
  expect(onUnlocked).not.toHaveBeenCalled();
});

it("success unlocks and clears the fields", async () => {
  recover.mockResolvedValueOnce({ two_step_turned_off: false, two_step_cleanup_failed: false });
  const onUnlocked = vi.fn();
  render(<RecoverScreen onUnlocked={onUnlocked} onCancel={() => {}} />);
  await fill();
  expect(onUnlocked).toHaveBeenCalled();
  expect(screen.getByLabelText("Recovery key")).toHaveValue("");
});

it("when recovery turned two-step unlock off, it says so before continuing", async () => {
  recover.mockResolvedValueOnce({ two_step_turned_off: true, two_step_cleanup_failed: false });
  const onUnlocked = vi.fn();
  render(<RecoverScreen onUnlocked={onUnlocked} onCancel={() => {}} />);
  await fill();
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Two-step unlock was turned off by recovery. Turn it on again in Settings.",
  );
  expect(screen.queryByRole("alert")).toBeNull();
  expect(onUnlocked).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onUnlocked).toHaveBeenCalled();
});

it("a failed removal of the old two-step data is shown with the notice", async () => {
  recover.mockResolvedValueOnce({ two_step_turned_off: true, two_step_cleanup_failed: true });
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await fill();
  expect(await screen.findByRole("status")).toHaveTextContent(/turned off by recovery/);
  expect(screen.getByRole("alert")).toHaveTextContent("could not remove the old two-step data");
});

it("mismatched passphrases are caught before calling the backend", async () => {
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await userEvent.type(screen.getByLabelText("Recovery key"), "k");
  await userEvent.type(screen.getByLabelText("New passphrase"), "a long new passphrase");
  await userEvent.type(screen.getByLabelText("Confirm new passphrase"), "a different passphrase");
  await userEvent.click(screen.getByRole("button", { name: "Reset passphrase" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/do not match/i);
  expect(recover).not.toHaveBeenCalled();
});
