import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ConflictDto, ConflictFieldDto } from "../../../bindings";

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
const field = (
  key: string,
  label: string,
  mine: string,
  theirs: string,
  pos: number,
  secret = false,
): ConflictFieldDto => ({
  key: key.split("."),
  label,
  mine,
  theirs,
  mine_raw: secret || mine === "removed" ? null : mine,
  theirs_raw: secret || theirs === "removed" ? null : theirs,
  secret,
  editable: !secret,
  pos,
});
const auto = (key: string, label: string, value: string, from: "same" | "you" | "theirs" | "both", pos: number) => ({
  key: [key],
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
  theirs_own: false,
  theirs_at: today(18, 2),
  earlier_mine: [{ at: today(16, 5), deleted: false, fields: [{ label: "Address", value: "10.0.4.19" }] }],
  earlier_dropped: 0,
  seen: "s1",
};
const one = (f: ConflictFieldDto, over: Partial<ConflictDto> = {}): ConflictDto => ({ ...DTO, fields: [f], ...over });

beforeEach(() => {
  vi.mocked(commands.conflictDetail).mockReset().mockResolvedValue(DTO);
  vi.mocked(commands.resolveConflict).mockReset();
  useConflicts.setState({ byVault: {}, status: "" });
  useHosts.setState({ refresh: async () => {} });
  useUi.setState({ editor: { kind: "conflict", vaultId: "t1", path: PATH } });
});

const keep = (label: string) => screen.getByRole("radiogroup", { name: `Keep for ${label}` });
async function open(onClose = () => {}) {
  render(<ResolveConflict vaultId="t1" path={PATH} onClose={onClose} />);
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/since the last sync/);
  return fly;
}
const push = (fly: HTMLElement) => within(fly).getByRole("button", { name: "Resolve and push" });

it("conflict_flyover_whole_host_and_conflicts_only", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  const fly = await open(onClose);
  expect(within(fly).getByText("Platform team / prod / databases / db-1")).toBeTruthy();
  expect(
    within(fly).getByText(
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
  for (const t of ["same", "from Priya", "both kept", "from you"]) expect(within(fly).getByText(t)).toBeTruthy();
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
  expect(within(fly).getByText("Earlier versions of mine (1)")).toBeTruthy();

  // Every field needs a choice before Resolve and push.
  expect(push(fly).getAttribute("aria-disabled")).toBe("true");
  await user.click(within(keep("Address")).getByRole("radio", { name: "Theirs" }));
  await user.click(within(keep("Jump through")).getByRole("radio", { name: "Edit" }));
  const edit = within(fly).getByRole("textbox", { name: "Jump through, your edit" });
  expect((edit as HTMLInputElement).value).toBe("bastion-eu › db-jump");
  await user.clear(edit);
  await user.type(edit, "nowhere");
  await user.click(within(keep("Password")).getByRole("radio", { name: "Mine" }));

  // A bad edit comes back as that field's error; nothing closes. Choosing again clears it.
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [{ key: ["jump"], message: "No host called nowhere in this vault" }],
    next: null,
    state: null,
  });
  await user.click(push(fly));
  expect(await within(fly).findByText("No host called nowhere in this vault")).toBeTruthy();
  expect(vi.mocked(commands.resolveConflict).mock.calls[0]).toEqual([
    "t1",
    PATH,
    [
      { key: ["hostname"], choice: "theirs" },
      { key: ["jump"], choice: { edit: "nowhere" } },
      { key: ["proxy", "password"], choice: "mine" },
    ],
    "s1",
  ]);
  expect(onClose).not.toHaveBeenCalled();
  await user.click(within(keep("Jump through")).getByRole("radio", { name: "Mine" }));
  expect(within(fly).queryByText("No host called nowhere in this vault")).toBeNull();

  // Then it goes through: announced, and the flyover closes (no conflict left).
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [],
    next: null,
    state: { type: "UpToDate" },
  });
  await user.click(push(fly));
  await waitFor(() => expect(useConflicts.getState().status).toBe("db-1 is resolved and pushed."));
  expect(useUi.getState().editor).toBeNull();
});

