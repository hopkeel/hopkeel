import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  // Every command the Keychain's panels call resolves to an empty list.
  commands: new Proxy({}, { get: () => async () => [] }),
}));
import { useHosts } from "../../state/hosts";
import { openEditor, useUi } from "../../state/ui";
import { Keychain } from "./Keychain";

it("New identity from the palette switches an open Keychain back to a new identity", async () => {
  render(<Keychain />);
  await userEvent.click(screen.getByRole("tab", { name: /Keys/ }));
  expect(screen.getByRole("tab", { name: /Keys/ })).toHaveAttribute("aria-selected", "true");
  act(() => openEditor("identity"));
  expect(screen.getByRole("tab", { name: /Identities/ })).toHaveAttribute("aria-selected", "true");
  act(() => openEditor("host")); // not the Keychain's editor
  expect(screen.getByRole("tab", { name: /Identities/ })).toHaveAttribute("aria-selected", "true");
});

it("an identity's context menu offers Edit, which opens its editor (A-09)", async () => {
  useHosts.setState({
    identities: [{ id: "i1", label: "ops", username: "root", auth_type: "agent", vault_id: "v" }],
    refresh: async () => {},
  });
  render(<Keychain />);
  fireEvent.contextMenu(await screen.findByRole("button", { name: /ops/ }));
  const menu = await screen.findByRole("menu", { name: "Actions for identity ops" });
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Edit…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
});

it("a member sees New key greyed with the reason when only admins add keys and passwords (owner R2 I2)", async () => {
  const team = { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true };
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ id: "p", name: "Personal", role: "owner" }, team] as never,
    navVault: "t1",
    refresh: async () => {},
  });
  render(<Keychain />);
  await userEvent.click(screen.getByRole("tab", { name: /Keys/ }));
  expect(screen.getByRole("button", { name: "New key" })).toBeDisabled();
  expect(screen.getByText("Only admins can add keys and passwords in this vault.")).toBeInTheDocument();
  // An admin is not held back.
  act(() =>
    useHosts.setState({
      vaults: [
        { id: "p", name: "Personal", role: "owner" },
        { ...team, role: "admin" },
      ] as never,
    }),
  );
  expect(screen.getByRole("button", { name: "New key" })).toBeEnabled();
});
