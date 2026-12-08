import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

import type { VaultOverviewDto, VaultSettingsDto, VaultSummaryDto } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    vaultOverview: vi.fn(),
    rotationLists: vi.fn(async () => []),
    listMembers: vi.fn(async () => ({ members: [], can_edit: false, blocked: null })),
    vaultSettings: vi.fn(),
    putVaultSettings: vi.fn(async () => null),
    removeVault: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    pushMyVersion: vi.fn(async () => ({ type: "UpToDate" })),
    syncNow: vi.fn(async () => ({ type: "HistoryRewritten" })),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { useVaultTab } from "./store";
import { VaultTab } from "./VaultTab";
import { vaultSummary } from "../../test/fixtures";

const summary = (over: Partial<VaultSummaryDto> = {}) => vaultSummary({ unverified: 2, ...over });
const overview = (over: Partial<VaultOverviewDto> = {}): VaultOverviewDto => ({
  summary: summary(),
  trusted_head: { id: "e03aa91", by: "Priya", time: 1_700_000_000 },
  unsynced: 0,
  members: [
    { name: "Priya", role: "admin", devices: 2 },
    { name: "Marco", role: "member", devices: 1 },
  ],
  hosts: 14,
  folders: 3,
  secrets: 42,
  format: "version 1",
  not_shared: 0,
  device_name: "laptop",
  ...over,
});
const settings = (over: Partial<VaultSettingsDto> = {}): VaultSettingsDto => ({
  id: "7f3a9c1e",
  name: "Platform team",
  url: "git@git.example.com:platform/hopkeel-vault.git",
  auth: { type: "Identity", value: "i1" },
  ca_pem: null,
  paused: false,
  can_rename: true,
  ask_before_sending: false,
  prefs_error: null,
  format: "version 1",
  account: null,
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview());
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings());
  vi.mocked(commands.listVaults).mockResolvedValue([summary()]);
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [summary()],
    identities: [{ id: "i1", vault_id: "p", label: "git-deploy", username: "git", auth_type: "key" }],
  });
  useVaultTab.setState({ tab: { id: "t1", section: "overview" } });
  useUi.setState({ closeTab: vi.fn() });
});

it("vault_tab_sections_and_overview_cards", async () => {
  render(<VaultTab />);
  const nav = screen.getByRole("navigation", { name: "Vault sections" });
  expect(within(nav).getByRole("button", { name: "Overview" })).toHaveAttribute("aria-current", "page");
  expect(within(nav).getByRole("button", { name: "Vault settings" })).toBeEnabled();
  expect(within(nav).getByRole("button", { name: "Members & access" })).toBeEnabled();
  // A team vault reviews nothing (owner 2026-11-23): no Changes section.
  expect(within(nav).queryByRole("button", { name: /^Changes/ })).toBeNull();
  expect(within(nav).getByRole("button", { name: "Activity" })).toBeEnabled();
  // Cards: needs review, using, members, this vault.
  expect(await screen.findByText("2 unverified changes")).toBeInTheDocument();
  expect(screen.getByText("e03aa91")).toBeInTheDocument();
  expect(screen.getByText("Trusted")).toBeInTheDocument();
  const members = screen.getByRole("region", { name: "Members" });
  expect(within(members).getByText("Priya")).toBeInTheDocument();
  expect(within(members).getByText("Marco")).toBeInTheDocument();
  expect(screen.getByText("14 in 3 folders")).toBeInTheDocument();
  expect(screen.getByText("version 1")).toBeInTheDocument();
  expect(screen.getByRole("heading", { level: 2, name: "Platform team" })).toBeInTheDocument();
});

/** Review M3: a link into a team vault's Changes (an old notice) never renders that page. */
it("a_team_vault_never_renders_changes", async () => {
  useVaultTab.setState({ tab: { id: "t1", section: "changes" } });
  render(<VaultTab />);
  expect(screen.queryByRole("region", { name: "Platform team changes" })).toBeNull();
  expect(await screen.findByRole("heading", { level: 2, name: "Platform team" })).toBeInTheDocument();
});