it("each field's choice is one radio group: one Tab stop, the arrows move and choose (A-03)", async () => {
  const user = userEvent.setup();
  const fly = await open();
  const radios = within(keep("Address")).getAllByRole("radio");
  expect(radios.map((r) => r.tabIndex)).toEqual([0, -1, -1]);
  radios[0]?.focus();
  await user.keyboard("{ArrowRight}");
  expect(document.activeElement).toBe(radios[1]);
  expect(radios[1]?.getAttribute("aria-checked")).toBe("true");
  expect(radios.map((r) => r.tabIndex)).toEqual([-1, 0, -1]);
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  expect(document.activeElement).toBe(radios[2]);
  expect(within(fly).getByRole("textbox", { name: "Address, your edit" })).toBeTruthy();
});

it("an edit starts from the side's value; a side with no value starts it empty, never 'removed'", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.conflictDetail).mockResolvedValue(one(field("username", "Username", "anna", "removed", 3000)));
  const fly = await open();
  expect(within(fly).getByText("removed")).toBeTruthy();
  await user.click(within(keep("Username")).getByRole("radio", { name: "Edit" }));
  expect((within(fly).getByRole("textbox", { name: "Username, your edit" }) as HTMLInputElement).value).toBe("");
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({ field_errors: [], next: null, state: null });
  await user.click(push(fly));
  await waitFor(() => expect(commands.resolveConflict).toHaveBeenCalled());
  expect(vi.mocked(commands.resolveConflict).mock.calls[0]?.[2]).toEqual([{ key: ["username"], choice: { edit: "" } }]);
});

it("a view that changed since is shown again: fields that moved start over, the rest keep their choice", async () => {
  const user = userEvent.setup();
  const fly = await open();
  await user.click(within(keep("Address")).getByRole("radio", { name: "Theirs" }));
  await user.click(within(keep("Jump through")).getByRole("radio", { name: "Mine" }));
  await user.click(within(keep("Password")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockRejectedValueOnce({
    kind: "Stale",
    message: "this conflict changed since it was shown",
    details: null,
  });
  vi.mocked(commands.conflictDetail).mockResolvedValueOnce({
    ...DTO,
    fields: DTO.fields.map((f) =>
      f.key[0] === "hostname" ? { ...f, theirs: "10.0.4.30", theirs_raw: "10.0.4.30" } : f,
    ),
    seen: "s2",
  });
  await user.click(push(fly));
  expect(await within(fly).findByText("This conflict changed since it was shown. Check it again.")).toBeTruthy();
  await within(fly).findByText("10.0.4.30");
  expect(
    within(keep("Address"))
      .getAllByRole("radio")
      .map((r) => r.getAttribute("aria-checked")),
  ).toEqual(["false", "false", "false"]);
  expect(within(keep("Jump through")).getByRole("radio", { name: "Mine" }).getAttribute("aria-checked")).toBe("true");
  expect(push(fly).getAttribute("aria-disabled")).toBe("true");
});

it("opens the next conflict after a resolve; Escape and Cancel change nothing", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  vi.mocked(commands.conflictDetail).mockResolvedValue(one(field("hostname", "Address", "a", "b", 1000)));
  const fly = await open(onClose);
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
  await user.click(push(fly));
  await waitFor(() =>
    expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/prod/web.toml" }),
  );
  await waitFor(() =>
    expect(useConflicts.getState().status).toBe("db-1 is resolved. It reaches the team at the next sync."),
  );
});

it("Tab and F6 stay inside the open flyover", async () => {
  const user = userEvent.setup();
  // Opened from a control outside, which an untrapped flyover's F6 would go back to.
  const { rerender } = render(<button type="button">Outside</button>);
  screen.getByRole("button", { name: "Outside" }).focus();
  rerender(
    <>
      <button type="button">Outside</button>
      <ResolveConflict vaultId="t1" path={PATH} onClose={() => {}} />
    </>,
  );
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/since the last sync/);
  push(fly).focus();
  await user.tab();
  expect(fly.contains(document.activeElement)).toBe(true);
  within(fly).getByRole("button", { name: "Close editor" }).focus();
  await user.tab({ shift: true });
  expect(fly.contains(document.activeElement)).toBe(true);
  const at = document.activeElement;
  const f6 = fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(at);
  expect(f6).toBe(false);
});

