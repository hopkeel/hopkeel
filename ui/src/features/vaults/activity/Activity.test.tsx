import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ActivityDto, ActivityGroupDto, ChangeDiffDto, VaultSummaryDto } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: {
    listActivity: vi.fn(),
    changeDiff: vi.fn(),
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
  },
}));
vi.mock("../../../app/clipboard", () => ({ copyText: vi.fn(async () => undefined) }));
vi.mock("../../hosts/reveal", () => ({ showInHosts: vi.fn() }));
import { commands } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { showInHosts } from "../../hosts/reveal";
import { Activity } from "./Activity";
import { useSync } from "../sync";

const vault: VaultSummaryDto = {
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
  helper_sign_in: false,
};
const id = (s: string) => s + "0".repeat(40 - s.length);
const group = (short: string, text: string, over: Partial<ActivityGroupDto> = {}): ActivityGroupDto => ({
  id: id(short),
  short,
  kind: "verified",
  text,
  time: 1_700_000_000,
  items: [],
  security: 0,
  folder: ["staging"],
  ...over,
});
const A = group("a41c9e2", "Priya changed 3 hosts in prod/", {
  folder: ["prod"],
  items: [
    { file: "prod/api-2", text: "port 22 → 2222", security: true },
    { file: "prod/api-3", text: "jump through + edge-1", security: true },
    { file: "prod/db-1", text: "tags + #replica", security: false },
  ],
});
const B = group("e03aa91", "Priya added host staging/worker");
const C = group("5be0d17", "Marco added host staging/cache", { kind: "accepted" });
const data: ActivityDto = {
  rounds: [
    { at: 1_700_000_100, groups: [A, B] },
    { at: 1_700_000_000, groups: [C] },
  ],
};

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(commands.listActivity).mockResolvedValue(data);
});

