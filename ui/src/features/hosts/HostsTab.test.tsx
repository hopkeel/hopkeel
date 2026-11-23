import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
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
        chain_ids: [],
        vault_id: "v",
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
        chain_ids: [],
        vault_id: "v",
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
    listVaults: vi.fn(async () => []),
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
    renameFolder: vi.fn(async () => null),
    checkFolderName: vi.fn(async (n: string) =>
      n === "aux"
        ? Promise.reject({
            kind: "InvalidInput",
            message: 'The folder name "aux" is a name Windows reserves.',
            details: null,
          })
        : null,
    ),
    checkNewFolder: vi.fn(async (_v: string, p: string[]) =>
      p.join("/") === "staging/Prod"
        ? Promise.reject({ kind: "Conflict", message: "staging/Prod already exists as staging/prod", details: null })
        : p.includes("aux")
          ? Promise.reject({
              kind: "InvalidInput",
              message: 'The folder name "aux" is a name Windows reserves.',
              details: null,
            })
          : null,
    ),
    deleteFolder: vi.fn(async () => null),
    deleteHost: vi.fn(async () => null),
    deleteHosts: vi.fn(async () => null),
    copyEntries: vi.fn(async () => null),
    adminOnlyProbe: vi.fn(async () => null),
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
import { useHosts } from "../../state/hosts";
import { openEditor, showEditor, useUi } from "../../state/ui";
import { HostsTab } from "./HostsTab";

beforeEach(() => {
  vi.mocked(commands.moveHost).mockClear();
  vi.mocked(commands.moveFolder).mockClear();
  vi.mocked(commands.copyEntries).mockClear();
});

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
  expect(useUi.getState().editor).toEqual({ kind: "host", id: null, folder: [], vaultId: "v1" });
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

// Cut / Copy / Paste replaces Move folder… and Move to… (P81, P82).
const tree = (name: string) => screen.getByRole("treeitem", { name: new RegExp(`^${name}\\b`) });
const menuItems = async () =>
  within(await screen.findByRole("menu"))
    .getAllByRole("menuitem")
    .map((i) => i.textContent);
const press = (el: HTMLElement, keys: string) => {
  el.focus();
  return userEvent.keyboard(keys);
};

// Owner R3 brought Move to… back as the picker between vaults (board OwnerCopyMove); no Move folder… button.
it("no Move folder… button remains", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("treeitem", { name: /^staging/ }));
  expect(screen.queryByRole("button", { name: "Move folder…" })).toBeNull();
});

it("a folder's menu has Cut and Copy; Paste appears only once something is marked, never on the cut folder", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("staging"));
  expect(await menuItems()).toEqual([
    "New folder…",
    "RenameF2",
    "CutCtrl+X",
    "CopyCtrl+C",
    "Copy to…",
    "Move to…",
    "Folder settings…",
    "Delete…Del",
  ]);
  const cut = screen.getByRole("menuitem", { name: "Cut" });
  expect(cut).toHaveAttribute("aria-keyshortcuts", "Control+X");
  await userEvent.click(cut);
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(tree("staging")).toHaveAttribute("data-cut", "true");
  // Never Paste on the cut folder itself.
  fireEvent.contextMenu(tree("staging"));
  expect(await menuItems()).toEqual([
    "New folder…",
    "RenameF2",
    "CutCtrl+X",
    "CopyCtrl+C",
    "Copy to…",
    "Move to…",
    "Folder settings…",
    "Delete…Del",
  ]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.contextMenu(tree("prod"));
  expect(await menuItems()).toEqual([
    "New folder…",
    "RenameF2",
    "CutCtrl+X",
    "CopyCtrl+C",
    "PasteCtrl+V",
    "Copy to…",
    "Move to…",
    "Folder settings…",
    "Delete…Del",
  ]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Paste" }));
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("v1", ["staging"], ["prod"]));
  // Cut-paste clears the clipboard.
  await waitFor(() => expect(tree("staging")).not.toHaveAttribute("data-cut"));
});

it("the blank tree area offers New folder…, and Paste (to the top level) only while something is marked", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^db-1\b/ });
  const blank = screen.getByRole("navigation", { name: "Folders" });
  fireEvent.contextMenu(blank);
  expect(await menuItems()).toEqual(["New folder…"]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await press(row, "{Control>}x{/Control}");
  fireEvent.contextMenu(blank);
  expect(await menuItems()).toEqual(["New folder…", "PasteCtrl+V"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Paste" }));
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", []));
});

it("Cut dims the item with a description until Esc clears it", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^db-1\b/ });
  await press(row, "{Control>}x{/Control}");
  expect(row).toHaveAttribute("data-cut", "true");
  expect(row).toHaveAttribute("aria-description", "Cut — paste to move");
  await userEvent.keyboard("{Escape}");
  expect(row).not.toHaveAttribute("data-cut");
  await press(tree("staging"), "{Control>}x{/Control}");
  expect(tree("staging")).toHaveAttribute("aria-description", "Cut — paste to move");
  await userEvent.keyboard("{Escape}");
  expect(tree("staging")).not.toHaveAttribute("aria-description");
});

