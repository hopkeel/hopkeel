// "Edit host…" from wherever a session is shown (owner, 2026-12-05): the tab menu on top, the left bar's rows, the
// collapsed bar, the "+N" menu's rows and a split pane's title menu.
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
// The flyover as the app's: a region that takes focus when an editor opens.
vi.mock("../features/hosts/EditorFlyover", async () => {
  const React = await import("react");
  const { useUi: ui } = await import("../state/ui");
  return {
    EditorFlyover: () => {
      const t = ui((s) => s.editor);
      const seq = ui((s) => s.editorSeq);
      return t ? <Fly key={seq} /> : null;
    },
  };
  function Fly() {
    const ref = React.useRef<HTMLElement>(null);
    React.useEffect(() => ref.current?.focus(), []);
    return <section ref={ref} className="flyover" tabIndex={-1} aria-label="Editor" />;
  }
});
import type { VaultSummaryDto } from "../bindings";
import { host } from "../extensions/testManifest";
import { splitPane } from "../features/panes/panes";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setSetting } from "../state/tabs";
import { setActive, useUi } from "../state/ui";
import { Shell } from "./App";

const vault = (id: string, read_only = false) =>
  // why: only id, role and read_only matter to the edit items
  ({
    id,
    name: id,
    role: "owner",
    read_only,
    state: { type: "UpToDate" },
    joining: null,
    attention: null,
  }) as VaultSummaryDto;
const st = () => useSessions.getState();
const EDITS = ["Edit host…", "Edit identity…", "Edit folder settings…"];
const menuItems = (menu: HTMLElement) =>
  within(menu)
    .getAllByRole("menuitem")
    .map((i) => i.getAttribute("aria-label") ?? i.textContent);

let db = "",
  local = "",
  old = "";
beforeEach(() => {
  localStorage.clear();
  setSetting({ tabMode: "top", barCollapsed: false, expandOnHover: false, groupByVault: false });
  useHosts.setState({
    hosts: [
      host({ id: "h1", label: "prod-db", identity: "ops", identity_id: "i1" }),
      host({ id: "h9", label: "legacy", vault_id: "old" }),
    ],
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "agent", vault_id: "v" }],
    vaults: [vault("v"), vault("old", true)],
    navVault: null,
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null, editorGone: null, editorInvoker: null });
  useSessions.setState({ sessions: {} });
  db = st().open({ hostId: "h1" }, "prod-db");
  local = st().open({ local: true }, "This device");
  old = st().open({ hostId: "h9" }, "legacy");
  setActive("hosts");
});
afterEach(() => vi.unstubAllGlobals());

it("a saved host's tab menu offers Edit host, Edit identity and Edit folder settings, each opening its editor", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  const menu = await screen.findByRole("menu", { name: "Tab actions" });
  expect(menuItems(menu).slice(3, 6)).toEqual(EDITS);
  // Each item leads with its icon (owner, 2026-12-05); one without a fitting glyph keeps the empty slot.
  const icon = (name: string) =>
    within(menu).getByRole("menuitem", { name }).querySelector(".mi-icon")?.getAttribute("data-icon") ?? null;
  expect(["Pin tab", "Edit host…", "Split right", "Split down", "Broadcast…", "Close tab"].map(icon)).toEqual([
    "pin",
    "edit",
    "panelSplit",
    "panelDown",
    null,
    "close",
  ]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Edit identity…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit folder settings…" }));
  expect(useUi.getState().editor).toEqual({ kind: "folder", folder: ["prod", "db"] });
});

it("from the keyboard: Edit host… opens the host editor, which keeps focus as the menu closes", async () => {
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /prod-db/ });
  await userEvent.click(tab);
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  const item = await screen.findByRole("menuitem", { name: "Edit host…" });
  item.focus();
  await userEvent.keyboard("{Enter}");
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await vi.waitFor(() => expect(screen.getByRole("region", { name: "Editor" })).toHaveFocus());
});

