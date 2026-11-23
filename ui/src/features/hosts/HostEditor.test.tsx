import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, onTestFinished, vi } from "vitest";

const empty = {
  identity: null,
  no_identity: false,
  proxy: null,
  no_proxy: false,
  jump: null,
  env: null,
  startup_snippet: null,
  terminal: null,
  detect_os: null,
  agent_forward: null,
};
const clip = vi.hoisted(() => ({ copyText: vi.fn(async () => {}) }));
vi.mock("../../app/clipboard", () => ({ copyText: clip.copyText }));
vi.mock("../../bindings", () => ({
  commands: {
    getHost: vi.fn(async () => ({
      id: "h1",
      label: "db-5",
      hostname: "10.20.4.15",
      port: null,
      username: null,
      folder: ["prod", "replicas"],
      identity: null,
      no_identity: false,
      proxy: null,
      no_proxy: false,
      jump: null,
      env: {},
      startup_snippet: null,
      tags: [],
      terminal: null,
      detect_os: null,
      agent_forward: null,
    })),
    getFolderSettings: vi.fn(async (_v: string, f: string[]) =>
      f.join("/") === "prod" ? { ...empty, identity: "i1" } : empty,
    ),
    saveHost: vi.fn(async () => "h1"),
    totpCode: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
    listVaults: vi.fn(async () => []),
    firstSecret: vi.fn(async () => null),
    firstSecretDone: vi.fn(async () => null),
    adminOnlyProbe: vi.fn(async () => null),
  },
}));
import { commands, type IdentitySummary, type ProxyForm } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { HostEditor } from "./HostEditor";

const open = async (hosts: never[] = []) => {
  const ids: IdentitySummary[] = [
    { id: "i1", label: "ops", username: "ops", auth_type: "key" as const, vault_id: "v" },
    { id: "i2", label: "dev", username: "dev", auth_type: "key" as const, vault_id: "v" },
  ];
  const orig = vi.mocked(commands.listIdentities).getMockImplementation(); // saving refreshes the store from this
  vi.mocked(commands.listIdentities).mockResolvedValue(ids);
  onTestFinished(() => void vi.mocked(commands.listIdentities).mockImplementation(orig!));
  useHosts.setState({ identities: ids, hosts, vault: { id: "v", name: "personal" } });
  render(<HostEditor hostId="h1" folder={[]} onClose={() => {}} onSaved={() => {}} />);
  return screen.findByRole("group", { name: "Identity" });
};
const saved = () => vi.mocked(commands.saveHost).mock.lastCall![0];
const save = () => userEvent.click(screen.getByRole("button", { name: "Save" }));

