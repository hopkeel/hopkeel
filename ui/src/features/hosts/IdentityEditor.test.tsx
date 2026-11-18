import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    getIdentity: vi.fn(async () => ({ id: "i1", label: "db", username: "root", auth_type: "password", key_id: null, has_password: true })),
    saveIdentity: vi.fn(async () => "i1"),
    listHosts: vi.fn(async () => []), listViews: vi.fn(async () => []), recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []), listKeys: vi.fn(async () => []), vaultLoadErrors: vi.fn(async () => []),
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
  await userEvent.click(screen.getByRole("button", { name: /save/i }));
  await waitFor(() => expect(commands.saveIdentity).toHaveBeenCalledWith(expect.objectContaining({ password: "hunter2" })));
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
