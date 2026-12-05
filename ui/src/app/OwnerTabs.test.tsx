// Owner redesign R1 (boards OwnerTabs, OwnerVaultTab): the vault tab, fixed Hosts and Keychain, sessions from every
// vault in their vault's colour, and the tabs on top or in a resizable, collapsible left bar.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const host = (id: string, label: string, vault_id: string) => ({
  id,
  label,
  folder: [],
  hostname: `${label}.example.com`,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const ident = (id: string, label: string, vault_id: string) => ({
  id,
  label,
  username: "root",
  auth_type: "Key",
  vault_id,
});
const TEAM = {
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:p/v.git",
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
};
vi.mock("../bindings", () => ({
  LINK_EVENT: "deep-link",
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => [host("h1", "mine", "p"), host("h2", "team-db", "t1")]),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => [ident("i1", "my-id", "p"), ident("i2", "team-id", "t1")]),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => [{ ...TEAM, id: "p", name: "Personal", role: "owner", remote: null }, TEAM]),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    pendingDeepLink: async () => null,
    lock: vi.fn(async () => null),
    listKnownHosts: vi.fn(async () => []),
  },
}));
const mounts = vi.fn(),
  unmounts = vi.fn();
vi.mock("../features/terminal/TerminalView", async () => {
  const React = await import("react");
  return {
    TerminalView: ({ sessionId }: { sessionId: string }) => {
      React.useEffect(() => {
        mounts(sessionId);
        return () => unmounts(sessionId);
      }, [sessionId]);
      return <div data-testid={`term-${sessionId}`} />;
    },
  };
});
vi.mock("../features/prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../features/tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
import { listCommands } from "../features/palette/commands";
import { rememberOs } from "../features/os/osCache";
import { useFiles } from "../features/files/useSftp";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { SETTINGS_KEY, readSettings, setSetting, suspendTabs, useSettings } from "../state/tabs";
import { showVault } from "../features/vaults/store";
import { useUi } from "../state/ui";
import { Shell } from "./App";
import { useClosedTabs } from "./sessionMarks";

const UBUNTU = { id: "ubuntu", id_like: ["debian"], pretty: "Ubuntu 24.04", kernel: null, arch: null };
const st = () => useSessions.getState();
/** Opens a saved host's session and brings it up. */
const openUp = (hostId: string, title: string) => {
  const id = st().open({ hostId }, title);
  st().markUp(id, `b-${id}`);
  return id;
};

beforeEach(() => {
  mounts.mockReset();
  unmounts.mockReset();
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useFiles.setState({ rows: {} });
  useHosts.setState({ navVault: null });
  useUi.setState({ active: "hosts" });
  setSetting({ tabMode: "top", barWidth: 300, barCollapsed: false, expandOnHover: false, groupByVault: false });
});
afterEach(() => vi.useRealTimers());

/** The left bar's in-flow column (what the terminal gives up) and the bar itself. */
const leftBar = () => {
  const bar = screen.getByRole("navigation", { name: "Session tabs" });
  return { bar, slot: bar.parentElement as HTMLElement };
};

it("tab_mode_setting_switches_top_and_left", async () => {
  const id = openUp("h1", "mine");
  render(<Shell />);
  expect(screen.getByRole("tablist", { name: "Tabs" })).not.toHaveAttribute("aria-orientation", "vertical");
  act(() => useUi.getState().openTool("tool:settings"));
  // Left-bar options are dimmed while the tabs are on top.
  expect(screen.getByRole("switch", { name: "Expand on hover" })).toBeDisabled();
  expect(screen.getByRole("switch", { name: "Group by vault" })).toBeDisabled();
  await userEvent.click(screen.getByRole("radio", { name: "On the left" }));
  expect(useSettings.getState().tabMode).toBe("left");
  expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}")).toMatchObject({ tabMode: "left" });
  expect(screen.getByRole("tablist", { name: "Tabs" })).toHaveAttribute("aria-orientation", "vertical");
  expect(within(leftBar().bar).getByRole("tab", { name: /mine/ })).toBeInTheDocument();
  expect(screen.getByRole("switch", { name: "Expand on hover" })).toBeEnabled();
  await userEvent.click(screen.getByRole("radio", { name: "On top" }));
  expect(screen.queryByRole("navigation", { name: "Session tabs" })).toBeNull();
  // The session's terminal never unmounts across mode switches (that would end the SSH session).
  expect(mounts).toHaveBeenCalledWith(id);
  expect(unmounts).not.toHaveBeenCalled();
});

