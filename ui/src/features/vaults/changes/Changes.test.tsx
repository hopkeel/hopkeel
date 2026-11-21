import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ChangeDiffDto, ChangeDto, ChangesDto, VaultSummaryDto } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: {
    listChanges: vi.fn(),
    changeDiff: vi.fn(),
    acceptChange: vi.fn(async () => null),
    endorseChange: vi.fn(async () => "e".repeat(40)),
    keepIgnoring: vi.fn(async () => null),
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
  },
}));
import { commands } from "../../../bindings";
import { Changes } from "./Changes";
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
};
const U = "9c1e04a" + "0".repeat(33);
const change = (over: Partial<ChangeDto> = {}): ChangeDto => ({
  id: U,
  short: "9c1e04a",
  kind: "unverified",
  who: null,
  reason: "Merged on the git server, not signed by a member",
  time: 1_700_000_000,
  summary: ["prod/api-1 · address changed"],
  security: ["address changed"],
  values: [{ file: "prod/api-1", field: "address", before: "10.20.1.5", after: "10.20.1.50" }],
  note: "Hopkeel keeps using the trusted version of prod/api-1 until someone who can edit prod/ endorses this change.",
  can_endorse: true,
  endorse_reason: null,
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
});
const list = (c: ChangeDto, me = "You · admin"): ChangesDto => ({
  changes: [c, verified],
  trusted: "e03aa91",
  waiting: 1,
  me,
});

beforeEach(() => {
  vi.clearAllMocks();
  useChangesRev.setState({ rev: 0, busy: null, err: null });
});

it("changes_cards_actions_order_and_viewer_variant", async () => {
  vi.mocked(commands.listChanges).mockResolvedValue(list(change()));
  const { unmount } = render(<Changes vault={vault} />);
  const card = await screen.findByRole("article", { name: /^Unverified: Merged on the git server/ });
  const names = within(card)
    .getAllByRole("button")
    .map((b) => b.textContent);
  expect(names).toEqual(["", "View diff", "Keep ignoring", "Accept for me only", "Endorse for the team"]);
  expect(within(card).getByText("Security-relevant: address changed")).toBeInTheDocument();
  expect(within(card).getByText("10.20.1.50")).toHaveClass("ch-add");
  expect(within(card).queryByText("prod/api-1 · address changed")).toBeNull();
  // The ⋯ menu: View diff, Copy commit id, then the card's order (M3-R17).
  await userEvent.click(within(card).getByRole("button", { name: /More actions for 9c1e04a/ }));
  const items = (await screen.findAllByRole("menuitem")).map((m) => m.textContent);
  expect(items).toEqual(["View diff", "Copy commit id", "Keep ignoring", "Accept for me only", "Endorse for the team"]);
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
    list(change({ can_endorse: false, endorse_reason: why }), "You · viewer of prod/, editor of staging/"),
  );
  render(<Changes vault={vault} />);
  const c2 = await screen.findByRole("article", { name: /^Unverified/ });
  const endorse = within(c2).getByRole("button", { name: "Endorse for the team" });
  expect(endorse).toBeDisabled();
  expect(endorse).toHaveAccessibleDescription(why);
  expect(within(c2).getByText(why)).toBeVisible();
  expect(within(c2).getByRole("button", { name: "Accept for me only" })).toBeEnabled();
  expect(screen.getByText("You · viewer of prod/, editor of staging/")).toBeInTheDocument();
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
          { field: "hostname", trusted: "10.20.1.5", incoming: "10.20.1.50", changed: true, security: true },
          { field: "auth.secret", trusted: "sealed", incoming: "changed", changed: true, security: false },
          { field: "label", trusted: "api-1", incoming: "api-1", changed: false, security: false },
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
  expect(within(t).getByText("sealed")).toBeInTheDocument();
  expect(within(t).getByText("changed")).toBeInTheDocument();
  expect(within(t).queryByText("Name")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Show unchanged fields" }));
  expect(within(t).getByText("Name")).toBeInTheDocument();
  expect(screen.getByText(/parents e03aa91 \(trusted\) and 7b2f1c0/)).toBeInTheDocument();
  expect(screen.getByText('+hostname = "10.20.1.50"')).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(await screen.findByRole("article", { name: /^Unverified/ })).toBeInTheDocument();
});
