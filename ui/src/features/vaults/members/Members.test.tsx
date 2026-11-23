import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type * as Common from "../../hosts/common";
import type { MembersDto, MemberRowDto, VaultSummaryDto } from "../../../bindings";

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
    editAccess: vi.fn(async () => ({ secrets: 12 })),
    addPerson: vi.fn(async () => ({ secrets: 3 })),
    removePerson: vi.fn(async () => ({ secrets: 31, rotate: [] })),
    previewAccess: vi.fn(async () => ({ secrets: 12 })),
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
import { EditAccess } from "./EditAccess";
import { Invite } from "./Invite";
import { Members } from "./Members";
import { onReencrypt } from "./reencrypt";
import { ReplaceDevices } from "./ReplaceDevices";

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
  admin_only_secrets: false,
  helper_sign_in: false,
  secret_folders: [],
  admin_only_outdated: false,
};
const row = (over: Partial<MemberRowDto>): MemberRowDto => ({
  id: "p",
  name: "Priya",
  role: "admin",
  you: false,
  devices: 2,
  fingerprint: "SHA256:4dQk 9Fz2 mT7e Lw0a",
  rules: [],
  ...over,
});
const MARCO = row({
  id: "m",
  name: "Marco",
  role: "member",
  devices: 1,
  fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r",
  rules: [
    { area: "prod/", level: "viewer" },
    { area: "staging/", level: "editor" },
  ],
});
const members = (can_edit: boolean): MembersDto => ({
  members: [row({}), row({ id: "y", name: "You", you: true }), MARCO],
  can_edit,
  access_toml: '[[grant]]\nperson = "m"\narea = "prod/"\nlevel = "viewer"\n',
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
  // Role is a word, never colour alone (A-07); folders in plain words.
  expect(rows[2]).toHaveTextContent("Member");
  expect(rows[2]).toHaveTextContent("prod/ viewer · staging/ editor");
  expect(rows[0]).toHaveTextContent("Everything");
  expect(rows[2]).toHaveTextContent("SHA256:Pq6s Jd0w 3nLx Bv7r");
  expect(screen.getByRole("button", { name: "Invite…" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Add person/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "More actions for Marco" })).toBeInTheDocument();
  unmount();

  // A member: the same list, every action hidden (not greyed).
  vi.mocked(commands.listMembers).mockResolvedValue(members(false));
  render(<Members vault={{ ...vault, role: "member" }} />);
  await screen.findByRole("table", { name: "Members" });
  expect(screen.queryByRole("button", { name: "Invite…" })).toBeNull();
  expect(screen.queryByRole("button", { name: /Add person/ })).toBeNull();
  expect(screen.queryByRole("button", { name: /More actions/ })).toBeNull();
  expect(screen.getByText(/Only an admin can change members and access/)).toBeInTheDocument();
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
  await user.click(within(d).getByRole("button", { name: "Remove Marco" }));
  expect(commands.removePerson).toHaveBeenCalledWith("t1", "m");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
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

it("edit_access_refuses_a_bad_folder_up_front_and_previews_the_reencryption", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.previewAccess).mockImplementation(async (_v, _p, _r, rules) => {
    if (rules.some((r) => !/^[\x20-\x7e]*$/.test(r.area)))
      return Promise.reject({
        kind: "InvalidInput",
        message: "an access rule takes a folder name in plain ASCII letters",
        details: null,
      });
    return {
      secrets: 12,
      access_toml: rules.map((r) => `[[grant]]\narea = "${r.area}"\nlevel = "${r.level}"\n`).join(""),
    };
  });
  const onClose = vi.fn();
  render(<EditAccess vaultId="t1" person="m" onClose={onClose} />);
  const fly = await screen.findByRole("dialog", { name: "Marco" });
  const member = within(fly).getByRole("radio", { name: "Member" });
  expect(member).toHaveAttribute("aria-checked", "true");
  // Nothing saves before core has checked the rules.
  expect(within(fly).getByRole("button", { name: "Save" })).toBeDisabled();
  // The role group is one Tab stop; arrow keys move and choose.
  expect(member).toHaveAttribute("tabindex", "0");
  expect(within(fly).getByRole("radio", { name: "Admin" })).toHaveAttribute("tabindex", "-1");
  member.focus();
  await user.keyboard("{ArrowRight}");
  expect(within(fly).getByRole("radio", { name: "Admin" })).toHaveAttribute("aria-checked", "true");
  expect(within(fly).getByRole("radio", { name: "Admin" })).toHaveFocus();
  await user.keyboard("{ArrowLeft}");
  expect(member).toHaveAttribute("aria-checked", "true");
  expect(within(fly).getByRole("combobox", { name: "Access to prod/" })).toHaveValue("viewer");
  // Neutral: an edit can take access away, so never "so Marco can read them".
  await within(fly).findByText(/Saving changes who can read 12 secrets; they are re-encrypted in the same change/);
  expect(fly).not.toHaveTextContent("can read them");
  // A non-ASCII folder: the reason shows, Save is off, and nothing is changed.
  await user.type(within(fly).getByRole("textbox", { name: "Add a folder" }), "café{Enter}");
  expect(await within(fly).findByRole("alert")).toHaveTextContent("plain ASCII letters");
  expect(within(fly).getByRole("button", { name: "Save" })).toBeDisabled();
  await user.click(within(fly).getByRole("button", { name: "Remove café/" }));
  await waitFor(() => expect(within(fly).getByRole("button", { name: "Save" })).toBeEnabled());
  // Show as access.toml: the file as Save would leave it.
  await user.selectOptions(within(fly).getByRole("combobox", { name: "Access to prod/" }), "editor");
  await user.click(within(fly).getByRole("button", { name: "Show as access.toml" }));
  await waitFor(() =>
    expect(within(fly).getByLabelText(/access.toml/)).toHaveTextContent('area = "prod/" level = "editor"'),
  );
  await user.selectOptions(within(fly).getByRole("combobox", { name: "Access to prod/" }), "viewer");
  await user.selectOptions(within(fly).getByRole("combobox", { name: "Access to staging/" }), "none");
  await waitFor(() => expect(within(fly).getByRole("button", { name: "Save" })).toBeEnabled());
  await user.click(within(fly).getByRole("button", { name: "Save" }));
  expect(commands.editAccess).toHaveBeenCalledWith("t1", "m", "member", [{ area: "prod/", level: "viewer" }]);
  expect(onClose).toHaveBeenCalled();
});