it("vault_tab_switches_hosts_and_keychain_scope_not_sessions", async () => {
  const team = openUp("h2", "team-db");
  const mine = openUp("h1", "mine");
  useUi.setState({ active: "hosts" });
  render(<Shell />);
  const list = await screen.findByRole("grid", { name: /hosts/i });
  await waitFor(() => expect(within(list).getByText("mine")).toBeInTheDocument());
  expect(within(list).queryByText("team-db")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Personal, switch vault" }));
  const item = await screen.findByRole("menuitemradio", { name: /Platform team/ });
  // Each vault says its state in words; Add and Join follow.
  expect(item).toHaveTextContent("Up to date");
  expect(screen.getByRole("menuitem", { name: "Add team vault…" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "Join team vault…" })).toBeInTheDocument();
  await userEvent.click(item);
  expect(useHosts.getState().navVault).toBe("t1");
  expect(screen.getByRole("button", { name: "Platform team, switch vault" })).toBeInTheDocument();
  await waitFor(() => expect(within(screen.getByRole("grid", { name: /hosts/i })).getByText("team-db")).toBeVisible());
  expect(within(screen.getByRole("grid", { name: /hosts/i })).queryByText("mine")).toBeNull();
  await userEvent.click(screen.getByRole("tab", { name: "Keychain" }));
  const ids = await screen.findByRole("list", { name: "Identities" });
  expect(within(ids).getByText("team-id")).toBeInTheDocument();
  expect(within(ids).queryByText("my-id")).toBeNull();
  expect(screen.getByText("In Platform team")).toBeInTheDocument();
  // Sessions from both vaults stay open and in the tabs.
  expect(screen.getByRole("tab", { name: /team-db/ })).toBeInTheDocument();
  expect(screen.getByRole("tab", { name: /mine/ })).toBeInTheDocument();
  expect(st().sessions[team]).toBeDefined();
  expect(st().sessions[mine]).toBeDefined();
  expect(unmounts).not.toHaveBeenCalled();
});

it("session_icon_takes_vault_colour", async () => {
  rememberOs("h1", UBUNTU);
  rememberOs("h2", UBUNTU);
  openUp("h2", "team-db");
  openUp("h1", "mine");
  render(<Shell />);
  const icon = (name: RegExp) => within(screen.getByRole("tab", { name })).getByRole("img", { name: /Ubuntu/ });
  await waitFor(() => expect(icon(/team-db/)).toHaveStyle({ "--vault": "#c4b5fd" }));
  expect(icon(/mine/)).toHaveStyle({ "--vault": "#8b95a5" });
  // The map is device-local and remembers the colour it gave each vault.
  expect(useSettings.getState().vaultColours).toMatchObject({ p: "#8b95a5", t1: "#c4b5fd" });
});

it("left_bar_collapse_resizes_once_hover_overlay_does_not", async () => {
  setSetting({ tabMode: "left", expandOnHover: true });
  openUp("h1", "mine");
  render(<Shell />);
  const { bar, slot } = leftBar();
  expect(slot).toHaveStyle({ width: "300px" });
  const widths: string[] = [];
  const watch = new MutationObserver(() => widths.push(slot.style.width));
  watch.observe(slot, { attributes: true, attributeFilter: ["style"] });
  await userEvent.click(within(bar).getByRole("button", { name: "Collapse tabs" }));
  expect(useSettings.getState().barCollapsed).toBe(true);
  expect(slot).toHaveStyle({ width: "48px" });
  vi.useFakeTimers();
  fireEvent.pointerEnter(bar);
  act(() => void vi.advanceTimersByTime(100));
  expect(bar).not.toHaveAttribute("data-peek");
  act(() => void vi.advanceTimersByTime(60));
  // The full bar shows over the terminal; the reserved column (and so the terminal) keeps its size.
  expect(bar).toHaveAttribute("data-peek");
  expect(bar).toHaveStyle({ width: "300px" });
  expect(slot).toHaveStyle({ width: "48px" });
  fireEvent.pointerLeave(bar);
  expect(bar).not.toHaveAttribute("data-peek");
  watch.disconnect();
  await act(async () => {}); // flush the observer
  expect(widths.filter((w, i) => w !== widths[i - 1])).toEqual(["48px"]);
});

it("left_bar_width_drag_and_reset_persist", () => {
  setSetting({ tabMode: "left" });
  render(<Shell />);
  const sep = screen.getByRole("separator", { name: "Resize tabs" });
  expect(sep).toHaveAttribute("aria-valuenow", "300");
  fireEvent.pointerDown(sep, { clientX: 300, pointerId: 1 });
  fireEvent.pointerMove(sep, { clientX: 350, pointerId: 1 });
  fireEvent.pointerUp(sep, { clientX: 350, pointerId: 1 });
  expect(useSettings.getState().barWidth).toBe(350);
  expect(leftBar().slot).toHaveStyle({ width: "350px" });
  expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}")).toMatchObject({ barWidth: 350 });
  // Clamped to 220–420.
  fireEvent.pointerDown(sep, { clientX: 350, pointerId: 1 });
  fireEvent.pointerMove(sep, { clientX: 2000, pointerId: 1 });
  fireEvent.pointerUp(sep, { clientX: 2000, pointerId: 1 });
  expect(useSettings.getState().barWidth).toBe(420);
  // The keyboard moves it too.
  sep.focus();
  fireEvent.keyDown(sep, { key: "ArrowLeft" });
  expect(useSettings.getState().barWidth).toBe(410);
  fireEvent.doubleClick(sep);
  expect(useSettings.getState().barWidth).toBe(300);
  expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}")).toMatchObject({ barWidth: 300 });
});

