import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
import { ToastHost } from "../../app/ToastHost";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

import type { DeviceDto, DeviceVaultDto, RevokedDto } from "../../bindings";

const clip = vi.hoisted(() => ({ copyText: vi.fn(async () => {}) }));
vi.mock("../../app/clipboard", () => ({ copyText: clip.copyText }));
const row = (over: Partial<DeviceVaultDto>): DeviceVaultDto => ({
  vault_id: "v1",
  name: "Personal",
  secrets: 4,
  waiting: 0,
  error: null,
  state: null,
  ...over,
});
const DEVICES: DeviceDto[] = [
  { id: "me", name: "work-laptop", fingerprint: "SHA256:a9Tm", this: true, added: 1_756_900_000, missing: [] },
  { id: "old", name: "old-laptop", fingerprint: "SHA256:Zr7B", this: false, added: 1_740_900_000, missing: [] },
];
const KEY = "AGE-SECRET-KEY-1QQQQRRRRSSSS";
vi.mock("../../bindings", () => ({
  commands: {
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    listDevices: vi.fn(async () => DEVICES),
    myKeys: vi.fn(async () => ({ name: "Marco", devices: [], fingerprint: "", recovery: "SHA256:Rc7v" })),
    pendingRecoveryUpdates: vi.fn(async () => []),
    renameDevice: vi.fn(async () => [row({})]),
    revokeDevice: vi.fn(),
    previewRevokeDevice: vi.fn(async () => ({ vaults: [], rotate: [], tokens: [] })),
    regenerateRecovery: vi.fn(),
    retryRecoveryUpdate: vi.fn(),
    addMyDevice: vi.fn(async () => row({ vault_id: "t1", name: "Platform team" })),
    vaultSettings: vi.fn(async () => ({
      id: "t1",
      name: "Platform team",
      url: "https://git.example.com/platform/vault.git",
      auth: { type: "Token" },
      ca_pem: null,
      paused: false,
      can_rename: true,
      format: "1",
      ask_before_sending: false,
      prefs_error: null,
    })),
    putVaultSettings: vi.fn(async () => null),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { Devices } from "./Devices";
import { RecoverySection } from "./RecoveryKey";

/** The recovery key moved to Security (F13); these tests drive it beside the devices list, as a revoke leads to it. */
const WithRecovery = () => (
  <>
    <Devices />
    <RecoverySection />
  </>
);

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({
    vaults: [
      { id: "v1", name: "Personal" },
      { id: "t1", name: "Platform team" },
    ] as never, // why: the page reads only the vault names
    // A revoke refreshes the vaults (their footer notes); the list here stays as set.
    refresh: vi.fn(async () => {}),
  });
});

const menuOf = async (name: string) => {
  await userEvent.click(await screen.findByRole("button", { name: `More actions for ${name}` }));
  return screen.findByRole("menu");
};

it("devices_list_marks_this_device_and_refuses_revoking_it_with_the_reason", async () => {
  render(<Devices />);
  const t = await screen.findByRole("table", { name: "Devices" });
  expect(t).toHaveTextContent("work-laptopThis device");
  expect(screen.getByText(/joins every vault you belong to: Personal and Platform team/)).toBeInTheDocument();
  const m = await menuOf("work-laptop");
  const revoke = within(m).getByRole("menuitem", { name: /Revoke…/ });
  expect(revoke).toHaveAttribute("aria-disabled", "true");
  expect(m).toHaveTextContent("This is the device you're using. Revoke it from another of your devices.");
});

it("rename_changes_the_label_in_every_vault", async () => {
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Rename…" }));
  const dlg = screen.getByRole("dialog", { name: "Rename old-laptop" });
  const input = within(dlg).getByLabelText("Device name");
  await userEvent.clear(input);
  await userEvent.type(input, "spare-laptop");
  await userEvent.click(within(dlg).getByRole("button", { name: "Rename" }));
  expect(commands.renameDevice).toHaveBeenCalledWith("old", "spare-laptop");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(toastTexts()).toContain("Renamed old-laptop to spare-laptop");
});

it("a refused rename keeps the dialog open with the name typed, inline, and toasts what failed", async () => {
  vi.mocked(commands.renameDevice).mockRejectedValueOnce({ kind: "Io", message: "vault is locked", details: null });
  useToasts.setState({ list: [] });
  render(
    <>
      <Devices />
      <ToastHost />
    </>,
  );
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Rename…" }));
  const dlg = screen.getByRole("dialog", { name: "Rename old-laptop" });
  const input = within(dlg).getByLabelText("Device name");
  await userEvent.clear(input);
  await userEvent.type(input, "spare-laptop");
  await userEvent.click(within(dlg).getByRole("button", { name: "Rename" }));
  expect(await within(dlg).findByRole("alert")).toHaveTextContent("vault is locked");
  expect(input).toHaveValue("spare-laptop");
  expect(toastTexts()).toEqual(["Couldn't rename old-laptop: vault is locked"]);
  // Dismissing the toast is not a press outside the dialog: the dialog and what was typed stay.
  await userEvent.click(screen.getByRole("button", { name: "Dismiss Couldn't rename old-laptop: vault is locked" }));
  expect(toastTexts()).toEqual([]);
  expect(screen.getByRole("dialog", { name: "Rename old-laptop" })).toBeInTheDocument();
  expect(input).toHaveValue("spare-laptop");
});

it("revoke_confirms_then_lists_rows_and_what_to_rotate", async () => {
  vi.mocked(commands.revokeDevice).mockResolvedValueOnce({
    tokens: [],
    vaults: [
      row({ secrets: 46 }),
      row({ vault_id: "t1", name: "Platform team", error: "this vault is still syncing" }),
    ],
    rotate: [
      { secret: "s1", label: "prod-deploy", kind: "SSH key" },
      { secret: "s2", label: "db-admin", kind: "password" },
    ],
  });
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  const dlg = screen.getByRole("dialog", { name: "Revoke old-laptop?" });
  expect(dlg).toHaveTextContent("old-laptop is removed from Personal and Platform team");
  expect(commands.revokeDevice).not.toHaveBeenCalled();
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "old-laptop");
  await userEvent.click(within(dlg).getByRole("button", { name: "Revoke old-laptop" }));
  expect(commands.revokeDevice).toHaveBeenCalledWith("old");
  const done = await screen.findByRole("dialog", { name: "old-laptop revoked" });
  const rows = within(done).getByRole("list", { name: "Vaults" });
  expect(rows).toHaveTextContent("Personal46 secrets re-encrypted");
  expect(rows).toHaveTextContent("Platform teamthis vault is still syncing");
  expect(done).toHaveTextContent("prod-deploy · SSH key");
  expect(done).toHaveTextContent("db-admin · password");
  await userEvent.click(within(done).getByRole("button", { name: "Done" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("revoking a device that could open a team vault's token offers to replace it in Change sign-in", async () => {
  vi.mocked(commands.revokeDevice).mockResolvedValueOnce({
    vaults: [row({})],
    rotate: [{ secret: "s9", label: "Access token for Platform team", kind: "access token" }],
    tokens: [
      { vault_id: "t1", name: "Platform team", url: "https://git.example.com/platform/vault.git", here: true },
      { vault_id: "t2", name: "Data team", url: "https://git.example.com/data/vault.git", here: true },
    ],
  });
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "old-laptop");
  await userEvent.click(screen.getByRole("button", { name: "Revoke old-laptop" }));
  let done = await screen.findByRole("dialog", { name: "old-laptop revoked" });
  expect(done).toHaveTextContent(
    "old-laptop could open Platform team's access token. Replace the token so old-laptop can't use it: make a new token on git.example.com, revoke the old one there, then enter the new one here.",
  );
  expect(done).toHaveTextContent("The old token stays valid on git.example.com until you revoke it there.");
  expect(within(done).getByRole("button", { name: "Later" })).toBeInTheDocument();
  // Cancel comes back to the list, so the other vault's token is still in reach.
  await userEvent.click(within(done).getByRole("button", { name: "Replace Platform team's token…" }));
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Change sign-in" })).getByRole("button", { name: "Cancel" }),
  );
  done = await screen.findByRole("dialog", { name: "old-laptop revoked" });
  await userEvent.click(within(done).getByRole("button", { name: "Replace Platform team's token…" }));
  const sign = await screen.findByRole("dialog", { name: "Change sign-in" });
  expect(commands.vaultSettings).toHaveBeenCalledWith("t1");
  await userEvent.type(within(sign).getByLabelText(/^Access token/, { selector: "input" }), "new-token");
  await userEvent.click(within(sign).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.putVaultSettings).toHaveBeenCalledWith("t1", {
      name: "Platform team",
      auth: { type: "Token" },
      token: "new-token",
      ca_pem: null,
      paused: false,
    }),
  );
  // Saved: back to the list, where only Data team's token is left to replace.
  done = await screen.findByRole("dialog", { name: "old-laptop revoked" });
  expect(done).not.toHaveTextContent("Platform team's access token");
  expect(done).toHaveTextContent("old-laptop could open Data team's access token.");
  expect(within(done).getByRole("button", { name: "Replace the token…" })).toBeInTheDocument();
  await userEvent.click(within(done).getByRole("button", { name: "Later" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("revoking the device that set the recovery key leads straight into a new key", async () => {
  vi.mocked(commands.revokeDevice).mockResolvedValueOnce({
    tokens: [],
    vaults: [row({ recovery_set_by_revoked: true })],
    rotate: [],
  });
  render(<WithRecovery />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "old-laptop");
  await userEvent.click(screen.getByRole("button", { name: "Revoke old-laptop" }));
  const done = await screen.findByRole("dialog", { name: "old-laptop revoked" });
  expect(within(done).getByRole("alert")).toHaveTextContent(
    "old-laptop set your recovery key in Personal, so it may know it. Make a new recovery key now.",
  );
  expect(within(done).queryByRole("button", { name: "Done" })).toBeNull();
  await userEvent.click(within(done).getByRole("button", { name: "Make a new recovery key…" }));
  expect(screen.getByRole("dialog", { name: "Make a new recovery key?" })).toBeInTheDocument();
});

it("regenerate_shows_the_key_once_gated_by_saved_and_drops_it_on_done", async () => {
  vi.mocked(commands.regenerateRecovery).mockResolvedValueOnce({
    recovery_key: KEY,
    vaults: [row({}), row({ vault_id: "t1", name: "Platform team", error: "Not on this computer" })],
    key_file_saved: true,
  });
  vi.mocked(commands.retryRecoveryUpdate).mockResolvedValueOnce(row({ vault_id: "t1", name: "Platform team" }));
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Make a new recovery key…" }));
  const ask = screen.getByRole("dialog", { name: "Make a new recovery key?" });
  expect(ask).toHaveTextContent("once every vault is updated (2 vaults)");
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "new key");
  await userEvent.click(within(ask).getByRole("button", { name: "Make new key" }));
  expect(commands.regenerateRecovery).toHaveBeenCalledWith(false);
  const once = await screen.findByRole("dialog", { name: "Your new recovery key" });
  // In groups of four to write down.
  expect(within(within(once).getByRole("group", { name: "New recovery key" })).getByText("SECR")).toBeInTheDocument();
  await userEvent.click(within(once).getByRole("button", { name: "Copy" }));
  expect(clip.copyText).toHaveBeenCalledWith(KEY, 60_000);
  await userEvent.click(within(once).getByRole("button", { name: "Update recovery key in Platform team" }));
  expect(commands.retryRecoveryUpdate).toHaveBeenCalledWith("t1");
  const done = within(once).getByRole("button", { name: "Done" });
  expect(done).toBeDisabled();
  await userEvent.click(within(once).getByRole("checkbox", { name: "I saved it somewhere safe" }));
  await userEvent.click(done);
  expect(screen.queryByText("AGE-")).toBeNull();
  expect(document.body.textContent).not.toContain("QQQQ");
});

it("regenerate while a vault is still on the old key warns first", async () => {
  vi.mocked(commands.regenerateRecovery)
    .mockRejectedValueOnce({
      kind: "PendingRecoveryUpdate",
      message: "Platform team still has your last key.",
      details: null,
    })
    .mockResolvedValueOnce({ recovery_key: KEY, vaults: [], key_file_saved: true });
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Make a new recovery key…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "new key");
  await userEvent.click(screen.getByRole("button", { name: "Make new key" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Platform team still has your last key.");
  await userEvent.click(screen.getByRole("button", { name: "Make new key anyway" }));
  expect(commands.regenerateRecovery).toHaveBeenLastCalledWith(true);
  expect(await screen.findByRole("dialog", { name: "Your new recovery key" })).toBeInTheDocument();
});

it("a vault still on the previous recovery key offers Update recovery key in <vault>", async () => {
  vi.mocked(commands.pendingRecoveryUpdates).mockResolvedValue([
    { id: "t1", name: "Platform team", url: "", auth_kind: "", ca_pem: null, token_named: false },
  ]);
  vi.mocked(commands.retryRecoveryUpdate).mockResolvedValueOnce(row({ vault_id: "t1", name: "Platform team" }));
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Update recovery key in Platform team" }));
  expect(commands.retryRecoveryUpdate).toHaveBeenCalledWith("t1");
});

it("Add device opens the flyover; a notice's Make new key… opens the confirm", async () => {
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Add device" }));
  expect(useUi.getState().editor).toEqual({ kind: "device" });
  useUi.setState({ settingsFocus: "regenerate" });
  expect(await screen.findByRole("dialog", { name: "Make a new recovery key?" })).toBeInTheDocument();
  await waitFor(() => expect(useUi.getState().settingsFocus).toBeNull());
});

it("keyboard: Shift+F10 opens a device's menu; Escape closes Rename and Revoke without changing anything", async () => {
  render(<Devices />);
  // Tab reaches the row's ⋯; Shift+F10 there opens the same menu.
  (await screen.findByRole("button", { name: "More actions for old-laptop" })).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  const m = await screen.findByRole("menu");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Rename…" }));
  expect(screen.getByRole("dialog", { name: "Rename old-laptop" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const m2 = await menuOf("old-laptop");
  await userEvent.click(within(m2).getByRole("menuitem", { name: "Revoke…" }));
  expect(screen.getByRole("dialog", { name: "Revoke old-laptop?" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.renameDevice).not.toHaveBeenCalled();
  expect(commands.revokeDevice).not.toHaveBeenCalled();
});

it("Escape never loses the shown-once key: it stays until I saved it is ticked", async () => {
  vi.mocked(commands.regenerateRecovery).mockResolvedValueOnce({ recovery_key: KEY, vaults: [], key_file_saved: true });
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Make a new recovery key…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "new key");
  await userEvent.click(screen.getByRole("button", { name: "Make new key" }));
  const once = await screen.findByRole("dialog", { name: "Your new recovery key" });
  await userEvent.keyboard("{Escape}");
  expect(screen.getByRole("dialog", { name: "Your new recovery key" })).toBe(once);
  await userEvent.click(within(once).getByRole("checkbox", { name: "I saved it somewhere safe" }));
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

/** A promise this test settles itself. */
function later<T>() {
  let settle: (v: T) => void = () => {};
  const p = new Promise<T>((r) => (settle = r));
  return { p, settle };
}

it("cancel or Escape while a new key is being made never loses it: the key still shows", async () => {
  const d = later<{ recovery_key: string; vaults: DeviceVaultDto[]; key_file_saved: boolean }>();
  vi.mocked(commands.regenerateRecovery).mockReturnValueOnce(d.p);
  render(<WithRecovery />);
  await userEvent.click(await screen.findByRole("button", { name: "Make a new recovery key…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "new key");
  await userEvent.click(screen.getByRole("button", { name: "Make new key" }));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await userEvent.keyboard("{Escape}");
  expect(screen.getByRole("dialog", { name: "Make a new recovery key?" })).toBeInTheDocument();
  d.settle({ recovery_key: KEY, vaults: [], key_file_saved: true });
  expect(await screen.findByRole("dialog", { name: "Your new recovery key" })).toBeInTheDocument();
});

it("Escape while a revoke runs keeps the dialog: its rows and rotation list still show", async () => {
  const d = later<RevokedDto>();
  vi.mocked(commands.revokeDevice).mockReturnValueOnce(d.p);
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "old-laptop");
  await userEvent.click(await screen.findByRole("button", { name: "Revoke old-laptop" }));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await userEvent.keyboard("{Escape}");
  d.settle({ vaults: [row({ recovery_set_by_revoked: true })], rotate: [], tokens: [] });
  expect(await screen.findByRole("dialog", { name: "old-laptop revoked" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Make a new recovery key…" })).toBeInTheDocument();
});

it("revoke_confirm_shows_counts_and_what_to_rotate_before_revoking", async () => {
  vi.mocked(commands.previewRevokeDevice).mockResolvedValueOnce({
    tokens: [],
    vaults: [row({ secrets: 4 }), row({ vault_id: "t1", name: "Platform team", secrets: 42 })],
    rotate: ["prod-deploy", "db-admin", "bastion-eu", "grafana", "ci-runner", "stg-db"].map((label, i) => ({
      secret: `s${i}`,
      label,
      kind: "password",
    })),
  });
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  const dlg = screen.getByRole("dialog", { name: "Revoke old-laptop?" });
  expect(await within(dlg).findByText(/the 46 secrets it could read are re-encrypted without it/)).toBeInTheDocument();
  expect(commands.previewRevokeDevice).toHaveBeenCalledWith("old");
  expect(dlg).toHaveTextContent("Rotate these 6 credentials:");
  expect(dlg).toHaveTextContent("grafana · password");
  expect(dlg).not.toHaveTextContent("ci-runner");
  expect(dlg).toHaveTextContent("and 2 more.");
  expect(commands.revokeDevice).not.toHaveBeenCalled();
});

it("the pending-key check says it is running, shows its error, and doesn't re-run on a dialog close", async () => {
  const d = later<never[]>();
  vi.mocked(commands.pendingRecoveryUpdates).mockReturnValueOnce(d.p);
  const { unmount } = render(<WithRecovery />);
  expect(await screen.findByText("Checking your vaults…")).toBeInTheDocument();
  d.settle([]);
  await waitFor(() => expect(screen.queryByText("Checking your vaults…")).toBeNull());
  // A rename doesn't re-run the check (it syncs the personal vault).
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Rename…" }));
  await userEvent.click(screen.getByRole("button", { name: "Rename" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.pendingRecoveryUpdates).toHaveBeenCalledTimes(1);
  unmount();
  vi.mocked(commands.pendingRecoveryUpdates).mockRejectedValueOnce({
    kind: "Offline",
    message: "offline",
    details: null,
  });
  render(<WithRecovery />);
  expect(await screen.findByText(/Couldn't check your vaults' recovery keys: offline/)).toBeInTheDocument();
});

it("the revoke preview: a non-admin vault re-encrypts only what they may change; a failed vault shows its row", async () => {
  vi.mocked(commands.previewRevokeDevice).mockResolvedValueOnce({
    tokens: [],
    vaults: [
      row({ secrets: 4 }),
      row({ vault_id: "t1", name: "Platform team", secrets: 9, limited: true }),
      row({ vault_id: "o1", name: "Ops", secrets: 0, error: "Not on this computer: add the vault here" }),
    ],
    rotate: [],
  });
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  const dlg = screen.getByRole("dialog", { name: "Revoke old-laptop?" });
  expect(
    await within(dlg).findByText(
      /removed from Personal and Platform team, and the secrets it could read are re-encrypted where you may change them; the rest wait for an editor/,
    ),
  ).toBeInTheDocument();
  expect(within(dlg).getByRole("list", { name: "Vaults" })).toHaveTextContent("OpsNot on this computer");
});

it("a failed revoke preview keeps the plain explanation and its error; Revoke still works", async () => {
  vi.mocked(commands.previewRevokeDevice).mockRejectedValueOnce({
    kind: "Io",
    message: "can't read Platform",
    details: null,
  });
  vi.mocked(commands.revokeDevice).mockResolvedValueOnce({ vaults: [row({})], rotate: [], tokens: [] });
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Revoke…" }));
  const dlg = screen.getByRole("dialog", { name: "Revoke old-laptop?" });
  expect(await within(dlg).findByRole("alert")).toHaveTextContent("can't read Platform");
  expect(dlg).toHaveTextContent(
    "old-laptop is removed from Personal and Platform team, and the secrets it could read are re-encrypted without it.",
  );
  expect(dlg).toHaveTextContent("git history keeps the old versions");
  await userEvent.type(await screen.findByRole("textbox", { name: /^To confirm, type/ }), "old-laptop");
  await userEvent.click(within(dlg).getByRole("button", { name: "Revoke old-laptop" }));
  expect(commands.revokeDevice).toHaveBeenCalledWith("old");
});

it("a device missing from a team vault offers Add, and this device says to use another", async () => {
  const missing = [{ vault_id: "t1", name: "Platform team" }];
  vi.mocked(commands.listDevices)
    .mockResolvedValueOnce([
      { ...DEVICES[0]!, missing },
      { ...DEVICES[1]!, missing },
    ])
    .mockResolvedValueOnce(DEVICES);
  render(<Devices />);
  const t = await screen.findByRole("table", { name: "Devices" });
  expect(t).toHaveTextContent("Not in Platform team: add it from another of your devices");
  expect(screen.queryByRole("button", { name: "Add work-laptop to Platform team" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Add old-laptop to Platform team" }));
  expect(commands.addMyDevice).toHaveBeenCalledWith("t1", "old");
  await waitFor(() => expect(t).not.toHaveTextContent("Not in Platform team"));
});

it("Rename says Saving… (disabled) until the rename settles", async () => {
  let done: () => void = () => {};
  vi.mocked(commands.renameDevice).mockImplementationOnce(() => new Promise((r) => (done = () => r([row({})]))));
  render(<Devices />);
  const m = await menuOf("old-laptop");
  await userEvent.click(within(m).getByRole("menuitem", { name: "Rename…" }));
  const dlg = screen.getByRole("dialog", { name: "Rename old-laptop" });
  await userEvent.type(within(dlg).getByLabelText("Device name"), "-2");
  await userEvent.click(within(dlg).getByRole("button", { name: "Rename" }));
  expect(within(dlg).getByRole("button", { name: "Saving…" })).toBeDisabled();
  done();
  await waitFor(() => expect(toastTexts()).toEqual(["Renamed old-laptop to old-laptop-2"]));
});
