import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => [
      {
        id: "h1",
        label: "db-1",
        folder: ["prod"],
        hostname: "10.0.0.1",
        port: 22,
        tags: [],
        chain_labels: [],
        username: "root",
        identity: null,
        auth: null,
        terminal: null,
      },
      {
        id: "h2",
        label: "web",
        folder: ["staging"],
        hostname: "10.0.0.2",
        port: 22,
        tags: [],
        chain_labels: [],
        username: null,
        identity: null,
        auth: null,
        terminal: null,
      },
    ]),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v1", name: "personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    getFolderSettings: vi.fn(async () => ({
      identity: null,
      jump: null,
      env: null,
      startup_snippet: null,
      terminal: null,
    })),
    moveHost: vi.fn(async () => null),
    moveFolder: vi.fn(async () => null),
    exportSshConfig: vi.fn(async () => ({
      written: 2,
      skipped: [
        { name: "bad", label: "bad", folder: ["prod"], message: "a value has a control character or a double quote" },
      ],
      warnings: [{ name: "prod-db-1", label: "db-1", folder: ["prod"], message: "Proxy not exported: socks5 px:1080" }],
    })),
  },
}));
const save = vi.hoisted(() => vi.fn(async (): Promise<string | null> => "/home/me/config"));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save }));
import { commands } from "../../bindings";
import { openEditor, showEditor, useUi } from "../../state/ui";
import { HostsTab } from "./HostsTab";

beforeEach(() => vi.mocked(commands.moveHost).mockClear());

it("drag host onto folder calls moveHost", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^db-1\b/ });
  const target = screen.getByRole("treeitem", { name: /^staging/ });
  fireEvent.dragStart(row);
  fireEvent.dragOver(target);
  fireEvent.drop(target);
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", ["staging"]));
});

it("rail cards follow the clicked host, and a multi-selection shows the hint", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  expect(await screen.findByText("Select a host to see its details")).toBeInTheDocument();
  fireEvent.click(await screen.findByRole("row", { name: /^db-1\b/ }));
  expect(screen.getByRole("row", { name: /^db-1\b/ })).toHaveAttribute("aria-current", "true");
  const aside = screen.getByRole("complementary", { name: "Rail" });
  expect(within(aside).getByText("10.0.0.1:22")).toBeInTheDocument();
  expect(within(aside).getAllByText("root")[0]).toBeInTheDocument();
  fireEvent.click(screen.getByRole("checkbox", { name: "Select db-1" }));
  // Once rows are checked the selection is what the rail shows, so no row stays "current".
  expect(screen.getByRole("row", { name: /^db-1\b/ })).not.toHaveAttribute("aria-current");
  fireEvent.click(screen.getByRole("checkbox", { name: "Select web" }));
  expect(within(aside).getByText("Select a host to see its details")).toBeInTheDocument();
});

it("filtering the clicked host out of the list clears the rail's host", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("row", { name: /^db-1\b/ }));
  const aside = screen.getByRole("complementary", { name: "Rail" });
  expect(within(aside).getByText("10.0.0.1:22")).toBeInTheDocument();
  fireEvent.change(screen.getByRole("searchbox", { name: "Filter hosts" }), { target: { value: "web" } });
  expect(within(aside).getByText("Select a host to see its details")).toBeInTheDocument();
});

it("New host from the palette opens the host editor", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  act(() => openEditor("host"));
  // The flyover lives in Shell; HostsTab hands it the folder open here.
  expect(useUi.getState().editor).toEqual({ kind: "host", id: null, folder: [] });
  act(() => showEditor(null));
});

// Second pass B-M7: editing an existing host from the palette always targets ROOT (the host's own folder is loaded),
// so the same host opened from the list is the same target and never raises a needless discard prompt.
it("Edit host from the palette targets the root folder whatever folder is open", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("treeitem", { name: /^staging/ }));
  act(() => openEditor("host", "h1"));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  act(() => showEditor(null));
});

it("a host the list forgot stays forgotten: filter out and back, or leave the folder and return", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const aside = screen.getByRole("complementary", { name: "Rail" });
  const filter = screen.getByRole("searchbox", { name: "Filter hosts" });
  fireEvent.click(await screen.findByRole("row", { name: /^db-1\b/ }));
  fireEvent.change(filter, { target: { value: "web" } });
  fireEvent.change(filter, { target: { value: "" } });
  expect(screen.getByRole("row", { name: /^db-1\b/ })).not.toHaveAttribute("aria-current");
  expect(within(aside).getByText("Select a host to see its details")).toBeInTheDocument();

  fireEvent.click(screen.getByRole("row", { name: /^db-1\b/ }));
  expect(within(aside).getByText("10.0.0.1:22")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("treeitem", { name: /^staging/ }));
  fireEvent.click(screen.getByRole("button", { name: "personal" }));
  expect(await screen.findByRole("row", { name: /^db-1\b/ })).not.toHaveAttribute("aria-current");
  expect(within(aside).getByText("Select a host to see its details")).toBeInTheDocument();
});

it("Run on selected hosts acts on what is still checked: a filter or folder change forgets the rest", async () => {
  const { useRuns } = await import("../snippets/runs");
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("checkbox", { name: "Select db-1" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Select web" }));
  expect(useRuns.getState().selected).toEqual(["h1", "h2"]);
  fireEvent.click(screen.getByRole("button", { name: "Run snippet…" }));
  expect(useRuns.getState().dialog?.hostIds).toEqual(["h1", "h2"]);
  act(() => useRuns.setState({ dialog: null }));
  fireEvent.change(screen.getByRole("searchbox", { name: "Filter hosts" }), { target: { value: "web" } });
  expect(useRuns.getState().selected).toEqual(["h2"]);
  fireEvent.click(screen.getByRole("treeitem", { name: /^staging/ }));
  expect(useRuns.getState().selected).toEqual([]);
});

it("Move folder… offers neither the folder, its subfolders nor its parent, and moves to the top level", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("treeitem", { name: /^staging/ }));
  fireEvent.click(screen.getByRole("button", { name: "Move folder…" }));
  const offered = [...document.querySelectorAll("#ask-options option")].map((o) => o.getAttribute("value"));
  expect(offered).toEqual(["prod"]);
  fireEvent.click(screen.getByRole("button", { name: "Move" }));
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith(["staging"], []));
});

it("Export to ssh_config… (selection bar and palette) saves the checked hosts and shows the result inline", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("checkbox", { name: "Select db-1" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Select web" }));
  // Palette path: the same dialog, from the checked hosts.
  act(() => openEditor("export"));
  fireEvent.click(await screen.findByRole("button", { name: "Choose file…" }));
  await waitFor(() => expect(commands.exportSshConfig).toHaveBeenCalledWith(["h1", "h2"], "/home/me/config"));
  const status = await screen.findByRole("status");
  expect(status).toHaveTextContent("Wrote 2 hosts.");
  expect(status).toHaveTextContent("a value has a control character or a double quote");
  expect(status).toHaveTextContent("Proxy not exported: socks5 px:1080");
  expect(status).toHaveTextContent("prod-db-1 (prod / db-1)");
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  // Selection bar path; cancelling the save dialog writes nothing.
  vi.mocked(commands.exportSshConfig).mockClear();
  save.mockResolvedValueOnce(null);
  fireEvent.click(screen.getByRole("button", { name: "Export to ssh_config…" }));
  fireEvent.click(await screen.findByRole("button", { name: "Choose file…" }));
  await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
  expect(commands.exportSshConfig).not.toHaveBeenCalled();
});
