// Owner 2026-11-23 (board M3SyncCenter): the Sync center replaces the Ready to send dialog. All vaults, one page per
// vault (To send, Came in, problem first), numbered dots on a line, "up to here" both ways, the header badge.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { useToasts } from "../../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
import type { ChangeDto, FailKindDto, OutgoingDto, VaultSummaryDto } from "../../../bindings";

const A = "a".repeat(40);
const B = "b".repeat(40);
const C = "c".repeat(40);
vi.mock("../../../bindings", () => ({
  commands: {
    readyToSend: vi.fn(),
    listChanges: vi.fn(),
    sendChanges: vi.fn(async () => ({ type: "UpToDate" })),
    discardWaiting: vi.fn(async () => null),
    acceptUpTo: vi.fn(async () => 3),
    listActivity: vi.fn(async () => ({ rounds: [] })),
    dismissRefused: vi.fn(async () => null),
    previewRemoveRefused: vi.fn(async () => ({
      tip: "b".repeat(40),
      changes: [
        { id: "b".repeat(40), short: "bbbbbbb", by: "Marco", why: "Marco's access changed since this was made", at: 1 },
        { id: "c".repeat(40), short: "ccccccc", by: null, why: "Holds a file too large for a vault", at: 2 },
      ],
    })),
    removeRefusedChanges: vi.fn(async () => ({ type: "UpToDate" })),
    changeDiff: vi.fn(async () => ({
      change: { id: "x", short: "aaaaaaa" },
      parents: [{ short: "1234567", trusted: true }],
      files: [{ host: "db", path: "hosts/db.toml", security: false, rows: [], file_diff: "+port = 2222" }],
    })),
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    pauseSync: vi.fn(async () => null),
    resumeSync: vi.fn(async () => null),
    listConflicts: vi.fn(async () => []),
    pendingMoves: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
  SYNC_EVENT: "sync-round",
}));
import { commands } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { useChangesRev, when } from "../changes/actions";
import { useSync } from "../sync";
import { SyncFooter } from "../SyncFooter";
import { SyncButton } from "./SyncButton";
import { SyncCenter } from "./SyncCenter";
import { openSyncCenter, useSyncCenter } from "./store";
import { problemOf, stamp } from "./words";
import { vaultSummary } from "../../../test/fixtures";

const NOW = Math.floor(Date.now() / 1000);
const vault = (over: Partial<VaultSummaryDto> = {}) =>
  vaultSummary({ name: "ARIA Team Vault", remote: "git@git.aria.example:aria/vault.git", ...over });
const personal = vault({ id: "p", name: "Personal", role: "owner", remote: null, state: { type: "LocalOnly" } });
/** A vault that reviews what came in: since 2026-11-23 only a personal vault with a server does. */
const reviewed = (over: Partial<VaultSummaryDto> = {}) => vault({ role: "owner", ...over });
const outgoing: OutgoingDto[] = [
  { id: A, text: "You changed the password of prod-db", detail: "Sealed value changed", time: NOW - 3 * 3600 },
  { id: B, text: "You added host ARIA-Utility-ATL2", detail: "198.51.100.31", time: NOW - 2 * 3600 },
  { id: C, text: "You moved 2 hosts to ARIA / Staging", detail: null, time: NOW - 4 * 60 },
];
const change = (id: string, line: string, time: number, over: Partial<ChangeDto> = {}): ChangeDto => ({
  id,
  short: id.slice(0, 7),
  kind: "unverified",
  who: "Priya · laptop",
  reason: null,
  time,
  summary: [line],
  security: [],
  values: [],
  note: null,
  can_endorse: true,
  endorse_reason: null,
  can_accept: true,
  accept_reason: null,
  too_large: false,
  ignored: false,
  ...over,
});
// Newest first, as the backend lists them.
const incoming = [
  change(C, "infra/build-runner-3 · added", NOW - 600),
  change(B, "members · Sam added", NOW - 700),
  change(A, "infra/db-primary · address 10.0.4.12 → 10.0.4.20", NOW - 800),
];
const changesDto = (changes: ChangeDto[]) => ({
  changes,
  trusted: "1234567",
  waiting: changes.length,
  me: "You · admin",
  ignored: 0,
  accepted: [],
});

const show = (vaults: VaultSummaryDto[], view: string) => {
  vi.mocked(commands.listVaults).mockResolvedValue(vaults);
  useHosts.setState({ vaults, vault: { id: "p", name: "Personal" } });
  useSyncCenter.setState({ view, back: null });
  return render(<SyncCenter />);
};
const rowsOf = (name: string) => within(screen.getByRole("list", { name })).getAllByRole("listitem");

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(commands.readyToSend).mockResolvedValue(outgoing);
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto([]));
  useSync.setState({ running: {}, lastAt: {}, fail: {}, cameIn: {} });
  useChangesRev.setState({ rev: 0, busy: null, vault: null, err: null, status: null });
  useSyncCenter.setState({ view: "all", back: null });
  useUi.setState({ active: "hosts" });
});

it("sync_center_lists_every_vault_with_its_one_action", async () => {
  show(
    [
      personal,
      vault({ ready_to_send: 3 }),
      vault({ id: "t2", name: "Infra Team", unverified: 2, state: { type: "WaitingForReview", unverified: 2 } }),
      vault({
        id: "t3",
        name: "Ops",
        state: { type: "PushFailed", reason: "the server refused the sign-in", kind: "Other", said: null },
      }),
    ],
    "all",
  );
  expect(screen.getByRole("heading", { level: 1, name: "All vaults" })).toBeInTheDocument();
  // No vault asks before sending: changes go out on their own (owner call, round 1).
  expect(screen.getByText(/Changes go out on their own\. What came in waits here for you\./)).toBeInTheDocument();
  expect(screen.queryByText(/Nothing leaves this device until you send it/)).toBeNull();
  const rows = rowsOf("Vaults");
  expect(
    rows.map((r) =>
      within(r)
        .queryAllByRole("button")
        .map((b) => b.textContent),
    ),
  ).toEqual([[], ["Review and send"], ["Review"], ["Open vault settings…"]]);
  expect(within(rows[0] as HTMLElement).getByText("Local only")).toBeInTheDocument();
  expect(within(rows[1] as HTMLElement).getByText("3 to send")).toBeInTheDocument();
  expect(within(rows[2] as HTMLElement).getByText("2 came in for review")).toBeInTheDocument();
  expect(screen.getByText("Hopkeel also syncs on its own every 5 minutes.")).toBeInTheDocument();
  // The nav marks the vaults that need you with a dot, never a count.
  const nav = screen.getByRole("navigation", { name: "Sync center" });
  expect(within(nav).getByRole("button", { name: "ARIA Team Vault, needs you" })).toBeInTheDocument();
  expect(within(nav).getByRole("button", { name: "Personal" })).toBeInTheDocument();
  expect(nav.textContent).not.toMatch(/\d/);
  await userEvent.click(screen.getByRole("button", { name: "Sync all now" }));
  expect(vi.mocked(commands.syncNow).mock.calls.map((c) => c[0])).toEqual(["t1", "t2", "t3"]);
  await userEvent.click(
    within(rows[1] as HTMLElement).getByRole("button", { name: "Review and send ARIA Team Vault" }),
  );
  expect(useSyncCenter.getState().view).toBe("t1");
  expect(await screen.findByRole("heading", { level: 1, name: "ARIA Team Vault" })).toBeInTheDocument();
});

