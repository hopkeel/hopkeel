import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

const rows = [{ id: "kh1", host: "h.example", port: 2222, key_type: "ssh-ed25519", fingerprint: "SHA256:abc" }];
const listKnownHosts = vi.fn(async () => rows.slice());
const deleteKnownHost = vi.fn(async (_id: string) => {
  rows.length = 0;
});
vi.mock("../../bindings", () => ({
  commands: { listKnownHosts: () => listKnownHosts(), deleteKnownHost: (id: string) => deleteKnownHost(id) },
}));
import { KnownHostsPanel } from "./KnownHostsPanel";

it("lists saved host keys and deletes one after confirming", async () => {
  render(<KnownHostsPanel />);
  const row = await screen.findByRole("row", { name: /h\.example/ });
  expect(within(row).getByText("SHA256:abc")).toBeInTheDocument();
  expect(within(row).getByText("2222")).toBeInTheDocument();
  await userEvent.click(within(row).getByRole("button", { name: "Delete…" }));
  expect(deleteKnownHost).not.toHaveBeenCalled();
  await userEvent.click(await screen.findByRole("button", { name: "Forget key" }));
  expect(deleteKnownHost).toHaveBeenCalledWith("kh1");
  expect(await screen.findByText(/No saved host keys/)).toBeInTheDocument();
});

it("a known host's context menu offers Delete…, from a right-click or Shift+F10 on its button (A-09)", async () => {
  rows.splice(0, rows.length, { id: "kh2", host: "k.example", port: 22, key_type: "ssh-ed25519", fingerprint: "x" });
  render(<KnownHostsPanel />);
  const row = await screen.findByRole("row", { name: "k.example" });
  fireEvent.contextMenu(row);
  const menu = await screen.findByRole("menu", { name: "Actions for k.example" });
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Delete…"]);
  await userEvent.keyboard("{Escape}");
  within(row).getByRole("button", { name: "Delete…" }).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete…" }));
  expect(await screen.findByRole("button", { name: "Forget key" })).toBeInTheDocument();
});