it("a host row's menu pastes into that host's folder, and is hidden on the cut host itself", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const db = await screen.findByRole("row", { name: /^db-1\b/ });
  await press(db, "{Control>}x{/Control}");
  fireEvent.contextMenu(db);
  expect(await menuItems()).not.toContain("PasteCtrl+V");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.contextMenu(screen.getByRole("row", { name: /^web\b/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Paste" }));
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", ["staging"]));
});

it("multi-select Copy says how many; Paste copies them and the clipboard stays for another copy", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("checkbox", { name: "Select db-1" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Select web" }));
  fireEvent.contextMenu(screen.getByRole("row", { name: /^web\b/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Copy 2 hosts" }));
  expect(screen.getByText("2 hosts copied")).toHaveAttribute("role", "status");
  await press(tree("prod"), "{Control>}v{/Control}");
  await waitFor(() => expect(commands.copyEntries).toHaveBeenCalledWith("v1", ["h1", "h2"], [], ["prod"]));
  expect(screen.getByText("2 hosts copied")).toBeInTheDocument();
  await press(tree("prod"), "{Control>}v{/Control}");
  await waitFor(() => expect(commands.copyEntries).toHaveBeenCalledTimes(2));
});

it("a folder copied onto itself is refused inline", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("prod"), "{Control>}c{/Control}");
  expect(screen.getByText("1 folder copied")).toBeInTheDocument();
  await userEvent.keyboard("{Control>}v{/Control}");
  expect(screen.getByRole("alert")).toHaveTextContent("Can't paste prod into prod — that's inside it.");
  expect(commands.copyEntries).not.toHaveBeenCalled();
});

it("a cut folder that would land on a same-named folder is refused inline (P82)", async () => {
  const base = await commands.listHosts();
  const extra = { ...base[0], id: "h3", label: "cache", folder: ["staging", "prod"] } as (typeof base)[number];
  vi.mocked(commands.listHosts).mockResolvedValue([...base, extra]);
  try {
    render(<HostsTab onOpenTool={() => {}} />);
    await screen.findByRole("row", { name: /^cache\b/ });
    const prod = screen.getAllByRole("treeitem", { name: /^prod\b/ })[0];
    if (!prod) throw new Error("no prod folder");
    await press(prod, "{Control>}x{/Control}");
    await press(tree("staging"), "{Control>}v{/Control}");
    expect(screen.getByRole("alert")).toHaveTextContent("staging already has a folder named prod.");
    expect(commands.moveFolder).not.toHaveBeenCalled();
  } finally {
    vi.mocked(commands.listHosts).mockResolvedValue(base);
  }
});

it("the shortcuts never fire from an input or over selected text", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^db-1\b/ });
  await press(screen.getByRole("searchbox", { name: "Filter hosts" }), "{Control>}x{/Control}");
  await press(screen.getByRole("checkbox", { name: "Select db-1" }), "{Control>}c{/Control}");
  expect(row).not.toHaveAttribute("data-cut");
  expect(screen.queryByText(/copied/)).toBeNull();
  const sel = vi.spyOn(window, "getSelection").mockReturnValue({ isCollapsed: false } as Selection);
  await press(row, "{Control>}x{/Control}");
  sel.mockRestore();
  expect(row).not.toHaveAttribute("data-cut");
});

it("a lock, or the marked host leaving the vault, clears the clipboard", async () => {
  const base = await commands.listHosts();
  render(<HostsTab onOpenTool={() => {}} />);
  await press(await screen.findByRole("row", { name: /^db-1\b/ }), "{Control>}c{/Control}");
  expect(screen.getByText("1 host copied")).toBeInTheDocument();
  act(() => useUi.setState((s) => ({ locks: s.locks + 1 })));
  expect(screen.queryByText("1 host copied")).toBeNull();
  await press(screen.getByRole("row", { name: /^db-1\b/ }), "{Control>}c{/Control}");
  vi.mocked(commands.listHosts).mockResolvedValue(base.filter((h) => h.id !== "h1"));
  try {
    await act(() => useHosts.getState().refresh());
    expect(screen.queryByText("1 host copied")).toBeNull();
  } finally {
    vi.mocked(commands.listHosts).mockResolvedValue(base);
  }
});

it("Ctrl+V on an item that is not a folder (Recent) pastes to the top level", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await press(await screen.findByRole("row", { name: /^db-1\b/ }), "{Control>}x{/Control}");
  await press(tree("Recent"), "{Control>}v{/Control}");
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", []));
});