it("vault_overview_and_settings_name_no_storage_engine_words", async () => {
  const words = /\b(commit\w*|push\w*|pull\w*|branch\w*|git server)\b/i; // "repository" is the server's one name (owner, F12)
  const r = render(<VaultTab />);
  await screen.findByText("2 unverified changes");
  expect(document.body.textContent).not.toMatch(words);
  r.unmount();
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  await screen.findByRole("button", { name: "Remove from this computer…" });
  expect(document.body.textContent).not.toMatch(words);
});

it("settings_admin_can_rename_and_pause", async () => {
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  const name = await screen.findByLabelText("Vault name");
  expect(name).toBeEnabled();
  // Read-only URL and the controller's ruling line.
  expect(screen.getByText("git@git.example.com:platform/hopkeel-vault.git", { selector: ".v-fp" })).toBeInTheDocument();
  expect(screen.getByText("To use another address, remove this vault and add it again.")).toBeInTheDocument();
  await userEvent.clear(name);
  await userEvent.type(name, "Platform");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(commands.putVaultSettings).toHaveBeenLastCalledWith("t1", {
    name: "Platform",
    auth: { type: "Identity", value: "i1" },
    token: null,
    ca_pem: null,
    paused: false,
  });
  await waitFor(() => expect(toastTexts()).toContain("Renamed Platform team to Platform"));
  await userEvent.click(screen.getByRole("switch", { name: "Pause sync" }));
  expect(vi.mocked(commands.putVaultSettings).mock.lastCall![1]).toMatchObject({ paused: true });
});

/** R02 (board UsabilitySignIn): Signs in as names the account the server gave for a token; otherwise the server decides. */
it("settings_say_which_account_the_vault_signs_in_as", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings({ auth: { type: "Token" }, account: "priya-ops" }));
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  const r = render(<VaultTab />);
  expect(await screen.findByText("priya-ops")).toBeInTheDocument();
  expect(screen.getByText("The account the repository sees for every change from this vault.")).toBeInTheDocument();
  r.unmount();
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings());
  const r2 = render(<VaultTab />);
  expect(await screen.findByText("The server decides which account the SSH key belongs to.")).toBeInTheDocument();
  r2.unmount();
  // git's credential helper: the account it signed in as last time, and that other computers may differ.
  vi.mocked(commands.vaultSettings).mockResolvedValue(
    settings({ auth: { type: "CredentialHelper" }, account: "priya" }),
  );
  render(<VaultTab />);
  expect(await screen.findByText("(last time: priya)")).toBeInTheDocument();
  expect(screen.getByText(/Whatever account git on this computer is signed in as/)).toBeInTheDocument();
  expect(screen.getByText("Your other computers may be signed in as someone else.")).toBeInTheDocument();
});

it("settings_member_name_is_read_only_with_reason", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings({ can_rename: false, paused: true, ca_pem: "PEM" }));
  useHosts.setState({ vaults: [summary({ role: "member", state: { type: "Paused" } })] });
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  const name = await screen.findByLabelText("Vault name");
  expect(name).toBeDisabled();
  expect(name).toHaveAccessibleDescription("Only admins can rename the vault.");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  expect(screen.getByRole("switch", { name: "Pause sync" })).toBeChecked();
  expect(screen.getAllByText("Paused").length).toBeGreaterThan(0);
  expect(screen.getByRole("button", { name: "Remove" })).toBeInTheDocument();
});

it("overview_says_what_isnt_shared_with_this_device_yet", async () => {
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ not_shared: 3 }));
  useVaultTab.setState({ tab: { id: "t1", section: "overview" } });
  render(<VaultTab />);
  expect(
    await screen.findByText(
      "3 saved passwords and keys aren't shared with laptop yet. Another member's Hopkeel can share them.",
    ),
  ).toBeInTheDocument();
});

