import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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
  expect(toastTexts()).toEqual(["Removed the key for h.example:2222"]);
});

it("a key that can't be forgotten says so in a toast and keeps the confirm open", async () => {
  rows.splice(0, rows.length, { id: "kh3", host: "m.example", port: 22, key_type: "ssh-ed25519", fingerprint: "y" });
  deleteKnownHost.mockRejectedValueOnce({ kind: "Io", message: "disk full", details: null });
  render(<KnownHostsPanel />);
  const row = await screen.findByRole("row", { name: /m\.example/ });
  await userEvent.click(within(row).getByRole("button", { name: "Delete…" }));
  await userEvent.click(await screen.findByRole("button", { name: "Forget key" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  expect(toastTexts()).toEqual([expect.stringMatching(/^Couldn't remove the key for m\.example.*: disk full$/)]);
  rows.length = 0;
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

it("a saved host key's menu edits the one host it belongs to", async () => {
  const { useHosts } = await import("../../state/hosts");
  const { useUi } = await import("../../state/ui");
  const { host } = await import("../../extensions/testManifest");
  useHosts.setState({
    hosts: [host({ id: "h1", label: "db", hostname: "db.example.com", port: 22 })],
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
    navVault: null,
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  rows.splice(
    0,
    rows.length,
    { id: "a", host: "db.example.com", port: 22, key_type: "ssh-ed25519", fingerprint: "x" },
    { id: "b", host: "other.example.com", port: 2222, key_type: "ssh-ed25519", fingerprint: "y" },
  );
  render(<KnownHostsPanel />);
  fireEvent.contextMenu(await screen.findByRole("row", { name: "db.example.com" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host db…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  fireEvent.contextMenu(screen.getByRole("row", { name: "other.example.com:2222" }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).queryByRole("menuitem", { name: /^Edit host/ })).toBeNull();
});
