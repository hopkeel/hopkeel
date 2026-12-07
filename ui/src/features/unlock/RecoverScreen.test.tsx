import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { DeviceDto } from "../../bindings";

const recover = vi.fn();
const devices = vi.fn(async (): Promise<DeviceDto[]> => []);
vi.mock("../../bindings", () => ({
  commands: {
    recover: (...a: unknown[]) => recover(...a),
    recoveryDevices: () => devices(),
  },
}));
import { RecoverScreen } from "./RecoverScreen";

const OK = { two_step_turned_off: false, two_step_cleanup_failed: false, remote_not_reached: false };
const DESK: DeviceDto = {
  id: "d1",
  name: "marco-desktop",
  fingerprint: "SHA256:Lk2P",
  this: false,
  added: 0,
  missing: [],
};
const PHONE: DeviceDto = {
  id: "d2",
  name: "marco-phone",
  fingerprint: "SHA256:Bw9x",
  this: false,
  added: 0,
  missing: [],
};
const OTHER = { kind: "OtherDevices", message: "Another of your devices is listed.", details: null };

beforeEach(() => {
  recover.mockReset();
  devices.mockReset();
  devices.mockResolvedValue([]);
});
afterEach(() => vi.unstubAllGlobals());

async function fill(key = "AGE-SECRET-KEY-1WRONG") {
  await userEvent.type(screen.getByLabelText("Recovery key"), key);
  await userEvent.type(screen.getByLabelText("New passphrase"), "a long new passphrase");
  await userEvent.type(screen.getByLabelText("Confirm new passphrase"), "a long new passphrase");
  await userEvent.click(screen.getByRole("button", { name: "Reset passphrase" }));
}

it("a wrong recovery key shows the error and clears every field", async () => {
  devices.mockResolvedValue([DESK]);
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

it("recovery_asks_whether_another_device_works_then_confirms_replacing_history", async () => {
  devices.mockResolvedValue([DESK, PHONE]);
  recover.mockRejectedValueOnce(OTHER).mockResolvedValueOnce(OK);
  const onUnlocked = vi.fn();
  render(<RecoverScreen onUnlocked={onUnlocked} onCancel={() => {}} />);
  // The key may be typed in its groups of four: spaces are dropped.
  await fill("AGE-SECR ETKE Y-1A");
  expect(await screen.findByRole("heading", { name: "Does any other device still work?" })).toBeInTheDocument();
  expect(recover).toHaveBeenLastCalledWith("AGE-SECRETKEY-1A", "a long new passphrase", "", false);
  expect(screen.getByRole("list", { name: "Your other devices" })).toHaveTextContent("marco-desktopmarco-phone");
  await userEvent.click(screen.getByRole("button", { name: "None of them work" }));
  expect(
    screen.getByRole("heading", { name: "Start your personal vault again on this computer?" }),
  ).toBeInTheDocument();
  expect(screen.getByText(/marco-desktop and marco-phone are removed/)).toBeInTheDocument();
  expect(screen.queryByText(/You're offline/)).toBeNull();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "start again");
  await userEvent.click(screen.getByRole("button", { name: "Replace history" }));
  expect(recover).toHaveBeenLastCalledWith("AGE-SECRETKEY-1A", "a long new passphrase", "", true);
  await userEvent.click(await screen.findByRole("button", { name: "Continue" }));
  expect(onUnlocked).toHaveBeenCalled();
});

it("pair from another device changes nothing", async () => {
  devices.mockResolvedValue([DESK]);
  recover.mockRejectedValueOnce(OTHER);
  const onCancel = vi.fn();
  render(<RecoverScreen onUnlocked={() => {}} onCancel={onCancel} />);
  await fill();
  await userEvent.click(await screen.findByRole("button", { name: "Pair from another device" }));
  expect(screen.getByRole("status")).toHaveTextContent("Nothing changed on this computer");
  expect(recover).toHaveBeenCalledTimes(1);
  await userEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(onCancel).toHaveBeenCalled();
});

it("offline, the confirm states what is lost; cancel drops the key", async () => {
  vi.stubGlobal("navigator", { ...navigator, onLine: false });
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await fill();
  // No other device listed: straight to the confirm, nothing sent yet.
  expect(await screen.findByText(/You're offline: changes the lost devices synced/)).toBeInTheDocument();
  expect(recover).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.getByLabelText("Recovery key")).toHaveValue("");
  expect(recover).not.toHaveBeenCalled();
});

it("when recovery turned two-step unlock off or missed the remote, it says so before continuing", async () => {
  recover.mockResolvedValueOnce({ ...OK, two_step_turned_off: true, remote_not_reached: true });
  const onUnlocked = vi.fn();
  render(<RecoverScreen onUnlocked={onUnlocked} onCancel={() => {}} />);
  await fill();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "start again");
  await userEvent.click(await screen.findByRole("button", { name: "Replace history" }));
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Two-step unlock was turned off by recovery. Turn it on again in Settings.",
  );
  expect(screen.getByText(/couldn't reach your repository first/)).toBeInTheDocument();
  expect(onUnlocked).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onUnlocked).toHaveBeenCalled();
});

it("a failed removal of the old two-step data is shown with the notice", async () => {
  recover.mockResolvedValueOnce({ ...OK, two_step_turned_off: true, two_step_cleanup_failed: true });
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await fill();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "start again");
  await userEvent.click(await screen.findByRole("button", { name: "Replace history" }));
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

it("a failed device check stops: nothing is sent without the other-devices question", async () => {
  devices.mockRejectedValueOnce({ kind: "Io", message: "can't read the vault", details: null });
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await fill();
  expect(await screen.findByRole("alert")).toHaveTextContent("can't read the vault");
  expect(recover).not.toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: "Replace history" })).toBeNull();
});

it("the replace confirm focuses Cancel, not the danger button", async () => {
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  await fill();
  await screen.findByRole("button", { name: "Replace history" });
  expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
});

it("the new passphrase shows the same strength meter as setup", async () => {
  render(<RecoverScreen onUnlocked={() => {}} onCancel={() => {}} />);
  const meter = screen.getByRole("meter", { name: "Passphrase strength" });
  expect(meter).toHaveAttribute("aria-valuetext", "Empty");
  await userEvent.type(screen.getByLabelText("New passphrase"), "short");
  expect(meter).toHaveAttribute("aria-valuetext", "Too short");
});
