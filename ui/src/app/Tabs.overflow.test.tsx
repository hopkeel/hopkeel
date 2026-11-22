import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
import { host } from "../extensions/testManifest";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setActive, useUi } from "../state/ui";
import { Shell } from "./App";

// jsdom has no layout: every tab is 100 px wide (+2 gap), New tab 30, "+N" 34; the strip is `room` px.
let room = 0;
const offset = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth");
const client = Object.getOwnPropertyDescriptor(Element.prototype, "clientWidth");
let ids: string[] = [];
// The strip's ResizeObserver: a test calls it as a window resize would.
let resized: (() => void)[] = [];
beforeEach(() => {
  room = 700;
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
      return this.classList.contains("tabstrip") ? room : 0;
    },
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      cb: () => void;
      constructor(cb: () => void) {
        this.cb = cb;
      }
      observe(el: Element) {
        if (el.classList.contains("tabstrip")) resized.push(this.cb);
      }
      disconnect() {}
    },
  );
  resized = [];
  useSessions.setState({ sessions: {} });
  const s = useSessions.getState();
  ids = Array.from({ length: 10 }, (_, i) => s.open({ quick: `u@h${i}` }, `host-${i}`));
});
afterEach(() => {
  if (offset) Object.defineProperty(HTMLElement.prototype, "offsetWidth", offset);
  if (client) Object.defineProperty(Element.prototype, "clientWidth", client);
  vi.unstubAllGlobals();
});

const frame = () => act(() => new Promise((r) => requestAnimationFrame(() => r(undefined))));
const over = (id: string) => document.getElementById(`tab-${id}`)?.parentElement?.hasAttribute("data-over");
const more = () => screen.getByRole("button", { name: /more tabs?$/ });

it("with more tabs than room, the right ones collapse into +N; the active one stays visible", async () => {
  // 700 - 30 (New tab) = 670 of room, less +N: Hosts, Keychain and three tabs at 102 each, then the active one.
  render(<Shell />);
  await frame();
  const active = ids[9] ?? "";
  expect(useUi.getState().active).toBe(active);
  expect(over(active)).toBe(false);
  const hidden = ids.filter(over);
  expect(hidden).toEqual(ids.slice(3, 9));
  expect(more()).toHaveTextContent("+6");
  expect(more()).toHaveAttribute("aria-label", "6 more tabs");
  expect(more()).toHaveAttribute("title", "6 more tabs");
  expect(more()).toHaveAttribute("aria-haspopup", "menu");
});

it("one tab in +N reads 1 more tab", async () => {
  // 30 (New tab) + 34 (+N) + Hosts, Keychain and nine tabs at 102: the tenth tab is hidden.
  room = 30 + 34 + 2 + 11 * 102; // the vault tab: 0 px wide here, plus its gap
  render(<Shell />);
  await frame();
  expect(ids.filter(over)).toHaveLength(1);
  expect(screen.getByRole("button", { name: "1 more tab" })).toHaveAttribute("title", "1 more tab");
});

it("everything fits: no +N", async () => {
  room = 2000;
  render(<Shell />);
  await frame();
  expect(screen.queryByRole("button", { name: /more tabs$/ })).toBeNull();
  expect(ids.some(over)).toBe(false);
});

it("+N lists the hidden tabs in order; choosing one activates it and brings it into view", async () => {
  render(<Shell />);
  await frame();
  await userEvent.click(more());
  const menu = await screen.findByRole("menu", { name: "More tabs" });
  const rows = within(menu).getAllByRole("menuitem");
  expect(rows.map((r) => r.textContent)).toEqual(["host-3", "host-4", "host-5", "host-6", "host-7", "host-8"]);
  await userEvent.click(rows[2] as HTMLElement); // as: getAllByRole found six
  expect(useUi.getState().active).toBe(ids[5]);
  await frame();
  expect(over(ids[5] ?? "")).toBe(false);
  expect(over(ids[9] ?? "")).toBe(true);
});

it("Ctrl+Tab cycles through every tab, hidden ones included; Ctrl+Shift+Tab goes back", async () => {
  act(() => setActive(ids[4] ?? ""));
  render(<Shell />);
  await frame();
  expect(over(ids[5] ?? "")).toBe(true);
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe(ids[5]);
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true, shiftKey: true });
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true, shiftKey: true });
  expect(useUi.getState().active).toBe(ids[3]);
  act(() => setActive(ids[9] ?? ""));
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe("hosts");
});

