import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { CopyToVaultDto, CopyToVaultForm, VaultSummaryDto } from "../../bindings";

// Owner redesign R3 (board OwnerCopyMove): copy and move between vaults.

const host = (id: string, label: string, vault_id: string, folder: string[]) => ({
  id,
  label,
  folder,
  hostname: `${label}.example.com`,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const TEAM: VaultSummaryDto = {
  id: "t1",
  name: "ARIA Team Vault",
  remote: "git@git.example.com:p/v.git",
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  ready_to_send: 0,
  admin_only_secrets: false,
  helper_sign_in: false,
};
const DTO: CopyToVaultDto = {
  hosts: 1,
  identities: 1,
  keys: 1,
  secrets: 2,
  not_copied: [],
  reused: [],
  readers: [],
  still_used: [],
  kept: null,
  encrypted_for: ["Priya", "Marco"],
};
vi.mock("../../bindings", () => ({
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => [
      host("h1", "gpu-1", "p", ["ARIA"]),
      host("h3", "bastion-eu", "p", ["jump"]),
      host("h2", "team-db", "t1", ["prod"]),
      host("h4", "stage-web", "t1", ["staging"]),
    ]),
    moveHost: vi.fn(async () => null),
    moveFolder: vi.fn(async () => null),
    copyEntries: vi.fn(async () => null),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => [{ ...TEAM, id: "p", name: "Personal", role: "owner", remote: null }, TEAM]),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    getFolderSettings: vi.fn(async () => ({})),
    checkFolderName: vi.fn(async () => null),
    checkNewFolder: vi.fn(async () => null),
    checkWriteInto: vi.fn(async (v: string, p: string[]) =>
      v === "t1" && p.join("/") === "staging"
        ? Promise.reject({
            kind: "Forbidden",
            message: "You can't add hosts to staging in ARIA Team Vault",
            details: null,
          })
        : null,
    ),
    copyToVault: vi.fn(async (_f: CopyToVaultForm, _m: string) => DTO),
  },
}));
import { commands } from "../../bindings";
import { HostsTab } from "./HostsTab";
import { useHosts } from "../../state/hosts";
import { showEditor, useUi } from "../../state/ui";
import { showVault } from "../vaults/store";

beforeEach(() => {
  vi.clearAllMocks();
  // Tests below change these answers; each starts from the plain ones.
  vi.mocked(commands.copyToVault).mockImplementation(async () => DTO);
  vi.mocked(commands.listVaults).mockImplementation(async () => [
    { ...TEAM, id: "p", name: "Personal", role: "owner", remote: null },
    TEAM,
  ]);
  useHosts.setState({ vaults: [], navVault: null, vault: null, hosts: [] });
  useUi.setState({ openTool: vi.fn(), active: "hosts" });
  showEditor(null);
});

const ready = async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
};
const modes = () => vi.mocked(commands.copyToVault).mock.calls.map((c) => c[1]);
const lastAlso = () => vi.mocked(commands.copyToVault).mock.calls.slice(-1)[0]?.[0].also_copy;

