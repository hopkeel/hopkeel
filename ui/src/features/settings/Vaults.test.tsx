import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { VaultSummaryDto } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    putSyncSettings: vi.fn(async () => null),
    removePersonalRemote: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
  SYNC_EVENT: "sync-round",
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { useVaultTab } from "../vaults/store";
import { SYNC_KEY, useSyncSettings } from "../vaults/syncSettings";
import { Vaults } from "./Vaults";

const team: VaultSummaryDto = {
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:platform/hopkeel-vault.git",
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
  secret_folders: [],
  admin_only_outdated: false,
};
beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useSyncSettings.setState({ interval_min: 5, on_focus: true });
  useUi.setState({ settingsFocus: null, editor: null });
  useHosts.setState({
    vaults: [
      {
        ...team,
        id: "p",
        name: "Personal",
        role: "owner",
        remote: null,
        state: { type: "LocalOnly" },
      },
      team,
    ],
  });
});

it("vaults_table_lists_each_vault_with_remote_role_and_sync", () => {
  render(<Vaults />);
  expect(screen.getByRole("heading", { level: 2, name: "Vaults" })).toBeInTheDocument();
  const rows = screen.getAllByRole("row").slice(1);
  expect(
    within(rows[0] as HTMLElement)
      .getAllByRole("cell")
      .map((c) => c.textContent),
  ).toEqual(["Personal", "None", "Owner", "Local only", ""]);
  const t = within(rows[1] as HTMLElement).getAllByRole("cell");
  expect(t.map((c) => c.textContent)).toEqual(["Platform team", team.remote, "Admin", "Up to date", ""]);
  expect(screen.getAllByRole("columnheader").map((c) => c.textContent)).toEqual([
    "Vault",
    "Remote",
    "You",
    "Sync",
    "Actions",
  ]);
});

it("the_row_menu_matches_the_vault_heading_menu", async () => {
  render(<Vaults />);
  await userEvent.click(screen.getByRole("button", { name: "More actions for Platform team" }));
  const menu = await screen.findByRole("menu");
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Open vault", "Sync now", "Copy remote URL", "Remove from this computer…"]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Sync now" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
  await userEvent.click(screen.getByRole("button", { name: "More actions for Platform team" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Remove from this computer…" }));
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "settings" });
});

it("add_team_vault_opens_the_add_flyover", async () => {
  render(<Vaults />);
  await userEvent.click(screen.getByRole("button", { name: "Add team vault" }));
  expect(useUi.getState().editor).toMatchObject({
    kind: "vault",
    mode: "clone",
  });
});

it("sync_settings_default_to_5_minutes_and_on_front_and_persist_and_push", async () => {
  render(<Vaults />);
  const every = screen.getByRole("combobox", { name: "Sync every" });
  expect(every).toHaveValue("5");
  expect([...(every as HTMLSelectElement).options].map((o) => o.text)).toEqual([
    "1 minute",
    "5 minutes",
    "15 minutes",
    "60 minutes",
  ]);
  await userEvent.selectOptions(every, "15");
  expect(JSON.parse(localStorage.getItem(SYNC_KEY) ?? "null")).toEqual({
    interval_min: 15,
    on_focus: true,
  });
  const sw = screen.getByRole("switch", {
    name: "Sync when Hopkeel comes to the front",
  });
  expect(sw).toBeChecked();
  expect(screen.getByText("Skipped if it synced less than a minute ago.")).toBeInTheDocument();
  await userEvent.click(sw);
  expect(sw).not.toBeChecked();
  expect(useSyncSettings.getState()).toMatchObject({
    interval_min: 15,
    on_focus: false,
  });
});

it("the_sync_cell_uses_the_footer_mapping_and_shows_the_last_sync", async () => {
  const { useSync } = await import("../vaults/sync");
  useSync.setState({ lastAt: { t1: Date.now() / 1000 - 120 } });
  const r = render(<Vaults />);
  expect(screen.getByText("· 2 min ago")).toBeInTheDocument();
  r.unmount();
  useHosts.setState({
    vaults: [{ ...team, state: { type: "WaitingForReview", unverified: 2 } }],
  });
  render(<Vaults />);
  expect(document.querySelector(".set-vt .sdot.fail")).toBeNull();
});

const items = async (name: string) => {
  await userEvent.click(screen.getByRole("button", { name: `More actions for ${name}` }));
  return within(await screen.findByRole("menu")).getAllByRole("menuitem");
};

it("personal_menu_offers_add_a_remote_and_show_in_hosts", async () => {
  useUi.setState({ active: "tool:settings" });
  render(<Vaults />);
  const menu = await items("Personal");
  expect(menu.map((i) => i.textContent)).toEqual(["Add a remote…", "Show in Hosts"]);
  expect(document.querySelectorAll("[role=menu] [role=separator]")).toHaveLength(1);
  await userEvent.click(screen.getByRole("menuitem", { name: "Add a remote…" }));
  expect(useUi.getState().editor).toEqual({ kind: "remote" });
  await userEvent.click((await items("Personal"))[1] as HTMLElement);
  expect(useUi.getState().active).toBe("hosts");
});

it("personal_menu_with_a_remote_syncs_copies_and_removes_after_confirm", async () => {
  const url = "git@git.example.com:you/hopkeel-personal.git";
  useHosts.setState({
    vaults: [
      {
        ...team,
        id: "p",
        name: "Personal",
        role: "owner",
        remote: url,
        state: { type: "UpToDate" },
      },
      team,
    ],
  });
  render(<Vaults />);
  expect(screen.getAllByRole("row")[1]).toHaveTextContent(url);
  const menu = await items("Personal");
  expect(menu.map((i) => i.textContent)).toEqual(["Sync now", "Copy remote URL", "Remove remote…"]);
  // Nothing is deleted: not styled as destructive.
  expect(menu[2]?.className).not.toMatch(/danger/);
  await userEvent.click(menu[0] as HTMLElement);
  expect(commands.syncNow).toHaveBeenCalledWith("p");
  await userEvent.click((await items("Personal"))[2] as HTMLElement);
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("heading")).toHaveTextContent("Stop syncing Personal with this remote?");
  expect(dlg).toHaveTextContent("Your vault stays on this computer and nothing on the sync server is changed.");
  // Nothing is deleted: the confirm's button is not destructive either.
  expect(within(dlg).getByRole("button", { name: "Remove remote" })).not.toHaveClass("btn-danger");
  await userEvent.click(within(dlg).getByRole("button", { name: "Cancel" }));
  expect(commands.removePersonalRemote).not.toHaveBeenCalled();
  await userEvent.click((await items("Personal"))[2] as HTMLElement);
  await userEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", {
      name: "Remove remote",
    }),
  );
  expect(commands.removePersonalRemote).toHaveBeenCalledWith(true);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});
