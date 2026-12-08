import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

import type * as Common from "../../hosts/common";
import type { EditBlock, MembersDto, MemberRowDto } from "../../../bindings";

const clip = vi.hoisted(() => ({ copyText: vi.fn(async () => {}) }));
vi.mock("../../../app/clipboard", () => ({ copyText: clip.copyText }));
const dlg = vi.hoisted(() => ({ pickFile: vi.fn(async (): Promise<string | null> => "/tmp/marco.hopkeel-keys") }));
vi.mock("../../hosts/common", async (orig) => ({
  ...(await orig<typeof Common>()),
  pickFile: dlg.pickFile,
}));
// No webview in jsdom: drops come from Choose file… here.
vi.mock("../../files/useOsDrop", () => ({ useOsDrop: () => {} }));
vi.mock("../../../bindings", () => ({
  commands: {
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    startNearby: vi.fn(async () => null),
    stopNearby: vi.fn(async () => null),
    listMembers: vi.fn(),
    rotationLists: vi.fn(async () => []),
    setMemberRole: vi.fn(async () => null),
    renameMember: vi.fn(async () => null),
    addPerson: vi.fn(async () => ({ secrets: 3 })),
    removePerson: vi.fn(async () => ({ secrets: 31, rotate: [] })),
    previewRemove: vi.fn(),
    previewReplaceDevices: vi.fn(),
    replaceDevices: vi.fn(),
    readKeyBundle: vi.fn(),
    createInvite: vi.fn(),
    listInvites: vi.fn(async () => []),
    revokeInvite: vi.fn(async () => null),
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
  REENCRYPT_EVENT: "reencrypt",
  SYNC_EVENT: "sync-round",
  NEARBY_EVENT: "nearby",
}));
import { commands } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { AddPerson } from "./AddPerson";
import { Invite } from "./Invite";
import { RenameMember } from "./RenameMember";
import { blockText } from "./editBlock";
import { Members } from "./Members";
import { onReencrypt } from "./reencrypt";
import { ReplaceDevices } from "./ReplaceDevices";
import { vaultSummary } from "../../../test/fixtures";

const vault = vaultSummary();
const row = (over: Partial<MemberRowDto>): MemberRowDto => ({
  id: "p",
  name: "Priya",
  role: "admin",
  you: false,
  devices: 2,
  fingerprint: "SHA256:4dQk 9Fz2 mT7e Lw0a",
  fingerprints: ["SHA256:4dQk 9Fz2 mT7e Lw0a", "SHA256:Zz9 Yy8"],
  ...over,
});
const MARCO = row({
  id: "m",
  name: "Marco",
  role: "member",
  devices: 1,
  fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r",
  fingerprints: ["SHA256:Pq6s Jd0w 3nLx Bv7r"],
});
const members = (can_edit: boolean, blocked: EditBlock | null = null): MembersDto => ({
  members: [row({}), row({ id: "y", name: "You", you: true }), MARCO],
  can_edit,
  blocked: can_edit ? null : (blocked ?? { type: "NotAdmin", admins: ["Priya"] }),
});

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({ vaults: [vault] });
  useUi.setState({ editor: null });
});

