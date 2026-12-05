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
