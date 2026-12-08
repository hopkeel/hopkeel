import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));
import type { RotationItemDto, RotationListDto } from "../../../bindings";

const { commands, channels } = vi.hoisted(() => ({
  channels: [] as { onmessage: (m: unknown) => void }[],
  commands: {
    rotationLists: vi.fn(),
    markRotated: vi.fn(async () => null),
    rotateKey: vi.fn(async () => "run1"),
    removeOldKey: vi.fn(async () => "run2"),
    cancelRun: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
}));
vi.mock("../../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      channels.push(this);
    }
  },
}));
import { CredentialsToRotate } from "./CredentialsToRotate";
import { useMembersRev } from "./Members";
import { vaultSummary } from "../../../test/fixtures";

const vault = vaultSummary({ name: "ARIA Team Vault", remote: "git@git.example.com:aria/hopkeel-vault.git" });
const item = (over: Partial<RotationItemDto>): RotationItemDto => ({
  secret: "s",
  label: "x",
  kind: "Password",
  variable: null,
  key_id: null,
  hosts: 1,
  done: false,
  changed_by: null,
  changed_by_you: false,
  changed_at: null,
  replaced: false,
  blocked: null,
  ...over,
});
const KEY = item({ secret: "s-key", label: "DigitalOcean-Generic", kind: "SshKey", key_id: "k1", hosts: 4 });
const DB = item({ secret: "s-db", label: "prod-db", kind: "Password" });
const PROXY = item({ secret: "s-px", label: "bastion-eu", kind: "ProxyPassword" });
const TOTP = item({ secret: "s-totp", label: "ARIA-PROD-MI300x1-192GB-ATL1", kind: "OneTimeCode" });
// 22 November 2026, noon UTC.
const AT = Date.UTC(2026, 10, 22, 12) / 1000;
const list = (items: RotationItemDto[]): RotationListDto => ({
  removal: "r1",
  name: "Marco",
  device: null,
  at: AT,
  left: items.filter((i) => !i.done).length,
  items,
});
const send = (step: unknown, host = "h1") =>
  act(() => channels[channels.length - 1]!.onmessage({ type: "Step", data: { host_id: host, step } }));
const finish = () => act(() => channels[channels.length - 1]!.onmessage({ type: "Finished" }));

beforeEach(() => {
  channels.length = 0;
  Object.values(commands).forEach((f) => f.mockClear());
  useMembersRev.setState({ rev: 0 });
});

it("lists what the person who left could read, for everyone, with the action each takes", async () => {
  commands.rotationLists.mockResolvedValue([list([KEY, DB, PROXY, TOTP])]);
  render(<CredentialsToRotate vault={vault} />);
  const s = await screen.findByRole("region", { name: /Credentials to rotate/ });
  expect(within(s).getByRole("heading")).toHaveTextContent("Credentials to rotate 4 left");
  expect(s).toHaveTextContent(
    "Marco left on 22 November. They can still read these from the vault's history, so change them. Any member can rotate a key or mark a password changed.",
  );
  const rows = within(s).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("DigitalOcean-GenericSSH key, used by 4 hosts");
  expect(rows[0]).toHaveTextContent("Adds a new key to the 4 hosts, shares it, then removes the old one.");
  expect(within(rows[0]!).getByRole("button", { name: "Rotate DigitalOcean-Generic now" })).toBeEnabled();
  expect(rows[1]).toHaveTextContent("prod-dbLogin password");
  expect(rows[1]).toHaveTextContent("Change it on the server, then save the new one here.");
  expect(rows[2]).toHaveTextContent("bastion-euProxy password");
  expect(rows[2]).not.toHaveTextContent("Change it on the server");
  expect(rows[3]).toHaveTextContent("One-time code secret");
  // Mark changed writes the signed mark, then the list reloads.
  await userEvent.click(within(rows[1]!).getByRole("button", { name: "Mark prod-db changed" }));
  expect(commands.markRotated).toHaveBeenCalledWith("t1", "r1", "s-db");
  await waitFor(() => expect(useMembersRev.getState().rev).toBe(1));
});

