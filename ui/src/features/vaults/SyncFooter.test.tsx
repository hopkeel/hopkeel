import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { SyncAttention, SyncStateDto, VaultSummaryDto } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    pauseSync: vi.fn(async () => null),
    resumeSync: vi.fn(async () => null),
    pushMyVersion: vi.fn(async () => ({ type: "UpToDate" })),
    discardLocalChanges: vi.fn(async () => "refs/hopkeel/discarded/1"),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    listConflicts: vi.fn(async () => [{ path: "hosts/prod/db-1.toml", label: "db-1", host_id: "h1" }]),
  },
  SYNC_EVENT: "sync-round",
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { SyncFooter } from "./SyncFooter";
import { cameIn, useSync } from "./sync";
import { useSyncCenter } from "./center/store";
import { useVaultTab } from "./store";
import { vaultSummary } from "../../test/fixtures";

const vault = (over: Partial<VaultSummaryDto> = {}) => vaultSummary(over);
const personal = vault({
  id: "p",
  name: "Personal",
  role: "owner",
  remote: null,
  state: { type: "LocalOnly" },
});
const show = (state: SyncStateDto, over: Partial<VaultSummaryDto> = {}, attention: SyncAttention | null = null) => {
  const vaults = [personal, vault({ state, attention, ...over })];
  vi.mocked(commands.listVaults).mockResolvedValue(vaults);
  // The footer shows the open vault's sync state (owner R2): the team vault is in view.
  useHosts.setState({ vaults, navVault: "t1", vault: { id: "p", name: "Personal" } });
  return render(<SyncFooter />);
};

beforeEach(() => {
  vi.clearAllMocks();
  useSync.setState({ running: {}, lastAt: {}, fail: {} });
  useUi.setState({ settingsFocus: null });
  useVaultTab.setState({ tab: { id: "", section: "overview" } });
});

it("the_footer_shows_only_the_open_vaults_sync_state", async () => {
  show({ type: "Offline", queued: 2 });
  const foot = screen.getByRole("group", { name: "Sync" });
  const rows = within(foot).getAllByRole("button");
  expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["Platform team sync: Offline, 2 queued"]);
  expect(rows[0]?.querySelector(".sdot")).toHaveClass("off");
  expect(within(rows[0] as HTMLElement).getByText("Offline")).toBeInTheDocument();
  // Personal in view: its row alone, warning it has no copy anywhere else.
  act(() => useHosts.setState({ navVault: null }));
  const box = within(foot)
    .getAllByRole("status")
    .find((el) => el.classList.contains("v-loud")) as HTMLElement;
  expect(within(box).getByText("Only on this computer")).toBeInTheDocument();
  expect(screen.queryByText("Platform team")).toBeNull();
  await userEvent.click(within(box).getByRole("button", { name: "Back up…" }));
  expect(useUi.getState().editor).toEqual({ kind: "remote" });
});

it("ready_to_send_line_opens_the_sync_center_and_changes_came_in_opens_activity", async () => {
  show({ type: "UpToDate" }, { ready_to_send: 2 });
  await userEvent.click(screen.getByRole("button", { name: "Review 2 changes ready to send in Platform team" }));
  expect(useSyncCenter.getState().view).toBe("t1");
  expect(screen.getByText("2 ready to send")).toBeInTheDocument();
  act(() => cameIn("t1", 3));
  await userEvent.click(screen.getByRole("button", { name: "View 3 changes that came in to Platform team" }));
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "activity" });
  expect(screen.queryByText(/came in/)).toBeNull();
});

it("a_token_a_revoked_device_could_open_is_noted_in_the_footer_until_replaced", () => {
  show({ type: "UpToDate" }, { token_readable_by: ["old-laptop"] });
  expect(screen.getByText("Replace the access token: old-laptop could open it.")).toBeInTheDocument();
  cleanup();
  show({ type: "UpToDate" }, { token_readable_by: ["old-laptop", "spare-pc"] });
  expect(screen.getByText("Replace the access token: old-laptop and spare-pc could open it.")).toBeInTheDocument();
  cleanup();
  show({ type: "UpToDate" });
  expect(screen.queryByText(/Replace the access token/)).toBeNull();
});

it("credential_helper_vault_shows_sign_in_warning", async () => {
  show({ type: "UpToDate" }, { helper_sign_in: true });
  const box = screen.getAllByRole("status").find((el) => el.classList.contains("v-loud")) as HTMLElement;
  expect(within(box).getByText("Sign in to sync")).toBeInTheDocument();
  expect(within(box).getByText("Background sync can't use your git credential helper")).toBeInTheDocument();
  await userEvent.click(within(box).getByRole("button", { name: "Add a token…" }));
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "settings" });
});