it("members_page_admin_sees_actions_member_sees_a_read_only_list", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  const { unmount } = render(<Members vault={vault} />);
  const table = await screen.findByRole("table", { name: "Members" });
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map((r) => within(r).getAllByRole("cell")[0]?.textContent)).toEqual(["Priya", "You", "Marco"]);
  // Board M3SimpleTeam 1: name, devices, and the role as a word (A-07); no folders, no fingerprints.
  expect(rows[2]).toHaveTextContent("Member");
  expect(rows[2]).toHaveTextContent("1 device");
  expect(rows[0]).toHaveTextContent("2 devices");
  expect(rows[0]).toHaveTextContent("Admin");
  expect(rows[2]).not.toHaveTextContent("SHA256");
  expect(
    screen.getByText(
      "Everyone in this vault can see and change every host, key and password. Admins also add and remove people.",
    ),
  ).toBeInTheDocument();
  // No line advertising a service that doesn't exist yet.
  expect(screen.queryByText(/Hopkeel service/)).toBeNull();
  expect(screen.getByRole("button", { name: "Invite person" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Add from key file…" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "More actions for Marco" })).toBeInTheDocument();
  unmount();

  // A member: the same list and actions, greyed, with why beside them (F3: never just gone).
  vi.mocked(commands.listMembers).mockResolvedValue(members(false));
  render(<Members vault={{ ...vault, role: "member" }} />);
  await screen.findByRole("table", { name: "Members" });
  const invite = screen.getByRole("button", { name: "Invite person" });
  expect(invite).toBeDisabled();
  expect(invite).toHaveAccessibleDescription("Only admins invite and change members. Admins here: Priya.");
  expect(screen.getByRole("button", { name: "Add from key file…" })).toBeDisabled();
  await userEvent.setup().click(screen.getByRole("button", { name: "More actions for Marco" }));
  expect(await screen.findByRole("menuitem", { name: "Make admin" })).toHaveAttribute("aria-disabled", "true");
  expect(screen.getByRole("menuitem", { name: "Rename…" })).toHaveAttribute("aria-disabled", "true");
  expect(screen.getByRole("menuitem", { name: "Remove from vault…" })).toHaveAttribute("aria-disabled", "true");
  expect(screen.getByRole("menuitem", { name: "Copy device fingerprints" })).not.toHaveAttribute(
    "aria-disabled",
    "true",
  );
});

it("each_reason_members_cant_be_changed_is_said_plainly", () => {
  const cases: [EditBlock, string][] = [
    [
      { type: "NotAdmin", admins: ["Priya", "Marco", "Ana"] },
      "Only admins invite and change members. Admins here: Priya, Marco and Ana.",
    ],
    [
      { type: "DeviceNotAdded", admin: true, devices: ["work-laptop"] },
      "This computer isn't an admin device yet. Add it from Settings › Devices on work-laptop.",
    ],
    [
      { type: "DeviceNotAdded", admin: false, devices: [] },
      "This computer isn't added to this vault yet. Add it from Settings › Devices on your other device.",
    ],
    [
      { type: "ReadOnly", reason: { type: "Recovered", message: "This device was recovered." } },
      "Read-only: This device was recovered.",
    ],
    [{ type: "ReadOnly", reason: { type: "NotAMember" } }, "Read-only: this computer isn't a member of this vault."],
  ];
  for (const [b, text] of cases) expect(blockText(b)).toBe(text);
});

/** Board M3SimpleTeam 2: a person's menu has only what a minimal vault needs. */
it("a_persons_menu_makes_admin_copies_fingerprints_and_removes", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  const items = (await screen.findAllByRole("menuitem")).map((m) => m.textContent);
  expect(items).toEqual([
    "Rename…",
    "Make admin",
    "Replace devices from key file…",
    "Copy device fingerprints",
    "Remove from vault…",
  ]);
  await user.click(screen.getByRole("menuitem", { name: "Make admin" }));
  expect(commands.setMemberRole).toHaveBeenCalledWith("t1", "m", "admin");
  await user.click(screen.getByRole("button", { name: "More actions for Priya" }));
  expect(await screen.findByRole("menuitem", { name: "Make member" })).toBeInTheDocument();
  await user.click(screen.getByRole("menuitem", { name: "Copy device fingerprints" }));
  expect(clip.copyText).toHaveBeenCalledWith("SHA256:4dQk 9Fz2 mT7e Lw0a\nSHA256:Zz9 Yy8");
  // The last admin can't step down: core's words are shown.
  vi.mocked(commands.setMemberRole).mockRejectedValueOnce({
    kind: "Conflict",
    message: "the last admin can't be made a member: make someone else an admin first",
    details: null,
  });
  await user.click(screen.getByRole("button", { name: "More actions for Priya" }));
  await user.click(await screen.findByRole("menuitem", { name: "Make member" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("the last admin can't be made a member");
});

it("remove_confirm_lists_what_to_rotate_and_names_the_person", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.previewRemove).mockResolvedValue({
    secrets: 31,
    rotate: [
      { secret: "a", label: "prod-ro", kind: "password" },
      { secret: "b", label: "staging-deploy", kind: "SSH key" },
      { secret: "c", label: "stg-db", kind: "password" },
      { secret: "d", label: "x", kind: "password" },
    ],
  });
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from vault…" }));
  const d = await screen.findByRole("dialog", { name: "Remove Marco from Platform team?" });
  await within(d).findByText(/the 31 secrets Marco could read are re-encrypted/);
  expect(commands.previewRemove).toHaveBeenCalledWith("t1", "m");
  // Plain words: removal doesn't take back what they already saw; label and kind only.
  expect(d).toHaveTextContent("Marco keeps every secret they could read until now");
  expect(d).toHaveTextContent("Rotate these 4 credentials after removing Marco:");
  expect(
    within(d)
      .getAllByRole("listitem")
      .map((l) => l.textContent),
  ).toEqual(["prod-ro · password", "staging-deploy · SSH key", "stg-db · password"]);
  expect(d).toHaveTextContent("and 1 more.");
  expect(commands.removePerson).not.toHaveBeenCalled();
  await user.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "Marco");
  await user.click(within(d).getByRole("button", { name: "Remove Marco" }));
  expect(commands.removePerson).toHaveBeenCalledWith("t1", "m");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(toastTexts()).toContain("Removed Marco");
});