it("group_by_vault_headings_fold", async () => {
  setSetting({ tabMode: "left" });
  openUp("h1", "mine");
  openUp("h2", "team-db");
  render(<Shell />);
  const { bar } = leftBar();
  // Off: the order they were opened, no headings.
  expect(within(bar).queryByRole("button", { name: "Platform team" })).toBeNull();
  await userEvent.click(within(bar).getByRole("button", { name: "Session options" }));
  await userEvent.click(await screen.findByRole("menuitemcheckbox", { name: "Group by vault" }));
  expect(useSettings.getState().groupByVault).toBe(true);
  const head = await within(bar).findByRole("button", { name: "Platform team" });
  expect(head).toHaveAttribute("aria-expanded", "true");
  expect(head).toHaveStyle({ "--vault": "#c4b5fd" });
  // The open vault's group (Personal here) comes first, then the rest in vault order.
  const rows = within(bar)
    .getAllByRole("tab")
    .map((t) => t.textContent);
  expect(rows.findIndex((t) => t?.includes("mine"))).toBeLessThan(rows.findIndex((t) => t?.includes("team-db")));
  expect(within(bar).getByRole("button", { name: "Personal" })).toHaveStyle({ "--vault": "#8b95a5" });
  await userEvent.click(head);
  expect(head).toHaveAttribute("aria-expanded", "false");
  expect(within(bar).queryByRole("tab", { name: /team-db/ })).toBeNull();
  expect(within(bar).getByRole("tab", { name: /mine/ })).toBeVisible();
});

it("full_rows_mark_only_when_needs_look", async () => {
  setSetting({ tabMode: "left" });
  const ok = openUp("h1", "ok-box");
  const dropped = openUp("h1", "dropped-box");
  const done = openUp("h1", "done-box");
  const waiting = openUp("h1", "waiting-box");
  useUi.setState({ active: ok });
  render(<Shell />);
  act(() => {
    st().applyEvent(dropped, { type: "Closed", data: { reason: "Connection lost", hop: null } });
    st().applyEvent(done, { type: "Exit", data: 0 });
    useFiles.setState({
      // why: a minimal transfer row; only tabId and the Conflict state count here.
      rows: {
        r1: {
          id: "r1",
          tabId: waiting,
          target: "a.txt",
          state: { type: "Conflict", data: { name: "a.txt" } },
        } as never,
      },
    });
  });
  const { bar } = leftBar();
  const row = (name: RegExp) => within(bar).getByRole("tab", { name });
  expect(within(row(/ok-box/)).queryByRole("img", { name: /needs you|dropped|finished/i })).toBeNull();
  expect(row(/ok-box/)).toHaveTextContent("Personal, connected");
  expect(within(row(/dropped-box/)).getByRole("img", { name: "Dropped" })).toBeInTheDocument();
  expect(within(row(/done-box/)).getByRole("img", { name: "Finished, not seen" })).toBeInTheDocument();
  expect(within(row(/waiting-box/)).getByRole("img", { name: "Needs you" })).toBeInTheDocument();
  // Seen once it is opened.
  await userEvent.click(row(/done-box/));
  expect(within(row(/done-box/)).queryByRole("img", { name: "Finished, not seen" })).toBeNull();
  // Collapsed icons show every state, connected too.
  await userEvent.click(within(bar).getByRole("button", { name: "Collapse tabs" }));
  expect(
    within(within(bar).getByRole("tab", { name: /ok-box/ })).getByRole("img", { name: /connected/i }),
  ).toBeVisible();
});