// P87: Cut, Copy and Paste are palette commands too, on the Hosts tab's selection, hidden when they can't work.
it("the palette's Cut, Copy and Paste act on the Hosts tab's selection and are hidden when they can't work", async () => {
  const { listCommands } = await import("../palette/commands");
  const cmd = (title: string) => listCommands().find((c) => c.title === title);
  useUi.setState({ active: "hosts" });
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  // Nothing selected, nothing marked: none of them.
  expect([cmd("Cut"), cmd("Copy"), cmd("Paste")]).toEqual([undefined, undefined, undefined]);
  fireEvent.click(screen.getByRole("row", { name: /^db-1\b/ }));
  expect(cmd("Cut")?.shortcut).toBe("Ctrl+X");
  expect(cmd("Copy")?.shortcut).toBe("Ctrl+C");
  act(() => void cmd("Cut")?.run());
  expect(screen.getByRole("row", { name: /^db-1\b/ })).toHaveAttribute("data-cut", "true");
  // Into the folder open in the tab (here the top level).
  expect(cmd("Paste")?.shortcut).toBe("Ctrl+V");
  await act(async () => cmd("Paste")?.run());
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", []));
  // Another tab is active: hidden.
  act(() => useUi.setState({ active: "other" }));
  expect(cmd("Copy")).toBeUndefined();
  act(() => useUi.setState({ active: "hosts" }));
});

it("two menus are never open at once: a right-click closes the open ⋯ or tree menu first", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const db = await screen.findByRole("row", { name: /^db-1\b/ });
  await press(db, "{Control>}x{/Control}");
  const menus = () =>
    screen.queryAllByRole("menu").filter((m) => !m.closest("[data-closed]") && !m.hasAttribute("data-closed"));
  // ⋯ on db-1, then a right-click on web: only web's menu, at the pointer.
  await userEvent.click(screen.getByRole("button", { name: "Actions for db-1" }));
  await screen.findByRole("menu");
  fireEvent.contextMenu(screen.getByRole("row", { name: /^web\b/ }), { clientX: 300, clientY: 200 });
  await waitFor(() => expect(menus()).toHaveLength(1));
  expect(within(menus()[0]!).getByRole("menuitem", { name: "Paste" })).toBeInTheDocument();
  // A folder's menu while the row menu is open: only the folder's.
  fireEvent.contextMenu(tree("prod"));
  await waitFor(() => expect(menus()).toHaveLength(1));
  expect(menus()[0]).toHaveAttribute("aria-label", "Actions for folder prod");
  // And back: the row's menu closes the folder's.
  fireEvent.contextMenu(screen.getByRole("row", { name: /^web\b/ }));
  await waitFor(() => expect(menus()).toHaveLength(1));
  expect(menus()[0]).not.toHaveAttribute("aria-label", "Actions for folder prod");
});

it("a right-click that lands on an open menu's backdrop opens the menu of the row under the pointer", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const db = await screen.findByRole("row", { name: /^db-1\b/ });
  await press(db, "{Control>}x{/Control}");
  await userEvent.click(screen.getByRole("button", { name: "Actions for db-1" }));
  await screen.findByRole("menu");
  const backdrop = document.querySelector("[role=presentation][data-base-ui-inert]");
  expect(backdrop).not.toBeNull();
  const web = screen.getByRole("row", { name: /^web\b/ });
  // jsdom has no hit testing: the backdrop is on top, the web row below it.
  document.elementsFromPoint = () => [backdrop as Element, web];
  try {
    fireEvent.contextMenu(backdrop as Element, { clientX: 300, clientY: 200 });
    // db-1 is cut, so only web's menu offers Paste.
    expect(await screen.findByRole("menuitem", { name: "Paste" })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getAllByRole("menu").filter((m) => !m.hasAttribute("data-closed"))).toHaveLength(1),
    );
  } finally {
    // @ts-expect-error -- jsdom has no elementsFromPoint; remove the stub so other tests see jsdom as it is
    delete document.elementsFromPoint;
  }
});

// A-09: the folder menu (New folder…, Rename, Folder settings…, Delete…) and the host row menu, by mouse and keys.
it("a folder's menu opens from Shift+F10 at the focused folder, its first item focused", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("staging"), "{Shift>}{F10}{/Shift}");
  const menu = await screen.findByRole("menu", { name: "Actions for folder staging" });
  await waitFor(() => expect(within(menu).getByRole("menuitem", { name: "New folder…" })).toHaveFocus());
});