it("Ctrl+Tab is left alone under an open dialog or in the flyover, but a closing menu does not block it", async () => {
  act(() => setActive(ids[4] ?? ""));
  render(<Shell />);
  await frame();
  const add = (html: string) => {
    const el = document.createElement("div");
    el.innerHTML = html;
    document.body.append(el);
    return el;
  };
  const dialog = add('<div role="dialog" data-open=""></div>');
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe(ids[4]);
  dialog.remove();
  const fly = add('<div class="flyover"><input /></div>');
  fireEvent.keyDown(fly.querySelector("input") ?? fly, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe(ids[4]);
  fly.remove();
  // A menu playing its exit motion is still in the DOM, without data-open: the key is ours again.
  const closing = add('<div role="menu"></div>');
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe(ids[5]);
  closing.remove();
});

it("arrow keys skip the hidden tabs", async () => {
  act(() => setActive(ids[4] ?? ""));
  render(<Shell />);
  await frame();
  screen.getByRole("tab", { name: /host-4/ }).focus();
  // host-5 to host-9 are in +N: the next tab in the strip is Hosts again.
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: /Hosts/ })).toHaveFocus();
});

it("one menu at a time: a right-click on a tab closes +N and opens the tab's menu; Shift+F10 opens it too", async () => {
  render(<Shell />);
  await frame();
  await userEvent.click(more());
  await screen.findByRole("menu", { name: "More tabs" });
  fireEvent.contextMenu(screen.getByRole("tab", { name: /host-1/ }));
  await vi.waitFor(() => expect(screen.queryByRole("menu", { name: "More tabs" })).toBeNull());
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu", { name: "Tab actions" })).toBeNull());
  screen.getByRole("tab", { name: /host-9/ }).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
});

it("opening a tab into a full strip keeps +N from the first render: the new tab counts as the widest until measured", async () => {
  render(<Shell />);
  await frame();
  let added = "";
  act(() => {
    added = useSessions.getState().open({ quick: "u@new" }, "new-tab");
  });
  // Same render, no frame yet: still collapsed, and the new (active) tab is in the strip.
  expect(more()).toBeInTheDocument();
  expect(over(added)).toBe(false);
  expect(ids.filter(over).length).toBeGreaterThan(0);
  await frame();
  expect(more()).toHaveTextContent("+7");
});

it("+N closes (and frees the menu registry) when every tab fits again", async () => {
  render(<Shell />);
  await frame();
  await userEvent.click(more());
  await screen.findByRole("menu", { name: "More tabs" });
  room = 2000;
  act(() => resized.forEach((cb) => cb()));
  await frame();
  await vi.waitFor(() => expect(screen.queryByRole("menu", { name: "More tabs" })).toBeNull());
  expect(screen.queryByRole("button", { name: /more tabs$/ })).toBeNull();
  // Narrowed again: "+N" comes back closed (without the fix its menu would still be open and show again).
  room = 700;
  act(() => resized.forEach((cb) => cb()));
  await frame();
  expect(more()).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByRole("menu")).toBeNull();
  // The registry is free: a tab's right-click opens its menu at once.
  fireEvent.contextMenu(screen.getByRole("tab", { name: /host-1/ }));
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
});

it("a +N row shows the tab's env tag", async () => {
  useHosts.setState({ hosts: [host({ id: "h-p", label: "prod-db", tags: ["prod"] })] });
  useSessions.setState({ sessions: {} });
  const s = useSessions.getState();
  ids = [0, 1, 2, 3].map((i) => s.open({ quick: `u@h${i}` }, `host-${i}`));
  ids.push(s.open({ hostId: "h-p" }, "prod-db"));
  [5, 6, 7, 8, 9].forEach((i) => ids.push(s.open({ quick: `u@h${i}` }, `host-${i}`)));
  render(<Shell />);
  await frame();
  await userEvent.click(more());
  const row = within(await screen.findByRole("menu", { name: "More tabs" })).getByRole("menuitem", { name: /prod-db/ });
  expect(row.querySelector(".env")).toHaveTextContent("PROD");
  useHosts.setState({ hosts: [] });
});

it("tabs in +N are never a Tab stop, nor their ×", async () => {
  render(<Shell />);
  await frame();
  const seen: Element[] = [];
  for (let i = 0; i < 40; i++) {
    await userEvent.tab();
    if (document.activeElement) seen.push(document.activeElement);
  }
  expect(seen.some((el) => el.closest("[data-over]"))).toBe(false);
  expect(seen).toContain(more());
});

it("Shift+F10 on a tab's × opens that tab's menu; Ctrl+Tab leaves an open menu alone", async () => {
  render(<Shell />);
  await frame();
  screen.getByRole("button", { name: "Close host-9" }).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  expect(await screen.findByRole("menu", { name: "Tab actions" })).toBeInTheDocument();
  fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
  expect(useUi.getState().active).toBe(ids[9]);
});
