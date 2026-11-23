import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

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
const TEAM = {
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:p/v.git",
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  secret_folders: [],
};
vi.mock("../../bindings", () => ({
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => [
      host("h1", "mine", "p", ["lab"]),
      host("h2", "team-db", "t1", ["prod"]),
      host("h3", "ops-box", "p", ["ops"]),
    ]),
    moveHost: vi.fn(async () => null),
    copyEntries: vi.fn(async () => null),
    copyDestinations: vi.fn(async () => []),
    copyToVault: vi.fn(async () => ({
      hosts: 1,
      identities: 0,
      keys: 0,
      secrets: 0,
      not_copied: [],
      reused: [],
      readers: [],
      still_used: [],
      kept: null,
      encrypted_for: [],
      readers_digest: null,
      waits: false,
      deferred: false,
    })),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => [{ ...TEAM, id: "p", name: "Personal", role: "owner", remote: null }, TEAM]),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    getFolderSettings: vi.fn(async () => ({})),
    checkFolderName: vi.fn(async () => null),
    checkNewFolder: vi.fn(async (_v: string, p: string[]) =>
      p.includes("ünï")
        ? Promise.reject({
            kind: "Forbidden",
            message: "only an admin can create a folder with a non-ASCII name",
            details: null,
          })
        : null,
    ),
    renameFolder: vi.fn(async () =>
      Promise.reject({ kind: "Forbidden", message: "only an admin can rename a folder", details: null }),
    ),
  },
}));
import { commands } from "../../bindings";
import { HostsTab } from "../hosts/HostsTab";
import { useHosts } from "../../state/hosts";
import { showEditor, useUi } from "../../state/ui";
import { showVault, useVaultTab } from "./store";

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({ vaults: [], navVault: null, vault: null, hosts: [] });
  useUi.setState({ openTool: vi.fn(), active: "hosts" });
  showEditor(null);
});

/** Brings the team vault into view (the vault tab's menu does this) and returns its "All hosts". */
const teamAll = async () => {
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
  act(() => showVault("t1"));
  await screen.findByRole("button", { name: "Open vault Platform team" });
  return screen.getByRole("treeitem", { name: /^All hosts/ });
};

it("nav_shows_one_vault_at_a_time", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const tree = await screen.findByRole("tree", { name: "Hosts and folders" });
  await within(tree).findByText("Personal");
  // Personal in view: its own hosts and folders only, no team section.
  expect(await screen.findByRole("row", { name: /^mine\b/ })).toBeInTheDocument();
  expect(screen.queryByRole("row", { name: /^team-db\b/ })).toBeNull();
  expect(within(tree).queryByRole("button", { name: "Open vault Platform team" })).toBeNull();
  fireEvent.click(await teamAll());
  expect(await screen.findByRole("row", { name: /^team-db\b/ })).toBeInTheDocument();
  expect(screen.queryByRole("row", { name: /^mine\b/ })).toBeNull();
  expect(within(tree).queryByText("Personal")).toBeNull();
  expect(within(tree).queryByRole("treeitem", { name: /^lab/ })).toBeNull();
});

it("the vault heading opens the Vault tab", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await teamAll();
  await userEvent.click(await screen.findByRole("button", { name: "Open vault Platform team" }));
  expect(useUi.getState().openTool).toHaveBeenCalledWith("tool:vault");
  expect(useVaultTab.getState().tab).toMatchObject({ id: "t1", section: "overview" });
});

it("the vault heading's right-click menu matches the board", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await teamAll();
  fireEvent.contextMenu(await screen.findByRole("button", { name: "Open vault Platform team" }));
  const menu = await screen.findByRole("menu", { name: "Vault actions" });
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Open vault", "Sync now", "Copy remote URL", "Remove from this computer…"]);
});

it("new host sends the vault the nav is in, and waits while the vault is unknown", async () => {
  vi.mocked(commands.vaultInfo).mockRejectedValueOnce(new Error("locked"));
  vi.mocked(commands.listVaults).mockRejectedValueOnce(new Error("locked"));
  const { unmount } = render(<HostsTab onOpenTool={() => {}} />);
  // Nothing loaded: New host is greyed with the reason, and nothing opens.
  fireEvent.click(await screen.findByRole("button", { name: "New…" }));
  const add = await screen.findByRole("menuitem", { name: /New host/ });
  expect(add).toHaveAttribute("aria-disabled", "true");
  expect(add).toHaveTextContent("Choose a vault");
  unmount();
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await teamAll());
  await waitFor(() => expect(useHosts.getState().navVault).toBe("t1"));
  fireEvent.click(screen.getByRole("button", { name: "New…" }));
  fireEvent.click(await screen.findByRole("menuitem", { name: /New host/ }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: null, folder: [], vaultId: "t1" });
});