it("after the last resolve focus goes to the host row; a round that didn't push says so", async () => {
  const user = userEvent.setup();
  useConflicts.setState({ byVault: { t1: [{ path: PATH, label: "db-1", host_id: "h1" }] }, status: "" });
  vi.mocked(commands.conflictDetail).mockResolvedValue(one(field("hostname", "Address", "a", "b", 1000)));
  render(
    <>
      <div role="row" tabIndex={-1} data-host="h1" aria-label="db-1" />
      <ResolveConflict vaultId="t1" path={PATH} onClose={() => {}} />
    </>,
  );
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  await within(fly).findByText(/both changed db-1/);
  await user.click(within(keep("Address")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockResolvedValueOnce({
    field_errors: [],
    next: null,
    state: { type: "LocalChangesRefused", count: 1, reason: "You no longer have write access to prod/" },
  });
  await user.click(push(fly));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("row", { name: "db-1" })));
  await waitFor(() =>
    expect(useConflicts.getState().status).toBe(
      "db-1 is resolved on this computer, but the team won't accept your changes: You no longer have write access to prod/.",
    ),
  );
});

it("names another of this person's devices, and says 'from the server' when no one is named", async () => {
  vi.mocked(commands.conflictDetail).mockResolvedValue({ ...DTO, theirs_by: "laptop-2", theirs_own: true });
  const { unmount } = render(<ResolveConflict vaultId="t1" path={PATH} onClose={() => {}} />);
  const fly = await screen.findByRole("dialog", { name: "Resolve conflict" });
  expect(await within(fly).findByText(/^This device and laptop-2 both changed db-1/)).toBeTruthy();
  expect(within(fly).getByText("from laptop-2")).toBeTruthy();
  expect(within(fly).getAllByText(/^Theirs · laptop-2 /).length).toBe(3);
  unmount();
  vi.mocked(commands.conflictDetail).mockResolvedValue({ ...DTO, theirs_by: null });
  const fly2 = await open();
  expect(within(fly2).getByText(/^db-1 changed here and on the server/)).toBeTruthy();
  expect(within(fly2).getByText("from the server")).toBeTruthy();
  expect(within(fly2).getAllByText(/^Theirs · from the server /).length).toBe(3);
  await act(async () => {});
});

it("any failure but a stale view shows its own reason and never reloads as if the view had changed", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.conflictDetail).mockResolvedValue(one(field("hostname", "Address", "a", "b", 1000)));
  const fly = await open();
  await user.click(within(keep("Address")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockRejectedValueOnce({
    kind: "Conflict",
    message: "the secret can't be re-sealed",
    details: null,
  });
  await user.click(push(fly));
  expect(await within(fly).findByText("the secret can't be re-sealed")).toBeTruthy();
  expect(within(fly).queryByText(/changed since it was shown/)).toBeNull();
  expect(commands.conflictDetail).toHaveBeenCalledTimes(1);
});

it("a conflict resolved elsewhere meanwhile is announced, and the next one waiting opens", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.conflictDetail).mockResolvedValue(one(field("hostname", "Address", "a", "b", 1000)));
  vi.mocked(commands.listConflicts).mockResolvedValueOnce([{ path: "hosts/web.toml", label: "web", host_id: null }]);
  const fly = await open();
  await user.click(within(keep("Address")).getByRole("radio", { name: "Mine" }));
  vi.mocked(commands.resolveConflict).mockRejectedValueOnce({
    kind: "NotFound",
    message: "no conflict",
    details: null,
  });
  await user.click(push(fly));
  await waitFor(() => expect(useConflicts.getState().status).toBe("db-1 was already resolved."));
  expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/web.toml" });
  expect(within(fly).queryByRole("alert")).toBeNull();
});