it("untrusted_and_conflict_rows_are_loud_boxes_with_buttons", async () => {
  const r = show({ type: "WaitingForReview", unverified: 2 });
  // The loud box (the resolve outcome's region is the other status).
  const box = screen.getAllByRole("status").find((el) => el.classList.contains("v-loud")) as HTMLElement;
  expect(within(box).getByText("2 unverified changes")).toBeInTheDocument();
  expect(within(box).getByText("Still using the trusted version")).toBeInTheDocument();
  await userEvent.click(
    within(box).getByRole("button", {
      name: "Review 2 unverified changes in Platform team",
    }),
  );
  // A team vault has no Changes section (owner 2026-11-23): Review opens the Sync center there.
  expect(useSyncCenter.getState().view).toBe("t1");
  r.unmount();
  show({ type: "Conflicts", paths: ["hosts/prod/db-1.toml"] });
  const resolve = screen.getByRole("button", { name: "Resolve the conflict in db-1" });
  expect(resolve).toHaveTextContent("Resolve…");
  // Resolve… opens the conflict flyover on the first file waiting, not the Changes page.
  await userEvent.click(resolve);
  await waitFor(() =>
    expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/prod/db-1.toml" }),
  );
});

it("loud_states_win_over_the_credential_helper_sign_in_and_it_keeps_sync_now", async () => {
  show({ type: "Conflicts", paths: ["hosts/prod/db-1.toml"] }, { helper_sign_in: true });
  expect(screen.getByText("1 conflict")).toBeInTheDocument();
  expect(screen.queryByText("Sign in to sync")).toBeNull();
  cleanup();
  show({ type: "UpToDate" }, { helper_sign_in: true });
  const box = screen.getAllByRole("status").find((el) => el.classList.contains("v-loud")) as HTMLElement;
  expect(
    within(box)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["Sync now", "Add a token…"]);
  await userEvent.click(within(box).getByRole("button", { name: "Sync now" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
});

it("sign_in_box_offers_sync_now_and_it_runs", async () => {
  show({ type: "UpToDate" }, {}, { type: "SignIn" });
  await userEvent.click(screen.getByRole("button", { name: "Sync now" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
});

it("the_footer_reflects_a_running_sync_now", () => {
  useSync.setState({ running: { t1: true } });
  show({ type: "UpToDate" });
  expect(
    screen.getByRole("button", {
      name: "Platform team sync: Syncing…, get, verify, send",
    }),
  ).toBeInTheDocument();
});

it("popover_and_row_menus_match_board", async () => {
  show({ type: "PushFailed", reason: "the repository has changes you don't have yet", kind: "Ahead", said: null });
  await userEvent.click(
    screen.getByRole("button", {
      name: "Platform team sync: Sending failed, the repository has changes you don't have yet",
    }),
  );
  const pop = await screen.findByRole("dialog", { name: "Platform team sync" });
  expect(within(pop).getByText("git@git.example.com:platform/hopkeel-vault.git")).toBeInTheDocument();
  expect(
    within(pop)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["Sync now", "Sync settings…", "Pause sync"]);
  await userEvent.click(within(pop).getByRole("button", { name: "Pause sync" }));
  expect(commands.pauseSync).toHaveBeenCalledWith("t1");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Platform team sync" })).toBeNull());

  fireEvent.contextMenu(
    screen.getByRole("button", {
      name: "Platform team sync: Sending failed, the repository has changes you don't have yet",
    }),
  );
  const menu = await screen.findByRole("menu", {
    name: "Sync actions for Platform team",
  });
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Sync now", "Open vault", "Sync settings…"]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Sync settings…" }));
  expect(useUi.getState().settingsFocus).toBe("vaults");
});

it("paused_popover_offers_resume_not_sync_now", async () => {
  show({ type: "Paused" });
  await userEvent.click(screen.getByRole("button", { name: /Platform team sync: Paused/ }));
  const pop = await screen.findByRole("dialog", { name: "Platform team sync" });
  expect(
    within(pop)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["Resume sync", "Sync settings…"]);
  await userEvent.click(within(pop).getByRole("button", { name: "Resume sync" }));
  expect(commands.resumeSync).toHaveBeenCalledWith("t1");
});

it("history_rewritten_push_my_version_is_admin_only_and_needs_a_destructive_confirm", async () => {
  const r = show({ type: "HistoryRewritten" });
  await userEvent.click(screen.getByRole("button", { name: "What now?" }));
  const pop = await screen.findByRole("dialog", { name: "Platform team sync" });
  await userEvent.click(within(pop).getByRole("button", { name: "Send my version…" }));
  const dlg = await screen.findByRole("dialog", {
    name: "Replace the repository's history with your version?",
  });
  expect(commands.pushMyVersion).not.toHaveBeenCalled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Cancel" }));
  expect(commands.pushMyVersion).not.toHaveBeenCalled();
  await userEvent.click(await screen.findByRole("button", { name: "What now?" }));
  await userEvent.click(await screen.findByRole("button", { name: "Send my version…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "Platform team");
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: /Replace the repository/ })).getByRole("button", {
      name: "Send my version",
    }),
  );
  expect(commands.pushMyVersion).toHaveBeenCalledWith("t1", true);
  r.unmount();
  show({ type: "HistoryRewritten" }, { role: "member" });
  await userEvent.click(screen.getByRole("button", { name: "What now?" }));
  const mp = await screen.findByRole("dialog", { name: "Platform team sync" });
  expect(within(mp).queryByRole("button", { name: /Send my version/ })).toBeNull();
});

it("refused_changes_discard_needs_a_destructive_confirm_with_the_ruled_body", async () => {
  show({
    type: "LocalChangesRefused",
    count: 3,
    reason: "You no longer have write access to prod/",
  });
  expect(screen.getByText("3 of your changes weren't accepted")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Discard…" }));
  const dlg = await screen.findByRole("dialog", {
    name: "Discard 3 changes on this computer?",
  });
  expect(
    within(dlg).getByText("They're removed from your vault and kept in a recovery copy on this computer."),
  ).toBeInTheDocument();
  expect(commands.discardLocalChanges).not.toHaveBeenCalled();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "Platform team");
  await userEvent.click(within(dlg).getByRole("button", { name: "Discard" }));
  expect(commands.discardLocalChanges).toHaveBeenCalledWith("t1", true);
});

it("a_discard_confirm_never_names_zero_changes", async () => {
  show({ type: "LocalChangesRefused", count: 3, reason: "r" });
  await userEvent.click(screen.getByRole("button", { name: "Discard…" }));
  await screen.findByRole("dialog", { name: "Discard 3 changes on this computer?" });
  act(() => useHosts.setState({ vaults: [personal, vault({ state: { type: "UpToDate" } })] }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

it("personal_with_a_remote_syncs_like_any_vault", async () => {
  const url = "git@git.example.com:you/hopkeel-personal.git";
  const vaults = [{ ...personal, remote: url, state: { type: "HistoryRewritten" } as SyncStateDto }, vault()];
  useHosts.setState({ vaults, navVault: null });
  const r = render(<SyncFooter />);
  await userEvent.click(screen.getByRole("button", { name: "What now?" }));
  const pop = await screen.findByRole("dialog", { name: "Personal sync" });
  // The owner decides for their own vault (M3-R11), as an admin does for a team vault.
  expect(within(pop).getByRole("button", { name: "Send my version…" })).toBeInTheDocument();
  r.unmount();
  useHosts.setState({ vaults: [{ ...personal, remote: url, state: { type: "UpToDate" } }, vault()] });
  render(<SyncFooter />);
  await userEvent.click(screen.getByRole("button", { name: /^Personal sync: Up to date/ }));
  const up = await screen.findByRole("dialog", { name: "Personal sync" });
  expect(within(up).getByText(url)).toBeInTheDocument();
  await userEvent.click(within(up).getByRole("button", { name: "Pause sync" }));
  expect(commands.pauseSync).toHaveBeenCalledWith("p");
});

it("the resolve outcome's status region is there before any outcome, and says it when it comes (A-05)", async () => {
  const { announceResolved, useConflicts } = await import("./conflicts/store");
  useConflicts.setState({ status: "" });
  show({ type: "UpToDate" });
  const region = screen.getByTestId("resolve-status");
  expect(region).toHaveAttribute("role", "status");
  expect(region).toBeEmptyDOMElement();
  act(() => announceResolved("db-1 is resolved and sent."));
  await waitFor(() => expect(region).toHaveTextContent("db-1 is resolved and sent."));
  // The same words again: cleared first, so they are announced again.
  act(() => announceResolved("db-1 is resolved and sent."));
  expect(region).toBeEmptyDOMElement();
  await waitFor(() => expect(region).toHaveTextContent("db-1 is resolved and sent."));
});

/** Storage-neutral wording (owner's rule): no engine words in what the sync footer and its popover say. */
const ENGINE_WORDS = /\b(commit\w*|push\w*|pull\w*|branch\w*|git server)\b/i; // "repository" is the server's one name (owner, F12)
const said = () =>
  [
    document.body.textContent ?? "",
    ...[...document.querySelectorAll("[aria-label]")].map((e) => e.getAttribute("aria-label") ?? ""),
  ].join(" ");

it("the_sync_footer_and_popover_name_no_storage_engine_words_in_any_state", async () => {
  const states: SyncStateDto[] = [
    { type: "UpToDate" },
    { type: "Offline", queued: 2 },
    { type: "Behind", incoming: 1 },
    { type: "PushFailed", reason: "the repository has changes you don't have yet", kind: "Ahead", said: null },
    { type: "WaitingForReview", unverified: 1 },
    { type: "Conflicts", paths: ["hosts/prod/db-1.toml"] },
    { type: "LocalChangesRefused", count: 1, reason: "You no longer have write access to prod/" },
    { type: "HistoryRewritten" },
    { type: "LocalOnly" },
    { type: "Paused" },
    { type: "NotSynced" },
  ];
  for (const state of states) {
    const r = show(state);
    expect(said(), state.type).not.toMatch(ENGINE_WORDS);
    const open =
      screen.queryByRole("button", { name: "What now?" }) ??
      screen.queryByRole("button", { name: /^Platform team sync/ });
    if (open) {
      await userEvent.click(open);
      await screen.findByRole("dialog", { name: "Platform team sync" });
      expect(said(), state.type).not.toMatch(ENGINE_WORDS);
    }
    r.unmount();
    cleanup();
  }
});
