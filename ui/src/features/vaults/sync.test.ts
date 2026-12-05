import { beforeEach, expect, it, vi } from "vitest";
import type { SyncEvent, VaultSummaryDto } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    putSyncSettings: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    listConflicts: vi.fn(async () => [{ path: "hosts/db-1.toml", label: "db-1", host_id: null }]),
  },
  SYNC_EVENT: "sync-round",
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { useNotices } from "../notify/store";
import { forgetReview, onSyncEvent, runSyncNow, useSync } from "./sync";
import { pushSyncSettings, setSyncSettings, useSyncSettings } from "./syncSettings";

const team = (over: Partial<VaultSummaryDto> = {}): VaultSummaryDto => ({
  id: "t1",
  name: "Platform team",
  remote: "git@x:p/v.git",
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  ready_to_send: 0,
  helper_sign_in: false,
  ...over,
});
const ev = (over: Partial<SyncEvent>): SyncEvent => ({
  vault_id: "t1",
  state: { type: "UpToDate" },
  detail: "",
  action: null,
  attention: null,
  applied: 0,
  groups: [],
  at: 1_700_000_000,
  review: "",
  ...over,
});
const items = () => useNotices.getState().items;

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useNotices.setState({ items: [] });
  useSync.setState({ running: {}, lastAt: {}, fail: {} });
  useHosts.setState({ vaults: [team()] });
});

it("events_update_the_footer_state_and_attention", () => {
  onSyncEvent(
    ev({
      state: { type: "Behind", incoming: 3 },
      attention: { type: "SignIn" },
    }),
  );
  expect(useHosts.getState().vaults[0]).toMatchObject({
    state: { type: "Behind", incoming: 3 },
    attention: { type: "SignIn" },
  });
  expect(useSync.getState().lastAt.t1).toBe(1_700_000_000);
});

it("review_and_conflicts_are_action_items_deduped_per_vault_and_resolved_when_clear", async () => {
  const review = ev({
    state: { type: "WaitingForReview", unverified: 2 },
    detail: "2 unverified changes in Platform team",
    action: "Review",
  });
  onSyncEvent(review);
  onSyncEvent(review);
  expect(items()).toHaveLength(1);
  expect(items()[0]).toMatchObject({
    kind: "action",
    title: "2 unverified changes in Platform team",
    actions: [{ label: "Review" }],
    link: { vault: { id: "t1", section: "changes" } },
  });
  onSyncEvent(
    ev({
      state: { type: "Conflicts", paths: ["db-1"] },
      detail: "1 conflict in Platform team",
      action: "Resolve",
    }),
  );
  expect(items().map((n) => n.actions[0]?.label)).toEqual(["Resolve…"]);
  // Resolve…, and the notice itself, open the conflict flyover on the first file waiting.
  expect(items()[0]).toMatchObject({ link: { conflict: { vault: "t1" } }, place: "Platform team › Resolve conflict" });
  useUi.setState({ editor: null });
  const { openDeepLink } = await import("../notify/deepLink");
  openDeepLink(items()[0]?.link ?? {});
  await vi.waitFor(() =>
    expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/db-1.toml" }),
  );
  useUi.setState({ editor: null });
  items()[0]?.actions[0]?.run();
  await vi.waitFor(() =>
    expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/db-1.toml" }),
  );
  onSyncEvent(ev({}));
  expect(items()).toEqual([]);
});

it("sign_in_is_one_action_item_however_many_rounds_repeat_it_and_leaves_on_success", async () => {
  const si = ev({
    attention: { type: "SignIn" },
    action: "SignIn",
    detail: "Sign in to sync Platform team",
  });
  for (let i = 0; i < 3; i++) onSyncEvent(si);
  expect(items()).toHaveLength(1);
  expect(items()[0]).toMatchObject({
    kind: "action",
    title: "Sign in to sync Platform team",
    actions: [{ label: "Sync now" }],
  });
  items()[0]?.actions[0]?.run();
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
  onSyncEvent(ev({}));
  expect(items()).toEqual([]);
});