it("new_folder_and_folder_settings_from_recent_go_to_the_open_vault", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await teamAll();
  // From Recent (not a folder of any vault): the open vault still decides, never the selection.
  fireEvent.click(screen.getByRole("treeitem", { name: /^Recent/ }));
  fireEvent.click(await screen.findByRole("button", { name: "New folder" }));
  await userEvent.type(screen.getByRole("textbox"), "edge");
  await waitFor(() => expect(commands.checkNewFolder).toHaveBeenLastCalledWith("t1", ["edge"]));
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  // The new folder opens in the team vault, and its settings are the team vault's.
  await userEvent.click(await screen.findByRole("button", { name: "Folder settings" }));
  expect(useUi.getState().editor).toMatchObject({ kind: "folder", folder: ["edge"], vaultId: "t1" });
});

it("a refused folder name in a team vault shows the backend's reason inline", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await teamAll());
  fireEvent.click(await screen.findByRole("button", { name: "New folder" }));
  await userEvent.type(screen.getByRole("textbox"), "ünï");
  expect(await screen.findByRole("alert")).toHaveTextContent("only an admin can create a folder with a non-ASCII name");
  expect(commands.checkNewFolder).toHaveBeenLastCalledWith("t1", ["ünï"]);
});

it("a team host dropped on a personal folder makes no moveHost call and says why", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await teamAll());
  const row = await screen.findByRole("row", { name: /^team-db\b/ });
  fireEvent.dragStart(row);
  // Mid-drag the personal vault comes into view (one vault at a time): its folders still refuse the team host.
  act(() => showVault("p"));
  const target = await screen.findByRole("treeitem", { name: /^lab/ });
  // A refusing folder neither accepts the drag nor shows as a target.
  const over = fireEvent.dragOver(target);
  expect(over).toBe(true);
  expect(target.className).not.toContain("drop-target");
  fireEvent.drop(target);
  expect(
    await screen.findByText("Hosts aren't dragged between vaults. Use Copy to… or Move to…, or Cut and Paste."),
  ).toBeInTheDocument();
  expect(commands.moveHost).not.toHaveBeenCalled();
});

it("a team vault's folder rows in the list take no drop, as its tree folders take none", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await teamAll());
  const row = await screen.findByRole("row", { name: /^team-db\b/ });
  const target = await screen.findByRole("row", { name: /^prod, folder/ });
  fireEvent.dragStart(row);
  expect(fireEvent.dragOver(target)).toBe(true);
  expect(target.className).not.toContain("drop-target");
  fireEvent.drop(target);
  expect(commands.moveHost).not.toHaveBeenCalled();
});

it("a same-vault drop still moves", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^mine\b/ });
  const target = screen.getByRole("treeitem", { name: /^ops/ });
  fireEvent.dragStart(row);
  fireEvent.dragOver(target);
  fireEvent.drop(target);
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", ["ops"]));
});

it("cut and paste of a team host into a personal folder is refused the same way", async () => {
  const { moveHostsTo } = await import("../hosts/moves");
  useHosts.setState({
    hosts: [host("h2", "team-db", "t1", ["prod"])] as never,
    vaults: [{ ...TEAM, id: "p", role: "owner" }, TEAM] as never,
  });
  expect(await moveHostsTo(["h2"], ["lab"])).toMatch(/aren't dragged between vaults/);
  expect(commands.moveHost).not.toHaveBeenCalled();
});

it("copying a team host and pasting into a personal folder opens the copy confirm, never copyEntries", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await teamAll());
  const row = await screen.findByRole("row", { name: /^team-db\b/ });
  row.focus();
  await userEvent.keyboard("{Control>}c{/Control}");
  act(() => showVault("p"));
  const target = await screen.findByRole("treeitem", { name: /^lab/ });
  target.focus();
  await userEvent.keyboard("{Control>}v{/Control}");
  // Owner R3: a Paste in another vault opens the confirm, pre-filled with Copy (never a silent paste).
  expect(await screen.findByRole("dialog", { name: "Copy 1 host to Personal › lab?" })).toBeInTheDocument();
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "t1", hosts: ["h2"], folders: [], also_copy: [], to: "p", target: ["lab"], readers_digest: null },
    "preview_copy",
  );
  expect(commands.copyEntries).not.toHaveBeenCalled();
});

it("hosts_new_menu_offers_join_team_vault", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("button", { name: "New…" }));
  const items = await screen.findAllByRole("menuitem");
  expect(items.map((i) => i.textContent?.replace(/Ctrl.*$/, ""))).toEqual([
    "New host",
    "Add team vault…",
    "Join team vault…",
  ]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Join team vault…" }));
  expect(useUi.getState().editor).toEqual({ kind: "join" });
});
