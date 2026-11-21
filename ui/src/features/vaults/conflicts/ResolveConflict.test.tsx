import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ConflictDto } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: {
    conflictDetail: vi.fn(),
    resolveConflict: vi.fn(),
    listConflicts: vi.fn(async () => []),
    listHosts: vi.fn(async () => []),
  },
}));
import { commands } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { ResolveConflict } from "./ResolveConflict";
import { useConflicts } from "./store";

const PATH = "hosts/prod/databases/db-1.toml";
const today = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  return Math.floor(d.getTime() / 1000);
};
const field = (key: string, label: string, mine: string, theirs: string, pos: number, secret = false) => ({
  key,
  label,
  mine,
  theirs,
  secret,
  editable: !secret,
  pos,
});
const auto = (key: string, label: string, value: string, from: "same" | "you" | "theirs" | "both", pos: number) => ({
  key,
  label,
  value,
  from,
  secret: false,
  pos,
});
const DTO: ConflictDto = {
  vault_id: "t1",
  path: PATH,
  host_label: "db-1",
  place: "Platform team / prod / databases / db-1",
  whole_file: false,
  fields: [
    field("hostname", "Address", "10.0.4.20", "10.0.4.21", 1000),
    field("jump", "Jump through", "bastion-eu", "bastion-eu › db-jump", 4000),
    field("proxy.password", "Password", "changed", "changed", 5000, true),
  ],
  auto: [
    auto("label", "Name", "db-1", "same", 0),
    auto("port", "Port", "22", "theirs", 2000),
    auto("tags", "Tags", "postgres, replica", "both", 8000),
    auto("identity", "Identity", "prod-deploy", "you", 9000),
  ],
  mine_at: today(17, 40),
  theirs_by: "Priya",
  theirs_at: today(18, 2),
  earlier_mine: [{ at: today(16, 5), deleted: false, fields: [{ label: "Address", value: "10.0.4.19" }] }],
  earlier_dropped: 0,
  seen: "s1",
};

beforeEach(() => {
  vi.mocked(commands.conflictDetail).mockReset().mockResolvedValue(DTO);
  vi.mocked(commands.resolveConflict).mockReset();
  useConflicts.setState({ byVault: {}, status: null });
  useHosts.setState({ refresh: async () => {} });
  useUi.setState({ editor: { kind: "conflict", vaultId: "t1", path: PATH } });
});

const keep = (label: string) => screen.getByRole("radiogroup", { name: `Keep for ${label}` });

it("conflict_flyover_whole_host_and_conflicts_only", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  render(<ResolveConflict vaultId="t1" path={PATH} onClose={onClose} />);
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  expect(within(fly).getByText("Platform team / prod / databases / db-1")).toBeTruthy();
  expect(
    await within(fly).findByText(
      "You and Priya both changed db-1 since the last sync. 3 fields merged on their own; 3 need you. Nothing syncs for db-1 until you resolve it.",
    ),
  ).toBeTruthy();

  // Whole host: every field in the editor's order, auto-merged ones say where they came from.
  const show = within(fly).getByRole("group", { name: "Show" });
  expect(within(show).getByRole("button", { name: "Whole host" }).getAttribute("aria-pressed")).toBe("true");
  const rows = within(fly)
    .getAllByTestId("cf-row")
    .map((r) => r.getAttribute("data-key"));
  expect(rows).toEqual(["label", "hostname", "port", "jump", "proxy.password", "tags", "identity"]);
  expect(within(fly).getByText("same")).toBeTruthy();
  expect(within(fly).getByText("from Priya")).toBeTruthy();
  expect(within(fly).getByText("both kept")).toBeTruthy();
  expect(within(fly).getByText("from you")).toBeTruthy();
  expect(within(fly).getAllByText(/^Mine · /)[0]?.textContent).toMatch(/^Mine · \d/);
  expect(within(fly).getAllByText(/^Theirs · Priya /).length).toBe(3);

  // A secret: "changed" on both sides, Mine / Theirs only.
  expect(
    within(keep("Password"))
      .getAllByRole("radio")
      .map((b) => b.textContent),
  ).toEqual(["Mine", "Theirs"]);
  expect(
    within(keep("Address"))
      .getAllByRole("radio")
      .map((b) => b.textContent),
  ).toEqual(["Mine", "Theirs", "Edit"]);

  // Conflicts only: the three to choose.
  await user.click(within(show).getByRole("button", { name: "Conflicts only" }));
  expect(
    within(fly)
      .getAllByTestId("cf-row")
      .map((r) => r.getAttribute("data-key")),
  ).toEqual(["hostname", "jump", "proxy.password"]);

  // Earlier versions of mine: a quiet disclosure.
  expect(within(fly).getByText("Earlier versions of mine (1)")).toBeTruthy();

  // Every field needs a choice before Resolve and push.
  const push = within(fly).getByRole("button", { name: "Resolve and push" });
  expect(push.getAttribute("aria-disabled")).toBe("true");
  await user.click(within(keep("Address")).getByRole("radio", { name: "Theirs" }));
  await user.click(within(keep("Jump through")).getByRole("radio", { name: "Edit" }));
  const edit = within(fly).getByRole("textbox", { name: "Jump through, your edit" });
  expect((edit as HTMLInputElement).value).toBe("bastion-eu › db-jump");
  await user.clear(edit);
  await user.type(edit, "nowhere");
  await user.click(within(keep("Password")).getByRole("radio", { name: "Mine" }));

  // A bad edit comes back as that field's error; nothing closes.
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [{ key: "jump", message: "No host called nowhere in this vault" }],
    next: null,
    state: null,
  });
  await user.click(push);
  expect(await within(fly).findByText("No host called nowhere in this vault")).toBeTruthy();
  expect(vi.mocked(commands.resolveConflict).mock.calls[0]).toEqual([
    "t1",
    PATH,
    [
      { key: "hostname", choice: "theirs" },
      { key: "jump", choice: { edit: "nowhere" } },
      { key: "proxy.password", choice: "mine" },
    ],
    "s1",
  ]);
  expect(onClose).not.toHaveBeenCalled();

  // Then it goes through: announced, and the flyover closes (no conflict left).
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [],
    next: null,
    state: { type: "UpToDate" },
  });
  await user.click(push);
  await waitFor(() => expect(useConflicts.getState().status).toBe("db-1 is resolved and pushed."));
  expect(useUi.getState().editor).toBeNull();
});