it("errors_are_one_keyed_notice_each_and_offline_is_never_a_notice", () => {
  const e = ev({
    attention: { type: "Error", kind: "Net", message: "bad url" },
    detail: "Couldn't sync Platform team: bad url",
  });
  onSyncEvent(e);
  onSyncEvent(e);
  expect(items()).toHaveLength(1);
  expect(items()[0]).toMatchObject({ kind: "notice" });
  onSyncEvent(
    ev({
      attention: { type: "Error", kind: "Net", message: "other" },
      detail: "Couldn't sync Platform team: other",
    }),
  );
  expect(items()).toHaveLength(1);
  onSyncEvent(ev({ state: { type: "Offline", queued: 2 } }));
  expect(items()).toEqual([]);
});

it("history_rewritten_and_refused_are_keyed_action_items_deduped_and_resolved_on_clear", () => {
  const hist = ev({ state: { type: "HistoryRewritten" }, detail: "Platform team: the remote's history was rewritten" });
  onSyncEvent(hist);
  onSyncEvent(hist);
  expect(items()).toHaveLength(1);
  expect(items()[0]).toMatchObject({
    kind: "action",
    key: "sync-history:t1",
    title: "Remote history rewritten in Platform team",
    actions: [{ label: "What now?" }],
    link: { vault: { id: "t1", section: "overview" } },
  });
  const refused = ev({ state: { type: "LocalChangesRefused", count: 3, reason: "no write access" } });
  onSyncEvent(refused);
  onSyncEvent(refused);
  expect(items()).toHaveLength(1);
  expect(items()[0]).toMatchObject({
    kind: "action",
    key: "sync-refused:t1",
    title: "3 of your changes weren't accepted in Platform team",
    actions: [{ label: "Details" }],
  });
  onSyncEvent(ev({ state: { type: "PushFailed", reason: "remote ahead" } }));
  expect(items()).toEqual([]);
});

it("each_applied_change_group_posts_a_notice_that_opens_activity", () => {
  const g = (short: string, text: string, security: number) => ({
    change: short + "0".repeat(33),
    short,
    text,
    security,
  });
  onSyncEvent(
    ev({
      applied: 3,
      groups: [g("a41c9e2", "Priya changed 3 hosts in prod/", 2), g("e03aa91", "Priya added host staging/worker", 0)],
    }),
  );
  expect(items()).toMatchObject([
    {
      kind: "notice",
      title: "Priya changed 3 hosts in prod/",
      warn: "2 security-relevant",
      place: "Platform team › Activity › a41c9e2",
    },
    {
      kind: "notice",
      title: "Priya added host staging/worker",
      warn: undefined,
      link: { vault: { id: "t1", section: "activity", change: "e03aa91" + "0".repeat(33) } },
    },
  ]);
  // A round that applied many: one notice for the lot. Nothing to tell (only endorses): no notice.
  useNotices.setState({ items: [] });
  onSyncEvent(ev({ applied: 6, groups: [1, 2, 3, 4, 5, 6].map((i) => g(`000000${i}`, `change ${i}`, 1)) }));
  expect(items()).toMatchObject([{ title: "6 changes synced in Platform team", warn: "6 security-relevant" }]);
  useNotices.setState({ items: [] });
  onSyncEvent(ev({ applied: 1 }));
  expect(items()).toEqual([]);
});

it("sync_now_shows_syncing_while_it_runs_and_ignores_a_second_press", async () => {
  let done: (s: { type: "UpToDate" }) => void = () => {};
  vi.mocked(commands.syncNow).mockReturnValueOnce(new Promise((r) => (done = r)));
  const p = runSyncNow("t1");
  expect(useSync.getState().running.t1).toBe(true);
  await runSyncNow("t1");
  expect(commands.syncNow).toHaveBeenCalledTimes(1);
  done({ type: "UpToDate" });
  await p;
  expect(useSync.getState().running.t1).toBeUndefined();
});

