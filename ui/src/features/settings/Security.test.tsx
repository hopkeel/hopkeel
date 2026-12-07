import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const change = vi.fn<(c: string, n: string) => Promise<null>>();
const age = vi.fn<() => Promise<number>>();
vi.mock("../../bindings", () => ({
  commands: {
    changePassphrase: (c: string, n: string) => change(c, n),
    passphraseAgeDays: () => age(),
    twoStepStatus: async () => ({ on: false, set_up_at: null }),
    myKeys: async () => ({ name: "Marco", devices: [], fingerprint: "", recovery: "SHA256:Rc7v" }),
    pendingRecoveryUpdates: async () => [],
    commitSigning: async () => ({ algorithm: "ed25519", fingerprint: "SHA256:x", vaults: [] }),
  },
}));
import { useUi } from "../../state/ui";
import { Settings } from "./Settings";

const NEW = "a brand new passphrase";
beforeEach(() => {
  change.mockReset();
  age.mockReset();
  age.mockResolvedValue(12);
  useUi.setState({ settingsFocus: null });
});

async function openDialog() {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: "Security" }));
  await userEvent.click(screen.getByRole("button", { name: "Change passphrase…" }));
  return screen.findByRole("dialog", { name: "Change passphrase" });
}
const field = (name: string) => screen.getByLabelText(name);
async function fill(cur: string, next: string, again: string) {
  if (cur) await userEvent.type(field("Current passphrase"), cur);
  if (next) await userEvent.type(field("New passphrase"), next);
  if (again) await userEvent.type(field("Repeat new passphrase"), again);
}
const submit = () => screen.getByRole("button", { name: "Change passphrase" });

it("Security sits between General and About and shows the passphrase row", async () => {
  render(<Settings />);
  const nav = screen.getByRole("navigation", { name: "Settings sections" });
  expect([...nav.querySelectorAll("button")].map((b) => b.textContent)).toEqual([
    "General",
    "Security",
    "Backups",
    "Devices",
    "Extensions",
    "Vaults",
    "Remote desktopBeta",
    "About",
  ]);
  await userEvent.click(screen.getByRole("button", { name: "Security" }));
  expect(screen.getByText("Vault passphrase")).toBeInTheDocument();
  expect(
    await screen.findByText(/re-seals the key on this device only.*Last changed 12 days ago\./),
  ).toBeInTheDocument();
});

it("submit waits for a long enough, matching, different new passphrase", async () => {
  await openDialog();
  expect(screen.getByText("Your recovery key does not change. Open sessions stay connected.")).toBeInTheDocument();
  expect(screen.getByText("4 words or 16+ characters recommended")).toBeInTheDocument();
  expect(submit()).toBeDisabled();
  await fill("old passphrase!", "short", "short");
  expect(screen.getByRole("meter", { name: "Passphrase strength" })).toHaveAttribute("aria-valuetext", "Too short");
  expect(submit()).toBeDisabled();
  await userEvent.clear(field("New passphrase"));
  await userEvent.type(field("New passphrase"), NEW);
  expect(screen.getByText("Does not match")).toBeInTheDocument();
  expect(submit()).toBeDisabled();
  await userEvent.clear(field("Repeat new passphrase"));
  await userEvent.type(field("Repeat new passphrase"), NEW);
  expect(screen.getByText("✓ Matches")).toBeInTheDocument();
  expect(submit()).toBeEnabled();
  // The same as the current one is refused.
  await userEvent.clear(field("Current passphrase"));
  await userEvent.type(field("Current passphrase"), NEW);
  expect(screen.getByText(/different from the current one/)).toBeInTheDocument();
  expect(submit()).toBeDisabled();
  expect(change).not.toHaveBeenCalled();
});

it("a wrong current passphrase shows inline on that field and keeps the others", async () => {
  change.mockRejectedValue({ kind: "WrongPassphrase", message: "Current passphrase is incorrect", details: null });
  await openDialog();
  await fill("not it at all", NEW, NEW);
  await userEvent.click(submit());
  expect(await screen.findByRole("alert")).toHaveTextContent("Current passphrase is incorrect");
  await waitFor(() => expect(field("Current passphrase")).toHaveFocus());
  const cur = field("Current passphrase") as HTMLInputElement; // getByLabelText returns HTMLElement; it is the input
  expect([cur.selectionStart, cur.selectionEnd]).toEqual([0, "not it at all".length]);
  expect(field("Current passphrase")).toHaveAttribute("aria-invalid", "true");
  expect(field("Current passphrase")).toHaveAccessibleDescription("Current passphrase is incorrect");
  expect(field("New passphrase")).toHaveValue(NEW);
  expect(field("Repeat new passphrase")).toHaveValue(NEW);
  expect(change).toHaveBeenCalledWith("not it at all", NEW);
});

it("closing clears every field (Cancel and Esc)", async () => {
  await openDialog();
  await fill("old passphrase!", NEW, NEW);
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await userEvent.click(screen.getByRole("button", { name: "Change passphrase…" }));
  await screen.findByRole("dialog");
  expect(field("Current passphrase")).toHaveValue("");
  expect(field("New passphrase")).toHaveValue("");
  await userEvent.type(field("New passphrase"), NEW);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await userEvent.click(screen.getByRole("button", { name: "Change passphrase…" }));
  await screen.findByRole("dialog");
  expect(field("New passphrase")).toHaveValue("");
});

it("success closes the dialog and says so", async () => {
  change.mockResolvedValue(null);
  await openDialog();
  age.mockResolvedValue(0);
  await fill("old passphrase!", NEW, NEW);
  await userEvent.click(submit());
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.getByRole("status")).toHaveTextContent("Passphrase changed");
  expect(change).toHaveBeenCalledWith("old passphrase!", NEW);
  expect(await screen.findByText(/Last changed today\./)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Change passphrase…" }));
  expect(field("Current passphrase")).toHaveValue("");
});

it("a request from the palette shows Security and opens the dialog", async () => {
  render(<Settings />);
  act(() => useUi.setState({ settingsFocus: "passphrase" }));
  expect(await screen.findByRole("dialog", { name: "Change passphrase" })).toBeInTheDocument();
  // hidden: the modal hides the page behind it from assistive tech.
  expect(screen.getByRole("button", { name: "Security", hidden: true })).toHaveAttribute("aria-current", "page");
  expect(useUi.getState().settingsFocus).toBeNull();
});

it("a stale Last changed load does not overwrite the value after a change", async () => {
  let resolveAge: (d: number) => void = () => {};
  age.mockReturnValue(new Promise<number>((r) => (resolveAge = r)));
  change.mockResolvedValue(null);
  await openDialog();
  await fill("old passphrase!", NEW, NEW);
  await userEvent.click(submit());
  expect(await screen.findByText(/Last changed today\./)).toBeInTheDocument();
  await act(async () => resolveAge(40));
  expect(screen.getByText(/Last changed today\./)).toBeInTheDocument();
});

it("the_recovery_key_is_in_security", async () => {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: "Security" }));
  expect(await screen.findByRole("heading", { name: "Recovery key" })).toBeInTheDocument();
  expect(await screen.findByText("SHA256:Rc7v")).toBeInTheDocument();
});
