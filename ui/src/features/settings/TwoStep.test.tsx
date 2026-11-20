import { render, screen } from "@testing-library/react";
import { StrictMode } from "react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { TwoStepProof, TwoStepStatus } from "../../bindings";

const status = vi.fn<() => Promise<TwoStepStatus>>();
const begin = vi.fn();
const confirm = vi.fn<(c: string) => Promise<null>>();
const cancel = vi.fn(async () => null);
const off = vi.fn<(p: TwoStepProof) => Promise<null>>();
vi.mock("../../bindings", () => ({
  commands: {
    twoStepStatus: () => status(),
    beginTwoStepSetup: () => begin(),
    confirmTwoStepSetup: (c: string) => confirm(c),
    cancelTwoStepSetup: () => cancel(),
    turnOffTwoStep: (p: TwoStepProof) => off(p),
  },
}));
import { TwoStep } from "./TwoStep";

// A 21×21 matrix with its first row dark.
const SETUP = {
  key: "JBSW Y3DP EHPK 3PXP JBSW Y3DP EHPK 3PXP",
  qr_width: 21,
  qr_dark: Array.from({ length: 21 * 21 }, (_, i) => i < 21),
};
const LIMIT =
  "The code key is stored on this device, sealed with your device key. It stops someone who has learned your passphrase from unlocking Hopkeel at this computer. It does not protect against someone who copies this device's files and also knows your passphrase.";

beforeEach(() => {
  for (const f of [status, begin, confirm, cancel, off]) f.mockClear();
  status.mockResolvedValue({ on: false, set_up_at: null });
  begin.mockResolvedValue(SETUP);
});

const sw = () => screen.getByRole("switch", { name: "Ask for a one-time code when unlocking" });

it("turning on shows the scan code, the grouped key and the honest limit; a valid code turns it on", async () => {
  const toast = vi.fn();
  render(<TwoStep onToast={toast} />);
  expect(await screen.findByText("Off")).toBeInTheDocument();
  expect(sw()).toHaveAttribute("aria-checked", "false");
  await userEvent.click(sw());
  expect(begin).toHaveBeenCalledTimes(1);
  const qr = await screen.findByRole("img", { name: /scan with an authenticator app/ });
  expect(qr.querySelectorAll("rect")).toHaveLength(21);
  expect(screen.getByText(SETUP.key)).toBeInTheDocument();
  expect(screen.getByText(LIMIT)).toBeInTheDocument();
  expect(sw()).toHaveAttribute("aria-checked", "true");

  const turnOn = screen.getByRole("button", { name: "Turn on" });
  expect(turnOn).toBeDisabled();
  confirm.mockRejectedValueOnce({ kind: "WrongCode", message: "x", details: null });
  await userEvent.type(screen.getByLabelText("Code from your authenticator app"), "000000");
  await userEvent.click(turnOn);
  expect(await screen.findByRole("alert")).toHaveTextContent(/not correct/);
  expect(toast).not.toHaveBeenCalled();

  confirm.mockResolvedValueOnce(null);
  status.mockResolvedValue({ on: true, set_up_at: Date.UTC(2026, 10, 12) / 1000 });
  await userEvent.type(screen.getByLabelText("Code from your authenticator app"), "123456");
  await userEvent.click(screen.getByRole("button", { name: "Turn on" }));
  expect(confirm).toHaveBeenLastCalledWith("123456");
  expect(toast).toHaveBeenCalledWith("Two-step unlock is on");
  expect(await screen.findByText(/^On · Set up on/)).toHaveTextContent("2026");
  expect(screen.queryByText(SETUP.key)).toBeNull();
});

it("cancel drops the key in the backend and closes the panel; the switch also cancels", async () => {
  render(<TwoStep onToast={() => {}} />);
  await screen.findByText("Off");
  await userEvent.click(sw());
  await screen.findByText(SETUP.key);
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(cancel).toHaveBeenCalledTimes(1);
  expect(screen.queryByText(SETUP.key)).toBeNull();
  expect(confirm).not.toHaveBeenCalled();

  await userEvent.click(sw());
  await screen.findByText(SETUP.key);
  expect(begin).toHaveBeenCalledTimes(2);
  await userEvent.click(sw());
  expect(cancel).toHaveBeenCalledTimes(2);
  expect(screen.queryByText(SETUP.key)).toBeNull();
});

it("leaving the page with the panel open drops the key in the backend; StrictMode does not cancel a live setup", async () => {
  const { unmount } = render(
    <StrictMode>
      <TwoStep onToast={() => {}} />
    </StrictMode>,
  );
  await screen.findByText("Off");
  expect(cancel).not.toHaveBeenCalled();
  await userEvent.click(sw());
  await screen.findByText(SETUP.key);
  expect(cancel).not.toHaveBeenCalled();
  unmount();
  expect(cancel).toHaveBeenCalledTimes(1);
});

it("a setup that starts after the page has gone is cancelled at once", async () => {
  let resolve: (v: typeof SETUP) => void = () => {};
  begin.mockReturnValueOnce(new Promise((r) => (resolve = r)));
  const { unmount } = render(<TwoStep onToast={() => {}} />);
  await screen.findByText("Off");
  await userEvent.click(sw());
  unmount();
  expect(cancel).not.toHaveBeenCalled();
  resolve(SETUP);
  await vi.waitFor(() => expect(cancel).toHaveBeenCalledTimes(1));
});

it("unmounting with no setup open cancels nothing", async () => {
  const { unmount } = render(<TwoStep onToast={() => {}} />);
  await screen.findByText("Off");
  unmount();
  expect(cancel).not.toHaveBeenCalled();
});

it("turning off asks for a current code, or the passphrase instead", async () => {
  status.mockResolvedValue({ on: true, set_up_at: null });
  const toast = vi.fn();
  render(<TwoStep onToast={toast} />);
  await screen.findByText("On");
  await userEvent.click(sw());
  const dlg = await screen.findByRole("dialog", { name: "Turn off two-step unlock" });
  expect(dlg).toBeInTheDocument();

  off.mockRejectedValueOnce({ kind: "WrongCode", message: "x", details: null });
  await userEvent.type(screen.getByLabelText("Current code"), "000000");
  await userEvent.click(screen.getByRole("button", { name: "Turn off" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("That code is not correct. Try again.");
  expect(screen.getByLabelText("Current code")).toHaveAttribute("aria-describedby", alert.id);
  expect(off).toHaveBeenLastCalledWith({ type: "Code", value: "000000" });

  await userEvent.click(screen.getByRole("button", { name: /Use your passphrase/ }));
  off.mockRejectedValueOnce({ kind: "WrongPassphrase", message: "x", details: null });
  await userEvent.type(screen.getByLabelText("Passphrase"), "nope");
  await userEvent.click(screen.getByRole("button", { name: "Turn off" }));
  const wrong = await screen.findByRole("alert");
  expect(wrong).toHaveTextContent("That passphrase is not correct.");
  expect(screen.getByLabelText("Passphrase")).toHaveAttribute("aria-describedby", wrong.id);
  off.mockResolvedValueOnce(null);
  await userEvent.type(screen.getByLabelText("Passphrase"), "correct horse battery");
  await userEvent.click(screen.getByRole("button", { name: "Turn off" }));
  expect(off).toHaveBeenLastCalledWith({ type: "Passphrase", value: "correct horse battery" });
  expect(toast).toHaveBeenCalledWith("Two-step unlock is off");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(await screen.findByText("Off")).toBeInTheDocument();
  expect(sw()).toHaveAttribute("aria-checked", "false");
});