it("keeps done items with who and when, counts what is left, and closes with the last one", async () => {
  const now = Math.floor(Date.now() / 1000);
  const done = { done: true, changed_by_you: true, changed_by: "You", changed_at: now };
  commands.rotationLists.mockResolvedValue([list([{ ...KEY, ...done }, { ...DB, ...done }, PROXY, TOTP])]);
  const { unmount } = render(<CredentialsToRotate vault={vault} />);
  const s = await screen.findByRole("region", { name: /Credentials to rotate/ });
  expect(within(s).getByRole("heading")).toHaveTextContent("2 left");
  const rows = within(s).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("Changed by you, just now");
  expect(rows[1]).toHaveTextContent("Changed by you, just now");
  expect(within(rows[0]!).queryByRole("button")).toBeNull();
  expect(within(rows[1]!).queryByRole("button")).toBeNull();
  // Nothing left: core leaves the list out, and the section is gone.
  unmount();
  commands.rotationLists.mockResolvedValue([]);
  const { container } = render(<CredentialsToRotate vault={vault} />);
  await waitFor(() => expect(commands.rotationLists).toHaveBeenCalledTimes(2));
  expect(container).toBeEmptyDOMElement();
});

it("greys what this person can't change, with core's reason", async () => {
  const why = "Only admins can add, change or remove keys and passwords in this vault.";
  commands.rotationLists.mockResolvedValue([
    list([
      { ...KEY, blocked: why },
      { ...DB, blocked: why },
    ]),
  ]);
  render(<CredentialsToRotate vault={vault} />);
  const rotate = await screen.findByRole("button", { name: "Rotate DigitalOcean-Generic now" });
  expect(rotate).toBeDisabled();
  expect(rotate).toHaveAccessibleDescription(why);
  expect(screen.getByRole("button", { name: "Mark prod-db changed" })).toBeDisabled();
});