it("remove_confirm_names_unsynced_changes_and_removes_locally", async () => {
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ unsynced: 2 }));
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  await userEvent.click(await screen.findByRole("button", { name: "Remove from this computer…" }));
  const dlg = await screen.findByRole("dialog", { name: "Remove Platform team from this computer?" });
  expect(
    within(dlg).getByText(/The team's copy on git.example.com and everyone else's copies are not touched/),
  ).toBeInTheDocument();
  expect(within(dlg).getByText("2 changes on this computer were never synced and will be lost.")).toBeInTheDocument();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "Platform team");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove from this computer" }));
  expect(commands.removeVault).toHaveBeenCalledWith("t1");
  await waitFor(() => expect(useUi.getState().closeTab).toHaveBeenCalledWith("tool:vault"));
  expect(toastTexts()).toEqual(["Removed Platform team"]);
});

it("a rename that lands says Renamed, even when the reload after it fails", async () => {
  const refresh = useHosts.getState().refresh;
  useHosts.setState({ refresh: () => Promise.reject(new Error("list_vaults failed")) });
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  const name = await screen.findByLabelText("Vault name");
  await userEvent.clear(name);
  await userEvent.type(name, "Platform");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  // The save landed: no "Couldn't save"; the failed reload says so inline.
  await waitFor(() => expect(screen.getByText("list_vaults failed")).toBeInTheDocument());
  expect(toastTexts()).toEqual(["Renamed Platform team to Platform"]);
  useHosts.setState({ refresh });
});

it("remove_confirm_without_unsynced_has_no_warning", async () => {
  useVaultTab.setState({ tab: { id: "t1", section: "settings" } });
  render(<VaultTab />);
  await userEvent.click(await screen.findByRole("button", { name: "Remove from this computer…" }));
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).queryByText(/never synced/)).toBeNull();
});

it("a_joined_vault_shows_its_waiting_or_declined_state_after_a_restart", async () => {
  vi.mocked(commands.vaultOverview).mockResolvedValue(
    overview({
      summary: summary({ joining: "waiting", ready_to_send: 0, helper_sign_in: false }),
    }),
  );
  const { unmount } = render(<VaultTab />);
  expect(await screen.findByRole("region", { name: "Waiting for approval" })).toHaveTextContent(
    "Nothing is readable until an admin approves",
  );
  unmount();
  vi.mocked(commands.vaultOverview).mockResolvedValue(
    overview({
      summary: summary({ joining: "declined", ready_to_send: 0, helper_sign_in: false }),
    }),
  );
  render(<VaultTab />);
  expect(await screen.findByRole("region", { name: "Not approved" })).toHaveTextContent(
    "Ask the admin for a new invite.",
  );
});

it("team_vault_after_recovery_shows_the_named_reason_read_only_and_share_my_keys", async () => {
  const MSG = "This device was recovered. Ask an admin to re-add it — send them your key file.";
  const rec = summary({ read_only: true, read_only_reason: { type: "Recovered", message: MSG } });
  useHosts.setState({ vaults: [rec] });
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ summary: rec }));
  useUi.setState({ editor: null });
  render(<VaultTab />);
  expect(screen.getByText("Read-only")).toBeInTheDocument();
  const note = await screen.findByText(MSG);
  const row = note.closest("[role=status]");
  expect(row).not.toBeNull();
  await userEvent.click(within(row as HTMLElement).getByRole("button", { name: "Share my keys…" })); // why: checked just above
  expect(useUi.getState().editor).toEqual({ kind: "share" });
  await userEvent.click(within(row as HTMLElement).getByRole("button", { name: "Dismiss" })); // why: as above
  expect(screen.queryByText(MSG)).toBeNull();
});

