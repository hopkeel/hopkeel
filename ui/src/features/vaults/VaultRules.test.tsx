// Owner R2 I1/I2 and the sign-in warning: Vault settings' colour (device-local), "Ask before sending changes"
// (device-local), "Only admins can add, change or remove keys and passwords" (team rule, admins only), and the credential helper note.
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { VaultSettingsDto, VaultSummaryDto } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    vaultSettings: vi.fn(),
    setSendReview: vi.fn(async () => null),
    setAdminOnlySecrets: vi.fn(async () => null),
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
import { useSettings } from "../../state/tabs";
import { VaultSettings } from "./VaultSettings";

const settings = (over: Partial<VaultSettingsDto> = {}): VaultSettingsDto => ({
  id: "t1",
  name: "ARIA Team Vault",
  url: "git@gitlab.example.com:aria/vault.git",
  auth: { type: "Agent" },
  ca_pem: null,
  paused: false,
  can_rename: true,
  format: "1",
  ask_before_sending: false,
  prefs_error: null,
  ...over,
});
const vault = (over: Partial<VaultSummaryDto> = {}) =>
  ({
    id: "t1",
    name: "ARIA Team Vault",
    remote: "git@gitlab.example.com:aria/vault.git",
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
    ...over,
  }) satisfies VaultSummaryDto;

beforeEach(() => {
  vi.clearAllMocks();
  useSettings.setState({ vaultColours: { t1: "#c4b5fd" } });
  useHosts.setState({ vaults: [vault()] });
});

it("colour_and_sending_rules_admin_view", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings());
  render(<VaultSettings vault={vault()} />);
  const colour = await screen.findByRole("radiogroup", { name: "Dot colour" });
  expect(within(colour).getByRole("radio", { name: "Violet" })).toBeChecked();
  await userEvent.click(within(colour).getByRole("radio", { name: "Sky" }));
  expect(useSettings.getState().vaultColours.t1).toBe("#7dd3fc");
  const ask = screen.getByRole("switch", { name: "Ask before sending changes" });
  expect(ask).toHaveAttribute("aria-checked", "false");
  expect(
    screen.getByText("Other changes wait in the Sync center too. Keys and passwords always wait."),
  ).toBeInTheDocument();
  await userEvent.click(ask);
  expect(commands.setSendReview).toHaveBeenCalledWith("t1", true);
  const admin = screen.getByRole("switch", { name: "Only admins can add, change or remove keys and passwords" });
  expect(admin).toBeEnabled();
  await userEvent.click(admin);
  expect(commands.setAdminOnlySecrets).toHaveBeenCalledWith("t1", true);
});

it("admin_sees_an_update_for_a_v1_rule_and_one_click_writes_the_strict_form", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings());
  render(<VaultSettings vault={vault({ admin_only_secrets: true, admin_only_outdated: true })} />);
  const up = await screen.findByRole("button", {
    name: "Update this rule to cover changing and removing credentials too",
  });
  await userEvent.click(up);
  expect(commands.setAdminOnlySecrets).toHaveBeenCalledWith("t1", true);
});

it("member_sees_the_admin_rule_greyed_with_the_reason", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings({ can_rename: false }));
  render(<VaultSettings vault={vault({ role: "member", admin_only_secrets: true })} />);
  const admin = await screen.findByRole("switch", { name: "Only admins can add, change or remove keys and passwords" });
  expect(admin).toBeDisabled();
  expect(admin).toHaveAttribute("aria-checked", "true");
  expect(screen.getByText("Only admins can change this.")).toBeInTheDocument();
});

it("credential_helper_sync_says_background_sync_cant_use_it", async () => {
  vi.mocked(commands.vaultSettings).mockResolvedValue(
    settings({ url: "https://git.example.com/aria/vault.git", auth: { type: "CredentialHelper" } }),
  );
  render(<VaultSettings vault={vault({ helper_sign_in: true })} />);
  expect(
    await screen.findByText("Background sync can't use your git credential helper. Add a token here."),
  ).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Add a token…" }));
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Change sign-in" })).toBeInTheDocument());
});

it("unreadable_device_choices_are_said_and_ask_before_sending_shows_on", async () => {
  const why =
    "This device's vault choices can't be read (x). Until vault-prefs.toml is fixed or removed, every change waits in the Sync center.";
  vi.mocked(commands.vaultSettings).mockResolvedValue(settings({ ask_before_sending: true, prefs_error: why }));
  render(<VaultSettings vault={vault()} />);
  expect(await screen.findByText(why)).toHaveAttribute("role", "alert");
  expect(screen.getByRole("switch", { name: "Ask before sending changes" })).toHaveAttribute("aria-checked", "true");
});
