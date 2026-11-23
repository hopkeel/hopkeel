import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { CopyToVaultDto, CopyToVaultForm, PendingMoveDto, VaultSummaryDto } from "../../bindings";

// Owner redesign R3 (board OwnerCopyMove): copy and move between vaults.

const host = (id: string, label: string, vault_id: string, folder: string[]) => ({
  id,
  label,
  folder,
  hostname: `${label}.example.com`,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const TEAM: VaultSummaryDto = {
  id: "t1",
  name: "ARIA Team Vault",
  remote: "git@git.example.com:p/v.git",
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
const DTO: CopyToVaultDto = {
  hosts: 1,
  identities: 1,
  keys: 1,
  secrets: 2,
  not_copied: [],
  reused: [],
  readers: [],
  still_used: [],
  kept: null,
  encrypted_for: [{ folder: ["prod"], names: ["Priya", "Marco"] }],
  readers_digest: "d1",
  waits: true,
  deferred: false,
};
/** The preview's answer: into the team vault it names readers and waits; into Personal neither. `move` into the team
 * vault keeps the originals until sent. */
const answer =
  (extra: Partial<CopyToVaultDto> = {}) =>
  async (f: CopyToVaultForm, m: string): Promise<CopyToVaultDto> => ({
    ...DTO,
    hosts: 1 + f.also_copy.length,
    waits: f.to === "t1",
    deferred: f.to === "t1" && m.endsWith("move"),
    encrypted_for: f.to === "t1" ? DTO.encrypted_for : [],
    ...extra,
  });
/** What copy_destinations answers: every folder (empty ones too), staging refused in the team vault. */
const DESTS: Record<string, { path: string[]; refused: string | null }[]> = {
  p: [
    { path: [], refused: null },
    { path: ["ARIA"], refused: null },
    { path: ["empty"], refused: null },
    { path: ["jump"], refused: null },
  ],
  t1: [
    { path: [], refused: null },
    { path: ["prod"], refused: null },
    { path: ["staging"], refused: "You can't add hosts to staging in ARIA Team Vault" },
  ],
};
vi.mock("../../bindings", () => ({
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => [
      host("h1", "gpu-1", "p", ["ARIA"]),
      host("h3", "bastion-eu", "p", ["jump"]),
      host("h2", "team-db", "t1", ["prod"]),
      host("h4", "stage-web", "t1", ["staging"]),
    ]),
    moveHost: vi.fn(async () => null),
    moveFolder: vi.fn(async () => null),
    copyEntries: vi.fn(async () => null),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => [{ ...TEAM, id: "p", name: "Personal", role: "owner", remote: null }, TEAM]),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    getFolderSettings: vi.fn(async () => ({})),
    checkFolderName: vi.fn(async () => null),
    checkNewFolder: vi.fn(async () => null),
    copyDestinations: vi.fn(async (v: string, _extra: string[][]) => DESTS[v] ?? []),
    copyToVault: vi.fn(async (_f: CopyToVaultForm, _m: string) => DTO),
    firstSecret: vi.fn(async () => null),
    pendingMoves: vi.fn(async (_clear: string | null): Promise<PendingMoveDto[]> => []),
    finishMove: vi.fn(async () => null),
  },
}));
import { commands } from "../../bindings";
import { HostsTab } from "./HostsTab";
import { useHosts } from "../../state/hosts";
import { showEditor, useUi } from "../../state/ui";
import { showVault } from "../vaults/store";
import { movesHost, useMoves } from "../../state/moves";

beforeEach(() => {
  vi.clearAllMocks();
  // Tests below change these answers; each starts from the plain ones.
  vi.mocked(commands.copyToVault).mockImplementation(answer());
  vi.mocked(commands.listVaults).mockImplementation(async () => [
    { ...TEAM, id: "p", name: "Personal", role: "owner", remote: null },
    TEAM,
  ]);
  useHosts.setState({ vaults: [], navVault: null, vault: null, hosts: [] });
  useMoves.setState({ moves: [] });
  useUi.setState({ openTool: vi.fn(), active: "hosts" });
  showEditor(null);
});