it("a local shell tab and a host in a read-only vault offer no edit items", async () => {
  render(<Shell />);
  for (const name of [/This device/, /legacy/]) {
    fireEvent.contextMenu(screen.getByRole("tab", { name }));
    const menu = await screen.findByRole("menu", { name: "Tab actions" });
    expect(menuItems(menu)).not.toContain("Edit host…");
    expect(menuItems(menu)).not.toContain("Edit folder settings…");
    await userEvent.keyboard("{Escape}");
    await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  }
  expect([local, old]).toHaveLength(2);
});

it("with unsaved changes in the open editor, Edit host… asks before discarding them", async () => {
  useUi.setState({ editor: { kind: "identity", id: "i1" }, editorDirty: "ops" });
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().discardAsk).toEqual({ next: { kind: "host", id: "h1", folder: [] } });
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
});

it("the left bar's rows and the collapsed bar's icons have the same edit items", async () => {
  setSetting({ tabMode: "left" });
  render(<Shell />);
  const bar = screen.getByRole("navigation", { name: "Session tabs" });
  fireEvent.contextMenu(within(bar).getByRole("tab", { name: /prod-db/ }));
  expect(menuItems(await screen.findByRole("menu", { name: "Tab actions" })).slice(3, 6)).toEqual(EDITS);
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await userEvent.click(within(bar).getByRole("button", { name: "Collapse tabs" }));
  fireEvent.contextMenu(within(bar).getByRole("tab", { name: /prod-db/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
});

it("a split tab's menu and its pane title menu edit the focused pane's host; the local pane's has none", async () => {
  render(<Shell />);
  // The local shell's tab gets a second pane on prod-db, which takes focus.
  act(() => {
    splitPane(local, "row", { hostId: "h1", quick: null }, "prod-db");
    setActive(local);
  });
  // The tab now reads as its focused pane (prod-db).
  fireEvent.contextMenu(document.getElementById(`tab-${local}`) as HTMLElement);
  expect(menuItems(await screen.findByRole("menu", { name: "Tab actions" })).slice(3, 6)).toEqual(EDITS);
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await userEvent.click(screen.getByRole("button", { name: "Pane actions for prod-db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  await userEvent.click(screen.getByRole("button", { name: "Pane actions for This device" }));
  const menu = await screen.findByRole("menu");
  expect(within(menu).queryByRole("menuitem", { name: "Edit host…" })).toBeNull();
});

it("a tab in +N opens its tab menu from that menu's row (right-click or Shift+F10)", async () => {
  const offset = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth");
  const client = Object.getOwnPropertyDescriptor(Element.prototype, "clientWidth");
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      if (this.classList.contains("tab-wrap")) return 100;
      if (this.classList.contains("new-tab")) return 30;
      return this.classList.contains("tov") ? 34 : 0;
    },
  });
  Object.defineProperty(Element.prototype, "clientWidth", {
    configurable: true,
    get(this: Element) {
      return this.classList.contains("tabstrip") ? 330 : 0;
    },
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  try {
    // Several tabs after prod-db, the last one active: prod-db goes into +N.
    for (let i = 0; i < 4; i++) st().open({ quick: `u@x${i}` }, `x${i}`);
    render(<Shell />);
    await act(() => new Promise((r) => requestAnimationFrame(() => r(undefined))));
    expect(document.getElementById(`tab-${db}`)?.parentElement).toHaveAttribute("data-over");
    await userEvent.click(screen.getByRole("button", { name: /more tabs?$/ }));
    const row = await screen.findByRole("menuitem", { name: /prod-db/ });
    fireEvent.contextMenu(row);
    const menu = await screen.findByRole("menu", { name: "Tab actions" });
    expect(menuItems(menu).slice(3, 6)).toEqual(EDITS);
    await userEvent.keyboard("{Escape}");
    await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    // From the keyboard: Shift+F10 on the row.
    await userEvent.click(screen.getByRole("button", { name: /more tabs?$/ }));
    (await screen.findByRole("menuitem", { name: /prod-db/ })).focus();
    await userEvent.keyboard("{Shift>}{F10}{/Shift}");
    const keyed = await screen.findByRole("menu", { name: "Tab actions" });
    await vi.waitFor(() => expect(within(keyed).getAllByRole("menuitem")[0]).toHaveFocus());
  } finally {
    if (offset) Object.defineProperty(HTMLElement.prototype, "offsetWidth", offset);
    if (client) Object.defineProperty(Element.prototype, "clientWidth", client);
  }
});

it("Edit host… that opens nothing (that editor is already open) gives focus back to the tab (review M1)", async () => {
  useUi.setState({ editor: { kind: "host", id: "h1", folder: [] } });
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /prod-db/ });
  tab.focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  const item = await screen.findByRole("menuitem", { name: "Edit host…" });
  item.focus();
  await userEvent.keyboard("{Enter}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await vi.waitFor(() => expect(tab).toHaveFocus());
});

it("an edit from a background tab's menu gives focus back to that tab when the editor closes (review M3)", async () => {
  setActive(local);
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /prod-db/ });
  fireEvent.contextMenu(tab);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editorInvoker).toBe(tab);
});

it("a host reached through two jump hosts: Edit host… for it, then Edit <jump host>… for each, in route order", async () => {
  useHosts.setState((h) => ({
    hosts: [
      ...h.hosts.map((x) =>
        x.id === "h1" ? { ...x, chain_labels: ["bastion", "db-jump"], chain_ids: ["b1", "j1"] } : x,
      ),
      host({ id: "b1", label: "bastion" }),
      host({ id: "j1", label: "db-jump" }),
    ],
  }));
  ["bastion", "db-jump", "prod-db"].forEach((label, hop_index) =>
    st().applyEvent(db, { type: "Progress", data: { hop_index, label, state: { type: "Up" } } }),
  );
  st().markUp(db, "b-1");
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  const menu = await screen.findByRole("menu", { name: "Tab actions" });
  expect(menuItems(menu).slice(3, 8)).toEqual([
    "Edit host…",
    "Edit bastion…",
    "Edit db-jump…",
    "Edit identity…",
    "Edit folder settings…",
  ]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Edit db-jump…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "j1", folder: [] });
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
});