it("copy_dialog_lists_vaults_and_confirms_team_target", async () => {
  await ready();
  // A: Copy to… and Move to… sit right after Cut and Copy on a folder's menu.
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  const items = (await screen.findAllByRole("menuitem")).map((i) => i.textContent?.replace(/Ctrl.*$/, ""));
  expect(items.slice(items.indexOf("Cut"), items.indexOf("Cut") + 4)).toEqual(["Cut", "Copy", "Copy to…", "Move to…"]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Copy to…" }));

  // B: every vault this device writes to, with its folders; the source folder can't take itself.
  const dlg = await screen.findByRole("dialog", { name: "Copy or move ARIA" });
  expect(within(dlg).getByText("1 host, with the identities, keys and host keys they use.")).toBeInTheDocument();
  expect(within(dlg).getByRole("radio", { name: "Personal › ARIA" })).toBeDisabled();
  expect(within(dlg).getByRole("radio", { name: "Personal › jump" })).toBeEnabled();
  expect(within(dlg).getByRole("radio", { name: "ARIA Team Vault" })).toBeEnabled();
  await userEvent.click(within(dlg).getByRole("radio", { name: "ARIA Team Vault › prod" }));
  expect(within(dlg).getByRole("status")).toHaveTextContent("Lands in ARIA Team Vault › prod");
  await userEvent.click(within(dlg).getByRole("button", { name: "Copy…" }));

  // C: the preview names who it is encrypted for (from the team's verified policy) and that it waits to be sent.
  const confirm = await screen.findByRole("dialog", { name: "Copy 1 host to ARIA Team Vault › prod?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "p", hosts: [], folders: [["ARIA"]], also_copy: [], to: "t1", target: ["prod"] },
    "preview_copy",
  );
  expect(within(confirm).getByText("Encrypted for Priya, Marco and you.")).toBeInTheDocument();
  expect(within(confirm).getByText("They wait in Ready to send until you send them.")).toBeInTheDocument();
  expect(within(confirm).getByText("2 saved secrets")).toBeInTheDocument();
  expect(modes()).toEqual(["preview_copy"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Copy" }));
  await waitFor(() => expect(modes()).toEqual(["preview_copy", "copy"]));
  // D1: the outcome stays until dismissed; the view doesn't switch.
  expect(await screen.findByText("Copied 1 host to ARIA Team Vault.")).toBeInTheDocument();
  expect(useHosts.getState().navVault).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Open ARIA Team Vault" }));
  expect(useHosts.getState().navVault).toBe("t1");
});

it("a jump host outside the selection is ticked to copy along by default", async () => {
  vi.mocked(commands.copyToVault).mockImplementation(async (f) => ({
    ...DTO,
    not_copied: f.also_copy.length ? [] : [{ kind: "JumpHost", id: "h3", label: "bastion-eu" }],
  }));
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  const box = await screen.findByRole("checkbox", { name: /Also copy bastion-eu/ });
  expect(box).toBeChecked();
  expect(lastAlso()).toEqual(["h3"]);
  const confirm = screen.getByRole("dialog", { name: /^Move 1 host to/ });
  await userEvent.click(box);
  await waitFor(() => expect(lastAlso()).toEqual([]));
  // The confirm stays up while it asks again, and the box keeps focus.
  expect(confirm).toBeInTheDocument();
  expect(box).toHaveFocus();
  expect(box).not.toBeChecked();
  expect(modes().every((m) => m === "preview_move")).toBe(true);
});

it("paste_in_another_vault_opens_the_confirm", async () => {
  await ready();
  const row = await screen.findByRole("row", { name: /^gpu-1\b/ });
  row.focus();
  await userEvent.keyboard("{Control>}c{/Control}");
  act(() => showVault("t1"));
  const prod = await screen.findByRole("treeitem", { name: /^prod/ });
  prod.focus();
  await userEvent.keyboard("{Control>}v{/Control}");
  // Never a silent paste: the confirm, pre-filled with Copy and the folder pasted into.
  const confirm = await screen.findByRole("dialog", { name: "Copy 1 host to ARIA Team Vault › prod?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "p", hosts: ["h1"], folders: [], also_copy: [], to: "t1", target: ["prod"] },
    "preview_copy",
  );
  expect(commands.copyEntries).not.toHaveBeenCalled();
  expect(modes()).toEqual(["preview_copy"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
  expect(modes()).toEqual(["preview_copy"]);
});

it("cut_paste_across_vaults_is_a_move", async () => {
  vi.mocked(commands.listVaults).mockImplementation(async () => [
    { ...TEAM, id: "p", name: "Personal", role: "owner", remote: null },
    { ...TEAM, ready_to_send: 1 },
  ]);
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Cut" }));
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^prod/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Paste" }));
  const confirm = await screen.findByRole("dialog", { name: "Move 1 host to ARIA Team Vault › prod?" });
  expect(modes()).toEqual(["preview_move"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  await waitFor(() => expect(modes()).toEqual(["preview_move", "move"]));
  expect(vi.mocked(commands.copyToVault).mock.calls[1]?.[0]).toMatchObject({
    from: "p",
    folders: [["ARIA"]],
    to: "t1",
  });
  expect(
    await screen.findByText("Moved 1 host to ARIA Team Vault. 1 change is ready to send there."),
  ).toBeInTheDocument();
  expect(commands.moveFolder).not.toHaveBeenCalled();
});

it("unwritable_folder_greyed_with_reason", async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy to…" }));
  const staging = await screen.findByRole("radio", { name: "ARIA Team Vault › staging" });
  await waitFor(() => expect(staging).toBeDisabled());
  expect(staging).toHaveAccessibleDescription("You can't add hosts to staging in ARIA Team Vault");
  expect(screen.getByRole("radio", { name: "ARIA Team Vault › prod" })).toBeEnabled();
});

it("refused_move_writes_nothing", async () => {
  vi.mocked(commands.copyToVault).mockRejectedValue({
    kind: "Forbidden",
    message: "Only admins can add keys and passwords in this vault.",
    details: null,
  });
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault › prod" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  // E: refused before anything is written, with the reason; the dialog stays open.
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Only admins can add keys and passwords in this vault. Nothing was moved.",
  );
  expect(screen.getByRole("dialog", { name: "Copy or move ARIA" })).toBeInTheDocument();
  expect(modes()).toEqual(["preview_move"]);
});

it("identity_in_use_is_copied_with_reason", async () => {
  vi.mocked(commands.copyToVault).mockResolvedValue({
    ...DTO,
    still_used: ["identity digitalocean-generic: copied, still used by 1 host here"],
  });
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault › prod" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  // F: moved hosts, but the identity still used here is copied and kept, and the confirm says why.
  const list = await screen.findByRole("list", { name: "What goes" });
  const row = within(list).getByText("identity digitalocean-generic").closest("li");
  expect(row).toHaveTextContent("copy: still used by 1 host here");
});

it("Copy to… on a host row in a team vault goes into Personal", async () => {
  await ready();
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^team-db\b/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy to…" }));
  const dlg = await screen.findByRole("dialog", { name: "Copy or move team-db" });
  await userEvent.click(within(dlg).getByRole("radio", { name: "Personal › jump" }));
  await userEvent.click(within(dlg).getByRole("button", { name: "Copy…" }));
  await screen.findByRole("dialog", { name: "Copy 1 host to Personal › jump?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "t1", hosts: ["h2"], folders: [], also_copy: [], to: "p", target: ["jump"] },
    "preview_copy",
  );
  // Into Personal: no one else to name, nothing waits.
  expect(screen.queryByText(/Encrypted for/)).toBeNull();
  expect(screen.queryByText(/Ready to send/)).toBeNull();
});

it("a destination in the source vault itself moves there as a Cut and Paste would, with no copy between vaults", async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "Personal › jump" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("p", ["ARIA"], ["jump"]));
  expect(commands.copyToVault).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("from a team vault, its own folders are not destinations (nothing moves inside a team vault)", async () => {
  await ready();
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^team-db\b/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  const prod = await screen.findByRole("radio", { name: "ARIA Team Vault › prod" });
  expect(prod).toBeDisabled();
  expect(prod).toHaveAccessibleDescription("Same vault");
  expect(screen.getByRole("radio", { name: "Personal › jump" })).toBeEnabled();
});