it("New folder… from a folder's menu creates inside that folder, not the open one", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "New folder…" }));
  expect(screen.getByLabelText("Name, inside staging")).toBeInTheDocument();
  await userEvent.type(screen.getByLabelText("Name, inside staging"), "eu{Enter}");
  expect(await screen.findByRole("treeitem", { name: /^eu\b/ })).toHaveAttribute("aria-level", "3");
});

it("create_flows_have_no_vault_picker_and_say_in_vault", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "New folder…" }));
  const dlg = screen.getByRole("dialog", { name: "New folder" });
  // The first line says where it saves; no vault picker anywhere (owner R2): to save elsewhere, switch first.
  const note = within(dlg).getByRole("note");
  expect(note).toHaveTextContent("In personal");
  const field = within(dlg).getByLabelText("Name, inside staging");
  expect(note.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(within(dlg).queryByRole("combobox")).toBeNull();
  expect(within(dlg).queryByLabelText(/vault/i)).toBeNull();
});

it("New folder… and inline rename show core's reason for a refused name as you type", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "New folder…" }));
  await userEvent.type(screen.getByLabelText("Name, inside staging"), "aux");
  expect(await screen.findByRole("alert")).toHaveTextContent("Windows reserves");
  expect(screen.getByLabelText("Name, inside staging")).toHaveAttribute("aria-invalid", "true");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await press(tree("staging"), "{F2}");
  const input = await screen.findByRole("textbox", { name: "Folder name" });
  await userEvent.clear(input);
  await userEvent.type(input, "aux");
  expect(await screen.findByRole("alert")).toHaveTextContent("Windows reserves");
  expect(commands.checkFolderName).toHaveBeenCalledWith("aux");
});

it("Rename (menu or F2) renames the folder in place; Esc cancels", async () => {
  vi.mocked(commands.renameFolder).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("staging"), "{F2}");
  const input = await screen.findByRole("textbox", { name: "Folder name" });
  await userEvent.keyboard("{Escape}");
  expect(input).not.toBeInTheDocument();
  expect(tree("staging")).toHaveFocus();
  expect(commands.renameFolder).not.toHaveBeenCalled();
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  await userEvent.clear(await screen.findByRole("textbox", { name: "Folder name" }));
  await userEvent.keyboard("a/b{Enter}");
  expect(screen.getByRole("alert")).toHaveTextContent("A folder name can't contain / or \\.");
  await userEvent.clear(screen.getByRole("textbox", { name: "Folder name" }));
  await userEvent.keyboard("stage{Enter}");
  await waitFor(() => expect(commands.renameFolder).toHaveBeenCalledWith("v1", ["staging"], "stage"));
});

it.each([
  ["a right-click", () => fireEvent.contextMenu(tree("staging"))],
  ["Shift+F10", () => press(tree("staging"), "{Shift>}{F10}{/Shift}")],
])("Rename from the menu opened by %s stays open and focused after the menu closes", async (_, open) => {
  vi.mocked(commands.renameFolder).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  // Selected, so the folder row is the tree's tab stop: the menu's close would focus it.
  await userEvent.click(tree("staging"));
  await open();
  // shortcut: jsdom's event timing makes Base UI skip its return focus here, so this pins the flow (open, focused,
  // Enter, Esc) but not the steal itself; the browser check is ItemMenu's `focusLeft` (owner-fixes-1, bug 1).
  await userEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // The menu's close must not hand focus back to the folder row: that blur would end the edit at once.
  const input = screen.getByRole("textbox", { name: "Folder name" });
  await waitFor(() => expect(input).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  expect(input).not.toBeInTheDocument();
  expect(tree("staging")).toHaveFocus();
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await waitFor(() => expect(screen.getByRole("textbox", { name: "Folder name" })).toHaveFocus());
  await userEvent.keyboard("{Control>}a{/Control}stage{Enter}");
  await waitFor(() => expect(commands.renameFolder).toHaveBeenCalledWith("v1", ["staging"], "stage"));
});

it("Delete… (menu or Del) asks first, then deletes the folder", async () => {
  vi.mocked(commands.deleteFolder).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("staging"), "{Delete}");
  const ask = await screen.findByRole("dialog", { name: "Delete folder staging?" });
  expect(ask).toHaveTextContent(
    "Its 1 host, the folders inside it, their folder settings and tunnels are removed from the vault.",
  );
  // No host outside staging jumps through web: no warning.
  expect(ask).not.toHaveTextContent("jump");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(commands.deleteFolder).not.toHaveBeenCalled();
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete…" }));
  await userEvent.click(await screen.findByRole("button", { name: "Delete folder" }));
  await waitFor(() => expect(commands.deleteFolder).toHaveBeenCalledWith("v1", ["staging"]));
});