it("send_up_to_here_sends_that_row_and_above", async () => {
  show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const rows = rowsOf("To send");
  const sendLabels = rows.map((r) => within(r).getAllByRole("button").slice(-1)[0]?.textContent);
  expect(sendLabels).toEqual(["Send", "Send up to here", "Send up to here"]);
  const second = within(rows[1] as HTMLElement).getByRole("button", {
    name: "Send You added host ARIA-Utility-ATL2 and the 1 change above it",
  });
  // Pointing at it fills the dots and the line down to that row, and the label counts them.
  fireEvent.mouseEnter(second);
  expect(second).toHaveTextContent("Send these 2");
  expect(rows.map((r) => r.dataset.lit === "true")).toEqual([true, true, false]);
  // The line fills between lit dots only: it stops at the target dot (review M9).
  const half = (r: HTMLElement | undefined, h: string) =>
    r?.querySelector(`[data-half="${h}"]`)?.hasAttribute("data-on");
  expect([half(rows[0], "down"), half(rows[1], "up"), half(rows[1], "down"), half(rows[2], "up")]).toEqual([
    true,
    true,
    false,
    false,
  ]);
  fireEvent.mouseLeave(second);
  expect(second).toHaveTextContent("Send up to here");
  expect(rows.map((r) => r.dataset.lit === "true")).toEqual([false, false, false]);
  await userEvent.click(second);
  expect(commands.sendChanges).toHaveBeenCalledWith("t1", B);
  expect(await screen.findByText("Sent 2 changes just now. Teammates get them on their next sync.")).toHaveAttribute(
    "role",
    "status",
  );
  await userEvent.click(screen.getByRole("button", { name: "Send all 3 changes" }));
  await waitFor(() => expect(commands.sendChanges).toHaveBeenLastCalledWith("t1", C));
});

it("discard_lights_row_and_below_and_confirm_counts", async () => {
  show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const rows = rowsOf("To send");
  const discard = within(rows[1] as HTMLElement).getByRole("button", {
    name: "Discard You added host ARIA-Utility-ATL2",
  });
  fireEvent.focus(discard);
  expect(rows.map((r) => r.dataset.lit === "true")).toEqual([false, true, true]);
  fireEvent.blur(discard);
  await userEvent.click(discard);
  const ask = await screen.findByRole("dialog", { name: "Discard 2 changes on this computer?" });
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "ARIA Team Vault");
  await userEvent.click(within(ask).getByRole("button", { name: "Discard" }));
  expect(commands.discardWaiting).toHaveBeenCalledWith("t1", B);
});

it("accept_up_to_here_accepts_the_chain_in_one_step", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto(incoming));
  show([personal, reviewed({ unverified: 3, state: { type: "WaitingForReview", unverified: 3 } })], "t1");
  await screen.findByText("infra/build-runner-3 · added");
  // Review alone is not a problem (board "Changes that came in"): the rows lead.
  expect(screen.queryByRole("region", { name: "Sync problem" })).toBeNull();
  const rows = rowsOf("Came in");
  // Oldest first, on the same numbered line.
  expect(rows.map((r) => r.querySelector("b")?.textContent)).toEqual([
    "infra/db-primary · address 10.0.4.12 → 10.0.4.20",
    "members · Sam added",
    "infra/build-runner-3 · added",
  ]);
  expect(rows.map((r) => within(r).getByRole("button", { name: /^Accept/ }).textContent)).toEqual([
    "Accept",
    "Accept up to here",
    "Accept up to here",
  ]);
  const third = within(rows[2] as HTMLElement).getByRole("button", { name: /^Accept/ });
  fireEvent.mouseEnter(third);
  expect(third).toHaveTextContent("Accept these 3");
  fireEvent.mouseLeave(third);
  // Core takes the row and every earlier one still waiting, in one step: a row its parent's acceptance made trusted
  // never stops the chain (review I1).
  await userEvent.click(third);
  expect(commands.acceptUpTo).toHaveBeenCalledTimes(1);
  expect(commands.acceptUpTo).toHaveBeenCalledWith("t1", C);
  expect(
    await screen.findByText("3 changes accepted for you only. Nothing new is signed or sent."),
  ).toBeInTheDocument();
  // Accept all takes every waiting change as core sees the fetch, every branch (tiny round N2).
  await userEvent.click(screen.getByRole("button", { name: "Accept all 3 changes" }));
  await waitFor(() => expect(commands.acceptUpTo).toHaveBeenLastCalledWith("t1", null));
  // A refusal is said, and nothing was taken.
  vi.mocked(commands.acceptUpTo).mockRejectedValueOnce({
    kind: "Forbidden",
    message: "the vault is busy",
    details: null,
  });
  await userEvent.click(within(rows[1] as HTMLElement).getByRole("button", { name: /^Accept/ }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Nothing was accepted: the vault is busy");
  // Never out of order: the per-row menu has no accept of its own.
  await userEvent.click(within(rows[2] as HTMLElement).getByRole("button", { name: /^More actions/ }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).queryByRole("menuitem", { name: /Accept/ })).toBeNull();
  expect(within(menu).getByRole("menuitem", { name: "Endorse for the team" })).toBeInTheDocument();
});

