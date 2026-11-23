import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ChangeDiffDto, ChangeDto, ChangesDto, VaultSummaryDto } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: {
    listChanges: vi.fn(),
    changeDiff: vi.fn(),
    acceptChange: vi.fn(async () => null),
    endorseChange: vi.fn(async () => "eeeeeee"),
    keepIgnoring: vi.fn(async () => null),
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
  },
}));
import { commands } from "../../../bindings";
import { Changes, failedFor } from "./Changes";
import { useChangesRev } from "./actions";

const vault: VaultSummaryDto = {
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:platform/hopkeel-vault.git",
  role: "admin",
  state: { type: "WaitingForReview", unverified: 1 },
  unverified: 1,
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
const U = "9c1e04a" + "0".repeat(33);
const change = (over: Partial<ChangeDto> = {}): ChangeDto => ({
  id: U,
  short: "9c1e04a",
  kind: "unverified",
  who: null,
  reason: "Merged on the sync server, not signed by a member",
  time: 1_700_000_000,
  summary: ["prod/api-1 · address changed"],
  security: ["address changed"],
  values: [{ file: "prod/api-1", field: "address", before: "10.20.1.5", after: "10.20.1.50" }],
  note: "Hopkeel keeps using the trusted version of prod/api-1 until someone who can edit prod/ endorses this change.",
  can_endorse: true,
  endorse_reason: null,
  can_accept: true,
  accept_reason: null,
  too_large: false,
  ignored: false,
  ...over,
});
const verified = change({
  id: "e03aa91" + "0".repeat(33),
  short: "e03aa91",
  kind: "verified",
  who: "Priya · laptop-2",
  reason: null,
  summary: ["Added host staging/worker"],
  security: [],
  values: [],
  note: null,
  can_endorse: false,
  can_accept: false,
});
const list = (c: ChangeDto | ChangeDto[], me = "You · admin", over: Partial<ChangesDto> = {}): ChangesDto => ({
  changes: [...(Array.isArray(c) ? c : [c]), verified],
  trusted: "e03aa91",
  waiting: 1,
  me,
  ignored: 0,
  accepted: [],
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  useChangesRev.setState({ rev: 0, busy: null, vault: null, err: null, status: null });
});

it("changes_cards_actions_order_and_viewer_variant", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(list(change()));
  const { unmount } = render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified: Merged on the sync server/ });
  const names = within(card)
    .getAllByRole("button")
    .map((b) => b.textContent);
  expect(names).toEqual(["", "View diff", "Keep ignoring", "Accept for me only", "Endorse for the team"]);
  expect(within(card).getByText("Security-relevant: address changed")).toBeInTheDocument();
  expect(within(card).getByText("10.20.1.50")).toHaveClass("ch-add");
  expect(within(card).queryByText("prod/api-1 · address changed")).toBeNull();
  // The ⋯ menu: View diff, Copy change id, then the card's order (M3-R17).
  await userEvent.click(within(card).getByRole("button", { name: /More actions for 9c1e04a/ }));
  const items = (await screen.findAllByRole("menuitem")).map((m) => m.textContent);
  expect(items).toEqual(["View diff", "Copy change id", "Keep ignoring", "Accept for me only", "Endorse for the team"]);
  await userEvent.keyboard("{Escape}");
  // A verified change has no actions; the side panel says what is in use.
  const v = screen.getByRole("article", { name: "Verified: Priya · laptop-2" });
  expect(within(v).queryByRole("button", { name: "Accept for me only" })).toBeNull();
  expect(screen.getByText(/1 newer change waits for review/)).toBeInTheDocument();
  await userEvent.click(within(card).getByRole("button", { name: "Accept for me only" }));
  expect(commands.acceptChange).toHaveBeenCalledWith("t1", U);
  await waitFor(() => expect(commands.listChanges).toHaveBeenCalledTimes(2));
  unmount();

  // Marco, a viewer of prod/: Endorse greyed with the reason as text (P88); Accept still works.
  const why = "Only someone who can edit prod/ can endorse. Accept it for yourself, or ask Priya.";
  vi.mocked(commands.listChanges).mockResolvedValue(
    list(change({ can_endorse: false, endorse_reason: why }), "You · viewer of prod/, editor of staging/", {
      accepted: [{ id: "a".repeat(40), short: "aaaaaaa", summary: "db · address changed" }],
    }),
  );
  render(<Changes vault={vault} />);
  const c2 = await screen.findByRole("article", { name: /^Unverified/ });
  const endorse = within(c2).getByRole("button", { name: "Endorse for the team" });
  expect(endorse).toBeDisabled();
  expect(endorse).toHaveAccessibleDescription(why);
  expect(within(c2).getByText(why)).toBeVisible();
  expect(within(c2).getByRole("button", { name: "Accept for me only" })).toBeEnabled();
  expect(screen.getByText("You · viewer of prod/, editor of staging/")).toBeInTheDocument();
  // The accepted panel lists what this device accepted (from its trust state).
  const panel = screen.getByRole("region", { name: "Accepted for you only" });
  expect(within(panel).getByText("aaaaaaa")).toBeInTheDocument();
  await userEvent.click(within(c2).getByRole("button", { name: "Keep ignoring" }));
  expect(commands.keepIgnoring).toHaveBeenCalledWith("t1", U);
  expect(commands.endorseChange).not.toHaveBeenCalled();
});