it("remove_confirm_escape_cancels_and_nothing_is_removed", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.previewRemove).mockResolvedValue({ secrets: 0, rotate: [] });
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from vault…" }));
  const d = await screen.findByRole("dialog", { name: "Remove Marco from Platform team?" });
  await waitFor(() => expect(d.contains(document.activeElement)).toBe(true));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.removePerson).not.toHaveBeenCalled();
});

it("reencrypt_card_sits_on_members_and_access", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await screen.findByRole("table", { name: "Members" });
  act(() =>
    onReencrypt({
      vault_id: "t1",
      subject: "Marco",
      secrets: 31,
      people: 2,
      rotate: [],
      queued: false,
      recovered: false,
      kept_aside: false,
      phase: { phase: "running", done: 3, total: 31 },
    }),
  );
  expect(screen.getByRole("region", { name: "Re-encryption" })).toHaveTextContent("Re-encrypting 31 secrets");
});

it("add_person_reads_the_key_file_and_adds_a_member", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.readKeyBundle).mockResolvedValue({
    name: "Marco",
    devices: [{ name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r" }],
    fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r",
    recovery: "SHA256:Rr1 Rr2",
  });
  const onClose = vi.fn();
  render(<AddPerson vaultId="t1" onClose={onClose} />);
  const fly = screen.getByRole("dialog", { name: "Add person" });
  expect(within(fly).getByRole("button", { name: "Add" })).toBeDisabled();
  await user.click(within(fly).getByRole("button", { name: "Choose file…" }));
  await within(fly).findByText("marco-laptop");
  expect(fly).toHaveTextContent("SHA256:Pq6s Jd0w 3nLx Bv7r");
  expect(fly).toHaveTextContent("Compare the fingerprint with Marco before you add them.");
  await user.click(within(fly).getByRole("button", { name: "Add Marco" }));
  expect(commands.addPerson).toHaveBeenCalledWith("t1", "/tmp/marco.hopkeel-keys", "member");
});

it("invite_shows_the_code_and_text_once_and_copies_the_text", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.createInvite).mockResolvedValue({
    id: "i1",
    code: "K7F4Q-X92MT",
    text: "hopkeel://join?v=1&url=git%40git.example.com&admin=SHA256%3Aabc&code=K7F4QX92MT",
    expires: 1_800_000_000,
  });
  const onClose = vi.fn();
  const { unmount } = render(<Invite vaultId="t1" onClose={onClose} />);
  let fly = screen.getByRole("dialog", { name: "Invite person" });
  expect(fly).toHaveTextContent("First give them access to the vault's repository.");
  await user.type(within(fly).getByRole("textbox", { name: "Name" }), "Marco");
  expect(fly).toHaveTextContent("They join as a member: they can see and change every host, key and password");
  await user.click(within(fly).getByRole("button", { name: "Create invite" }));
  expect(commands.createInvite).toHaveBeenCalledWith("t1");
  fly = await screen.findByRole("dialog", { name: "Invite for Marco" });
  expect(fly).toHaveTextContent("K7F4Q-X92MT");
  expect(fly).toHaveTextContent("Valid for 7 days · single use");
  expect(fly).toHaveTextContent("Anyone with this invite can join as this person until you approve them.");
  await user.click(within(fly).getByRole("button", { name: "Copy invite" }));
  // Cleared from the clipboard after a minute, as the two-step setup key.
  expect(clip.copyText).toHaveBeenCalledWith(expect.stringContaining("hopkeel://join?v=1"), 60_000);
  await user.click(within(fly).getByRole("button", { name: "Done" }));
  expect(onClose).toHaveBeenCalled();
  unmount();
  // Opened again: the form, never the code.
  render(<Invite vaultId="t1" onClose={onClose} />);
  expect(screen.queryByText("K7F4Q-X92MT")).toBeNull();
});