it("Folder settings… opens the folder's editor", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("prod"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Folder settings…" }));
  expect(useUi.getState().editor).toEqual({ kind: "folder", folder: ["prod"] });
  act(() => showEditor(null));
});

it("a host row's context menu has the ⋯ menu's items; Delete… asks, and Del deletes the selection", async () => {
  vi.mocked(commands.deleteHosts).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("treeitem", { name: /^All hosts/ }));
  const web = await screen.findByRole("row", { name: /^web\b/ });
  await userEvent.click(within(web).getByRole("button", { name: "Actions for web" }));
  const dots = await menuItems();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.contextMenu(web);
  expect(await menuItems()).toEqual(dots);
  expect(dots).toEqual([
    "ConnectEnter",
    "Edit…",
    "Duplicate",
    "CutCtrl+X",
    "CopyCtrl+C",
    "Copy to…",
    "Move to…",
    "Browse files",
    "Copy link",
    "Delete…Del",
  ]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Delete…" }));
  expect(await screen.findByRole("dialog", { name: "Delete web?" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Select db-1" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Select web" }));
  fireEvent.contextMenu(web);
  expect(await screen.findByRole("menuitem", { name: "Delete 2 hosts…" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await press(web, "{Delete}");
  await userEvent.click(await screen.findByRole("button", { name: "Delete 2 hosts" }));
  // One command, one commit, for the whole selection.
  await waitFor(() => expect(commands.deleteHosts).toHaveBeenCalledWith(["h1", "h2"]));
});

it("the delete-folder confirm counts the hosts outside it that really jump through it (by id, not label)", async () => {
  const base = await commands.listHosts();
  const row = (id: string, label: string, folder: string[], chain_ids: string[]) =>
    ({ ...base[0], id, label, folder, chain_labels: [], chain_ids }) as (typeof base)[number];
  // Two hosts named "web": h2 in staging, w2 in prod. api jumps through h2, cache through w2 (same label).
  vi.mocked(commands.listHosts).mockResolvedValue([
    ...base,
    row("w2", "web", ["prod"], []),
    row("api", "api", ["prod"], ["h2"]),
    row("cache", "cache", ["prod"], ["w2"]),
  ]);
  try {
    render(<HostsTab onOpenTool={() => {}} />);
    await screen.findByRole("row", { name: /^db-1\b/ });
    await press(tree("staging"), "{Delete}");
    expect(await screen.findByRole("dialog", { name: "Delete folder staging?" })).toHaveTextContent(
      "1 host outside this folder jumps through a host in it; it will fail to connect.",
    );
  } finally {
    vi.mocked(commands.listHosts).mockResolvedValue(base);
  }
});

it("a rename that the vault refuses keeps the name field open with the error", async () => {
  vi.mocked(commands.renameFolder).mockRejectedValueOnce({
    kind: "Conflict",
    message: "prod already exists",
    details: null,
  });
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("staging"), "{F2}");
  await userEvent.clear(await screen.findByRole("textbox", { name: "Folder name" }));
  await userEvent.keyboard("prod{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("prod already exists");
  expect(screen.getByRole("textbox", { name: "Folder name" })).toHaveValue("prod");
});

it("after a folder delete the tab shows its parent, and an editor on the folder closes", async () => {
  vi.mocked(commands.deleteFolder).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.click(tree("staging"));
  expect(tree("staging")).toHaveAttribute("aria-selected", "true");
  act(() => useUi.setState({ editor: { kind: "folder", folder: ["staging"] }, editorDirty: null }));
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete…" }));
  await userEvent.click(await screen.findByRole("button", { name: "Delete folder" }));
  await waitFor(() => expect(commands.deleteFolder).toHaveBeenCalledWith("v1", ["staging"]));
  await waitFor(() =>
    expect(screen.getByRole("treeitem", { name: /^All hosts/ })).toHaveAttribute("aria-selected", "true"),
  );
  expect(useUi.getState().editor).toBeNull();
});

it("Duplicate copies the host in Rust (secrets re-sealed there), into its own folder", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  fireEvent.click(await screen.findByRole("treeitem", { name: /^All hosts/ }));
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^db-1\b/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Duplicate" }));
  // getHost/saveHost would carry a sealed variable's `keep` to a new owner, which the backend refuses.
  await waitFor(() => expect(commands.copyEntries).toHaveBeenCalledWith("v", ["h1"], [], ["prod"]));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("a rename saved by a click elsewhere leaves focus where the user clicked", async () => {
  vi.mocked(commands.renameFolder).mockClear();
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  await press(tree("staging"), "{F2}");
  // The name is unchanged, so the folder's item comes back at once: focus must stay on the filter.
  const input = await screen.findByRole("textbox", { name: "Folder name" });
  const filter = screen.getByRole("searchbox", { name: "Filter hosts" });
  await userEvent.click(filter);
  await waitFor(() => expect(input).not.toBeInTheDocument());
  expect(filter).toHaveFocus();
  expect(commands.renameFolder).not.toHaveBeenCalled();
});

it("a cut folder pasted elsewhere reports its note as a status, not an error", async () => {
  vi.mocked(commands.listViews).mockResolvedValue([
    { id: "v1", label: "Prod view", query: "folder:prod", vault_id: "v" },
  ]);
  try {
    render(<HostsTab onOpenTool={() => {}} />);
    await screen.findByRole("row", { name: /^db-1\b/ });
    await screen.findByRole("treeitem", { name: /^Prod view/ });
    await press(tree("prod"), "{Control>}x{/Control}");
    await press(tree("staging"), "{Control>}v{/Control}");
    await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("v1", ["prod"], ["staging"]));
    expect(await screen.findByText(/Prod view still filters on prod/)).toHaveAttribute("role", "status");
    expect(screen.queryByRole("alert")).toBeNull();
  } finally {
    vi.mocked(commands.listViews).mockResolvedValue([]);
  }
});

it("a right-click on Recent, Connected or a view gets no native menu", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  // fireEvent returns false when the event's default was prevented.
  expect(fireEvent.contextMenu(screen.getByRole("treeitem", { name: /^Recent/ }))).toBe(false);
  expect(fireEvent.contextMenu(screen.getByRole("treeitem", { name: /^Connected/ }))).toBe(false);
  expect(fireEvent.contextMenu(screen.getByRole("button", { name: "New view" }))).toBe(false);
});

it("New folder… refuses a name that differs only in case from a sibling as you type (core's check)", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(tree("staging"));
  await userEvent.click(await screen.findByRole("menuitem", { name: "New folder…" }));
  await userEvent.type(screen.getByLabelText("Name, inside staging"), "Prod");
  expect(await screen.findByRole("alert")).toHaveTextContent("staging/Prod already exists as staging/prod");
  expect(commands.checkNewFolder).toHaveBeenCalledWith("v1", ["staging", "Prod"]);
});

// A folder in the list, as a file manager: its subfolders first, then only the hosts directly in it.
const nested = async () => {
  const base = (await commands.listHosts())[0];
  if (!base) throw new Error("the mock lists hosts");
  const at = (id: string, label: string, folder: string[]) => ({ ...base, id, label, folder });
  return [
    at("h1", "db-1", ["prod"]),
    at("h3", "eu-1", ["prod", "eu"]),
    at("h4", "us-1", ["prod", "us"]),
    at("h5", "us-2", ["prod", "us", "east"]),
    at("h2", "web", ["staging"]),
  ];
};
async function withNested(body: () => Promise<void>) {
  const listHosts = vi.mocked(commands.listHosts);
  const was = listHosts.getMockImplementation();
  const list = await nested();
  listHosts.mockImplementation(async () => list);
  try {
    render(<HostsTab onOpenTool={() => {}} />);
    fireEvent.click(await screen.findByRole("treeitem", { name: /^prod\b/ }));
    await body();
  } finally {
    listHosts.mockImplementation(was ?? (async () => []));
  }
}
// The list remounts per folder, so each look finds the grid afresh.
const grid = () => screen.getByRole("grid", { name: "Hosts" });
const listRow = (name: RegExp | string) => within(grid()).getByRole("row", { name });
const names = () =>
  within(grid())
    .getAllByRole("row")
    .slice(1)
    .map((r) => r.getAttribute("aria-label")?.split(",")[0]);
const tabStops = () =>
  within(grid())
    .getAllByRole("row")
    .filter((r) => r.tabIndex === 0);

it("a folder lists its subfolders first, then only the hosts directly in it; All hosts lists every host", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    // The count is every host below it; "inside" when some sit deeper than the subfolder itself.
    expect(listRow("eu, folder, 1 host")).toBeInTheDocument();
    expect(listRow("us, folder, 2 hosts inside")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("treeitem", { name: /^All hosts/ }));
    await waitFor(() =>
      expect(names()).toEqual(["This device", "prod", "staging", "db-1", "eu-1", "us-1", "us-2", "web"]),
    );
  });
});