it("a tab menu whose tab closes under it closes too (review M1)", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /legacy/ }));
  await screen.findByRole("menu", { name: "Tab actions" });
  act(() => useUi.getState().closeTab(old));
  await vi.waitFor(() => expect(screen.queryByRole("menu", { name: "Tab actions" })).toBeNull());
});

it("right-clicking an inactive tab while another tab's menu is open opens the menu at that tab, acting on it", async () => {
  setActive(db);
  render(<Shell />);
  // Each tab's box at its own place, so where the menu sits says which tab it is anchored to.
  const place = (name: RegExp, left: number) => {
    const wrap = screen.getByRole("tab", { name }).parentElement;
    if (wrap) wrap.getBoundingClientRect = () => new DOMRect(left, 10, 80, 30);
  };
  place(/prod-db/, 100);
  place(/legacy/, 400);
  const x = (m: HTMLElement) => m.closest<HTMLElement>(".tab-menu-pos")?.style.transform;
  // With no menu open, it opens at the inactive tab (it did before the fix too).
  fireEvent.contextMenu(screen.getByRole("tab", { name: /legacy/ }));
  const cold = await screen.findByRole("menu", { name: "Tab actions" });
  await vi.waitFor(() => expect(x(cold)).toMatch(/^translate\(400px,/));
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // With the active tab's menu open: the failing case, where it stayed at the active tab.
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod-db/ }));
  const first = await screen.findByRole("menu", { name: "Tab actions" });
  await vi.waitFor(() => expect(x(first)).toMatch(/^translate\(100px,/));
  fireEvent.contextMenu(screen.getByRole("tab", { name: /legacy/ }));
  const menu = await screen.findByRole("menu", { name: "Tab actions" });
  await vi.waitFor(() => expect(x(menu)).toMatch(/^translate\(400px,/));
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Pin tab" }));
  expect(st().sessions[old]?.pinned).toBe(true);
  expect(st().sessions[db]?.pinned).toBeFalsy();
  // Not activated: pinning doesn't need it.
  expect(screen.getByRole("tab", { name: /prod-db/ })).toHaveAttribute("aria-selected", "true");
});