it("activity_deeplink_outlines_group", async () => {
  render(<Activity vault={vault} change={B.id} />);
  const linked = await screen.findByRole("article", { name: /Priya added host staging\/worker/ });
  // The linked group is outlined and takes focus (A-05).
  expect(linked).toHaveAttribute("aria-current", "true");
  await waitFor(() => expect(linked).toHaveFocus());
  const a = screen.getByRole("article", { name: /Priya changed 3 hosts in prod\// });
  expect(a).not.toHaveAttribute("aria-current");
  // Rounds newest first, counted in groups.
  const rounds = screen.getAllByRole("heading", { level: 3, name: /^Synced / }).map((h) => h.textContent);
  expect(rounds).toHaveLength(2);
  expect(rounds[0]).toMatch(/· 2 changes$/);
  expect(rounds[1]).toMatch(/· 1 change$/);
  // An accepted change is tagged as what this device uses.
  expect(screen.getByRole("article", { name: /^Accepted for you: Marco/ })).toBeInTheDocument();
  // One row per item, security-relevant ones flagged; each opens the diff.
  expect(within(a).getByText("port 22 → 2222")).toBeInTheDocument();
  expect(within(a).getAllByText("Security-relevant")).toHaveLength(2);
  expect(within(a).getAllByRole("button", { name: /^View diff/ })).toHaveLength(3);
  expect(within(linked).queryByRole("button", { name: /^View diff/ })).toBeNull();

  // ⋯ in card order: View diff, Show hosts in Hosts, Copy change id (announced).
  await userEvent.click(within(a).getByRole("button", { name: /More actions for a41c9e2/ }));
  const items = (await screen.findAllByRole("menuitem")).map((m) => m.textContent);
  expect(items).toEqual(["View diff", "Show hosts in Hosts", "Copy change id"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Copy change id" }));
  expect(copyText).toHaveBeenCalledWith(A.id);
  await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("a41c9e2's change id is copied."));
  await userEvent.click(within(a).getByRole("button", { name: /More actions for a41c9e2/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Show hosts in Hosts" }));
  expect(showInHosts).toHaveBeenCalledWith("t1", ["prod"]);

  // View diff opens the change's diff in place; back returns focus to that button.
  const diff: ChangeDiffDto = {
    change: {
      id: A.id,
      short: A.short,
      kind: "verified",
      who: "Priya · laptop-2",
      reason: null,
      time: A.time,
      summary: [],
      security: [],
      values: [],
      note: null,
      can_endorse: false,
      endorse_reason: null,
      can_accept: false,
      accept_reason: null,
      too_large: false,
      ignored: false,
    },
    parents: [{ short: "e03aa91", trusted: true }],
    files: [],
  };
  vi.mocked(commands.changeDiff).mockResolvedValue(diff);
  await userEvent.click(within(a).getByRole("button", { name: "View diff for prod/api-3" }));
  expect(commands.changeDiff).toHaveBeenCalledWith("t1", A.id);
  await userEvent.click(await screen.findByRole("button", { name: "Activity" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "View diff for prod/api-3" })).toHaveFocus());
});

it("says when nothing has synced yet", async () => {
  vi.mocked(commands.listActivity).mockResolvedValue({ rounds: [] });
  render(<Activity vault={vault} />);
  expect(await screen.findByText(/Nothing synced yet/)).toBeInTheDocument();
});

it("reloads after every round, even when the state stays Up to date", async () => {
  render(<Activity vault={vault} />);
  await screen.findByRole("article", { name: /Priya changed 3 hosts/ });
  expect(commands.listActivity).toHaveBeenCalledTimes(1);
  act(() => useSync.setState((s) => ({ lastAt: { ...s.lastAt, t1: 1_700_000_500 } })));
  await waitFor(() => expect(commands.listActivity).toHaveBeenCalledTimes(2));
});

it("a reload that fails is said over the last list; a link to a change not listed is announced", async () => {
  render(<Activity vault={vault} change={id("fffffff")} />);
  await screen.findByRole("article", { name: /Priya changed 3 hosts/ });
  await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("That change isn't in Activity."));
  vi.mocked(commands.listActivity).mockRejectedValueOnce({ kind: "Busy", message: "this vault is syncing: try again" });
  act(() => useSync.setState((s) => ({ lastAt: { ...s.lastAt, t1: 1_700_000_900 } })));
  expect(await screen.findByRole("alert")).toHaveTextContent("this vault is syncing: try again");
  expect(screen.getByRole("article", { name: /Priya changed 3 hosts/ })).toBeInTheDocument();
});

it("a change whose host still exists edits it from the card's menu", async () => {
  const { useHosts } = await import("../../../state/hosts");
  const { useUi } = await import("../../../state/ui");
  const { host } = await import("../../../extensions/testManifest");
  useHosts.setState({ vaults: [vault], navVault: null, hosts: [host({ id: "w1", vault_id: "t1" })] });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  vi.mocked(commands.listActivity).mockResolvedValue({
    rounds: [{ at: 1, groups: [{ ...B, edits: [{ kind: "host", id: "w1", label: "worker" }] }] }],
  });
  render(<Activity vault={vault} />);
  await userEvent.click(await screen.findByRole("button", { name: /^More actions for e03aa91/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host worker…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "w1", folder: [] });
});

it("a host deleted after the page loaded is no longer offered (review M5)", async () => {
  const { useHosts } = await import("../../../state/hosts");
  const { host } = await import("../../../extensions/testManifest");
  useHosts.setState({ vaults: [vault], navVault: null, hosts: [host({ id: "w1", vault_id: "t1" })] });
  vi.mocked(commands.listActivity).mockResolvedValue({
    rounds: [{ at: 1, groups: [{ ...B, edits: [{ kind: "host", id: "w1", label: "worker" }] }] }],
  });
  render(<Activity vault={vault} />);
  await userEvent.click(await screen.findByRole("button", { name: /^More actions for e03aa91/ }));
  expect(await screen.findByRole("menuitem", { name: "Edit host worker…" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  act(() => useHosts.setState({ hosts: [] }));
  await userEvent.click(screen.getByRole("button", { name: /^More actions for e03aa91/ }));
  await screen.findByRole("menuitem", { name: "View diff" });
  expect(screen.queryByRole("menuitem", { name: "Edit host worker…" })).toBeNull();
});
