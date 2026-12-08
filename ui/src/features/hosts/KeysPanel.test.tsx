import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "key", vault_id: "v" }],
    keys: [
      {
        id: "k1",
        label: "ops-2020",
        key_type: "ssh-ed25519",
        fingerprint: "SHA256:abc",
        has_passphrase: false,
        vault_id: "v",
        used_by: ["i1"],
        hosts: 2,
        created: "2020-01-01",
      },
    ],
  });
  render(<KeysPanel />);
  await userEvent.click(screen.getByRole("row", { name: /ops-2020/ }));
  await userEvent.click(screen.getByRole("button", { name: "More actions for key ops-2020" }));
  const menu = await screen.findByRole("menu");
  const items = within(menu).getAllByRole("menuitem");
  expect(items.map((i) => i.getAttribute("aria-label") ?? i.textContent)).toEqual([
    "Rotate…",
    "Change passphrase…",
    "Delete…",
  ]);
  // Only menu items and a separator sit in the menu (ARIA); each reason is inside its item.
  expect([...menu.children].every((c) => ["menuitem", "separator"].includes(c.getAttribute("role") ?? ""))).toBe(true);
  const del = within(menu).getByRole("menuitem", { name: "Delete…" });
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription("Can't delete while identity ops uses it.");
  expect(within(menu).getByRole("menuitem", { name: "Rotate…" })).not.toHaveAttribute("aria-disabled", "true");
  // The old bottom action block is gone.
  expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Rotate…" })).toBeNull();
});

it("Delete is enabled when no identity uses the key, and keeps its confirm", async () => {
  vi.mocked(commands.deleteKey).mockResolvedValue(null);
  await openKey();
  await userEvent.click(screen.getByRole("button", { name: "More actions for key ops-2020" }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).getByRole("menuitem", { name: "Rotate…" })).toHaveAccessibleDescription(
    "No host signs in with this key, so there is nothing to rotate.",
  );
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Delete…" }));
  const dlg = await screen.findByRole("dialog", { name: "Delete ops-2020?" });
  expect(commands.deleteKey).not.toHaveBeenCalled();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "ops-2020");
  await userEvent.click(within(dlg).getByRole("button", { name: "Delete key" }));
  expect(commands.deleteKey).toHaveBeenCalledWith("k1");
  await waitFor(() => expect(toastTexts()).toContain("Deleted ops-2020"));
});

const k1: KeySummary = {
  id: "k1",
  label: "ops-2020",
  key_type: "ssh-ed25519",
  fingerprint: "SHA256:abc",
  has_passphrase: false,
  vault_id: "v",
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
  expect(toastTexts()).toContain("Renamed ops-2020 to ops-2026");
  // Focus returns to the name button.
  expect(within(detail).getByRole("button", { name: /^Rename key/ })).toHaveFocus();
});

it("Esc cancels a rename and returns focus to the name; a name is trimmed, and blank after trimming is refused", async () => {
  const detail = await openKey();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("x{Escape}");
  expect(within(detail).getByRole("button", { name: "Rename key ops-2020" })).toHaveFocus();
  expect(commands.renameKey).not.toHaveBeenCalled();
  await userEvent.click(within(detail).getByRole("button", { name: "Rename key ops-2020" }));
  await userEvent.keyboard("   {Enter}");
  expect(within(detail).getByRole("alert")).toHaveTextContent("Enter a name.");
  expect(commands.renameKey).not.toHaveBeenCalled();
  await userEvent.keyboard("{Control>}a{/Control}  ops-c  {Enter}");
  expect(commands.renameKey).toHaveBeenCalledWith("k1", "ops-c");
});

it("blur saves only a changed, valid name; an empty name shows an error", async () => {
  const detail = await openKey();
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

it("Change passphrase… (in the ⋯ menu) opens a dialog", async () => {
  const detail = await openKey();
  await userEvent.click(within(detail).getByRole("button", { name: "More actions for key ops-2020" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Change passphrase…" }));
  const dlg = await screen.findByRole("dialog", { name: "Change passphrase of ops-2020" });
  await userEvent.type(within(dlg).getByLabelText("New passphrase (blank removes it)"), "pw");
  await userEvent.click(within(dlg).getByRole("button", { name: "Change passphrase" }));
  expect(commands.changeKeyPassphrase).toHaveBeenCalledWith("k1", null, "pw");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(toastTexts()).toContain("Changed the passphrase of ops-2020");
});

it("a key row's context menu (right-click or Shift+F10) has the ⋯ menu's items and selects the row", async () => {
  vi.mocked(commands.deleteKey).mockResolvedValue(null);
  await openKey();
  await userEvent.click(screen.getByRole("button", { name: "More actions for key ops-2020" }));
  const names = (m: HTMLElement) =>
    within(m)
      .getAllByRole("menuitem")
      .map((i) => i.getAttribute("aria-label") ?? i.textContent);
  const dots = names(await screen.findByRole("menu"));
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  const row = screen.getByRole("row", { name: /ops-2020/ });
  fireEvent.contextMenu(row);
  const ctx = await screen.findByRole("menu", { name: "Actions for key ops-2020" });
  expect(names(ctx)).toEqual(dots);
  // Base UI focuses the popup a tick after it opens. Esc before that finds focus still on the ⋯ trigger (outside the
  // popup), which finalFocus rightly reads as "an item moved focus away" and leaves alone (a slow CI runner did this).
  await waitFor(() => expect(ctx.contains(document.activeElement)).toBe(true));
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // The menu stays mounted, so its close hands focus back to the row it opened on.
  await waitFor(() => expect(row).toHaveFocus());
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  const menu = await screen.findByRole("menu", { name: "Actions for key ops-2020" });
  await waitFor(() => expect(within(menu).getAllByRole("menuitem")[1]).toHaveFocus());
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Delete…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "ops-2020");
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Delete ops-2020?" })).getByRole("button", { name: "Delete key" }),
  );
  expect(commands.deleteKey).toHaveBeenCalledWith("k1");
});

it("Edit key… from elsewhere selects that key; a key one identity uses offers Edit identity", async () => {
  const { useUi } = await import("../../state/ui");
  const k = (id: string, label: string, used_by: string[]): KeySummary => ({
    id,
    label,
    key_type: "ssh-ed25519",
    fingerprint: `SHA256:${id}`,
    has_passphrase: false,
    vault_id: "v",
    used_by,
    hosts: 1,
    created: "2024-01-01",
  });
  useHosts.setState({
    vault: { id: "v", name: "personal" },
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
    navVault: null,
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "key", vault_id: "v" }],
    keys: [k("k1", "first", []), k("k2", "deploy", ["i1"])],
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null, itemFocus: { kind: "key", id: "k2" } });
  render(<KeysPanel />);
  await waitFor(() => expect(screen.getByRole("row", { name: /deploy/ })).toHaveAttribute("aria-selected", "true"));
  expect(useUi.getState().itemFocus).toBeNull();
  fireEvent.contextMenu(screen.getByRole("row", { name: /deploy/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit identity ops…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  fireEvent.contextMenu(screen.getByRole("row", { name: /first/ }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).queryByRole("menuitem", { name: /^Edit identity/ })).toBeNull();
});
