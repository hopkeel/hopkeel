import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

// The real idle card, so focus behaviour across the tab strip is what the app does.
vi.mock("../features/terminal/TerminalView", async () => {
  const { IdleCard } = await import("../features/terminal/IdleCard");
  const { ConnLogPanel } = await import("../features/connect/ConnLogPanel");
  const { useSessions: sessions } = await import("../state/sessions");
  return {
    TerminalView: ({ sessionId }: { sessionId: string }) => {
      const idle = sessions((x) => x.sessions[sessionId]?.state === "idle");
      const logOpen = sessions((x) => x.sessions[sessionId]?.logOpen);
      return (
        <div data-testid={`term-${sessionId}`}>
          {idle && <IdleCard sessionId={sessionId} />}
          {logOpen && (
            <ConnLogPanel
              id={`connlog-${sessionId}`}
              title="t"
              log={[]}
              start={0}
              onClose={() => sessions.getState().setLogOpen(sessionId, false)}
            />
          )}
        </div>
      );
    },
  };
});
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
import { buildItems } from "../features/palette/CommandPalette";
import { listCommands } from "../features/palette/commands";
import { useSessions } from "../state/sessions";
import { setActive, useUi } from "../state/ui";
import { Shell } from "./App";

let a = "",
  b = "",
  c = "",
  d = "";
beforeEach(() => {
  useSessions.setState({ sessions: {} });
  const s = useSessions.getState();
  a = s.open({ quick: "a@a" }, "alpha");
  b = s.open({ quick: "b@b" }, "bravo");
  c = s.open({ quick: "c@c" }, "charlie");
  d = s.open({ quick: "d@d" }, "delta");
  s.setPinned(c, true);
  setActive("hosts");
});
const tabNames = () => screen.getAllByRole("tab").map((t) => t.dataset.tab);

it("pinned tabs sit right after Hosts and Keychain, then a hidden divider, and have a pin and no ×", () => {
  const { container } = render(<Shell />);
  expect(tabNames()).toEqual(["hosts", "tool:keychain", c, a, b, d]);
  const divider = container.querySelector(".tab-divider");
  expect(divider).toHaveAttribute("aria-hidden", "true");
  // DOM order: charlie's tab, the divider, alpha's tab.
  expect(divider?.previousElementSibling).toContainElement(screen.getByRole("tab", { name: /charlie/ }));
  expect(screen.getByRole("tab", { name: /charlie/ })).toHaveAccessibleName("Pinned Connecting charlie");
  expect(screen.queryByRole("button", { name: "Close charlie" })).toBeNull();
  expect(screen.getByRole("button", { name: "Close alpha" })).toBeInTheDocument();
});

it("Ctrl+W and middle-click leave a pinned tab open, and the palette's Close tab is disabled for it", async () => {
  render(<Shell />);
  await userEvent.click(screen.getByRole("tab", { name: /charlie/ }));
  await userEvent.keyboard("{Control>}w{/Control}");
  await userEvent.keyboard("{Control>}{Shift>}w{/Shift}{/Control}");
  fireEvent(screen.getByRole("tab", { name: /charlie/ }), new MouseEvent("auxclick", { button: 1, bubbles: true }));
  expect(screen.getByRole("tab", { name: /charlie/ })).toBeInTheDocument();
  expect(buildItems("close tab", []).find((i) => i.id === "cmd:tab.close")?.disabled).toBe(true);
  await userEvent.click(screen.getByRole("tab", { name: /alpha/ }));
  expect(buildItems("close tab", []).find((i) => i.id === "cmd:tab.close")?.disabled).toBeFalsy();
});

it("arrow keys and Home/End move across the pinned group and the divider in visual order", async () => {
  render(<Shell />);
  screen.getByRole("tab", { name: /Hosts/ }).focus();
  await userEvent.keyboard("{ArrowRight}{ArrowRight}");
  expect(screen.getByRole("tab", { name: /charlie/ })).toHaveFocus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: /alpha/ })).toHaveFocus();
  await userEvent.keyboard("{ArrowLeft}");
  expect(screen.getByRole("tab", { name: /charlie/ })).toHaveFocus();
  await userEvent.keyboard("{End}");
  expect(screen.getByRole("tab", { name: /delta/ })).toHaveFocus();
  await userEvent.keyboard("{Home}");
  expect(screen.getByRole("tab", { name: /Hosts/ })).toHaveFocus();
});

it("the ContextMenu key opens the tab menu on its first item; Esc closes it and focus returns to the tab", async () => {
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /alpha/ });
  await userEvent.click(tab);
  await userEvent.keyboard("{ContextMenu}");
  const menu = await screen.findByRole("menu", { name: "Tab actions" });
  const items = within(menu).getAllByRole("menuitem");
  // A greyed item is named by its label; its reason is its description (P88).
  expect(items.map((i) => i.getAttribute("aria-label") ?? i.textContent)).toEqual([
    "Pin tab",
    "Connection log",
    "Save output…",
    "Split right",
    "Split down",
    "Pick for split viewCtrl+Space",
    "Broadcast…",
    "Close pane",
    "Close tabCtrl+W",
    "Close other tabs",
    "Close tabs to the right",
  ]);
  // The shortcut is shown, not read as part of the name; it is the item's aria-keyshortcuts.
  expect(within(menu).getByRole("menuitem", { name: "Close tab" })).toHaveAttribute("aria-keyshortcuts", "Control+W");
  await vi.waitFor(() => expect(items[0]).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await vi.waitFor(() => expect(tab).toHaveFocus());
  // Shift+F10 opens it too.
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
});

