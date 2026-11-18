import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  // Every command the Keychain's panels call resolves to an empty list.
  commands: new Proxy({}, { get: () => async () => [] }),
}));
import { openEditor } from "../../state/ui";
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