it("strip_menu_moves_tabs", async () => {
  render(<Shell onOpenPalette={() => {}} />);
  const strip = screen.getByRole("tablist", { name: "Tabs" }).parentElement as HTMLElement;
  fireEvent.contextMenu(strip, { clientX: 600, clientY: 20 });
  const items = screen.getAllByRole("menuitem").map((m) => m.textContent);
  expect(items[0]).toBe("Move tabs to the left");
  expect(items).toContain("New tab");
  expect(items).toContain("Tab settings…");
  await userEvent.click(screen.getByRole("menuitem", { name: "Move tabs to the left" }));
  expect(useSettings.getState().tabMode).toBe("left");
  fireEvent.contextMenu(leftBar().bar, { clientX: 100, clientY: 500 });
  await userEvent.click(screen.getByRole("menuitem", { name: "Move tabs to the top" }));
  expect(useSettings.getState().tabMode).toBe("top");
  // The palette has the same command, and the shortcut collapses the left bar.
  expect(listCommands().map((c) => c.title)).toContain("Move tabs to the left");
  act(() => setSetting({ tabMode: "left" }));
  fireEvent.keyDown(window, { key: "B", ctrlKey: true, shiftKey: true });
  expect(useSettings.getState().barCollapsed).toBe(true);
});

it("reopen_closed_tab_brings_the_last_one_back_and_only_shows_when_there_is_one", async () => {
  useClosedTabs.setState({ tabs: [] });
  openUp("h1", "mine");
  render(<Shell onOpenPalette={() => {}} />);
  const strip = () => screen.getByRole("tablist", { name: "Tabs" }).parentElement as HTMLElement;
  fireEvent.contextMenu(strip(), { clientX: 600, clientY: 20 });
  expect(screen.queryByRole("menuitem", { name: "Reopen closed tab" })).toBeNull();
  expect(listCommands().map((c) => c.title)).not.toContain("Reopen closed tab");
  await userEvent.keyboard("{Escape}");
  await userEvent.click(screen.getByRole("button", { name: "Close mine" }));
  expect(screen.queryByRole("tab", { name: /mine/ })).toBeNull();
  fireEvent.contextMenu(strip(), { clientX: 600, clientY: 20 });
  await userEvent.click(await screen.findByRole("menuitem", { name: "Reopen closed tab" }));
  expect(screen.getByRole("tab", { name: /mine/ })).toHaveAttribute("aria-selected", "true");
  expect(useClosedTabs.getState().tabs).toHaveLength(0);
});

it("left_rows_close_by_x_and_middle_click_and_open_the_tab_menu", async () => {
  setSetting({ tabMode: "left" });
  const a = openUp("h1", "alpha");
  openUp("h1", "bravo");
  render(<Shell />);
  const { bar } = leftBar();
  // Right-click: the same tab menu as the top strip, never the browser's.
  const ev = fireEvent.contextMenu(within(bar).getByRole("tab", { name: /alpha/ }));
  expect(ev).toBe(false);
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("menuitem", { name: "Pin tab" }));
  expect(st().sessions[a]?.pinned).toBe(true);
  // A pinned row has no ×; the other closes by its × …
  expect(within(bar).queryByRole("button", { name: "Close alpha" })).toBeNull();
  await userEvent.click(within(bar).getByRole("button", { name: "Close bravo" }));
  expect(within(bar).queryByRole("tab", { name: /bravo/ })).toBeNull();
  // … and middle-click leaves a pinned row open.
  fireEvent(within(bar).getByRole("tab", { name: /alpha/ }), new MouseEvent("auxclick", { button: 1, bubbles: true }));
  expect(within(bar).getByRole("tab", { name: /alpha/ })).toBeInTheDocument();
  // A right-click on another control in the bar opens nothing, the browser's menu included.
  expect(fireEvent.contextMenu(within(bar).getByRole("button", { name: "New tab" }))).toBe(false);
});