it("pending_invites_revoke_is_confirmed", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.listInvites).mockResolvedValue([
    {
      id: "i1",
      vault_id: "t1",
      created: 1_700_000_000,
      expires: 1_700_600_000,
      state: "pending",
      requests: [],
    },
  ]);
  render(<Members vault={vault} />);
  const list = await screen.findByRole("region", { name: "Pending invites" });
  expect(list).toHaveTextContent("Invite from");
  await user.click(within(list).getByRole("button", { name: /^Revoke/ }));
  const d = await screen.findByRole("dialog", { name: "Revoke this invite?" });
  expect(commands.revokeInvite).not.toHaveBeenCalled();
  await user.click(within(d).getByRole("button", { name: "Revoke invite" }));
  expect(commands.revokeInvite).toHaveBeenCalledWith("i1");
});

it("a_used_invite_offers_no_revoke", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.listInvites).mockResolvedValue([
    { id: "i2", vault_id: "t1", created: 0, expires: 0, state: "used", requests: [] },
  ]);
  render(<Members vault={vault} />);
  const list = await screen.findByRole("region", { name: "Pending invites" });
  expect(list).toHaveTextContent("Used · approved, waiting to sync");
  expect(list).toHaveTextContent("Remove from vault");
  expect(within(list).queryByRole("button", { name: /Revoke/ })).toBeNull();
});

const PREVIEW = {
  digest: "dg1",
  person: "m",
  name: "Marco",
  added: [{ name: "marco-laptop2", fingerprint: "SHA256:Hn3v Ct8y 2eRq Ud5m" }],
  removed: [
    { name: "marco-desktop", fingerprint: "SHA256:Lk2P 0vNa 8sGe qW5c" },
    { name: "marco-phone", fingerprint: "SHA256:Bw9x 4mQe 1aTj Yz6k" },
  ],
  recovery_changed: false,
  recovery: "SHA256:Rc",
  rotate: [{ secret: "a", label: "prod-ro", kind: "password" }],
};

it("replace_devices_is_on_a_persons_menu_and_previews_before_replacing", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Replace devices from key file…" }));
  expect(useUi.getState().editor).toEqual({ kind: "replace", vaultId: "t1", person: "m", name: "Marco" });
});

it("replace_devices_flyover_shows_new_and_removed_devices_and_re_previews_on_conflict", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  vi.mocked(commands.previewReplaceDevices)
    .mockResolvedValueOnce(PREVIEW)
    .mockResolvedValueOnce({ ...PREVIEW, digest: "dg2" });
  vi.mocked(commands.replaceDevices)
    .mockRejectedValueOnce({
      kind: "Conflict",
      message: "the key file or the vault changed since it was shown: open it again",
      details: null,
    })
    .mockResolvedValueOnce({ secrets: 12, rotate: [] });
  render(<ReplaceDevices vaultId="t1" person="m" name="Marco" onClose={onClose} />);
  const fly = screen.getByRole("dialog", { name: "Replace devices" });
  const go = within(fly).getByRole("button", { name: "Replace Marco's devices" });
  expect(go).toBeDisabled();
  await user.click(within(fly).getByRole("button", { name: "Choose file…" }));
  expect(commands.previewReplaceDevices).toHaveBeenCalledWith("t1", "/tmp/marco.hopkeel-keys");
  expect(await within(fly).findByText("Person matches")).toBeInTheDocument();
  expect(fly).toHaveTextContent("marco-laptop2 · new");
  const removed = within(fly).getByRole("region", { name: "Removed" });
  expect(removed).toHaveTextContent("marco-desktopSHA256:Lk2P 0vNa 8sGe qW5cremoved");
  expect(removed.querySelector("s")).not.toBeNull();
  expect(fly).toHaveTextContent("Compare these fingerprints with Marco before you save.");
  // The vault changed since the preview: a fresh one, and the admin presses again (never a dead end).
  await user.click(go);
  expect(commands.replaceDevices).toHaveBeenLastCalledWith("t1", "/tmp/marco.hopkeel-keys", "dg1");
  expect(await within(fly).findByRole("alert")).toHaveTextContent("This is the new preview");
  expect(onClose).not.toHaveBeenCalled();
  await user.click(within(fly).getByRole("button", { name: "Replace Marco's devices" }));
  expect(commands.replaceDevices).toHaveBeenLastCalledWith("t1", "/tmp/marco.hopkeel-keys", "dg2");
  expect(onClose).toHaveBeenCalled();
});