it("a team vault that doesn't list this computer explains it, offers both ways in and its facts (FirstRunNotMember)", async () => {
  const nm = summary({
    name: "Platform team",
    remote: "git@git.example.com:platform/hopkeel-vault.git",
    read_only: true,
    read_only_reason: { type: "NotAMember" },
  });
  useHosts.setState({ vaults: [nm] });
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ summary: nm }));
  render(<VaultTab />);
  const guide = await screen.findByRole("region", { name: "This computer isn't a member of Platform team yet" });
  expect(guide).toHaveTextContent("Nothing is wrong with the vault.");
  expect(within(guide).getByRole("button", { name: "Use invite code" })).toBeInTheDocument();
  expect(guide).toHaveTextContent("Servergit.example.com");
  expect(guide).toHaveTextContent("AdminsPriya");
  expect(guide).toHaveTextContent("Last change");
  // Pair this computer explains that pairing replaces this computer's setup, then leads to Reset this computer.
  await userEvent.click(within(guide).getByRole("button", { name: "Pair this computer" }));
  await userEvent.click(await screen.findByRole("button", { name: "Go to Reset this computer" }));
  expect(useUi.getState().settingsFocus).toBe("reset");
  await userEvent.click(within(guide).getByRole("button", { name: "Remove it from this computer" }));
  expect(useVaultTab.getState().tab).toMatchObject({ section: "settings" });
});

it("after_recovery_replacing_the_remote_history_needs_a_round_then_a_confirm", async () => {
  const mine = summary({ id: "t1", role: "owner", replace_remote: true });
  useHosts.setState({ vaults: [mine] });
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ summary: mine }));
  const { unmount } = render(<VaultTab />);
  const card = await screen.findByRole("region", { name: "Replace the repository's history" });
  // Send my version needs a round that saw the rewritten history: sync first.
  await userEvent.click(within(card).getByRole("button", { name: "Sync now" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
  expect(commands.pushMyVersion).not.toHaveBeenCalled();
  unmount();
  const seen = { ...mine, state: { type: "HistoryRewritten" } as const };
  useHosts.setState({ vaults: [seen] });
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ summary: seen }));
  render(<VaultTab />);
  const card2 = await screen.findByRole("region", { name: "Replace the repository's history" });
  await userEvent.click(within(card2).getByRole("button", { name: "Send my version…" }));
  expect(commands.pushMyVersion).not.toHaveBeenCalled();
  const dlg = await screen.findByRole("dialog", { name: "Replace the repository's history with this computer's?" });
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "Platform team");
  await userEvent.click(within(dlg).getByRole("button", { name: "Replace history" }));
  expect(commands.pushMyVersion).toHaveBeenCalledWith("t1", true);
});

it("overview_leads_to_credentials_to_rotate_while_any_are_left", async () => {
  vi.mocked(commands.rotationLists).mockResolvedValue([
    {
      removal: "r1",
      name: "Marco",
      device: null,
      at: Date.UTC(2026, 10, 22, 12) / 1000,
      left: 3,
      items: [],
    },
  ]);
  useVaultTab.setState({ tab: { id: "t1", section: "overview" } });
  render(<VaultTab />);
  const card = await screen.findByRole("region", { name: "Credentials to rotate" });
  expect(card).toHaveTextContent("Marco left on 22 November. 3 credentials they could read still need changing.");
  await userEvent.click(within(card).getByRole("button", { name: "Show" }));
  expect(useVaultTab.getState().tab).toMatchObject({ id: "t1", section: "members" });
});

it("personal_vault_keeps_its_changes_section", () => {
  useHosts.setState({ vaults: [summary({ id: "p", role: "owner" })] });
  useVaultTab.setState({ tab: { id: "p", section: "overview" } });
  render(<VaultTab />);
  const nav = screen.getByRole("navigation", { name: "Vault sections" });
  expect(within(nav).getByRole("button", { name: /^Changes/ })).toBeEnabled();
});

it("old_role_vault_opens_read_only_with_the_reason", async () => {
  const message = "This vault was made with a test build of Hopkeel that had folder access, so it opens read-only.";
  const s = summary({ read_only: true, read_only_reason: { type: "FolderAccess", message } });
  useHosts.setState({ vaults: [s] });
  vi.mocked(commands.vaultOverview).mockResolvedValue(overview({ summary: s }));
  render(<VaultTab />);
  expect(await screen.findByText(message)).toBeInTheDocument();
  expect(screen.getByText("Read-only")).toHaveAttribute(
    "title",
    "Made with a test build of Hopkeel that had folder access.",
  );
});