it("a_blocked_row_disables_every_accept_below_it_and_says_why", async () => {
  const [c, b, a] = incoming as [ChangeDto, ChangeDto, ChangeDto];
  const big = { ...b, too_large: true, can_accept: false, accept_reason: "It holds a file too large for a vault." };
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto([c, big, a]));
  show([personal, reviewed({ unverified: 3 })], "t1");
  await screen.findByText("infra/build-runner-3 · added");
  const rows = rowsOf("Came in");
  const accepts = rows.map((r) => within(r).getByRole("button", { name: /^Accept/ }));
  expect(accepts.map((x) => (x as HTMLButtonElement).disabled)).toEqual([false, true, true]);
  const all = screen.getByRole("button", { name: "Accept all 3 changes" });
  expect(all).toBeDisabled();
  // The reason is visible text, tied to every greyed button (WebKit shows no tooltip on a disabled one).
  const why = "Change 2 can't be accepted: It holds a file too large for a vault.";
  expect(screen.getByText(why)).toBeVisible();
  for (const x of [accepts[1], accepts[2], all]) expect(x).toHaveAccessibleDescription(why);
  expect(accepts[0]).not.toHaveAccessibleDescription(why);
});

it("a_row_with_no_named_signer_says_why_instead", async () => {
  const [c, b, a] = incoming as [ChangeDto, ChangeDto, ChangeDto];
  const unsigned = { ...a, who: null, reason: "Not signed by a member" };
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto([c, b, unsigned]));
  show([personal, reviewed({ unverified: 3 })], "t1");
  await screen.findByText("infra/build-runner-3 · added");
  const first = rowsOf("Came in")[0] as HTMLElement;
  expect(first).toHaveTextContent("Not signed by a member");
  expect(first).not.toHaveTextContent("signed by Priya");
});

it("ignored_changes_stay_in_the_chain_so_nothing_is_skipped", async () => {
  const [c, b, a] = incoming as [ChangeDto, ChangeDto, ChangeDto];
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto([c, { ...b, ignored: true }, a]));
  show([personal, reviewed({ unverified: 3 })], "t1");
  await screen.findByText("infra/build-runner-3 · added");
  expect(commands.listChanges).toHaveBeenCalledWith("t1", true);
  const rows = rowsOf("Came in");
  expect(rows).toHaveLength(3);
  expect(rows[1]).toHaveTextContent("Ignored on this device");
  await userEvent.click(within(rows[2] as HTMLElement).getByRole("button", { name: /^Accept/ }));
  expect(commands.acceptUpTo).toHaveBeenCalledWith("t1", C);
});

it("ignored_changes_never_light_the_badge_or_the_dot", async () => {
  const quiet = vault({ id: "t2", name: "Infra Team", unverified: 1, ignored: 1 });
  const paused = vault({ ready_to_send: 2, state: { type: "Paused" } });
  useHosts.setState({ vaults: [personal, paused, quiet] });
  render(<SyncButton />);
  // A paused vault's waiting changes still need you; an ignored one doesn't.
  expect(screen.getByRole("button", { name: "Sync center, 2 changes need you" })).toBeInTheDocument();
  show([personal, paused, quiet], "all");
  const nav = screen.getByRole("navigation", { name: "Sync center" });
  expect(within(nav).getByRole("button", { name: "Infra Team" })).toBeInTheDocument();
  expect(within(nav).getByRole("button", { name: "ARIA Team Vault, needs you" })).toBeInTheDocument();
});

it("a_personal_vault_with_a_server_reviews_what_came_in", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto([incoming[2] as ChangeDto]));
  const mine = {
    ...personal,
    remote: "git@git.example.com:me/vault.git",
    state: { type: "UpToDate" as const },
    unverified: 1,
  };
  show([mine], "p");
  await screen.findByText("infra/db-primary · address 10.0.4.12 → 10.0.4.20");
  expect(rowsOf("Came in")).toHaveLength(1);
  expect(commands.readyToSend).not.toHaveBeenCalled();
  expect(screen.queryByRole("heading", { name: "To send" })).toBeNull();
});

it("a_personal_vault_without_a_server_lives_on_this_computer", async () => {
  show([personal], "p");
  expect(await screen.findByText("This vault lives on this computer.")).toBeInTheDocument();
  expect(screen.queryByText(/go out on their own/)).toBeNull();
});

it("the_lead_line_says_nothing_leaves_only_when_every_vault_asks_first", () => {
  const { unmount } = show([personal, vault({ ask_before_sending: true })], "all");
  expect(screen.getByText(/Nothing leaves this device until you send it\./)).toBeInTheDocument();
  unmount();
  // A personal vault with a server sends on its own: the line can't claim nothing leaves (tiny round N5).
  const synced = { ...personal, remote: "git@git.example.com:me/vault.git", state: { type: "UpToDate" as const } };
  show([synced, vault({ ask_before_sending: true })], "all");
  expect(screen.getByText(/Changes go out on their own\./)).toBeInTheDocument();
});

it("an_offline_send_never_claims_it_was_sent", async () => {
  vi.mocked(commands.sendChanges).mockResolvedValueOnce({ type: "Offline", queued: 3 });
  show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  await userEvent.click(screen.getByRole("button", { name: "Send all 3 changes" }));
  const said = await screen.findByText(/3 changes go out when git\.aria\.example is back/);
  expect(said).toHaveAttribute("role", "status");
  expect(screen.queryByText(/Sent 3 changes/)).toBeNull();
  // Said in the sticky header row, so it shows wherever the list is scrolled.
  expect(said.closest(".sc-sech")).not.toBeNull();
});

it("rows_stay_busy_until_the_reload_lands", async () => {
  show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  let reload: (v: OutgoingDto[]) => void = () => {};
  vi.mocked(commands.readyToSend).mockImplementationOnce(() => new Promise((r) => (reload = r)));
  await userEvent.click(screen.getByRole("button", { name: "Send You changed the password of prod-db" }));
  await waitFor(() => expect(commands.readyToSend).toHaveBeenCalledTimes(2));
  // Sent, but the list hasn't reloaded: its rows can't act on what already went.
  expect(screen.getByRole("button", { name: /^Discard You moved/ })).toBeDisabled();
  await act(async () => reload(outgoing.slice(1)));
  await waitFor(() => expect(screen.getByRole("button", { name: /^Discard You moved/ })).toBeEnabled());
});

