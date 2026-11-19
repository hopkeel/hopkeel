import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    publicKey: vi.fn(async () => "ssh-ed25519 AAAA test"),
    deleteKey: vi.fn(),
    renameKey: vi.fn(async () => null),
    changeKeyPassphrase: vi.fn(async () => null),
  },
}));
import { commands, type KeySummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { KeysPanel } from "./KeysPanel";

it("KeysPanel delete disabled with reason while in use", async () => {
  useHosts.setState({
    vault: { id: "v", name: "personal" },
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "key" }],
    keys: [
      {
        id: "k1",
        label: "ops-2020",
        key_type: "ssh-ed25519",
        fingerprint: "SHA256:abc",
        has_passphrase: false,
        vault: "v",
        used_by: ["i1"],
        hosts: 2,
        created: "2020-01-01",
      },
    ],
  });
  render(<KeysPanel />);
  await userEvent.click(screen.getByRole("row", { name: /ops-2020/ }));
  expect(screen.getByRole("button", { name: "Delete" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Rotate…" })).toBeEnabled();
  expect(screen.getByText("Can't delete while an identity uses it.")).toBeInTheDocument();
});

const k1: KeySummary = {
  id: "k1",
  label: "ops-2020",
  key_type: "ssh-ed25519",
  fingerprint: "SHA256:abc",
  has_passphrase: false,
  vault: "v",
  used_by: [],
  hosts: 0,
  created: "2020-01-01",
};
beforeEach(() => {
  vi.mocked(commands.renameKey).mockReset().mockResolvedValue(k1);
  vi.mocked(commands.changeKeyPassphrase).mockReset().mockResolvedValue(k1);
});
async function openKey() {
  useHosts.setState({ vault: { id: "v", name: "personal" }, identities: [], keys: [k1], refresh: async () => {} });
  render(<KeysPanel />);
  await userEvent.click(screen.getByRole("row", { name: /ops-2020/ }));
  return screen.getByRole("region", { name: "Key ops-2020" });
}

it("the key name is the rename control (P71): no Rename button, pencil + name, Enter saves", async () => {
  const detail = await openKey();
  expect(within(detail).queryByRole("button", { name: "Rename" })).toBeNull();
  const name = within(detail).getByRole("button", { name: "Rename key ops-2020" });
  expect(name).toHaveTextContent("ops-2020");
  expect(name.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  await userEvent.click(name);
  const input = within(detail).getByRole("textbox", { name: "Key name" });
  expect(input).toHaveValue("ops-2020");
  expect(input).toHaveFocus();
  // Prefilled and selected: typing replaces the whole name.
  await userEvent.keyboard("ops-2026{Enter}");
  expect(commands.renameKey).toHaveBeenCalledTimes(1);
  expect(commands.renameKey).toHaveBeenCalledWith("k1", "ops-2026");
  await waitFor(() => expect(within(detail).queryByRole("textbox", { name: "Key name" })).toBeNull());
  // Focus returns to the name button.
  expect(within(detail).getByRole("button", { name: /^Rename key/ })).toHaveFocus();
});

it("Esc returns focus to the name; a name is trimmed, and blank after trimming is refused", async () => {
  const detail = await openKey();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("x{Escape}");
  expect(within(detail).getByRole("button", { name: "Rename key ops-2020" })).toHaveFocus();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("   {Enter}");
  expect(within(detail).getByRole("alert")).toHaveTextContent("Enter a name.");
  expect(commands.renameKey).not.toHaveBeenCalled();
  await userEvent.keyboard("{Control>}a{/Control}  ops-c  {Enter}");
  expect(commands.renameKey).toHaveBeenCalledWith("k1", "ops-c");
});

it("Esc cancels a rename; blur saves only a changed, valid name; an empty name shows an error", async () => {
  const detail = await openKey();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("other{Escape}");
  expect(within(detail).getByRole("button", { name: "Rename key ops-2020" })).toBeInTheDocument();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.tab(); // blur, unchanged
  expect(commands.renameKey).not.toHaveBeenCalled();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("{Backspace}{Enter}");
  expect(within(detail).getByRole("alert")).toHaveTextContent("Enter a name.");
  expect(within(detail).getByRole("textbox", { name: "Key name" })).toBeInTheDocument();
  expect(commands.renameKey).not.toHaveBeenCalled();
  await userEvent.keyboard("ops-b");
  await userEvent.tab(); // blur, changed and valid
  expect(commands.renameKey).toHaveBeenCalledTimes(1);
  expect(commands.renameKey).toHaveBeenCalledWith("k1", "ops-b");
});

it("a refused rename keeps the input and shows the error inline", async () => {
  vi.mocked(commands.renameKey).mockRejectedValue({ kind: "Invalid", message: "name taken", details: null });
  const detail = await openKey();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("dup{Enter}");
  expect(await within(detail).findByRole("alert")).toHaveTextContent("name taken");
  expect(within(detail).getByRole("textbox", { name: "Key name" })).toHaveValue("dup");
});

it("Change passphrase… opens a dialog; the key-actions row does not wrap", async () => {
  const detail = await openKey();
  const change = within(detail).getByRole("button", { name: "Change passphrase…" });
  expect(change.parentElement).toHaveClass("key-acts");
  await userEvent.click(change);
  const dlg = await screen.findByRole("dialog", { name: "Change passphrase of ops-2020" });
  await userEvent.type(within(dlg).getByLabelText("New passphrase (blank removes it)"), "pw");
  await userEvent.click(within(dlg).getByRole("button", { name: "Change passphrase" }));
  expect(commands.changeKeyPassphrase).toHaveBeenCalledWith("k1", null, "pw");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});