it("a filter inside a folder searches its whole subtree: in prod, filter eu lists eu-1", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter hosts" }), { target: { value: "eu" } });
    await waitFor(() => expect(names()).toEqual(["eu-1"]));
  });
});

it("a folder holding only subfolders says no host sits directly in it", async () => {
  const listHosts = vi.mocked(commands.listHosts);
  const was = listHosts.getMockImplementation();
  const deep = (await nested()).filter((h) => h.label !== "db-1");
  listHosts.mockImplementation(async () => deep);
  try {
    render(<HostsTab onOpenTool={() => {}} />);
    fireEvent.click(await screen.findByRole("treeitem", { name: /^prod\b/ }));
    await waitFor(() => expect(names()).toEqual(["eu", "us"]));
    expect(screen.getByText("No hosts directly in this folder.")).toBeInTheDocument();
    expect(screen.queryByText("No hosts here.")).toBeNull();
  } finally {
    listHosts.mockImplementation(was ?? (async () => []));
  }
});

it("Cancel on Delete… from a folder row's ⋯ gives focus back to that row", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    await userEvent.click(within(listRow(/^eu, folder/)).getByRole("button", { name: "Actions for folder eu" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Delete…" }));
    await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(listRow(/^eu, folder/)).toHaveFocus());
  });
});