it("the_discard_confirm_counts_again_when_more_arrive", async () => {
  const v = vault({ ready_to_send: 3 });
  show([personal, v], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  await userEvent.click(screen.getByRole("button", { name: "Discard You added host ARIA-Utility-ATL2" }));
  await screen.findByRole("dialog", { name: "Discard 2 changes on this computer?" });
  const D = "d".repeat(40);
  vi.mocked(commands.readyToSend).mockResolvedValue([
    ...outgoing,
    { id: D, text: "You added host x", detail: null, time: NOW },
  ]);
  act(() => useHosts.setState({ vaults: [personal, { ...v, ready_to_send: 4 }] }));
  expect(await screen.findByRole("dialog", { name: "Discard 3 changes on this computer?" })).toBeInTheDocument();
});

it("escape_with_a_diff_open_or_from_a_row_goes_back", async () => {
  useUi.setState({ active: "tool:sync" });
  show([personal, vault({ ready_to_send: 3 })], "t1");
  useSyncCenter.setState({ back: "s-1" });
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const row = rowsOf("To send")[2] as HTMLElement;
  await userEvent.click(within(row).getByRole("button", { name: /^View diff/ }));
  await within(row).findByText("hosts/db.toml");
  within(row)
    .getByRole("button", { name: /^Hide diff/ })
    .focus();
  await userEvent.keyboard("{Escape}");
  expect(useUi.getState().active).toBe("s-1");
});

it("an_unreadable_time_shows_no_time", async () => {
  vi.mocked(commands.readyToSend).mockResolvedValue([{ ...(outgoing[0] as OutgoingDto), time: null }]);
  show([personal, vault({ ready_to_send: 1 })], "t1");
  const row = await screen.findByText("You changed the password of prod-db");
  const li = row.closest("li") as HTMLElement;
  expect(li).toHaveTextContent("Sealed value changed");
  expect(li.textContent).not.toMatch(/1970|Jan 1|· $/);
});

it("one_refused_change_reads_in_the_singular", () => {
  show([personal, vault({ state: { type: "LocalChangesRefused", count: 1, reason: "no write access" } })], "t1");
  expect(screen.getByRole("region", { name: "Sync problem" })).toHaveTextContent("1 of your changes wasn't accepted.");
});

it("escape_in_a_confirm_or_menu_stays_on_the_page", async () => {
  useUi.setState({ active: "tool:sync" });
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto(incoming));
  const r = show([personal, vault({ ready_to_send: 3 })], "t1");
  useSyncCenter.setState({ back: "s-1" });
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  await userEvent.click(within(rowsOf("To send")[0] as HTMLElement).getByRole("button", { name: /^Discard/ }));
  await screen.findByRole("dialog");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(useUi.getState().active).toBe("tool:sync");
  r.unmount();
  show([personal, reviewed({ unverified: 3 })], "t1");
  useSyncCenter.setState({ back: "s-1" });
  await screen.findByText("infra/build-runner-3 · added");
  await userEvent.click(within(rowsOf("Came in")[0] as HTMLElement).getByRole("button", { name: /^More actions/ }));
  await screen.findByRole("menu");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(useUi.getState().active).toBe("tool:sync");
});

it("bulk_button_stays_visible_with_many_rows", async () => {
  const many = Array.from({ length: 14 }, (_, i) => ({
    id: String(i).padStart(40, "0"),
    text: `You added host h-${i}`,
    detail: null,
    time: NOW - 60 * (20 - i),
  }));
  vi.mocked(commands.readyToSend).mockResolvedValue(many);
  show([personal, vault({ ready_to_send: 14 })], "t1");
  await screen.findByText("You added host h-13");
  const list = screen.getByRole("list", { name: "To send" });
  const all = screen.getByRole("button", { name: "Send all 14 changes" });
  // The bulk button sits in the section's sticky header row beside the title, never inside the scrolling rows.
  expect(list.contains(all)).toBe(false);
  const head = all.closest(".sc-sech");
  expect(head).not.toBeNull();
  expect(within(head as HTMLElement).getByRole("heading", { name: "To send" })).toBeInTheDocument();
  expect(within(list).getAllByRole("listitem")).toHaveLength(14);
});