const ready = async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
};
const modes = () => vi.mocked(commands.copyToVault).mock.calls.map((c) => c[1]);
const lastAlso = () => vi.mocked(commands.copyToVault).mock.calls.slice(-1)[0]?.[0].also_copy;

it("copy_dialog_lists_vaults_and_confirms_team_target", async () => {
  await ready();
  // A: Copy to… and Move to… sit right after Cut and Copy on a folder's menu.
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  const items = (await screen.findAllByRole("menuitem")).map((i) => i.textContent?.replace(/Ctrl.*$/, ""));
  expect(items.slice(items.indexOf("Cut"), items.indexOf("Cut") + 4)).toEqual(["Cut", "Copy", "Copy to…", "Move to…"]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Copy to…" }));

  // B: every vault this device writes to, with its folders; the source folder can't take itself.
  const dlg = await screen.findByRole("dialog", { name: "Copy or move ARIA" });
  expect(within(dlg).getByText("1 host, with the identities, keys and host keys they use.")).toBeInTheDocument();
  expect(within(dlg).getByRole("radio", { name: "Personal › ARIA" })).toBeDisabled();
  expect(within(dlg).getByRole("radio", { name: "Personal › jump" })).toBeEnabled();
  expect(within(dlg).getByRole("radio", { name: "ARIA Team Vault" })).toBeEnabled();
  await userEvent.click(within(dlg).getByRole("radio", { name: "ARIA Team Vault › prod" }));
  expect(within(dlg).getByRole("status")).toHaveTextContent("Lands in ARIA Team Vault › prod");
  await userEvent.click(within(dlg).getByRole("button", { name: "Copy…" }));

  // C: the preview names who it is encrypted for (from the team's verified policy) and that it waits to be sent.
  const confirm = await screen.findByRole("dialog", { name: "Copy 1 host to ARIA Team Vault › prod?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "p", hosts: [], folders: [["ARIA"]], also_copy: [], to: "t1", target: ["prod"], readers_digest: null },
    "preview_copy",
  );
  expect(within(confirm).getByText("Encrypted for Priya, Marco and you.")).toBeInTheDocument();
  // A copy (not a move): no line about originals.
  expect(within(confirm).queryByText(/The originals stay/)).toBeNull();
  expect(within(confirm).getByText("They wait in the Sync center until you send them.")).toBeInTheDocument();
  expect(within(confirm).getByText("2 saved secrets")).toBeInTheDocument();
  expect(modes()).toEqual(["preview_copy"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Copy" }));
  await waitFor(() => expect(modes()).toEqual(["preview_copy", "copy"]));
  // The write carries the readers the person saw (review F3).
  expect(vi.mocked(commands.copyToVault).mock.calls[1]?.[0].readers_digest).toBe("d1");
  // D1: the outcome stays until dismissed; the view doesn't switch.
  expect(await screen.findByText("Copied 1 host to ARIA Team Vault.")).toBeInTheDocument();
  expect(useHosts.getState().navVault).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Open ARIA Team Vault" }));
  expect(useHosts.getState().navVault).toBe("t1");
});

it("a jump host outside the selection is ticked to copy along by default", async () => {
  vi.mocked(commands.copyToVault).mockImplementation(async (f, m) => ({
    ...(await answer()(f, m)),
    not_copied: f.also_copy.length ? [] : [{ kind: "JumpHost", id: "h3", label: "bastion-eu" }],
  }));
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  const box = await screen.findByRole("checkbox", { name: /Also copy bastion-eu/ });
  expect(box).toBeChecked();
  expect(lastAlso()).toEqual(["h3"]);
  // The jump host is counted apart: it is copied, never moved (review F4).
  const confirm = screen.getByRole("dialog", { name: "Move 1 host, copy bastion-eu to ARIA Team Vault?" });
  expect(
    within(within(confirm).getByRole("list", { name: "What goes" }))
      .getByText("bastion-eu")
      .closest("li"),
  ).toHaveTextContent("copy: jump host, stays here");
  await userEvent.click(box);
  await waitFor(() => expect(lastAlso()).toEqual([]));
  // The confirm stays up while it asks again, and the box keeps focus.
  expect(confirm).toBeInTheDocument();
  expect(box).toHaveFocus();
  expect(box).not.toBeChecked();
  expect(modes().every((m) => m === "preview_move")).toBe(true);
});

it("paste_in_another_vault_opens_the_confirm", async () => {
  await ready();
  const row = await screen.findByRole("row", { name: /^gpu-1\b/ });
  row.focus();
  await userEvent.keyboard("{Control>}c{/Control}");
  act(() => showVault("t1"));
  const prod = await screen.findByRole("treeitem", { name: /^prod/ });
  prod.focus();
  await userEvent.keyboard("{Control>}v{/Control}");
  // Never a silent paste: the confirm, pre-filled with Copy and the folder pasted into.
  const confirm = await screen.findByRole("dialog", { name: "Copy 1 host to ARIA Team Vault › prod?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "p", hosts: ["h1"], folders: [], also_copy: [], to: "t1", target: ["prod"], readers_digest: null },
    "preview_copy",
  );
  expect(commands.copyEntries).not.toHaveBeenCalled();
  expect(modes()).toEqual(["preview_copy"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
  expect(modes()).toEqual(["preview_copy"]);
});

it("cut_paste_across_vaults_is_a_move", async () => {
  vi.mocked(commands.listVaults).mockImplementation(async () => [
    { ...TEAM, id: "p", name: "Personal", role: "owner", remote: null },
    { ...TEAM, ready_to_send: 1 },
  ]);
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Cut" }));
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^prod/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Paste" }));
  const confirm = await screen.findByRole("dialog", { name: "Move 1 host to ARIA Team Vault › prod?" });
  expect(modes()).toEqual(["preview_move"]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  await waitFor(() => expect(modes()).toEqual(["preview_move", "move"]));
  expect(vi.mocked(commands.copyToVault).mock.calls[1]?.[0]).toMatchObject({
    from: "p",
    folders: [["ARIA"]],
    to: "t1",
  });
  expect(
    await screen.findByText(
      "Moved 1 host to ARIA Team Vault. The originals stay in Personal until the copy has gone out. 1 change is ready to send there.",
    ),
  ).toBeInTheDocument();
  expect(commands.moveFolder).not.toHaveBeenCalled();
});

it("unwritable_folder_greyed_with_reason", async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy to…" }));
  const staging = await screen.findByRole("radio", { name: "ARIA Team Vault › staging" });
  await waitFor(() => expect(staging).toBeDisabled());
  expect(staging).toHaveAccessibleDescription("You can't add hosts to staging in ARIA Team Vault");
  expect(screen.getByRole("radio", { name: "ARIA Team Vault › prod" })).toBeEnabled();
});

it("refused_move_writes_nothing", async () => {
  vi.mocked(commands.copyToVault).mockRejectedValue({
    kind: "Forbidden",
    message: "Only admins can add, change or remove keys and passwords in this vault.",
    details: null,
  });
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault › prod" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  // E: refused before anything is written, with the reason; the dialog stays open.
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Only admins can add, change or remove keys and passwords in this vault. Nothing was moved.",
  );
  expect(screen.getByRole("dialog", { name: "Copy or move ARIA" })).toBeInTheDocument();
  expect(modes()).toEqual(["preview_move"]);
});

it("identity_in_use_is_copied_with_reason", async () => {
  vi.mocked(commands.copyToVault).mockResolvedValue({
    ...DTO,
    still_used: ["identity digitalocean-generic: copied, still used by 1 host here"],
  });
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault › prod" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  // F: moved hosts, but the identity still used here is copied and kept, and the confirm says why.
  const list = await screen.findByRole("list", { name: "What goes" });
  const row = within(list).getByText("identity digitalocean-generic").closest("li");
  expect(row).toHaveTextContent("copy: still used by 1 host here");
});

it("Copy to… on a host row in a team vault goes into Personal", async () => {
  await ready();
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^team-db\b/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy to…" }));
  const dlg = await screen.findByRole("dialog", { name: "Copy or move team-db" });
  await userEvent.click(within(dlg).getByRole("radio", { name: "Personal › jump" }));
  await userEvent.click(within(dlg).getByRole("button", { name: "Copy…" }));
  await screen.findByRole("dialog", { name: "Copy 1 host to Personal › jump?" });
  expect(commands.copyToVault).toHaveBeenCalledWith(
    { from: "t1", hosts: ["h2"], folders: [], also_copy: [], to: "p", target: ["jump"], readers_digest: null },
    "preview_copy",
  );
  // Into Personal: no one else to name, nothing waits.
  expect(screen.queryByText(/Encrypted for/)).toBeNull();
  expect(screen.queryByText(/Sync center/)).toBeNull();
});

it("a destination in the source vault itself moves there as a Cut and Paste would, with no copy between vaults", async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "Personal › jump" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("p", ["ARIA"], ["jump"]));
  expect(commands.copyToVault).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("from a team vault, its own folders are not destinations (nothing moves inside a team vault)", async () => {
  await ready();
  act(() => showVault("t1"));
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^team-db\b/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  const prod = await screen.findByRole("radio", { name: "ARIA Team Vault › prod" });
  expect(prod).toBeDisabled();
  expect(prod).toHaveAccessibleDescription("Same vault");
  expect(screen.getByRole("radio", { name: "Personal › jump" })).toBeEnabled();
});

// Owner R3 review round 1.

const moveAriaToProd = async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "ARIA Team Vault › prod" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  return screen.findByRole("dialog", { name: /^Move 1 host to ARIA Team Vault › prod\?$/ });
};

it("a move into a team vault says the originals stay until sent, and never asks the first-secret question", async () => {
  const confirm = await moveAriaToProd();
  expect(within(confirm).getByText("The originals stay in Personal until the copy has gone out.")).toBeInTheDocument();
  expect(within(confirm).getByText("They wait in the Sync center until you send them.")).toBeInTheDocument();
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  await waitFor(() => expect(modes()).toEqual(["preview_move", "move"]));
  expect(commands.firstSecret).not.toHaveBeenCalled();
});

it("no waiting line when the change won't wait", async () => {
  vi.mocked(commands.copyToVault).mockImplementation(answer({ waits: false }));
  const confirm = await moveAriaToProd();
  expect(within(confirm).queryByText(/Sync center/)).toBeNull();
});

it("a failure at the write keeps the dialog open with core's words and shows no result", async () => {
  vi.mocked(commands.copyToVault).mockImplementation(async (f, m) => {
    if (m === "move")
      throw {
        kind: "Conflict",
        message: "The copy failed (disk full) and 1 of its files could not be removed.",
        details: null,
      };
    return answer()(f, m);
  });
  const confirm = await moveAriaToProd();
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  expect(await within(confirm).findByRole("alert")).toHaveTextContent(
    "The copy failed (disk full) and 1 of its files could not be removed.",
  );
  expect(within(confirm).getByRole("alert")).not.toHaveTextContent("Nothing was");
  expect(screen.getByRole("dialog")).toBe(confirm);
  expect(screen.queryByText(/^Moved /)).toBeNull();
});

it("when who can open them changed since the confirm, it says so and asks again", async () => {
  let seal = "d1";
  vi.mocked(commands.copyToVault).mockImplementation(async (f, m) => {
    if (!m.startsWith("preview") && f.readers_digest !== seal)
      throw { kind: "ReadersChanged", message: "Who can open these changed. Review again.", details: null };
    return answer({ readers_digest: seal })(f, m);
  });
  const confirm = await moveAriaToProd();
  seal = "d2";
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  expect(await within(confirm).findByRole("alert")).toHaveTextContent("Who can open these changed. Review again.");
  // Asked again: the next Move sends the new readers and goes through.
  await waitFor(() => expect(modes()).toEqual(["preview_move", "move", "preview_move"]));
  await waitFor(() => expect(within(confirm).getByRole("button", { name: "Move" })).toBeEnabled());
  await userEvent.click(within(confirm).getByRole("button", { name: "Move" }));
  await waitFor(() => expect(vi.mocked(commands.copyToVault).mock.calls.slice(-1)[0]?.[0].readers_digest).toBe("d2"));
  expect(await screen.findByText(/^Moved 1 host/)).toBeInTheDocument();
});

it("folders read by different people are named per folder, never as unconfirmed", async () => {
  vi.mocked(commands.copyToVault).mockImplementation(
    answer({
      encrypted_for: [
        { folder: ["prod", "ARIA"], names: ["Priya", "Ben"] },
        { folder: ["prod", "ARIA", "gpus"], names: [] },
      ],
    }),
  );
  const confirm = await moveAriaToProd();
  expect(
    within(confirm).getByText("Encrypted per folder. prod/ARIA: Priya, Ben and you; prod/ARIA/gpus: you."),
  ).toBeInTheDocument();
  expect(within(confirm).queryByText(/can't confirm/)).toBeNull();
});

it("a folder without hosts is a destination too (one listing per vault)", async () => {
  await ready();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy to…" }));
  expect(await screen.findByRole("radio", { name: "Personal › empty" })).toBeEnabled();
  expect(
    vi
      .mocked(commands.copyDestinations)
      .mock.calls.map((c) => c[0])
      .sort(),
  ).toEqual(["p", "t1"]);
});

it("moving within Personal from the picker leaves another item's Copy mark alone", async () => {
  await ready();
  const row = await screen.findByRole("row", { name: /^bastion-eu\b/ });
  row.focus();
  await userEvent.keyboard("{Control>}c{/Control}");
  expect(screen.getByText("1 host copied")).toBeInTheDocument();
  fireEvent.contextMenu(await screen.findByRole("treeitem", { name: /^ARIA/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  await userEvent.click(await screen.findByRole("radio", { name: "Personal › jump" }));
  await userEvent.click(screen.getByRole("button", { name: "Move…" }));
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("p", ["ARIA"], ["jump"]));
  expect(screen.getByText("1 host copied")).toBeInTheDocument();
});

it("an unfinished move shows in the footer with Finish and Keep both", async () => {
  const stuck: PendingMoveDto = {
    id: "m1",
    from: "p",
    from_name: "Personal",
    to: "t1",
    to_name: "ARIA Team Vault",
    hosts: [],
    folders: [["ARIA"]],
    moved: 1,
    change: "c".repeat(40),
    stuck: "The originals are still in Personal: Personal wouldn't let you remove host gpu-1",
    source_at: "a".repeat(40),
    copied: [{ original: "h1", copy: "n1" }],
  };
  const waiting: PendingMoveDto = { ...stuck, id: "m2", stuck: null };
  let left = [stuck, waiting];
  vi.mocked(commands.pendingMoves).mockImplementation(async (clear) => {
    left = left.filter((m) => m.id !== clear);
    return left;
  });
  vi.mocked(commands.finishMove).mockImplementation(async (id) => {
    left = left.filter((m) => m.id !== id);
    return null;
  });
  await ready();
  // Only the one the person must settle: a copy that just waits to be sent is the Sync center's.
  expect(await screen.findByText("A move to ARIA Team Vault didn't finish")).toBeInTheDocument();
  expect(screen.getAllByText(/didn't finish/)).toHaveLength(1);
  expect(screen.getByText(/wouldn't let you remove host gpu-1/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Finish the move to ARIA Team Vault" }));
  expect(commands.finishMove).toHaveBeenCalledWith("m1");
  await waitFor(() => expect(screen.queryByText(/didn't finish/)).toBeNull());

  // One the app stopped before checking: no Finish, Keep both forgets it.
  left = [{ ...stuck, id: "m3", change: null, stuck: null }];
  act(() => useHosts.setState({ vaults: [...useHosts.getState().vaults] }));
  expect(
    await screen.findByText("Hopkeel stopped before it could check the copy in ARIA Team Vault."),
  ).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Finish/ })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: /^Keep both/ }));
  expect(commands.pendingMoves).toHaveBeenCalledWith("m3");
  await waitFor(() => expect(screen.queryByText(/didn't finish/)).toBeNull());
});

// Owner R3 review round 2.

const waiting = (over: Partial<PendingMoveDto> = {}): PendingMoveDto => ({
  id: "w1",
  from: "p",
  from_name: "Personal",
  to: "t1",
  to_name: "ARIA Team Vault",
  hosts: [],
  folders: [["ARIA"]],
  moved: 1,
  change: "c".repeat(40),
  stuck: null,
  source_at: "a".repeat(40),
  copied: [{ original: "h1", copy: "n1" }],
  ...over,
});

it("the originals of a waiting move say where they are going, and moving them again says so first", async () => {
  vi.mocked(commands.pendingMoves).mockImplementation(async () => [waiting()]);
  const confirm = await moveAriaToProd();
  expect(within(confirm).getByText(/^Already moving to ARIA Team Vault: gpu-1\./)).toBeInTheDocument();
  await userEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
  // The list shows it (the ARIA folder is open from the move's menu, or All hosts lists it).
  fireEvent.click(screen.getByRole("treeitem", { name: /^All hosts/ }));
  expect(await screen.findByRole("row", { name: /^gpu-1\b.*moving to ARIA Team Vault/ })).toBeInTheDocument();
  expect(screen.getByText("Moving to ARIA Team Vault")).toBeInTheDocument();
  // Not stuck, target open: nothing in the footer (the Sync center has it).
  expect(screen.queryByText(/didn't finish/)).toBeNull();
});

it("only the hosts the move copied read as moving, not one added to the folder since (review R2-4)", () => {
  expect(movesHost(waiting(), { id: "h1" }, "p")).toBe(true);
  expect(movesHost(waiting(), { id: "h9" }, "p")).toBe(false);
  expect(movesHost(waiting(), { id: "h1" }, "t1")).toBe(false);
});

it("a move record that can't be read shows in the footer with Keep both", async () => {
  vi.mocked(commands.pendingMoves).mockImplementation(async () => [
    waiting({
      id: "unreadable:p",
      to: "",
      to_name: "",
      change: null,
      copied: [],
      stuck: "A move record can't be read. Keep both: the copies and the originals stay where they are.",
    }),
  ]);
  await ready();
  expect(await screen.findByText("A move record in Personal can't be read")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Finish/ })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: /^Keep both/ }));
  expect(commands.pendingMoves).toHaveBeenCalledWith("unreadable:p");
});

it("a move whose target vault isn't open shows in the footer with Keep both only", async () => {
  vi.mocked(commands.pendingMoves).mockImplementation(async () => [waiting({ to: "gone", to_name: "Old Team" })]);
  await ready();
  expect(await screen.findByText("A move to Old Team didn't finish")).toBeInTheDocument();
  expect(screen.getByText("Old Team isn't open here. The originals are still in Personal.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Finish/ })).toBeNull();
  expect(screen.getByRole("button", { name: /^Keep both/ })).toBeInTheDocument();
});

it("Finish says what stayed because it changed since the move", async () => {
  let left = [waiting({ stuck: "Host gpu-3 changed in Personal since the move, so nothing was removed." })];
  vi.mocked(commands.pendingMoves).mockImplementation(async () => left);
  vi.mocked(commands.finishMove).mockImplementation(async () => {
    left = [];
    return "Kept in Personal: host gpu-3 (changed since the move).";
  });
  await ready();
  expect(await screen.findByText(/gpu-3 changed in Personal since the move/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Finish the move to ARIA Team Vault" }));
  expect(await screen.findByText("Kept in Personal: host gpu-3 (changed since the move).")).toBeInTheDocument();
});