it("a folder row opens on click, Enter or its menu's Open, and focus lands on the new listing", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    // A click opens the subfolder, in the nav too.
    fireEvent.click(listRow(/^eu, folder/));
    expect(await screen.findByRole("treeitem", { name: /^eu\b/ })).toHaveAttribute("aria-selected", "true");
    await waitFor(() => expect(names()).toEqual(["eu-1"]));
    fireEvent.click(screen.getByRole("treeitem", { name: /^prod\b/ }));
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    // Keyboard: up from the first host reaches the folder rows, and Enter opens one; focus follows into the list.
    await press(listRow(/^db-1\b/), "{ArrowUp}");
    expect(listRow(/^us, folder/)).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    expect(await screen.findByRole("treeitem", { name: /^us\b/ })).toHaveAttribute("aria-selected", "true");
    await waitFor(() => expect(names()).toEqual(["east", "us-1"]));
    await waitFor(() => expect(listRow(/^us-1\b/)).toHaveFocus());
    // The menu's Open does the same.
    await userEvent.keyboard("{ArrowUp}");
    expect(listRow(/^east, folder/)).toHaveFocus();
    await userEvent.keyboard("{Shift>}{F10}{/Shift}");
    await userEvent.click(await screen.findByRole("menuitem", { name: "Open" }));
    await waitFor(() => expect(names()).toEqual(["us-2"]));
    await waitFor(() => expect(listRow(/^us-2\b/)).toHaveFocus());
  });
});

it("folder rows: their menu is the tree's, and its keys (Del, cut, copy, Esc) work on the row", async () => {
  vi.mocked(commands.deleteFolder).mockClear();
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    // Its menu is the tree's for that folder, after Open; Rename stays in the tree, where its field is.
    fireEvent.contextMenu(listRow("eu, folder, 1 host"));
    expect(await menuItems()).toEqual([
      "OpenEnter",
      "New folder…",
      "CutCtrl+X",
      "CopyCtrl+C",
      "Copy to…",
      "Move to…",
      "Folder settings…",
      "Delete…Del",
    ]);
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    // The right-click made it the row the arrows move from.
    expect(listRow(/^eu, folder/)).toHaveAttribute("tabindex", "0");
    await press(listRow(/^eu, folder/), "{Control>}x{/Control}");
    expect(listRow(/^eu, folder/)).toHaveAttribute("data-cut", "true");
    expect(tree("eu")).toHaveAttribute("data-cut", "true");
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(listRow(/^eu, folder/)).not.toHaveAttribute("data-cut"));
    await userEvent.keyboard("{Delete}");
    expect(await screen.findByRole("dialog", { name: "Delete folder prod/eu?" })).toBeInTheDocument();
    // Once deleted, the row is gone and focus stays in the list, on its tab stop.
    const list = (await nested()).filter((h) => h.label !== "eu-1");
    vi.mocked(commands.listHosts).mockImplementation(async () => list);
    await userEvent.click(screen.getByRole("button", { name: "Delete folder" }));
    await waitFor(() => expect(commands.deleteFolder).toHaveBeenCalledWith("v1", ["prod", "eu"]));
    await waitFor(() => expect(names()).toEqual(["us", "db-1"]));
    await waitFor(() => expect(tabStops()[0]).toHaveFocus());
  });
});