it("an inherited field is live, dimmed, and has no Override button", async () => {
  const row = await open();
  expect(row).toHaveTextContent("from prod");
  expect(await screen.findByDisplayValue("Inherit: ops (key) (from prod)")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Override/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Reset Identity to inherited" })).toBeNull();
});

it("editing an inherited field saves an own value; the reset arrow returns it to null", async () => {
  await open();
  const jump = screen.getByRole("group", { name: "Terminal" });
  await userEvent.type(within(jump).getByLabelText("Size"), "14");
  expect(jump).toHaveTextContent("set here");
  await save();
  expect(saved().terminal).toMatchObject({ font_size: 14 });
  await userEvent.click(screen.getByRole("button", { name: "Reset Terminal to inherited" }));
  await save();
  expect(saved().terminal).toBeNull();
});

it("saves variables in the EnvVar shape, and refuses Save while a name is invalid", async () => {
  await open();
  vi.mocked(commands.saveHost).mockClear();
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name, row 1" }), "9X");
  await save();
  expect(commands.saveHost).not.toHaveBeenCalled();
  expect(screen.getByText(/^Fix the variables marked in Environment/)).toHaveAttribute("role", "alert");
  await userEvent.clear(screen.getByRole("textbox", { name: "Name, row 1" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name, row 1" }), "API_TOKEN");
  await userEvent.type(screen.getByRole("textbox", { name: "Value of API_TOKEN" }), "t0k");
  await userEvent.click(screen.getByRole("button", { name: "Seal API_TOKEN" }));
  await save();
  expect(saved().env).toEqual({ API_TOKEN: { value: "t0k", sealed: true, keep: null, unseal: false } });
});

it("choosing an identity, None, or Inherit sets or resets identity", async () => {
  await open();
  const sel = screen.getByRole("combobox", { name: "Identity for this host" });
  await userEvent.selectOptions(sel, "None — username only");
  await save();
  expect(saved()).toMatchObject({ identity: null, no_identity: true });
  await userEvent.selectOptions(sel, "i2");
  expect(screen.getByRole("group", { name: "Identity" })).toHaveTextContent("overrides prod: ops (key)");
  await save();
  expect(saved()).toMatchObject({ identity: "i2", no_identity: false });
  await userEvent.selectOptions(sel, within(sel).getByRole("option", { name: /^Inherit/ }));
  await save();
  expect(saved()).toMatchObject({ identity: null, no_identity: false });
});

it("a value equal to the inherited one saves as inherited", async () => {
  await open();
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Identity for this host" }), "i1");
  await save();
  expect(saved()).toMatchObject({ identity: null, no_identity: false });
});

it("HostEditor saves a trimmed username and hints when nothing resolves", async () => {
  useHosts.setState({ identities: [], hosts: [], vault: { id: "v", name: "personal" } });
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockResolvedValue(empty);
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  render(<HostEditor hostId="h1" folder={[]} onClose={() => {}} onSaved={() => {}} />);
  const user = await screen.findByLabelText("Username");
  expect(user).toHaveAttribute("placeholder", "e.g. admin");
  expect(screen.getByText(/will need a username or an identity/)).toBeInTheDocument();
  await userEvent.type(user, " admin ");
  expect(screen.queryByText(/will need a username/)).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(commands.saveHost).toHaveBeenCalledWith(expect.objectContaining({ username: "admin" }));
});

it("a folder's no_identity is the inherited identity; picking the root identity is kept", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockImplementation(async (_v: string, f: string[]) =>
    f.length === 1 ? { ...empty, identity: "i1" } : f.length === 2 ? { ...empty, no_identity: true } : empty,
  );
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open();
  expect(await screen.findByDisplayValue("Inherit: None (from replicas)")).toBeInTheDocument();
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Identity for this host" }), "i1");
  await save();
  expect(saved()).toMatchObject({ identity: "i1", no_identity: false });
});

it("None — username only is kept when nothing is inherited", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockResolvedValue(empty);
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open();
  await userEvent.selectOptions(
    screen.getByRole("combobox", { name: "Identity for this host" }),
    "None — username only",
  );
  await save();
  expect(saved()).toMatchObject({ identity: null, no_identity: true });
});

it("a jump route equal to the inherited one saves as inherited", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockImplementation(async (_v: string, f: string[]) =>
    f.length === 1 ? { ...empty, jump: ["b1"] } : empty,
  );
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open([
    { id: "b1", label: "bastion" },
    { id: "b2", label: "other" },
  ] as never[]);
  await userEvent.click(screen.getByRole("button", { name: "Override" }));
  await userEvent.click(screen.getByRole("button", { name: "Add jump host" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "other" }));
  await userEvent.click(screen.getByRole("button", { name: "Remove other" }));
  await save();
  expect(saved().jump).toBeNull();
});

it("terminal settings: encoding is read-only UTF-8, and the editor says changes apply to new sessions", async () => {
  await open();
  const term = screen.getByRole("group", { name: "Terminal" });
  const enc = within(term).getByLabelText("Encoding");
  expect(enc).toHaveAttribute("readonly");
  expect(enc).toHaveAccessibleDescription(/Encoding is UTF-8 only/);
  expect(term).toHaveTextContent("Applies to new sessions");
});

it("the OS probe inherits the nearest folder, then Settings, and saves Inherit/On/Off", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockImplementation(async (_v: string, f: string[]) =>
    f.length === 1 ? { ...empty, detect_os: false } : empty,
  );
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open();
  const sel = screen.getByRole("combobox", { name: "Detect the remote OS" });
  expect(await screen.findByDisplayValue("Inherit: Off (from prod)")).toBe(sel);
  await save();
  expect(saved()).toMatchObject({ detect_os: null });
  await userEvent.selectOptions(sel, "On");
  expect(screen.getByRole("group", { name: "Detect the remote OS" })).toHaveTextContent("overrides prod: Off");
  await save();
  expect(saved()).toMatchObject({ detect_os: true });
});

it("editor shows warning when enabled", async () => {
  await open();
  const box = screen.getByRole("checkbox", { name: "Forward my SSH agent" });
  expect(box).not.toBeChecked();
  expect(screen.queryByText(/Anyone with root on this host/)).toBeNull();
  await userEvent.click(box);
  expect(
    screen.getByText("Anyone with root on this host can use your agent while you are connected."),
  ).toBeInTheDocument();
  await save();
  expect(saved()).toMatchObject({ agent_forward: true });
});

