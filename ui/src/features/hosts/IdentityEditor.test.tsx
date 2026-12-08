import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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
  await waitFor(() => expect(toastTexts()).toContain("Saved Lab"));
});

it("IdentityEditor says Saving… (disabled) until the save settles; a failure keeps the form and toasts", async () => {
  let fail: (e: unknown) => void = () => {};
  vi.mocked(commands.saveIdentity).mockImplementationOnce(() => new Promise((_, r) => (fail = r)));
  render(<IdentityEditor target={{ id: null }} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.type(await screen.findByLabelText("Name"), "Lab");
  await userEvent.type(screen.getByLabelText("Username"), "open");
  await userEvent.click(screen.getByRole("radio", { name: /None \(username only\)/ }));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled());
  fail({ kind: "Io", message: "vault is read-only", details: null });
  await waitFor(() => expect(screen.getByRole("button", { name: "Save" })).toBeEnabled());
  expect(screen.getByLabelText("Name")).toHaveValue("Lab");
  expect(toastTexts()).toEqual(["Couldn't save Lab: vault is read-only"]);
});