// ── Review round 1 ──────────────────────────────────────────────────────────────────────────────────────────────

it("tool_tabs_get_rows_in_left_mode_with_a_close_and_their_panel_label", async () => {
  setSetting({ tabMode: "left" });
  render(<Shell />);
  act(() => useUi.getState().openTool("tool:settings"));
  const { bar } = leftBar();
  const row = within(bar).getByRole("tab", { name: "Settings" });
  expect(row).toHaveAttribute("aria-selected", "true");
  expect(row).toHaveAttribute("tabindex", "0");
  // The panel is labelled by that row.
  const panel = document.getElementById("panel-tool:settings");
  expect(panel?.getAttribute("aria-labelledby")).toBe(row.id);
  await userEvent.click(within(bar).getByRole("button", { name: "Close Settings" }));
  expect(within(bar).queryByRole("tab", { name: "Settings" })).toBeNull();
  expect(within(bar).getByRole("tab", { name: "Hosts" })).toHaveAttribute("aria-selected", "true");
});

it("arrow_keys_skip_rows_in_a_folded_group", async () => {
  setSetting({ tabMode: "left", groupByVault: true });
  const team = openUp("h2", "team-db");
  const mine = openUp("h1", "mine");
  useUi.setState({ active: mine });
  render(<Shell />);
  const { bar } = leftBar();
  // Personal is open, so its group comes first; fold the team's.
  await userEvent.click(within(bar).getByRole("button", { name: "Platform team" }));
  within(bar).getByRole("tab", { name: /mine/ }).focus();
  await userEvent.keyboard("{ArrowDown}");
  // Past the last visible row it wraps to Hosts; the hidden team session is never activated.
  expect(useUi.getState().active).not.toBe(team);
  expect(within(bar).getByRole("tab", { name: "Hosts" })).toHaveFocus();
  await userEvent.keyboard("{End}");
  expect(within(bar).getByRole("tab", { name: /mine/ })).toHaveFocus();
});

it("collapsed_group_headings_keep_the_vault_name", () => {
  setSetting({ tabMode: "left", groupByVault: true, barCollapsed: true });
  openUp("h2", "team-db");
  render(<Shell />);
  const head = within(leftBar().bar).getByRole("button", { name: "Platform team" });
  expect(head).toHaveAttribute("title", "Platform team");
});

it("peek_closes_after_a_menu_and_on_collapse", async () => {
  setSetting({ tabMode: "left", barCollapsed: true, expandOnHover: true });
  render(<Shell />);
  const { bar } = leftBar();
  vi.useFakeTimers();
  fireEvent.pointerEnter(bar);
  act(() => void vi.advanceTimersByTime(200));
  expect(bar).toHaveAttribute("data-peek");
  vi.useRealTimers();
  // A bar menu open while the pointer leaves keeps the peek; once it closes, the next move outside ends it.
  fireEvent.click(within(bar).getByRole("button", { name: "Session options" }));
  await screen.findByRole("menuitemcheckbox", { name: "Group by vault" });
  fireEvent.pointerLeave(bar);
  expect(bar).toHaveAttribute("data-peek");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.pointerMove(document.body);
  expect(bar).not.toHaveAttribute("data-peek");
  // Expand then collapse again (the shortcut): no peek comes back by itself.
  vi.useFakeTimers();
  fireEvent.pointerEnter(bar);
  act(() => void vi.advanceTimersByTime(200));
  vi.useRealTimers();
  expect(bar).toHaveAttribute("data-peek");
  act(() => setSetting({ barCollapsed: false }));
  act(() => setSetting({ barCollapsed: true }));
  expect(bar).not.toHaveAttribute("data-peek");
});

it("vault_tab_names_the_vault_in_its_tooltip", () => {
  render(<Shell />);
  const tab = screen.getByRole("button", { name: "Personal, switch vault" });
  expect(tab).toHaveAttribute("title", "Personal, switch vault");
});