it("add_person_reads_the_key_file_and_adds_with_rules", async () => {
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
  await user.type(within(fly).getByRole("textbox", { name: "Add a folder" }), "prod{Enter}");
  // Waits for core's check of the new rule.
  expect(within(fly).getByRole("button", { name: "Add Marco" })).toBeDisabled();
  await waitFor(() => expect(within(fly).getByRole("button", { name: "Add Marco" })).toBeEnabled());
  await user.click(within(fly).getByRole("button", { name: "Add Marco" }));
  expect(commands.addPerson).toHaveBeenCalledWith("t1", "/tmp/marco.hopkeel-keys", "member", [
    { area: "prod/", level: "viewer" },
  ]);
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
  let fly = screen.getByRole("dialog", { name: "Invite someone" });
  expect(fly).toHaveTextContent("First give them access to the vault on your sync server.");
  await user.type(within(fly).getByRole("textbox", { name: "Name" }), "Marco");
  await user.type(within(fly).getByRole("textbox", { name: "Add a folder" }), "prod{Enter}");
  await waitFor(() => expect(within(fly).getByRole("button", { name: "Create invite" })).toBeEnabled());
  await user.click(within(fly).getByRole("button", { name: "Create invite" }));
  expect(commands.createInvite).toHaveBeenCalledWith("t1", [{ area: "prod/", level: "viewer" }]);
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
      rules: [{ area: "prod/", level: "viewer" }],
      created: 1_700_000_000,
      expires: 1_700_600_000,
      state: "pending",
      requests: [],
    },
  ]);
  render(<Members vault={vault} />);
  const list = await screen.findByRole("region", { name: "Pending invites" });
  expect(list).toHaveTextContent("prod/ viewer");
  await user.click(within(list).getByRole("button", { name: /^Revoke/ }));
  const d = await screen.findByRole("dialog", { name: "Revoke this invite?" });
  expect(commands.revokeInvite).not.toHaveBeenCalled();
  await user.click(within(d).getByRole("button", { name: "Revoke invite" }));
  expect(commands.revokeInvite).toHaveBeenCalledWith("i1");
});

it("a_used_invite_offers_no_revoke", async () => {
  vi.mocked(commands.listMembers).mockResolvedValue(members(true));
  vi.mocked(commands.listInvites).mockResolvedValue([
    { id: "i2", vault_id: "t1", rules: [], created: 0, expires: 0, state: "used", requests: [] },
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

it("only_one_admin_warns_and_make_someone_admin_opens_edit_access", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listMembers).mockResolvedValue({
    ...members(true),
    members: [row({ id: "y", name: "You", you: true }), MARCO],
  });
  const { unmount } = render(<Members vault={vault} />);
  const warn = await screen.findByText("Only one admin — add a second so the vault survives a lost device.");
  expect(warn.closest("[role=status]")).not.toBeNull();
  await user.click(screen.getByRole("button", { name: "Make someone admin…" }));
  expect(useUi.getState().editor).toEqual({ kind: "access", vaultId: "t1", person: "m" });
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
  const form = screen.getByRole("dialog", { name: "Invite someone" });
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
    "Anyone with access to this sync address can see host names, addresses, usernames and who is on the team. Passwords, keys and one-time code secrets are encrypted, and only the people you give access can open them.",
  );
  expect(who).toHaveTextContent(
    "If someone leaves, they keep what they could read until then, so Hopkeel lists those credentials to change.",
  );
});
