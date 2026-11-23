import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    getIdentity: vi.fn(async () => ({
      id: "i1",
      label: "db",
      username: "root",
      auth_type: "password",
      key_id: null,
      has_password: true,
    })),
    saveIdentity: vi.fn(async () => "i1"),
    totpCode: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
    listVaults: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { IdentityEditor } from "./IdentityEditor";

it("IdentityEditor never renders password value", async () => {
  render(<IdentityEditor target={{ id: "i1" }} onClose={() => {}} onSaved={() => {}} />);
  const pw = await screen.findByLabelText(/new password/i);
  expect(pw).toHaveAttribute("type", "password");
  expect(pw).toHaveValue("");
  expect(screen.getByText(/password saved/i)).toBeInTheDocument();
  await userEvent.type(pw, "hunter2");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveIdentity).toHaveBeenCalledWith(expect.objectContaining({ password: "hunter2" }), null),
  );
  await waitFor(() => expect(pw).toHaveValue(""));
});

it("IdentityEditor saves the none type with no secret fields", async () => {
  render(<IdentityEditor target={{ id: null }} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.type(await screen.findByLabelText("Name"), "Lab");
  await userEvent.type(screen.getByLabelText("Username"), "open");
  await userEvent.click(screen.getByRole("radio", { name: /None \(username only\)/ }));
  expect(document.querySelector("input[type=password], textarea")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveIdentity).toHaveBeenLastCalledWith(
      {
        id: null,
        vault_id: "v",
        label: "Lab",
        username: "open",
        auth_type: "none",
        password: null,
        key_id: null,
      },
      null,
    ),
  );
});

it("a member can't change a password or make a key when only admins change keys and passwords", async () => {
  useHosts.setState({
    vaults: [
      { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true },
    ] as never,
    identities: [{ id: "i1", label: "db", username: "root", auth_type: "password", vault_id: "t1" }],
  });
  render(<IdentityEditor target={{ id: "i1" }} onClose={() => {}} onSaved={() => {}} />);
  const pw = await screen.findByLabelText(/new password/i);
  expect(pw).toBeDisabled();
  expect(pw).toHaveAccessibleDescription("Only admins can add, change or remove keys and passwords in this vault.");
  // Switching away from a saved password would drop it.
  expect(screen.getByRole("radio", { name: /^SSH key/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: /^SSH agent/ })).toBeDisabled();
  useHosts.setState({ vaults: [], identities: [] });
});

it("a member can choose a saved key but not make one when only admins change keys and passwords", async () => {
  vi.mocked(commands.getIdentity).mockResolvedValueOnce({
    id: "i2",
    label: "ops",
    username: "root",
    auth_type: "key",
    key_id: null,
    has_password: false,
  });
  useHosts.setState({
    vaults: [
      { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true },
    ] as never,
    identities: [{ id: "i2", label: "ops", username: "root", auth_type: "key", vault_id: "t1" }],
  });
  render(<IdentityEditor target={{ id: "i2" }} onClose={() => {}} onSaved={() => {}} />);
  expect(await screen.findByRole("radio", { name: "Generate new" })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "Import file or paste" })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "Use a saved key" })).toBeEnabled();
  useHosts.setState({ vaults: [], identities: [] });
});