it("opens the next conflict after a resolve; Escape and Cancel change nothing", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  vi.mocked(commands.conflictDetail).mockResolvedValue({
    ...DTO,
    fields: [field("hostname", "Address", "a", "b", 1000)],
  });
  render(<ResolveConflict vaultId="t1" path={PATH} onClose={onClose} />);
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/both changed db-1/);
  await user.keyboard("{Escape}");
  expect(onClose).toHaveBeenCalledTimes(1);
  await user.click(within(fly).getByRole("button", { name: "Cancel" }));
  expect(onClose).toHaveBeenCalledTimes(2);
  expect(commands.resolveConflict).not.toHaveBeenCalled();

  await user.click(within(keep("Address")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [],
    next: "hosts/prod/web.toml",
    state: { type: "Offline", queued: 1 },
  });
  await user.click(within(fly).getByRole("button", { name: "Resolve and push" }));
  await waitFor(() =>
    expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/prod/web.toml" }),
  );
  expect(useConflicts.getState().status).toBe("db-1 is resolved. It reaches the team at the next sync.");
});

it("Tab stays inside the open flyover", async () => {
  const user = userEvent.setup();
  render(
    <>
      <button type="button">Outside</button>
      <ResolveConflict vaultId="t1" path={PATH} onClose={() => {}} />
    </>,
  );
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/both changed db-1/);
  const push = within(fly).getByRole("button", { name: "Resolve and push" });
  push.focus();
  await user.tab();
  expect(fly.contains(document.activeElement)).toBe(true);
  within(fly).getByRole("button", { name: "Close editor" }).focus();
  await user.tab({ shift: true });
  expect(fly.contains(document.activeElement)).toBe(true);
});

it("after the last resolve focus goes to the host row; a round that didn't push says so", async () => {
  const user = userEvent.setup();
  useConflicts.setState({ byVault: { t1: [{ path: PATH, label: "db-1", host_id: "h1" }] }, status: null });
  vi.mocked(commands.conflictDetail).mockResolvedValue({
    ...DTO,
    fields: [field("hostname", "Address", "a", "b", 1000)],
  });
  render(
    <>
      <div role="row" tabIndex={-1} data-host="h1" aria-label="db-1" />
      <ResolveConflict vaultId="t1" path={PATH} onClose={() => {}} />
    </>,
  );
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/both changed db-1/);
  await user.click(within(keep("Address")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({ field_errors: [], next: null, state: null });
  await user.click(within(fly).getByRole("button", { name: "Resolve and push" }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("row", { name: "db-1" })));
  expect(useConflicts.getState().status).toBe("db-1 is resolved. It reaches the team at the next sync.");
});
