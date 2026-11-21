import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    getIdentity: vi.fn(async () => ({
      id: "i-team",
      label: "team-id",
      username: "deploy",
      auth_type: "key",
      key_id: null,
      has_password: false,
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
import { useHosts } from "../../state/hosts";
import { IdentityEditor } from "../hosts/IdentityEditor";
import { RouteSection } from "../hosts/RouteSection";

const TEAM = {
  id: "t1",
  name: "Platform team",
  remote: null,
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
};
const h = (id: string, label: string, vault_id: string): HostSummary =>
  ({
    id,
    label,
    hostname: `${label}.x`,
    port: 22,
    username: null,
    folder: [],
    tags: [],
    chain_labels: [],
    chain_ids: [],
    vault_id,
  }) as never;
const key = (id: string, label: string, vault_id: string) => ({
  id,
  label,
  key_type: "ssh-ed25519",
  fingerprint: "SHA256:x",
  has_passphrase: false,
  vault_id,
  used_by: [],
  hosts: 0,
  created: "2026-01-01",
});

beforeEach(() => {
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ ...TEAM, id: "p", name: "Personal", role: "owner" }, TEAM] as never,
    navVault: null,
    hosts: [h("hp", "personal-box", "p"), h("ht", "team-box", "t1")],
    keys: [key("kp", "personal-key", "p"), key("kt", "team-key", "t1")] as never,
    identities: [{ id: "i-team", vault_id: "t1", label: "team-id", username: "deploy", auth_type: "key" }],
  });
});

it("a team host's jump picker lists only team hosts", async () => {
  render(
    <RouteSection value={[]} inherited={null} vaultId="t1" dest={{ label: "x", address: "y" }} onChange={() => {}} />,
  );
  await userEvent.click(screen.getByRole("button", { name: "Add jump host" }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).getByText("team-box")).toBeInTheDocument();
  expect(within(menu).queryByText("personal-box")).toBeNull();
});

it("a personal host's jump picker lists only personal hosts", async () => {
  render(
    <RouteSection value={[]} inherited={null} vaultId="p" dest={{ label: "x", address: "y" }} onChange={() => {}} />,
  );
  await userEvent.click(screen.getByRole("button", { name: "Add jump host" }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).getByText("personal-box")).toBeInTheDocument();
  expect(within(menu).queryByText("team-box")).toBeNull();
});

it("a team identity's key picker lists only team keys", async () => {
  render(<IdentityEditor target={{ id: "i-team" }} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.click(await screen.findByRole("radio", { name: /Saved key|Use a saved key/ }));
  const pick = screen.getByLabelText("Saved key");
  const opts = within(pick)
    .getAllByRole("option")
    .map((o) => o.textContent);
  expect(opts.join("|")).toContain("team-key");
  expect(opts.join("|")).not.toContain("personal-key");
});