it("view_diff_shows_fields_first_secrets_only_as_sealed_and_changed", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(list(change()));
  const diff: ChangeDiffDto = {
    change: change(),
    parents: [
      { short: "e03aa91", trusted: true },
      { short: "7b2f1c0", trusted: false },
    ],
    files: [
      {
        host: "prod/api-1",
        path: "hosts/prod/api-1.toml",
        security: true,
        rows: [
          {
            field: "hostname",
            trusted: "10.20.1.5",
            incoming: "10.20.1.50",
            changed: true,
            security: true,
            sealed: false,
          },
          {
            field: "auth.secret",
            trusted: "sealed",
            incoming: "changed",
            changed: true,
            security: false,
            sealed: true,
          },
          { field: "label", trusted: "api-1", incoming: "api-1", changed: false, security: false, sealed: false },
        ],
        file_diff: '-hostname = "10.20.1.5"\n+hostname = "10.20.1.50"',
      },
    ],
  };
  vi.mocked(commands.changeDiff).mockResolvedValue(diff);
  render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified/ });
  await userEvent.click(within(card).getByRole("button", { name: "View diff" }));
  const t = await screen.findByRole("table", { name: "prod/api-1 fields" });
  expect(commands.changeDiff).toHaveBeenCalledWith("t1", U);
  expect(within(t).getByText("Trusted · e03aa91")).toBeInTheDocument();
  expect(within(t).getByText("Address")).toBeInTheDocument();
  expect(within(t).getByText("sealed")).toHaveClass("ch-sec");
  expect(within(t).getByText("changed")).toHaveClass("ch-sec");
  // Opening the diff focuses its heading (A-05).
  expect(screen.getByRole("heading", { level: 2 })).toHaveFocus();
  expect(within(t).queryByText("Name")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Show unchanged fields" }));
  expect(within(t).getByText("Name")).toBeInTheDocument();
  expect(screen.getByText(/parents e03aa91 \(trusted\) and 7b2f1c0 · 1 host changed/)).toBeInTheDocument();
  expect(screen.getByText('+hostname = "10.20.1.50"')).toBeInTheDocument();
  // An action that fails on the diff page says so there.
  vi.mocked(commands.acceptChange).mockRejectedValueOnce({ kind: "Busy", message: "this vault is syncing: try again" });
  await userEvent.click(screen.getByRole("button", { name: "Accept for me only" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("this vault is syncing: try again");
  // Accept takes its own button away: focus goes back to the diff's heading.
  vi.mocked(commands.changeDiff).mockResolvedValueOnce({
    ...diff,
    change: change({ kind: "accepted", can_accept: false }),
  });
  await userEvent.click(screen.getByRole("button", { name: "Accept for me only" }));
  await waitFor(() => expect(screen.getByRole("heading", { level: 2 })).toHaveFocus());
  expect(screen.getByRole("status")).toHaveTextContent(
    "9c1e04a is accepted for you only. Nothing new is signed or sent.",
  );
  // Back restores focus to that card's View diff.
  await userEvent.click(screen.getByRole("button", { name: "Changes" }));
  const back = await screen.findByRole("article", { name: /^Unverified/ });
  await waitFor(() => expect(within(back).getByRole("button", { name: "View diff" })).toHaveFocus());
});

it("a_diff_that_fails_to_load_keeps_the_cards_short_id_in_the_breadcrumb", async () => {
  vi.mocked(commands.changeDiff).mockRejectedValue({ kind: "Store", message: "unreadable", details: null });
  render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified/ });
  await userEvent.click(within(card).getByRole("button", { name: "View diff" }));
  expect(await screen.findByRole("alert")).toBeInTheDocument();
  expect(screen.getByText(/› 9c1e04a/)).toBeInTheDocument();
});

it("keep_ignoring_on_the_diff_page_returns_to_the_list_and_focus_moves_on", async () => {
  const other = change({ id: "41b7d2e" + "0".repeat(33), short: "41b7d2e", reason: "File edited outside Hopkeel" });
  vi.mocked(commands.listChanges).mockResolvedValue(list([change(), other], "You · admin", { waiting: 2 }));
  vi.mocked(commands.changeDiff).mockResolvedValue({ change: change(), parents: [], files: [] });
  render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /Merged on the sync server/ });
  await userEvent.click(within(card).getByRole("button", { name: "View diff" }));
  await screen.findByRole("heading", { level: 2 });
  vi.mocked(commands.listChanges).mockResolvedValue(list(other, "You · admin", { ignored: 1 }));
  await userEvent.click(screen.getByRole("button", { name: "Keep ignoring" }));
  expect(commands.keepIgnoring).toHaveBeenCalledWith("t1", U);
  const next = await screen.findByRole("article", { name: /File edited outside Hopkeel/ });
  await waitFor(() => expect(next).toHaveFocus());
  expect(screen.getByRole("status")).toHaveTextContent("9c1e04a is hidden until a newer change arrives.");
  // With no card after it, focus goes to the list heading.
  vi.mocked(commands.listChanges).mockResolvedValue({ ...list(other, "You · admin", { ignored: 2 }), changes: [] });
  await userEvent.click(within(next).getByRole("button", { name: "Keep ignoring" }));
  await waitFor(() => expect(screen.getByRole("heading", { name: "Recent changes, newest first" })).toHaveFocus());
  // The hidden card can be shown again.
  expect(screen.getByText(/2 ignored/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Show" }));
  expect(commands.listChanges).toHaveBeenLastCalledWith("t1", true);
});

