// Owner R2 D2: the first key or password saved into a team vault asks once who can open it, by name; Save, Keep it in
// Personal instead, or Cancel. Asked again until a save after Save succeeds.
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    firstSecret: vi.fn(),
    firstSecretDone: vi.fn(async () => null),
    generateKey: vi.fn(async () => ({ id: "k9" })),
    importKey: vi.fn(async () => ({ id: "k9" })),
    saveIdentity: vi.fn(async () => "i9"),
    getIdentity: vi.fn(),
    importSshConfig: vi.fn(async () => ({
      hosts_added: 1,
      identities_added: 0,
      keys_added: 1,
      tunnels_added: 0,
      skipped: [],
      notes: [],
    })),
    importSshDir: vi.fn(async () => ({
      hosts_added: 0,
      identities_added: 0,
      keys_added: 1,
      tunnels_added: 0,
      skipped: [],
      notes: [],
    })),
    totpCode: vi.fn(async () => null),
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
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { IdentityEditor } from "../hosts/IdentityEditor";
import { ImportDialog } from "../hosts/ImportDialog";
import { KeysPanel, NewKeyDialog } from "../hosts/KeysPanel";
import { encryptedFor } from "./FirstSecret";

const VAULTS = [
  { id: "p", name: "Personal", role: "owner" },
  { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false },
];
const inTeam = () =>
  useHosts.setState({ vault: { id: "p", name: "Personal" }, vaults: VAULTS as never, navVault: "t1" });

beforeEach(() => {
  vi.clearAllMocks();
  inTeam();
  vi.mocked(commands.firstSecret).mockResolvedValue({ vault: "ARIA Team Vault", names: ["Priya", "Marco", "Ben"] });
});

async function generate(name: string) {
  render(<NewKeyDialog mode="generate" onClose={() => {}} onCreated={() => {}} />);
  await userEvent.type(screen.getByLabelText("Name"), name);
  await userEvent.click(screen.getByRole("button", { name: "Generate" }));
  return screen.findByRole("dialog", { name: `Save ${name} in ARIA Team Vault?` });
}

it("first_secret_confirm_names_who_can_open_it_and_saves_once", async () => {
  const ask = await generate("ARIA-GPU-Deploy");
  expect(commands.firstSecret).toHaveBeenCalledWith("t1", null);
  expect(within(ask).getByText("Encrypted for Priya, Marco, Ben and you.")).toBeInTheDocument();
  expect(
    within(ask)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["Cancel", "Keep it in Personal instead", "Save"]);
  expect(commands.generateKey).not.toHaveBeenCalled();
  await userEvent.click(within(ask).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(commands.generateKey).toHaveBeenCalledWith("ARIA-GPU-Deploy", "ed25519", null, "t1"));
  await waitFor(() => expect(commands.firstSecretDone).toHaveBeenCalledWith("t1"));
});

it("keep_it_in_personal_saves_there_and_cancel_saves_nothing", async () => {
  let ask = await generate("one");
  await userEvent.click(within(ask).getByRole("button", { name: "Keep it in Personal instead" }));
  await waitFor(() => expect(commands.generateKey).toHaveBeenCalledWith("one", "ed25519", null, "p"));
  expect(commands.firstSecretDone).not.toHaveBeenCalled();
  cleanup();
  inTeam();
  vi.mocked(commands.generateKey).mockClear();
  ask = await generate("two");
  await userEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Save two/ })).toBeNull());
  expect(commands.generateKey).not.toHaveBeenCalled();
});

it("nothing_to_ask_saves_straight_away", async () => {
  vi.mocked(commands.firstSecret).mockResolvedValue(null);
  render(<NewKeyDialog mode="generate" onClose={() => {}} onCreated={() => {}} />);
  await userEvent.type(screen.getByLabelText("Name"), "k");
  await userEvent.click(screen.getByRole("button", { name: "Generate" }));
  await waitFor(() => expect(commands.generateKey).toHaveBeenCalledWith("k", "ed25519", null, "t1"));
  expect(commands.firstSecretDone).not.toHaveBeenCalled();
});

it("a_new_identity_with_a_password_asks_and_can_go_to_personal_with_it", async () => {
  render(<IdentityEditor target={{ id: null }} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.type(screen.getByLabelText("Name"), "ops");
  await userEvent.type(screen.getByLabelText("Username"), "root");
  await userEvent.click(screen.getByRole("radio", { name: /Password/ }));
  await userEvent.type(screen.getByLabelText("Password"), "pw");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  const ask = await screen.findByRole("dialog", { name: "Save ops in ARIA Team Vault?" });
  await userEvent.click(within(ask).getByRole("button", { name: "Keep it in Personal instead" }));
  await waitFor(() => expect(commands.saveIdentity).toHaveBeenCalled());
  expect(vi.mocked(commands.saveIdentity).mock.calls[0]?.[0]).toMatchObject({ vault_id: "p", password: "pw" });
});

it("a_saved_identitys_password_names_no_one_and_stays_in_its_vault", async () => {
  // Hosts may already use it: its password is sealed to their readers too, which the confirm can't list.
  useHosts.setState({
    identities: [{ id: "i1", label: "ops", username: "root", auth_type: "password", vault_id: "t1" }] as never,
  });
  vi.mocked(commands.getIdentity).mockResolvedValue({
    id: "i1",
    label: "ops",
    username: "root",
    auth_type: "password",
    key_id: null,
    has_password: true,
  } as never);
  render(<IdentityEditor target={{ id: "i1" }} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.type(await screen.findByLabelText(/New password/), "pw2");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  const ask = await screen.findByRole("dialog", { name: "Save ops in ARIA Team Vault?" });
  expect(within(ask).getByText(encryptedFor(null, "used"))).toBeInTheDocument();
  expect(within(ask).queryByRole("button", { name: "Keep it in Personal instead" })).toBeNull();
});

it("import_from_ssh_asks_first_too", async () => {
  render(<KeysPanel />);
  await userEvent.click(screen.getByRole("button", { name: "Import from ~/.ssh" }));
  const ask = await screen.findByRole("dialog", { name: "Save keys from ~/.ssh in ARIA Team Vault?" });
  expect(commands.importSshDir).not.toHaveBeenCalled();
  await userEvent.click(within(ask).getByRole("button", { name: "Keep it in Personal instead" }));
  await waitFor(() => expect(commands.importSshDir).toHaveBeenCalledWith("p"));
});

it("encrypted_for_reads_as_a_sentence_and_never_guesses", () => {
  expect(encryptedFor([])).toBe("Encrypted for you.");
  expect(encryptedFor(["Priya"])).toBe("Encrypted for Priya and you.");
  expect(encryptedFor(["Priya", "Ben"])).toBe("Encrypted for Priya, Ben and you.");
  // Two different reasons, each said truly (owner R2 F10).
  expect(encryptedFor(null)).toBe(
    "Hopkeel can't confirm this vault's members yet; it will be encrypted for them once it can.",
  );
  expect(encryptedFor(null, "used")).toBe(
    "Who else can open it can't be listed here: it follows who reads the hosts that use it.",
  );
});

it("an_ssh_config_import_into_a_team_vault_asks_once", async () => {
  render(<ImportDialog onClose={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "Import" }));
  const ask = await screen.findByRole("dialog", {
    name: "Save the keys and passwords from this SSH config in ARIA Team Vault?",
  });
  expect(commands.importSshConfig).not.toHaveBeenCalled();
  await userEvent.click(within(ask).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(commands.importSshConfig).toHaveBeenCalledWith("t1", null));
  expect(commands.firstSecret).toHaveBeenCalledTimes(1);
});