it("the_device_sync_setting_is_pushed_at_start_and_on_every_change", () => {
  const stop = pushSyncSettings();
  expect(commands.putSyncSettings).toHaveBeenLastCalledWith({
    interval_min: 5,
    on_focus: true,
  });
  setSyncSettings({ interval_min: 15 });
  expect(commands.putSyncSettings).toHaveBeenLastCalledWith({
    interval_min: 15,
    on_focus: true,
  });
  expect(JSON.parse(localStorage.getItem("hopkeel.sync.v1") ?? "null")).toEqual({ interval_min: 15, on_focus: true });
  stop();
  setSyncSettings({ on_focus: false });
  expect(commands.putSyncSettings).toHaveBeenCalledTimes(2);
  expect(useSyncSettings.getState().on_focus).toBe(false);
});

it("the_recovered_device_names_why_it_refuses_an_unrelated_history", () => {
  useNotices.setState({ items: [] });
  useHosts.setState({ vaults: [team({ id: "p", name: "Personal", role: "owner" })] });
  const detail =
    "Personal: the remote holds an unrelated history (another device sent a vault history this one replaced): nothing was applied";
  onSyncEvent(ev({ vault_id: "p", state: { type: "HistoryRewritten" }, detail }));
  const n = items().find((x) => x.key === "sync-history:p");
  expect(n?.kind).toBe("action");
  expect(n?.title).toContain("the remote holds an unrelated history");
  expect(n?.actions.map((a) => a.label)).toEqual(["What now?"]);
});

it("host badges reload when what waits for review may have changed, though nothing was applied", () => {
  const list = vi.mocked(commands.listHosts);
  onSyncEvent(ev({ review: "a" }));
  expect(list).toHaveBeenCalledTimes(1);
  // Every later round while the same change waits: no reload.
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 1 }, review: "a" }));
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 1 }, review: "a" }));
  expect(list).toHaveBeenCalledTimes(1);
  // A new fetch, an accept or a new trusted head moves the token.
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 2 }, review: "b" }));
  expect(list).toHaveBeenCalledTimes(2);
  // Another vault keeps its own token.
  onSyncEvent(ev({ vault_id: "t2", review: "b" }));
  expect(list).toHaveBeenCalledTimes(3);
  // A lock drops every token: the same token after an unlock reloads.
  useUi.setState((s) => ({ locks: s.locks + 1 }));
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 2 }, review: "b" }));
  expect(list).toHaveBeenCalledTimes(4);
  // A removed vault forgets its token.
  forgetReview("t1");
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 2 }, review: "b" }));
  expect(list).toHaveBeenCalledTimes(5);
});

/** Minimal team vaults: a round that refused a change from outside the vault says so once, as a notice whose action
 * opens the Sync center at that vault. */
it("a_refused_outside_change_is_one_notice_that_opens_the_sync_center", async () => {
  const { useSyncCenter } = await import("./center/store");
  const openTool = vi.fn();
  useUi.setState({ openTool, active: "hosts" });
  const refused = ev({ action: "Refused", detail: "A change from someone outside Platform team was refused" });
  onSyncEvent(refused);
  onSyncEvent(refused);
  expect(items()).toHaveLength(1);
  const n = items()[0];
  expect(n).toMatchObject({ kind: "notice", title: "A change from someone outside Platform team was refused" });
  n?.actions?.[0]?.run();
  expect(openTool).toHaveBeenCalledWith("tool:sync");
  expect(useSyncCenter.getState().view).toBe("t1");
});

/** A team vault has no Changes section: its Review opens the Sync center at that vault. */
it("a_team_vaults_review_opens_the_sync_center", async () => {
  const { useSyncCenter } = await import("./center/store");
  const openTool = vi.fn();
  useUi.setState({ openTool, active: "hosts" });
  onSyncEvent(ev({ state: { type: "WaitingForReview", unverified: 1 }, detail: "1 change waits" }));
  items()[0]?.actions?.[0]?.run();
  expect(openTool).toHaveBeenCalledWith("tool:sync");
  expect(useSyncCenter.getState().view).toBe("t1");
});