it("replace_devices_refuses_another_persons_key_file", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.previewReplaceDevices).mockResolvedValueOnce({ ...PREVIEW, person: "b", name: "Ben" });
  render(<ReplaceDevices vaultId="t1" person="m" name="Marco" onClose={() => {}} />);
  await user.click(screen.getByRole("button", { name: "Choose file…" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("This key file is Ben's, not Marco's.");
  expect(screen.getByRole("button", { name: "Replace Marco's devices" })).toBeDisabled();
});

it("only_one_admin_warns", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue({
    ...members(true),
    members: [row({ id: "y", name: "You", you: true }), MARCO],
  });
  const { unmount } = render(<Members vault={vault} />);
  const warn = await screen.findByText(/^Only one admin — make a second one/);
  expect(warn.closest("[role=status]")).not.toBeNull();
  unmount();
  // Two admins: no warning.
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await screen.findByRole("table", { name: "Members" });
  expect(screen.queryByText(/Only one admin/)).toBeNull();
});

it("replace_devices_shows_other_errors_as_they_are", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.previewReplaceDevices).mockResolvedValueOnce(PREVIEW);
  vi.mocked(commands.replaceDevices).mockRejectedValueOnce({
    kind: "Conflict",
    message: "a device in the file belongs to another member",
    details: null,
  });
  render(<ReplaceDevices vaultId="t1" person="m" name="Marco" onClose={() => {}} />);
  await user.click(screen.getByRole("button", { name: "Choose file…" }));
  await user.click(await screen.findByRole("button", { name: "Replace Marco's devices" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("a device in the file belongs to another member");
  expect(screen.queryByText(/This is the new preview/)).toBeNull();
  expect(commands.previewReplaceDevices).toHaveBeenCalledTimes(1);
});

it("invite_waits_nearby_while_open_when_the_setting_is_on", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getNearbySetting).mockResolvedValueOnce(true);
  vi.mocked(commands.createInvite).mockResolvedValue({
    id: "i1",
    code: "K7F4Q-X92MT",
    text: "hopkeel://join?v=1&url=git%40git.example.com&admin=SHA256%3Aabc&code=K7F4QX92MT",
    expires: 1_800_000_000,
  });
  const { unmount } = render(<Invite vaultId="t1" onClose={vi.fn()} />);
  const form = screen.getByRole("dialog", { name: "Invite person" });
  await user.type(within(form).getByRole("textbox", { name: "Name" }), "Marco");
  await waitFor(() => expect(within(form).getByRole("button", { name: "Create invite" })).toBeEnabled());
  // Nothing nearby before the invite exists.
  expect(commands.startNearby).not.toHaveBeenCalled();
  await user.click(within(form).getByRole("button", { name: "Create invite" }));
  const fly = await screen.findByRole("dialog", { name: "Invite for Marco" });
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  const [scr, session] = vi.mocked(commands.startNearby).mock.calls[0] ?? [];
  expect(scr).toEqual({ screen: "Invite", vault_id: "t1", invite_id: "i1" });
  const sec = await within(fly).findByRole("region", { name: "Nearby" });
  expect(sec).toHaveTextContent("On this network");
  expect(sec).toHaveTextContent("Nearby: waiting for Marco's computer on this network");
  expect(sec).toHaveTextContent("Stops when you close this panel.");
  unmount();
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
});