it("rotates a key in three steps: added and tested, shared, then the old key off now or later", async () => {
  commands.rotationLists.mockResolvedValue([list([KEY, DB])]);
  render(<CredentialsToRotate vault={vault} />);
  await userEvent.click(await screen.findByRole("button", { name: "Rotate DigitalOcean-Generic now" }));
  const dlg = screen.getByRole("dialog", { name: "Rotate DigitalOcean-Generic" });
  const steps = within(dlg).getByRole("list", { name: "Steps" });
  expect(steps).toHaveTextContent("Add the new key to the 4 hosts");
  expect(steps).toHaveTextContent("Do this soon: Marco still has the old key.");
  await userEvent.click(within(dlg).getByRole("button", { name: "Add the new key" }));
  expect(commands.rotateKey).toHaveBeenCalledWith(
    "k1",
    { label: `DigitalOcean-Generic-${new Date().getFullYear()}`, key_type: "ed25519", passphrase: null },
    "r1",
    expect.anything(),
  );
  send({ type: "Verified" }, "h1");
  send({ type: "Switched" }, "h1");
  send({ type: "Switched" }, "h2");
  finish();
  const items = within(steps).getAllByRole("listitem");
  expect(items[0]).toHaveTextContent("Added the new key to 2 hosts");
  expect(items[0]).toHaveTextContent("Done");
  expect(items[1]).toHaveTextContent("Shared with the team");
  expect(items[1]).toHaveTextContent("Waiting in the Sync center until you send it.");
  expect(items[1]).toHaveTextContent("Done");
  expect(items[2]).toHaveTextContent("Now");
  expect(dlg).toHaveTextContent("Open sessions stay connected. SSH only checks the key when connecting.");
  expect(within(dlg).getByRole("button", { name: "Later" })).toBeEnabled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove old key now" }));
  expect(commands.removeOldKey).toHaveBeenCalledWith("t1", "r1", "s-key", expect.anything());
  send({ type: "Rotated", data: { old_removed: true } }, "h1");
  send({ type: "Rotated", data: { old_removed: true } }, "h2");
  finish();
  expect(within(steps).getAllByRole("listitem")[2]).toHaveTextContent("Done");
  await waitFor(() => expect(toastTexts()).toEqual([expect.stringMatching(/^Removed the old key of /)]));
  await userEvent.click(within(dlg).getByRole("button", { name: "Done" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("a key whose new key is already out opens at the last step", async () => {
  commands.rotationLists.mockResolvedValue([list([{ ...KEY, replaced: true }])]);
  render(<CredentialsToRotate vault={vault} />);
  expect(await screen.findByText(/The new key is on the 4 hosts\. Remove the old one soon\./)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Rotate DigitalOcean-Generic now" }));
  const dlg = screen.getByRole("dialog");
  expect(within(dlg).getAllByRole("listitem")[2]).toHaveTextContent("Now");
  await userEvent.click(within(dlg).getByRole("button", { name: "Later" }));
  expect(commands.rotateKey).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("names each action by its credential and keeps hint ids unique across lists", async () => {
  const why = "Only admins can add, change or remove keys and passwords in this vault.";
  const second = { ...list([{ ...DB, blocked: why }]), removal: "r2" };
  commands.rotationLists.mockResolvedValue([list([{ ...DB, blocked: why }]), second]);
  const { container } = render(<CredentialsToRotate vault={vault} />);
  await screen.findAllByRole("button", { name: "Mark prod-db changed" });
  const ids = [...container.querySelectorAll("[id]")].map((e) => e.id);
  expect(new Set(ids).size).toBe(ids.length);
});

it("says so when the old key came off but marking it changed failed", async () => {
  commands.rotationLists.mockResolvedValue([list([{ ...KEY, replaced: true }])]);
  render(<CredentialsToRotate vault={vault} />);
  await userEvent.click(await screen.findByRole("button", { name: "Rotate DigitalOcean-Generic now" }));
  await userEvent.click(screen.getByRole("button", { name: "Remove old key now" }));
  send({ type: "Rotated", data: { old_removed: true } }, "h1");
  act(() =>
    channels[channels.length - 1]!.onmessage({
      type: "Failed",
      data: "The old key is off every host, but marking it changed failed: busy",
    }),
  );
  finish();
  expect(screen.getByRole("alert")).toHaveTextContent("marking it changed failed: busy");
  expect(screen.queryByRole("button", { name: "Done" })).toBeNull();
});

it("a credential whose place still exists edits that place from its row's menu", async () => {
  const { useHosts } = await import("../../../state/hosts");
  const { useUi } = await import("../../../state/ui");
  useHosts.setState({
    vaults: [vault],
    navVault: null,
    identities: [{ id: "i1", label: "db-login", username: "db", auth_type: "password", vault_id: "t1" }],
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  commands.rotationLists.mockResolvedValue([
    list([{ ...DB, place: { kind: "identity", id: "i1", label: "db-login" } }, PROXY]),
  ]);
  render(<CredentialsToRotate vault={vault} />);
  const s = await screen.findByRole("region", { name: /Credentials to rotate/ });
  const rows = within(s).getAllByRole("listitem");
  await userEvent.click(within(rows[0]!).getByRole("button", { name: "More actions for prod-db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit identity db-login…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  expect(within(rows[1]!).queryByRole("button", { name: /^More actions/ })).toBeNull();
});

it("the row's menu goes as the vault turns read-only here, without a reload (review M5)", async () => {
  const { useHosts } = await import("../../../state/hosts");
  useHosts.setState({
    vaults: [vault],
    navVault: null,
    identities: [{ id: "i1", label: "db-login", username: "db", auth_type: "password", vault_id: "t1" }],
  });
  commands.rotationLists.mockResolvedValue([
    list([{ ...DB, place: { kind: "identity", id: "i1", label: "db-login" } }]),
  ]);
  render(<CredentialsToRotate vault={vault} />);
  const s = await screen.findByRole("region", { name: /Credentials to rotate/ });
  expect(within(s).getByRole("button", { name: "More actions for prod-db" })).toBeInTheDocument();
  act(() => useHosts.setState({ vaults: [{ ...vault, read_only: true }] }));
  expect(within(s).queryByRole("button", { name: "More actions for prod-db" })).toBeNull();
});