it("Pin tab and Unpin tab from the menu (right-click); a pinned tab's Close tab is disabled", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /bravo/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Pin tab" }));
  expect(useSessions.getState().sessions[b]?.pinned).toBe(true);
  expect(tabNames()).toEqual(["hosts", "tool:keychain", b, c, a, d]);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /charlie/ }));
  const close = await screen.findByRole("menuitem", { name: "Close tab" });
  expect(close).toHaveAttribute("aria-disabled", "true");
  expect(close).toHaveAccessibleDescription("Unpin the tab to close it.");
  expect(screen.getByRole("menuitem", { name: "Close pane" })).toHaveAccessibleDescription(
    "The tab has one pane; split it first.",
  );
  await userEvent.click(screen.getByRole("menuitem", { name: "Unpin tab" }));
  expect(useSessions.getState().sessions[c]?.pinned).toBe(false);
  expect(tabNames()).toEqual(["hosts", "tool:keychain", b, a, c, d]);
});

it("Close other tabs and Close tabs to the right never close pinned tabs", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /alpha/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Close tabs to the right" }));
  expect(tabNames()).toEqual(["hosts", "tool:keychain", c, a]);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /alpha/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Close other tabs" }));
  expect(tabNames()).toEqual(["hosts", "tool:keychain", c, a]);
  // From the pinned tab: the others go, it stays.
  fireEvent.contextMenu(screen.getByRole("tab", { name: /charlie/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Close other tabs" }));
  expect(tabNames()).toEqual(["hosts", "tool:keychain", c]);
  act(() => useUi.getState().closeTab(c));
  expect(tabNames()).toEqual(["hosts", "tool:keychain", c]);
  expect(d).not.toBe("");
});

it("the Hosts tab has no context menu", () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /Hosts/ }));
  expect(screen.queryByRole("menu")).toBeNull();
});

it("the palette's Settings command opens Settings as a closable tool tab", async () => {
  render(<Shell />);
  act(() => {
    void listCommands()
      .find((x) => x.id === "settings.open")
      ?.run();
  });
  expect(screen.getByRole("tab", { name: "Settings" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("heading", { name: "General" })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Close Settings" }));
  expect(screen.queryByRole("tab", { name: "Settings" })).toBeNull();
});

it("Shell restores saved tabs once the host list has loaded, idle and pinned first; clicking an idle tab connects it", async () => {
  const { useHosts } = await import("../state/hosts");
  const { suspendTabs, TABS_KEY } = await import("../state/tabs");
  suspendTabs();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [], loaded: false });
  localStorage.setItem(
    TABS_KEY,
    JSON.stringify({
      tabs: [
        { kind: "quick", target: "x@one", pinned: false },
        { kind: "quick", target: "y@two", pinned: true },
      ],
      active: null,
    }),
  );
  render(<Shell />);
  expect(tabNames()).toEqual(["hosts", "tool:keychain"]);
  act(() => useHosts.setState({ loaded: true }));
  expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual([
    "Hosts",
    "Keychain",
    "Pinned Not connected (restored) y@two",
    "Not connected (restored) x@one",
  ]);
  await userEvent.click(screen.getByRole("tab", { name: /x@one/ }));
  expect(screen.getByRole("tab", { name: /x@one/ })).toHaveAccessibleName("Connecting x@one");
  expect(screen.getByRole("tab", { name: /y@two/ })).toHaveAccessibleName("Pinned Not connected (restored) y@two");
  act(() => suspendTabs());
  localStorage.clear();
  useHosts.setState({ loaded: false });
});

it("arrowing across idle tabs connects nothing and keeps focus on the tab; resting connects; Enter connects at once", async () => {
  const { DWELL_MS } = await import("../state/tabs");
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  useSessions.setState({ sessions: {} });
  const [p = "", q = "", r = ""] = useSessions
    .getState()
    .restore(["p@p", "q@q", "r@r"].map((t) => ({ target: { hostId: null, quick: t }, title: t, pinned: false })));
  render(<Shell />);
  const state = (id: string) => useSessions.getState().sessions[id]?.state;
  screen.getByRole("tab", { name: /Hosts/ }).focus();
  await user.keyboard("{ArrowRight}{ArrowRight}{ArrowRight}");
  expect(screen.getByRole("tab", { name: /q@q/ })).toHaveFocus();
  expect([state(p), state(q)]).toEqual(["idle", "idle"]);
  act(() => void vi.advanceTimersByTime(DWELL_MS));
  expect([state(p), state(q), state(r)]).toEqual(["idle", "connecting", "idle"]);
  expect(screen.getByRole("tab", { name: /q@q/ })).toHaveFocus();
  // Enter on an idle tab connects at once.
  await user.keyboard("{ArrowRight}{Enter}");
  expect(state(r)).toBe("connecting");
  expect(state(p)).toBe("idle");
  vi.useRealTimers();
});

it("Connection log in the tab menu opens that tab's log panel and shows the tab", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /bravo/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Connection log" }));
  expect(useSessions.getState().sessions[b]?.logOpen).toBe(true);
  expect(useSessions.getState().sessions[a]?.logOpen).toBe(false);
  expect(useUi.getState().active).toBe(b);
  // Focus lands in the panel once the menu has closed (not back on the tab), so Esc closes it at once.
  await vi.waitFor(() => expect(screen.getByRole("log")).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  expect(useSessions.getState().sessions[b]?.logOpen).toBe(false);
});