it("known_hosts_hide_the_vault_line", async () => {
  render(<Shell />);
  await userEvent.click(screen.getByRole("tab", { name: "Keychain" }));
  expect(await screen.findByText("In Personal")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("tab", { name: "Known hosts" }));
  expect(screen.getByRole("heading", { name: "Keychain" })).toBeVisible();
  expect(screen.queryByText("In Personal")).toBeNull();
});

/** A fresh launch: the module's restore runs again and the settings are read back from this device. */
const restart = () => {
  suspendTabs();
  useHosts.setState({ navVault: null, loaded: false, vaults: [] });
  useSettings.setState(readSettings());
};
const unlockAgain = () => act(async () => void (await useHosts.getState().refresh()));

it("remember_last_vault_across_lock_and_restart", async () => {
  render(<Shell />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
  act(() => showVault("t1"));
  expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}")).toMatchObject({ lastVault: "t1" });
  await act(async () => {
    await listCommands()
      .find((c) => c.id === "vault.lock")
      ?.run();
  });
  // Locked: nothing of the vault shows; after unlock the same vault is back in view.
  expect(useHosts.getState().navVault).toBeNull();
  await unlockAgain();
  expect(useHosts.getState().navVault).toBe("t1");
  restart();
  await unlockAgain();
  expect(useHosts.getState().navVault).toBe("t1");
  // Choosing Personal is remembered too.
  act(() => showVault("p"));
  restart();
  await unlockAgain();
  expect(useHosts.getState().navVault).toBeNull();
});

it("after_lock_the_restore_uses_this_unlocks_vault_list", async () => {
  render(<Shell />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
  act(() => showVault("t1"));
  await act(async () => {
    await listCommands()
      .find((c) => c.id === "vault.lock")
      ?.run();
  });
  expect(useHosts.getState().vaults).toEqual([]);
  // The list fails on unlock: the pre-lock list is gone, so Personal shows and the memory stays.
  const { commands } = await import("../bindings");
  vi.mocked(commands.listVaults).mockRejectedValueOnce(new Error("busy"));
  await unlockAgain();
  expect(useHosts.getState().navVault).toBeNull();
  expect(useSettings.getState().lastVault).toBe("t1");
});

it("removed_last_vault_falls_back_to_personal", async () => {
  setSetting({ lastVault: "gone" });
  restart();
  render(<Shell />);
  await waitFor(() => expect(useHosts.getState().loaded).toBe(true));
  expect(useHosts.getState().navVault).toBeNull();
  // A failed vault list is not "gone": nothing is decided against an empty list.
  setSetting({ lastVault: "t1" });
  restart();
  const { commands } = await import("../bindings");
  vi.mocked(commands.listVaults).mockRejectedValueOnce(new Error("busy"));
  await unlockAgain();
  expect(useHosts.getState().navVault).toBeNull();
  expect(useSettings.getState().lastVault).toBe("t1");
  // The vault in view is removed: Personal comes into view and is what comes back (rejoining it later never pulls
  // the view back to it).
  await unlockAgain();
  act(() => showVault("t1"));
  vi.mocked(commands.listVaults).mockResolvedValueOnce([
    { ...TEAM, id: "p", name: "Personal", role: "owner", remote: null },
  ] as never);
  await unlockAgain();
  expect(useHosts.getState().navVault).toBeNull();
  expect(useSettings.getState().lastVault).toBeNull();
});

it("ctrl_shift_b_is_left_alone_with_tabs_on_top", () => {
  render(<Shell />);
  // Not swallowed: the terminal (and the shell) get it.
  expect(fireEvent.keyDown(window, { key: "B", ctrlKey: true, shiftKey: true })).toBe(true);
  expect(useSettings.getState().barCollapsed).toBe(false);
});

it("reopen_closed_tab_reopens_a_team_host_in_its_own_vault_while_personal_is_open", async () => {
  useClosedTabs.setState({ tabs: [] });
  setSetting({ tabMode: "left" });
  openUp("h2", "team-db");
  render(<Shell />);
  const { bar } = leftBar();
  await userEvent.click(within(bar).getByRole("button", { name: "Close team-db" }));
  expect(useHosts.getState().navVault).toBeNull();
  act(() => {
    void listCommands()
      .find((c) => c.id === "tabs.reopen")
      ?.run();
  });
  const row = within(bar).getByRole("tab", { name: /team-db/ });
  expect(row).toHaveTextContent("Platform, ");
  expect(Object.values(st().sessions).map((s) => s.hostId)).toEqual(["h2"]);
});