it("a folder row's tab stop survives the rows above the hosts going away (a filter hides them)", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    await press(listRow(/^db-1\b/), "{ArrowUp}");
    expect(listRow(/^us, folder/)).toHaveFocus();
    fireEvent.change(screen.getByRole("searchbox", { name: "Filter hosts" }), { target: { value: "db" } });
    await waitFor(() => expect(names()).toEqual(["db-1"]));
    expect(tabStops()).toEqual([listRow(/^db-1\b/)]);
  });
});

it("host rows dropped on a folder row move into it (a team vault's take none: NavSections.test)", async () => {
  await withNested(async () => {
    await waitFor(() => expect(names()).toEqual(["eu", "us", "db-1"]));
    fireEvent.dragStart(listRow(/^db-1\b/));
    expect(fireEvent.dragOver(listRow(/^eu, folder/))).toBe(false);
    fireEvent.drop(listRow(/^eu, folder/));
    await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", ["prod", "eu"]));
  });
});

it("a member's Delete… on a host or folder holding a key or password is greyed with the reason (admin-only rule)", async () => {
  const base = await commands.listHosts();
  vi.mocked(commands.listHosts).mockResolvedValue(base.map((h) => (h.id === "h1" ? { ...h, holds_secrets: true } : h)));
  const summary = {
    remote: null,
    state: { type: "UpToDate" },
    unverified: 0,
    conflicts: 0,
    read_only: false,
    attention: null,
    joining: null,
    ready_to_send: 0,
    helper_sign_in: false,
    secret_folders: [],
    admin_only_outdated: false,
  };
  vi.mocked(commands.listVaults).mockResolvedValue([
    { ...summary, id: "v1", name: "personal", role: "owner", admin_only_secrets: false },
    {
      ...summary,
      id: "v",
      name: "ARIA Team Vault",
      role: "member",
      admin_only_secrets: true,
      secret_folders: [["staging"]],
    },
  ] as never);
  vi.mocked(commands.deleteFolder).mockClear();
  // Core says: renaming prod/ and deleting web would re-seal (web is the last host reaching a shared key).
  vi.mocked(commands.adminOnlyProbe).mockImplementation(async (_v, p) =>
    (p.type === "MoveFolder" && p.from.join("/") === "prod") || (p.type === "DeleteHosts" && p.ids.includes("h2"))
      ? "Only admins can add, change or remove keys and passwords in this vault."
      : null,
  );
  render(<HostsTab onOpenTool={() => {}} />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
  act(() => useHosts.setState({ navVault: "v" }));
  fireEvent.click(await screen.findByRole("treeitem", { name: /^All hosts/ }));
  const db = await screen.findByRole("row", { name: /^db-1\b/ });
  fireEvent.contextMenu(db);
  const del = within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Delete…" });
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription("Only admins can add, change or remove keys and passwords in this vault.");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // Del on the row asks nothing either.
  await press(db, "{Delete}");
  expect(screen.queryByRole("dialog")).toBeNull();
  // The folder holding it: greyed too, Del included; a folder without one is not.
  fireEvent.contextMenu(tree("prod"));
  const fdel = within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Delete…" });
  expect(fdel).toHaveAttribute("aria-disabled", "true");
  expect(fdel).toHaveAccessibleDescription("Only admins can add, change or remove keys and passwords in this vault.");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await press(tree("prod"), "{Delete}");
  expect(screen.queryByRole("dialog")).toBeNull();
  // Renaming prod/ would re-seal (the probe): greyed with the reason.
  fireEvent.contextMenu(tree("prod"));
  const menu = await screen.findByRole("menu");
  await waitFor(() =>
    expect(within(menu).getByRole("menuitem", { name: "Rename" })).toHaveAttribute("aria-disabled", "true"),
  );
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // A folder whose own settings hold one: greyed too.
  fireEvent.contextMenu(tree("staging"));
  expect(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Delete…" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // A host holding nothing sealed of its own, but the last one reaching a shared key: greyed (N3).
  fireEvent.contextMenu(await screen.findByRole("row", { name: /^web\b/ }));
  const webMenu = await screen.findByRole("menu");
  await waitFor(() =>
    expect(within(webMenu).getByRole("menuitem", { name: "Delete…" })).toHaveAttribute("aria-disabled", "true"),
  );
  await userEvent.keyboard("{Escape}");
  vi.mocked(commands.adminOnlyProbe).mockImplementation(async () => null);
  vi.mocked(commands.listHosts).mockResolvedValue(base);
  vi.mocked(commands.listVaults).mockResolvedValue([]);
  act(() => useHosts.setState({ navVault: null }));
});