it("with no folder setting the OS probe inherits the Settings default", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  vi.mocked(commands.getFolderSettings).mockResolvedValue(empty);
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open();
  expect(await screen.findByDisplayValue("Inherit: On (from Settings)")).toBeInTheDocument();
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Detect the remote OS" }), "Off");
  await save();
  expect(saved()).toMatchObject({ detect_os: false });
});

it("the proxy row shows the folder's proxy, sets an own one with a password, or stops it", async () => {
  const orig = vi.mocked(commands.getFolderSettings).getMockImplementation();
  const folderProxy: ProxyForm = {
    kind: "socks5",
    host: "gw",
    port: 1080,
    username: null,
    password: null,
    has_password: false,
  };
  vi.mocked(commands.getFolderSettings).mockImplementation(async (_v: string, f: string[]) =>
    f.join("/") === "prod" ? { ...empty, proxy: folderProxy } : empty,
  );
  onTestFinished(() => void vi.mocked(commands.getFolderSettings).mockImplementation(orig!));
  await open();
  const row = screen.getByRole("group", { name: "Proxy" });
  expect(row).toHaveTextContent("from prod");
  expect(within(row).queryByLabelText("Proxy host")).toBeNull();
  const sel = screen.getByRole("combobox", { name: "Proxy type" });
  expect(sel).toHaveDisplayValue("Inherit: SOCKS5 gw:1080 (from prod)");

  await userEvent.selectOptions(sel, "HTTP CONNECT");
  await userEvent.type(screen.getByLabelText("Proxy host"), "px.example.com");
  await userEvent.type(screen.getByLabelText("Proxy username"), "me");
  await userEvent.type(screen.getByLabelText("Proxy password"), "hunter2");
  await save();
  expect(saved()).toMatchObject({
    no_proxy: false,
    proxy: { kind: "http", host: "px.example.com", port: 8080, username: "me", password: "hunter2" },
  });

  await userEvent.selectOptions(sel, "None — connect directly");
  await save();
  expect(saved()).toMatchObject({ proxy: null, no_proxy: true });
  await userEvent.click(screen.getByRole("button", { name: "Reset Proxy to inherited" }));
  await save();
  expect(saved()).toMatchObject({ proxy: null, no_proxy: false });
});

it("copy_link_gives_the_hosts_connect_link", async () => {
  const base = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValueOnce({ ...base, vault_id: "01J0VAULT" });
  await open();
  await userEvent.click(screen.getByRole("button", { name: "Copy link" }));
  expect(clip.copyText).toHaveBeenCalledWith("hopkeel://connect/01J0VAULT/h1");
});

it("a sealed value saved into a team vault asks the first-secret confirm, naming its folder's readers (owner R2 F5)", async () => {
  const base = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValueOnce({ ...base, vault_id: "t1" });
  vi.mocked(commands.firstSecret).mockResolvedValue({ vault: "Platform team", names: ["Priya"] });
  await open();
  vi.mocked(commands.saveHost).mockClear();
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name, row 1" }), "API_TOKEN");
  await userEvent.type(screen.getByRole("textbox", { name: "Value of API_TOKEN" }), "t0k");
  await userEvent.click(screen.getByRole("button", { name: "Seal API_TOKEN" }));
  await save();
  const ask = await screen.findByRole("dialog", { name: "Save db-5 in Platform team?" });
  expect(commands.firstSecret).toHaveBeenCalledWith("t1", ["prod", "replicas"]);
  expect(within(ask).getByText("Encrypted for Priya and you.")).toBeInTheDocument();
  // A saved host stays in its vault: no Personal choice.
  expect(within(ask).queryByRole("button", { name: "Keep it in Personal instead" })).toBeNull();
  expect(commands.saveHost).not.toHaveBeenCalled();
  await userEvent.click(within(ask).getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(commands.saveHost).toHaveBeenCalled());
  expect(commands.firstSecretDone).toHaveBeenCalledWith("t1");
});