it("an_endorse_is_announced_and_its_card_says_it_is_queued", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(list(change()));
  render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified/ });
  vi.mocked(commands.listChanges).mockResolvedValue(
    list(
      change({
        kind: "endorsed",
        reason: null,
        who: null,
        can_endorse: false,
        can_accept: false,
        note: "Endorsed. It reaches the team at the next sync.",
      }),
      "You · admin",
      { waiting: 0 },
    ),
  );
  await userEvent.click(within(card).getByRole("button", { name: "Endorse for the team" }));
  expect(commands.endorseChange).toHaveBeenCalledWith("t1", U);
  expect(await screen.findByRole("status")).toHaveTextContent("9c1e04a is endorsed (eeeeeee). It reaches the team");
  const queued = await screen.findByRole("article", { name: /^Endorsed/ });
  expect(within(queued).getByText("Endorsed. It reaches the team at the next sync.")).toBeInTheDocument();
  expect(within(queued).queryByRole("button", { name: "Endorse for the team" })).toBeNull();
  // The endorsed card is still listed: focus stays on it.
  await waitFor(() => expect(screen.getByRole("article", { name: /^Endorsed/ })).toHaveFocus());
});

it("a_change_too_large_for_a_vault_offers_only_view_and_ignore_and_blocks_accept_elsewhere", async () => {
  const big = change({
    id: "b16b16b" + "0".repeat(33),
    short: "b16b16b",
    reason: "Holds a file too large for a vault",
    too_large: true,
    can_endorse: false,
    can_accept: false,
    note: "It holds a file too large for a vault, so Hopkeel can't read or apply it. Ask whoever sent it to remove it.",
  });
  const blocked =
    "A newer change holds a file too large for a vault, so nothing fetched can be applied until it's removed.";
  vi.mocked(commands.listChanges).mockResolvedValue(
    list([big, change({ accept_reason: blocked, can_endorse: false, endorse_reason: "It holds a file too large…" })]),
  );
  render(<Changes vault={vault} />);
  const b = await screen.findByRole("article", { name: /too large/ });
  expect(
    within(b)
      .getAllByRole("button")
      .map((x) => x.textContent),
  ).toEqual(["", "View diff", "Keep ignoring"]);
  expect(within(b).getByText(/Ask whoever sent it to remove it/)).toBeInTheDocument();
  const other = screen.getByRole("article", { name: /Merged on the sync server/ });
  const accept = within(other).getByRole("button", { name: "Accept for me only" });
  expect(accept).toBeDisabled();
  expect(accept).toHaveAccessibleDescription(blocked);
});

it("a_failed_reload_drops_the_focus_move_and_another_vaults_outcome_is_not_shown", async () => {
  // Another vault's failure is never shown here.
  useChangesRev.setState({ vault: "t2", err: "boom elsewhere", status: "done elsewhere" });
  vi.mocked(commands.listChanges).mockResolvedValue(list(change()));
  const { rerender } = render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified/ });
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  // The reload after an accept fails (the vault is busy): no focus move waits for a later reload.
  vi.mocked(commands.listChanges).mockRejectedValueOnce({ kind: "Busy", message: "this vault is syncing: try again" });
  const accept = within(card).getByRole("button", { name: "Accept for me only" });
  await userEvent.click(accept);
  await waitFor(() => expect(commands.listChanges).toHaveBeenCalledTimes(2));
  accept.focus();
  vi.mocked(commands.listChanges).mockResolvedValue(list(change({ kind: "accepted", can_accept: false })));
  rerender(<Changes vault={{ ...vault, unverified: 0 }} />);
  await screen.findByRole("article", { name: /^Accepted for you/ });
  expect(screen.getByRole("article", { name: /^Accepted for you/ })).not.toHaveFocus();
});

it("only_a_reload_made_at_or_after_the_action_cancels_its_focus_move", () => {
  const w = { to: "after" as const, id: U, order: [U], rev: 3 };
  expect(failedFor(w, 2)).toBe(false);
  expect(failedFor(w, 3)).toBe(true);
  expect(failedFor(w, 4)).toBe(true);
  expect(failedFor({ to: "view", id: U }, 9)).toBe(false);
  expect(failedFor(null, 9)).toBe(false);
});