it("problem_state_leads_with_the_fix_and_keeps_rows", async () => {
  show(
    [
      personal,
      vault({
        ready_to_send: 3,
        state: { type: "PushFailed", reason: "the server refused the sign-in", kind: "Other", said: null },
      }),
    ],
    "t1",
  );
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent("The server refused the sign-in.");
  expect(problem).toHaveTextContent("Your 3 changes are safe on this device");
  expect(within(problem).getByRole("button", { name: "Open vault settings" })).toBeInTheDocument();
  // The problem comes before the sections, and the waiting rows stay listed.
  const toSend = screen.getByRole("heading", { name: "To send" });
  expect(problem.compareDocumentPosition(toSend) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(rowsOf("To send")).toHaveLength(3);
});

it("a_refused_push_that_isnt_a_sign_in_offers_sync_now_not_the_token", async () => {
  show(
    [
      personal,
      vault({
        ready_to_send: 3,
        state: {
          type: "PushFailed",
          reason: "the repository has changes you don't have yet",
          kind: "Ahead",
          said: null,
        },
      }),
    ],
    "t1",
  );
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent("The repository has changes you don't have yet.");
  expect(problem).not.toHaveTextContent(/token/);
  expect(within(problem).getByRole("button", { name: "Sync now" })).toBeInTheDocument();
});

/** Board UsabilityRefused: a refusal the server explains is said in plain words, with what to do and the server's
 * own words on request; "permission" in a refusal is not mistaken for a bad token, and none promises to resend. */
it("a_recognised_refusal_says_what_happened_and_what_to_do", async () => {
  const refused = (kind: "Protected" | "NoWrite" | "TooLarge", said: string) =>
    vault({
      ready_to_send: 3,
      remote: "https://priya@git.example.com/team/vault.git",
      state: { type: "PushFailed", reason: `pre-receive hook declined: the server said "${said}"`, kind, said },
    });
  const r = show([personal, refused("Protected", "Not allowed to push to protected branch main")], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  let problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent("The repository didn't take your 3 changes.");
  expect(problem).toHaveTextContent("only lets some accounts change main");
  expect(problem).toHaveTextContent("Your changes are kept here and go out at the next sync after that.");
  expect(problem).not.toHaveTextContent(/on its own/);
  expect(problem).toHaveTextContent("Ask a maintainer of git.example.com/team/vault to let that account push");
  for (const name of ["Change sign-in…", "Copy the server's message", "Sync now"])
    expect(within(problem).getByRole("button", { name })).toBeInTheDocument();
  expect(problem).toHaveTextContent("The server said: Not allowed to push to protected branch main");
  r.unmount();
  const r2 = show([personal, refused("NoWrite", "User permission denied for writing.")], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent("can read this repository but not change it");
  expect(problem).not.toHaveTextContent(/token/);
  r2.unmount();
  show([personal, refused("TooLarge", "blobs which exceed the 10MiB limit:")], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  expect(screen.getByRole("region", { name: "Sync problem" })).toHaveTextContent(
    "larger than the server allows (the server said 10 MiB).",
  );
});

/** R02 (board UsabilityRefused): the account a token signs in as, as the server named it, is said; for any other
 * sign-in, or a token the server didn't name, the server decides and nothing is guessed. */
it("a_refusal_names_the_account_only_when_the_server_did", async () => {
  const said = "Not allowed to push to protected branch main";
  const refused = (over: Partial<VaultSummaryDto>, kind: "Protected" | "Other" = "Protected") =>
    vault({
      ready_to_send: 3,
      remote: "https://git.example.com/team/vault.git",
      state: { type: "PushFailed", reason: `pre-receive hook declined: the server said "${said}"`, kind, said },
      ...over,
    });
  const r = show([personal, refused({ sign_in: { type: "Token" }, account: "priya-ops" })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  let problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent(
    "and priya-ops isn't one of them. Hopkeel signed in as priya-ops with an access token.",
  );
  expect(problem).toHaveTextContent("to let priya-ops push to main");
  r.unmount();
  // git's credential helper: the account it signed in as, as the server named it.
  const rh = show([personal, refused({ sign_in: { type: "CredentialHelper" }, account: "priya" })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent(
    "and priya isn't one of them. Hopkeel signed in as priya through git's credential helper on this computer.",
  );
  rh.unmount();
  // A Keychain identity names its SSH key and the key's short fingerprint.
  onTestFinished(() => useHosts.setState({ keys: [] }));
  useHosts.setState({
    keys: [
      {
        id: "k9",
        label: "work-ed25519",
        key_type: "ed25519",
        fingerprint: "SHA256:Rc7vQ2xW9pLm0aZ4LmT",
        has_passphrase: false,
        vault_id: "v1",
        used_by: ["i9"],
        hosts: 0,
        created: "2026-11-01",
      },
    ],
  });
  const lines: [Partial<VaultSummaryDto>, string][] = [
    [{ sign_in: { type: "Token" } }, "with an access token; the server decides which account that token belongs to."],
    [
      { sign_in: { type: "Identity", value: "i9" } },
      "with the SSH key work-ed25519 (SHA256:Rc7v…4LmT); the server decides which account that key belongs to.",
    ],
    [{ sign_in: { type: "Agent" } }, "the keys your SSH agent offers; the server decides which account"],
    [{ sign_in: { type: "CredentialHelper" } }, "through git's credential helper on this computer; the server decides"],
  ];
  for (const [over, line] of lines) {
    const named = over.sign_in?.type === "Identity" || over.sign_in?.type === "Agent";
    const rr = show([personal, refused({ account: named ? "stale" : null, ...over }, "Other")], "t1");
    await screen.findByText("You moved 2 hosts to ARIA / Staging");
    problem = screen.getByRole("region", { name: "Sync problem" });
    expect(problem).toHaveTextContent(line);
    expect(problem).toHaveTextContent("The server said:");
    expect(problem).not.toHaveTextContent(/stale/);
    rr.unmount();
  }
});

it("an_unrecognised_refusal_shows_the_servers_words_and_never_promises_to_send_on_its_own", async () => {
  show(
    [
      personal,
      vault({
        ready_to_send: 3,
        state: {
          type: "PushFailed",
          reason: 'pre-receive hook declined: the server said "coverage 80% (needs 90%)"',
          kind: "Other",
          said: "coverage 80% (needs 90%)",
        },
      }),
    ],
    "t1",
  );
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).not.toHaveTextContent(/on its own/);
  expect(problem).toHaveTextContent("The repository didn't take your 3 changes.");
  expect(problem).toHaveTextContent("The server said: coverage 80% (needs 90%)");
  expect(problem).toHaveTextContent("Your 3 changes are safe on this device and go out once the server takes them.");
  expect(problem).not.toHaveTextContent(/below/);
});

/** With no words from the server (libgit2's own refusal), the card says so plainly and points at nothing below. */
it("an_unrecognised_refusal_without_the_servers_words_points_at_nothing", async () => {
  show(
    [
      personal,
      vault({
        ready_to_send: 3,
        state: { type: "PushFailed", reason: "hook declined", kind: "Other", said: null },
      }),
    ],
    "t1",
  );
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  expect(problem).toHaveTextContent("Hook declined.");
  expect(problem).toHaveTextContent("Your 3 changes are safe on this device and go out once the server takes them.");
  expect(problem).not.toHaveTextContent(/below|The server said|on its own/);
  expect(within(problem).queryByRole("button", { name: "Copy the server's message" })).toBeNull();
});

/** TS-06: every kind is worded (a new one fails this test's type check), only the repository being ahead with
 * nothing said sends again on its own, and nothing points below unless the server's words are there. */
it("every_refusal_kind_is_worded_with_and_without_the_servers_words", () => {
  const kinds = {
    Ahead: 0,
    Protected: 0,
    NoWrite: 0,
    ForcePush: 0,
    PushRule: 0,
    TooLarge: 0,
    Other: 0,
  } satisfies Record<FailKindDto, 0>;
  // The keys are exactly FailKindDto: `satisfies` above checks them both ways.
  for (const kind of Object.keys(kinds) as FailKindDto[])
    for (const said of [null, "Not allowed"]) {
      const p = problemOf(
        vault({ ready_to_send: 3, state: { type: "PushFailed", reason: "hook declined", kind, said } }),
      );
      expect(p?.said, `${kind} ${said}`).toBe(said ?? undefined);
      expect(p?.safe, `${kind} ${said}`).not.toMatch(/below/);
      expect(/on its own/.test(p?.safe ?? ""), `${kind} ${said}`).toBe(kind === "Ahead" && said === null);
    }
});

/** Copy says in a word whether it worked, beside the buttons, with no box of its own. */
it("copying_the_servers_message_says_whether_it_worked", async () => {
  const user = userEvent.setup();
  show(
    [
      personal,
      vault({
        ready_to_send: 3,
        state: { type: "PushFailed", reason: "hook declined", kind: "Other", said: "coverage 80% (needs 90%)" },
      }),
    ],
    "t1",
  );
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  const copy = within(problem).getByRole("button", { name: "Copy the server's message" });
  expect(within(problem).getByRole("status")).toHaveTextContent("");
  await user.click(copy);
  expect(await within(problem).findByText("Copied")).toHaveAttribute("role", "status");
  expect(await navigator.clipboard.readText()).toBe("coverage 80% (needs 90%)");
  vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("denied"));
  await user.click(copy);
  expect(await within(problem).findByText("Couldn't copy")).toHaveAttribute("role", "status");
});

it("paused_sync_disables_send_all_with_the_reason", async () => {
  show([personal, vault({ ready_to_send: 3, state: { type: "Paused" } })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const problem = screen.getByRole("region", { name: "Sync problem" });
  expect(within(problem).getByRole("button", { name: "Resume sync" })).toBeInTheDocument();
  const all = screen.getByRole("button", { name: "Send all 3 changes" });
  expect(all).toBeDisabled();
  expect(all).toHaveAccessibleDescription("Sync is paused: resume it to send.");
});

it("every_row_shows_when_it_was_made", async () => {
  // The clock holds still: the page and the assertion read the same minute.
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(Date.now());
  onTestFinished(() => void vi.useRealTimers());
  vi.mocked(commands.listChanges).mockResolvedValue(changesDto(incoming));
  const r = show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const now = Date.now();
  const sent = rowsOf("To send");
  outgoing.forEach((o, i) => {
    const row = sent[i] as HTMLElement;
    expect(row).toHaveTextContent(stamp(o.time, now));
    expect(row).toHaveAccessibleName(expect.stringContaining(stamp(o.time, now)));
  });
  r.unmount();
  show([personal, reviewed({ unverified: 3 })], "t1");
  await screen.findByText("infra/build-runner-3 · added");
  const came = rowsOf("Came in");
  [...incoming].reverse().forEach((c, i) => {
    const row = came[i] as HTMLElement;
    expect(row).toHaveTextContent(`${stamp(c.time, now)} · signed by Priya · laptop`);
    expect(row).toHaveAccessibleName(expect.stringContaining(stamp(c.time, now)));
  });
});

it("stamp_says_minutes_then_today_then_the_date", () => {
  const now = new Date();
  now.setHours(12, 0, 0, 0);
  const at = now.getTime();
  const secs = (ms: number) => Math.floor(ms / 1000);
  expect(stamp(secs(at - 4 * 60_000), at)).toBe("4 min ago");
  expect(stamp(secs(at - 3 * 3_600_000), at)).toBe(`today ${when(secs(at - 3 * 3_600_000))}`);
  const before = secs(at - 2 * 86_400_000);
  expect(stamp(before, at)).toBe(when(before));
});

it("header_badge_counts_send_and_review_across_vaults", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool });
  useHosts.setState({
    vaults: [personal, vault({ ready_to_send: 3 }), vault({ id: "t2", name: "Infra Team", unverified: 2 })],
  });
  render(<SyncButton />);
  const btn = screen.getByRole("button", { name: "Sync center, 5 changes need you" });
  expect(btn).toHaveTextContent("5");
  await userEvent.click(btn);
  expect(openTool).toHaveBeenCalledWith("tool:sync");
  act(() => useHosts.setState({ vaults: [personal] }));
  expect(screen.getByRole("button", { name: "Sync center, nothing needs you" })).not.toHaveTextContent(/\d/);
});

it("ready_to_send_sheet_callers_open_the_page", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool, active: "s-1" });
  const vaults = [personal, vault({ ready_to_send: 2 })];
  useHosts.setState({ vaults, navVault: "t1", vault: { id: "p", name: "Personal" } });
  render(<SyncFooter />);
  await userEvent.click(screen.getByRole("button", { name: "Review 2 changes ready to send in ARIA Team Vault" }));
  expect(useSyncCenter.getState()).toEqual({ view: "t1", back: "s-1" });
  expect(openTool).toHaveBeenCalledWith("tool:sync");
});

it("escape_goes_back_and_the_heading_takes_focus", async () => {
  useUi.setState({ active: "tool:sync" });
  show([personal, vault()], "all");
  useSyncCenter.setState({ back: "s-1" });
  const h = screen.getByRole("heading", { level: 1, name: "All vaults" });
  await waitFor(() => expect(h).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  expect(useUi.getState().active).toBe("s-1");
  act(() => openSyncCenter("t1"));
  expect(useSyncCenter.getState().view).toBe("t1");
});

it("palette_opens_the_page_syncs_all_and_pauses_one", async () => {
  const { listCommands } = await import("../../palette/commands");
  const openTool = vi.fn();
  useUi.setState({ openTool, active: "hosts" });
  useHosts.setState({ vaults: [personal, vault({ ready_to_send: 3 }), vault({ id: "t2", name: "Infra Team" })] });
  const byTitle = (t: string) => listCommands().find((c) => c.title === t);
  const open = byTitle("Open sync center");
  expect(open?.note?.()).toBe("3 changes to send in ARIA Team Vault");
  await open?.run();
  expect(openTool).toHaveBeenCalledWith("tool:sync");
  await byTitle("Sync all vaults now")?.run();
  expect(vi.mocked(commands.syncNow).mock.calls.map((c) => c[0])).toEqual(["t1", "t2"]);
  await byTitle("Pause sync for Infra Team")?.run();
  expect(commands.pauseSync).toHaveBeenCalledWith("t2");
  // Personal has no server here: nothing to pause.
  expect(byTitle("Pause sync for Personal")).toBeUndefined();
});

it("vault_menu_opens_the_page_at_the_vault_in_view", async () => {
  const { VaultMenu } = await import("../VaultMenu");
  const openTool = vi.fn();
  useUi.setState({ openTool, active: "hosts" });
  useHosts.setState({ vaults: [personal, vault()], navVault: "t1", vault: { id: "p", name: "Personal" } });
  render(<VaultMenu className="vt" />);
  await userEvent.click(screen.getByRole("button", { name: "ARIA Team Vault, switch vault" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Sync center" }));
  expect(useSyncCenter.getState().view).toBe("t1");
  expect(openTool).toHaveBeenCalledWith("tool:sync");
});

it("row_buttons_wait_while_a_send_runs_and_view_diff_opens_in_place", async () => {
  let done: (v: { type: "UpToDate" }) => void = () => {};
  vi.mocked(commands.sendChanges).mockImplementationOnce(() => new Promise((r) => (done = r)));
  show([personal, vault({ ready_to_send: 3 })], "t1");
  await screen.findByText("You moved 2 hosts to ARIA / Staging");
  const rows = rowsOf("To send");
  await userEvent.click(
    within(rows[0] as HTMLElement).getByRole("button", { name: "Send You changed the password of prod-db" }),
  );
  for (const b of within(rows[1] as HTMLElement).getAllByRole("button", { name: /^(Send|Discard) / }))
    expect(b).toBeDisabled();
  done({ type: "UpToDate" });
  await waitFor(() => expect(screen.getByRole("button", { name: "Send all 3 changes" })).toBeEnabled());
  const row = rowsOf("To send")[2] as HTMLElement;
  await userEvent.click(within(row).getByRole("button", { name: "View diff You moved 2 hosts to ARIA / Staging" }));
  expect(commands.changeDiff).toHaveBeenCalledWith("t1", C);
  expect(await within(row).findByText("hosts/db.toml")).toBeInTheDocument();
  expect(within(row).getByRole("button", { name: "Hide diff You moved 2 hosts to ARIA / Staging" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
});

/** Board M3SimpleTeam 3: a team vault reviews nothing. No Came in, no Accept; what members changed is listed as it
 * arrives, newest first, each with when. */
it("a_team_vault_lists_what_came_from_the_team_and_reviews_nothing", async () => {
  vi.mocked(commands.listActivity).mockResolvedValue({
    rounds: [
      {
        at: NOW - 3600,
        groups: [
          {
            id: "g1",
            short: "1111111",
            kind: "verified",
            text: "Ana added host build-runner-3",
            time: NOW - 3600,
            items: [],
            security: 0,
            folder: null,
          },
        ],
      },
      {
        at: NOW - 720,
        groups: [
          {
            id: "g2",
            short: "2222222",
            kind: "verified",
            text: "Priya changed the address of db-primary",
            time: NOW - 720,
            items: [],
            security: 0,
            folder: null,
          },
        ],
      },
    ],
  });
  show([personal, vault()], "t1");
  const team = await screen.findByRole("list", { name: "From the team" });
  expect(screen.getByText("Changes from members apply on their own; there is nothing to review.")).toBeInTheDocument();
  const rows = within(team).getAllByRole("listitem");
  expect(rows.map((r) => r.textContent)).toEqual([
    `Priya changed the address of db-primary · ${stamp(NOW - 720, Date.now())}`,
    `Ana added host build-runner-3 · ${stamp(NOW - 3600, Date.now())}`,
  ]);
  expect(screen.queryByRole("list", { name: "Came in" })).toBeNull();
  expect(screen.queryByRole("button", { name: /^Accept/ })).toBeNull();
  expect(commands.listChanges).not.toHaveBeenCalled();
});

/** A change from outside the team is refused and said plainly: what, why it's safe, who to tell; details on request;
 * Dismiss hides it on this device. */
it("a_refused_change_is_said_with_details_and_dismiss", async () => {
  const refused = {
    kind: "outside" as const,
    changes: [
      {
        id: A,
        short: "aaaaaaa",
        kind: "outside" as const,
        why: "Signed by a device this vault doesn't list",
        at: NOW - 60,
        removed: true,
      },
    ],
    waiting: false,
  };
  show([personal, vault({ refused })], "t1");
  const block = await screen.findByRole("region", { name: "Refused change" });
  expect(block).toHaveTextContent("A change from someone outside this vault was refused");
  expect(block).toHaveTextContent(
    "It was signed by a key that isn't a member's, so nothing in your vault changed. Someone with access to git.aria.example may be trying to add changes; tell an admin.",
  );
  await userEvent.click(within(block).getByText("Show details"));
  expect(block).toHaveTextContent(
    `aaaaaaa · Signed by a device this vault doesn't list · ${stamp(NOW - 60, Date.now())}`,
  );
  await userEvent.click(within(block).getByRole("button", { name: "Dismiss" }));
  expect(commands.dismissRefused).toHaveBeenCalledWith("t1");
});

it("a_members_change_by_a_non_admin_is_said_in_its_own_words", async () => {
  const refused = {
    kind: "not_admin" as const,
    changes: [{ id: A, short: "aaaaaaa", kind: "not_admin" as const, why: "x", at: NOW, removed: true }],
    waiting: false,
  };
  show([personal, vault({ refused })], "t1");
  const block = await screen.findByRole("region", { name: "Refused change" });
  expect(block).toHaveTextContent("A change to who is in this vault, by someone who isn't an admin, was refused");
  expect(block).toHaveTextContent("Nothing in your vault changed.");
});

const waiting = {
  kind: "stale" as const,
  changes: [
    { id: A, short: "bbbbbbb", kind: "stale" as const, why: "Marco's access changed since this was made", at: NOW },
    { id: "c".repeat(40), short: "ccccccc", kind: "waiting" as const, why: "Builds on a refused change", at: NOW },
  ],
  waiting: true,
};

/** Review I5: every refused change the footer counts is listed with why, a change signed before its signer's access
 * changed and one built on it included; an admin removes them after a confirm that shows who and when, leased on the
 * tip shown; nothing is dismissed while they still block. */
it("an_admin_removes_refused_changes_after_a_confirm", async () => {
  show([personal, vault({ refused: waiting, state: { type: "ChangesRefused", refused: 2 } })], "t1");
  const block = await screen.findByRole("region", { name: "Refused change" });
  expect(block).toHaveTextContent("Nothing after it applies until it's removed from the server.");
  await userEvent.click(within(block).getByText("Show details"));
  expect(block).toHaveTextContent("bbbbbbb · Marco's access changed since this was made");
  expect(block).toHaveTextContent("ccccccc · Builds on a refused change");
  expect(within(block).queryByRole("button", { name: "Dismiss" })).toBeNull();
  await userEvent.click(within(block).getByRole("button", { name: "Remove refused changes…" }));
  const dlg = await screen.findByRole("dialog", { name: "Remove 2 refused changes from git.aria.example?" });
  expect(dlg).toHaveTextContent("bbbbbbb · Marco · Marco's access changed since this was made");
  expect(dlg).toHaveTextContent("ccccccc · no member · Holds a file too large for a vault");
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "ARIA Team Vault");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove" }));
  expect(commands.removeRefusedChanges).toHaveBeenCalledWith("t1", "b".repeat(40), true);
  await waitFor(() => expect(toastTexts()).toContain("Removed 2 refused changes"));
});

/** N5: a long list shows its first 20 and says how many more, never silently fewer than the footer counts. */
it("a_long_refused_list_says_how_many_more", async () => {
  const changes = Array.from({ length: 23 }, (_, i) => ({
    id: String(i).padStart(40, "0"),
    short: String(i).padStart(7, "0"),
    kind: "outside" as const,
    why: "x",
    at: NOW,
  }));
  show([personal, vault({ refused: { kind: "outside", changes, waiting: true } })], "t1");
  const block = await screen.findByRole("region", { name: "Refused change" });
  await userEvent.click(within(block).getByText("Show details"));
  expect(within(block).getAllByRole("listitem")).toHaveLength(20);
  expect(block).toHaveTextContent("and 3 more.");
});

it("a_member_is_told_to_ask_an_admin_to_remove_refused_changes", async () => {
  show([personal, vault({ role: "member", refused: waiting })], "t1");
  const block = await screen.findByRole("region", { name: "Refused change" });
  expect(block).toHaveTextContent("Ask an admin to remove them.");
  expect(within(block).queryByRole("button", { name: "Remove refused changes…" })).toBeNull();
  expect(commands.previewRemoveRefused).not.toHaveBeenCalled();
});

/** The state and the refused list together say it once: the Refused block, not a second problem block. */
it("a_refused_state_shows_one_block_and_its_row_says_show", async () => {
  const refused = {
    kind: "not_allowed" as const,
    changes: [{ id: A, short: "aaaaaaa", kind: "not_allowed" as const, why: "x", at: NOW }],
    waiting: true,
  };
  show([personal, vault({ refused, state: { type: "ChangesRefused", refused: 1 } })], "all");
  const nav = screen.getByRole("navigation", { name: "Sync center" });
  await userEvent.click(within(nav).getByRole("button", { name: /^ARIA Team Vault/ }));
  const block = await screen.findByRole("region", { name: "Refused change" });
  expect(block).toHaveTextContent("A change no member may make was refused");
  expect(screen.queryByRole("region", { name: "Sync problem" })).toBeNull();
});

it("a To send or From the team row whose change touched a host still there edits it from the row's menu", async () => {
  vi.mocked(commands.readyToSend).mockResolvedValue([
    { ...outgoing[1]!, edits: [{ kind: "host", id: "h1", label: "ARIA-Utility-ATL2" }] },
    outgoing[2]!,
  ]);
  vi.mocked(commands.listActivity).mockResolvedValue({
    rounds: [
      {
        at: NOW - 720,
        groups: [
          {
            id: "g2",
            short: "2222222",
            kind: "verified",
            text: "Priya changed the address of db-primary",
            time: NOW - 720,
            items: [],
            security: 0,
            folder: null,
            edits: [{ kind: "host", id: "h2", label: "db-primary" }],
          },
          {
            id: "g3",
            short: "3333333",
            kind: "verified",
            text: "Priya removed host old-box",
            time: NOW - 800,
            items: [],
            security: 0,
            folder: null,
          },
        ],
      },
    ],
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  show([personal, vault({ ready_to_send: 2 })], "t1");
  const { host } = await import("../../../extensions/testManifest");
  useHosts.setState({ hosts: [host({ id: "h1", vault_id: "t1" }), host({ id: "h2", vault_id: "t1" })] });
  const [first, second] = await waitFor(() => {
    const r = rowsOf("To send");
    expect(r).toHaveLength(2);
    return r;
  });
  await userEvent.click(within(first as HTMLElement).getByRole("button", { name: /^More actions for / }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host ARIA-Utility-ATL2…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  // A row with nothing to edit has no menu.
  expect(within(second as HTMLElement).queryByRole("button", { name: /^More actions for / })).toBeNull();
  const team = await waitFor(() => rowsOf("From the team"));
  await userEvent.click(within(team[0] as HTMLElement).getByRole("button", { name: /^More actions for / }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host db-primary…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h2", folder: [] });
  expect(within(team[1] as HTMLElement).queryByRole("button", { name: /^More actions for / })).toBeNull();
});

it("a personal vault's Came in row edits the host its change touched", async () => {
  vi.mocked(commands.readyToSend).mockResolvedValue([]);
  vi.mocked(commands.listChanges).mockResolvedValue(
    changesDto([
      change(A, "db-primary · address", NOW - 800, { edits: [{ kind: "host", id: "h2", label: "db-primary" }] }),
    ]),
  );
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  const mine = vault({
    id: "p",
    name: "Personal",
    role: "owner",
    remote: "git@git.example.com:me/vault.git",
    unverified: 1,
    state: { type: "WaitingForReview", unverified: 1 },
  });
  show([mine], "p");
  const { host } = await import("../../../extensions/testManifest");
  useHosts.setState({ hosts: [host({ id: "h2", vault_id: "p" })] });
  const came = await waitFor(() => rowsOf("Came in"));
  await userEvent.click(within(came[0] as HTMLElement).getByRole("button", { name: /^More actions for / }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host db-primary…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h2", folder: [] });
});

it("To send and From the team rows drop an item whose host was deleted after loading (review M5)", async () => {
  const { host } = await import("../../../extensions/testManifest");
  vi.mocked(commands.readyToSend).mockResolvedValue([
    { ...outgoing[1]!, edits: [{ kind: "host", id: "h1", label: "ARIA-Utility-ATL2" }] },
  ]);
  vi.mocked(commands.listActivity).mockResolvedValue({
    rounds: [
      {
        at: NOW - 720,
        groups: [
          {
            id: "g2",
            short: "2222222",
            kind: "verified",
            text: "Priya changed the address of db-primary",
            time: NOW - 720,
            items: [],
            security: 0,
            folder: null,
            edits: [{ kind: "host", id: "h2", label: "db-primary" }],
          },
        ],
      },
    ],
  });
  show([personal, vault({ ready_to_send: 1 })], "t1");
  useHosts.setState({ hosts: [host({ id: "h1", vault_id: "t1" }), host({ id: "h2", vault_id: "t1" })] });
  const [send] = await waitFor(() => rowsOf("To send"));
  const [team] = await waitFor(() => rowsOf("From the team"));
  expect(within(send as HTMLElement).getByRole("button", { name: /^More actions for / })).toBeInTheDocument();
  expect(within(team as HTMLElement).getByRole("button", { name: /^More actions for / })).toBeInTheDocument();
  act(() => useHosts.setState({ hosts: [] }));
  expect(within(send as HTMLElement).queryByRole("button", { name: /^More actions for / })).toBeNull();
  expect(within(team as HTMLElement).queryByRole("button", { name: /^More actions for / })).toBeNull();
});