it("a member's secret fields are greyed with the reason when only admins change keys and passwords", async () => {
  const base = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValueOnce({
    ...base,
    vault_id: "t1",
    proxy: { kind: "socks5", host: "gw", port: 1080, username: "me", password: null, has_password: true },
    env: {
      API_TOKEN: { value: null, sealed: true, keep: "s1", unseal: false },
      REGION: { value: "eu", sealed: false, keep: null, unseal: false },
    },
  });
  await open();
  useHosts.setState({
    vaults: [
      { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true },
    ] as never,
  });
  const pw = await screen.findByLabelText("Proxy password");
  expect(pw).toBeDisabled();
  expect(pw).toHaveAccessibleDescription("Only admins can add, change or remove keys and passwords in this vault.");
  expect(screen.getByRole("button", { name: "Remove stored password" })).toBeDisabled();
  // No switch that would drop the stored password: Inherit, None, an empty username, Reset.
  const kind = within(screen.getByRole("combobox", { name: "Proxy type" }));
  expect(kind.getByRole("option", { name: /^Inherit/ })).toBeDisabled();
  expect(kind.getByRole("option", { name: "None — connect directly" })).toBeDisabled();
  expect(kind.getByRole("option", { name: "HTTP CONNECT" })).toBeEnabled();
  expect(screen.getByLabelText("Proxy username")).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Reset Proxy to inherited" })).toBeNull();
  // A sealed value can't be replaced, unsealed or removed; a plain one can't be sealed. Plain edits stay open.
  expect(screen.getByLabelText("Value of API_TOKEN, sealed")).toBeDisabled();
  expect(screen.getByRole("button", { name: "Unseal API_TOKEN" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Remove API_TOKEN" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Seal REGION" })).toBeDisabled();
  expect(screen.getByRole("textbox", { name: "Value of REGION" })).toBeEnabled();
  expect(screen.getByLabelText("Proxy host")).toBeEnabled();
  // A pasted value that looks secret comes in sealed: never trapped, it can still be removed (save refuses it).
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  fireEvent.paste(screen.getByRole("textbox", { name: "Name, row 3" }), {
    clipboardData: { getData: () => "PGHOST=db\nPGPASSWORD=pw" },
  });
  expect(screen.getByLabelText("Value of PGPASSWORD, sealed")).toBeEnabled();
  expect(screen.getByRole("button", { name: "Remove PGPASSWORD" })).toBeEnabled();
  // It sealed itself: the reason shows on the row (saving refuses it).
  expect(screen.getByLabelText("Value of PGPASSWORD, sealed")).toHaveAccessibleDescription(
    "Only admins can add, change or remove keys and passwords in this vault.",
  );
  // An admin is not held back.
  useHosts.setState({
    vaults: [{ id: "t1", name: "ARIA Team Vault", role: "admin", read_only: false, admin_only_secrets: true }] as never,
  });
  await vi.waitFor(() => expect(screen.getByLabelText("Proxy password")).toBeEnabled());
});

it("a member's folder and identity choices are greyed exactly where core would refuse them (probe)", async () => {
  const base = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValueOnce({ ...base, vault_id: "t1" });
  // Core says: the identity "ops" and the folder "staging" would re-seal; nothing else would.
  vi.mocked(commands.adminOnlyProbe).mockImplementation(async (_v, p) =>
    p.type === "SaveHost" && (p.identity === "i1" || p.folder.join("/") === "staging")
      ? "Only admins can add, change or remove keys and passwords in this vault."
      : null,
  );
  await open([
    { id: "h1", label: "db-5", vault_id: "t1", holds_secrets: true, auth: null },
    { id: "j1", label: "bastion", vault_id: "t1", holds_secrets: true, auth: null, hostname: "b", port: 22 },
  ] as never);
  useHosts.setState({
    vaults: [
      { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true },
    ] as never,
    identities: [
      { id: "i1", label: "ops", username: "ops", auth_type: "key", vault_id: "t1" },
      { id: "i3", label: "lab", username: "lab", auth_type: "agent", vault_id: "t1" },
    ],
  });
  const pick = within(screen.getByRole("combobox", { name: "Identity for this host" }));
  await vi.waitFor(() => expect(pick.getByRole("option", { name: "ops (ops)" })).toBeDisabled());
  expect(pick.getByRole("option", { name: "lab (lab)" })).toBeEnabled();
  // The folder field takes any name; one core would refuse says why and holds Save.
  const folder = screen.getByLabelText("Folder");
  expect(folder).toBeEnabled();
  await userEvent.clear(folder);
  await userEvent.type(folder, "staging");
  await vi.waitFor(() =>
    expect(folder).toHaveAccessibleDescription(
      "Only admins can add, change or remove keys and passwords in this vault.",
    ),
  );
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  await userEvent.clear(folder);
  await userEvent.type(folder, "prod/replicas");
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Save" })).toBeEnabled());
  vi.mocked(commands.adminOnlyProbe).mockImplementation(async () => null);
  useHosts.setState({ vaults: [] });
});