it("members_page_says_who_can_see_what", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue(members(false));
  render(<Members vault={vault} />);
  await screen.findByRole("table", { name: "Members" });
  const who = screen.getByRole("region", { name: "Who can see what" });
  expect(who).toHaveTextContent(
    "Every member can see and change everything in this vault. Anyone with access to the repository can see host names, addresses, usernames and who is on the team; passwords, keys and one-time code secrets stay encrypted to members' devices. If someone leaves, they keep what they could read until then, so Hopkeel lists those credentials to change.",
  );
});

/** Owner T9e: an admin renames a member; a name someone else has is refused as you type. */
it("an_admin_renames_a_member_and_a_taken_name_is_refused", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const box = await screen.findByRole("dialog", { name: "Rename Marco" });
  const input = within(box).getByRole("textbox", { name: "Name" });
  await user.clear(input);
  await user.type(input, "priya");
  expect(within(box).getByRole("alert")).toHaveTextContent("Priya is already in Platform team. Pick another name.");
  expect(within(box).getByRole("button", { name: "Rename" })).toBeDisabled();
  await user.clear(input);
  await user.type(input, "  Marco Rossi ");
  await user.click(within(box).getByRole("button", { name: "Rename" }));
  expect(commands.renameMember).toHaveBeenCalledWith("t1", "m", "Marco Rossi");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(toastTexts()).toContain("Renamed Marco to Marco Rossi");
});

it("a name core finds taken (a member who arrived meanwhile) stays inline, with no toast", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.renameMember).mockRejectedValueOnce({
    kind: "NameTaken",
    message: "Marco Rossi is already in this vault: pick another name",
    details: null,
  });
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const box = await screen.findByRole("dialog", { name: "Rename Marco" });
  const input = within(box).getByRole("textbox", { name: "Name" });
  await user.clear(input);
  await user.type(input, "Marco Rossi");
  await user.click(within(box).getByRole("button", { name: "Rename" }));
  expect(await within(box).findByRole("alert")).toHaveTextContent("pick another name");
  expect(toastTexts()).toEqual([]);
});

/** Review 2026-12-07: names are told apart as core tells them: accents in either case, composed or not; and a name
 * past the limit is refused before it is sent. */
it("a_rename_tells_names_apart_as_core_does", async () => {
  const user = userEvent.setup();
  const marco = MARCO;
  const emile = { ...marco, id: "e", name: "\u00c9mile" };
  render(
    <RenameMember
      vaultId="t1"
      vaultName="Platform team"
      person={marco}
      members={[marco, emile]}
      onClose={() => {}}
      onDone={() => {}}
    />,
  );
  const box = await screen.findByRole("dialog", { name: "Rename Marco" });
  const input = within(box).getByRole("textbox", { name: "Name" });
  for (const same of ["\u00e9mile", "E\u0301mile", " e\u0301MILE "]) {
    await user.clear(input);
    await user.type(input, same);
    expect(within(box).getByRole("alert")).toHaveTextContent("\u00c9mile is already in Platform team.");
  }
  await user.clear(input);
  await user.type(input, "x".repeat(65));
  expect(within(box).getByRole("alert")).toHaveTextContent("A name can be at most 64 characters.");
  expect(within(box).getByRole("button", { name: "Rename" })).toBeDisabled();
});

it("a member rename says Saving… (disabled) until it settles", async () => {
  const user = userEvent.setup();
  let done: () => void = () => {};
  vi.mocked(commands.renameMember).mockImplementationOnce(() => new Promise((r) => (done = () => r(null))));
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  render(<Members vault={vault} />);
  await user.click(await screen.findByRole("button", { name: "More actions for Marco" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const box = await screen.findByRole("dialog", { name: "Rename Marco" });
  await user.type(within(box).getByRole("textbox", { name: "Name" }), " R");
  await user.click(within(box).getByRole("button", { name: "Rename" }));
  expect(within(box).getByRole("button", { name: "Saving…" })).toBeDisabled();
  done();
  await waitFor(() => expect(toastTexts()).toEqual(["Renamed Marco to Marco R"]));
});
