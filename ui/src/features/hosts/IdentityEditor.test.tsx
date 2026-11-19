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
  },
}));
import { commands } from "../../bindings";
import { IdentityEditor } from "./IdentityEditor";

it("IdentityEditor never renders password value", async () => {
  render(<IdentityEditor identityId="i1" onDone={() => {}} />);
  const pw = await screen.findByLabelText(/new password/i);
  expect(pw).toHaveAttribute("type", "password");
  expect(pw).toHaveValue("");
  expect(screen.getByText(/password saved/i)).toBeInTheDocument();
  await userEvent.type(pw, "hunter2");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveIdentity).toHaveBeenCalledWith(expect.objectContaining({ password: "hunter2" })),
  );
  await waitFor(() => expect(pw).toHaveValue(""));
});

it("IdentityEditor clears a pasted key when the selected identity changes", async () => {
  const { rerender } = render(<IdentityEditor identityId={null} onDone={() => {}} />);
  await userEvent.click(screen.getByLabelText("Import file or paste"));
  await userEvent.type(screen.getByLabelText("Paste a private key"), "-----BEGIN KEY");
  rerender(<IdentityEditor identityId="i1" onDone={() => {}} />);
  await screen.findByDisplayValue("root");
  rerender(<IdentityEditor identityId={null} onDone={() => {}} />);
  await userEvent.click(screen.getByLabelText("Import file or paste"));
  expect(screen.getByLabelText("Paste a private key")).toHaveValue("");
});

it("IdentityEditor saves the none type with no secret fields", async () => {
  render(<IdentityEditor identityId={null} onDone={() => {}} />);
  await userEvent.type(await screen.findByLabelText("Name"), "Lab");
  await userEvent.type(screen.getByLabelText("Username"), "open");
  await userEvent.click(screen.getByRole("radio", { name: /None \(username only\)/ }));
  expect(document.querySelector("input[type=password], textarea")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: /create identity/i }));
  await waitFor(() =>
    expect(commands.saveIdentity).toHaveBeenLastCalledWith({
      id: null,
      label: "Lab",
      username: "open",
      auth_type: "none",
      password: null,
      key_id: null,
    }),
  );
});
