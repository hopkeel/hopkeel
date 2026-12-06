import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HostSummary, TunnelDto } from "../../bindings";
import { useTunnels } from "../tunnels/store";
import { row } from "../tunnels/testRows";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { showCards } from "../palette/commands";
import { toggleRail, useUi } from "../../state/ui";
import { Rail } from "./Rail";
import { listRailCards, registerRailCard, unregisterRailCard } from "./cards";
import { useRailPrefs } from "./prefs";

const base: HostSummary = {
  id: "h1",
  label: "db",
  folder: ["prod"],
  hostname: "10.0.0.1",
  port: 22,
  tags: ["web"],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};
const set = (h: Partial<HostSummary>) => useHosts.setState({ hosts: [{ ...base, ...h }] });
const TEST_IDS = ["t-a", "t-b", "t-null", "t-ext"];
const mem = () => {
  const m = new Map<string, string>();
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
  };
};
const headers = () =>
  screen.getAllByRole("heading", { level: 3 }).map((h) => h.querySelector(".rcard-title")?.textContent);
const toggleOf = (title: RegExp | string) => screen.getByRole("button", { name: new RegExp(`^${title}`) });
const bodyOf = (title: string) => {
  const el = document.getElementById(toggleOf(title).getAttribute("aria-controls") ?? "");
  if (!(el instanceof HTMLElement)) throw new Error(`no body for ${title}`);
  return el;
};
const menuOf = (title: string) => fireEvent.click(screen.getByRole("button", { name: `Actions for ${title} card` }));
const ext = () =>
  registerRailCard({ id: "t-ext", title: "Disk usage", order: 45, provider: "Host Stats", render: () => "82%" });

afterEach(() => TEST_IDS.forEach(unregisterRailCard));
beforeEach(() => {
  vi.stubGlobal("localStorage", mem());
  useUi.setState({ railOpen: true, cardsOpen: null, active: "hosts" });
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  useSessions.setState({ sessions: {} });
});

it("registry orders by order, hides null renders, and unregister removes", () => {
  registerRailCard({ id: "t-b", title: "B", order: 2000, render: () => "b" });
  registerRailCard({ id: "t-a", title: "A", order: 1999, render: () => "a" });
  registerRailCard({ id: "t-null", title: "Hidden", order: 2001, render: () => null });
  const ids = listRailCards().map((c) => c.id);
  expect(ids.indexOf("t-a")).toBeLessThan(ids.indexOf("t-b"));
  set({});
  render(<Rail tabId="hosts" hostId="h1" />);
  expect(toggleOf("B")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Hidden/ })).toBeNull();
  unregisterRailCard("t-b");
  expect(listRailCards().map((c) => c.id)).not.toContain("t-b");
});

it("shows username-only and identity variants with header summaries", () => {
  set({ username: "root" });
  const { unmount } = render(<Rail tabId="hosts" hostId="h1" />);
  expect(screen.getAllByText("root").length).toBeGreaterThan(0);
  expect(screen.getByText("username only")).toBeInTheDocument();
  expect(screen.getByText("10.0.0.1:22")).toBeInTheDocument();
  expect(toggleOf("Route")).toHaveTextContent("Direct");
  // Host and Login repeat a body row, so their summaries show only while collapsed.
  expect(toggleOf("Host")).not.toHaveTextContent("10.0.0.1");
  expect(toggleOf("Login")).not.toHaveTextContent("root");
  fireEvent.click(toggleOf("Host"));
  fireEvent.click(toggleOf("Login"));
  expect(toggleOf("Host")).toHaveTextContent("10.0.0.1");
  expect(toggleOf("Login")).toHaveTextContent("root");
  unmount();
  useRailPrefs.setState({ collapsed: {} });
  set({ username: "dev", identity: "Dev", auth: "agent", chain_labels: ["bastion"] });
  render(<Rail tabId="hosts" hostId="h1" />);
  expect(screen.getByText("Dev · SSH agent")).toBeInTheDocument();
  expect(document.querySelector(".route-path")?.textContent).toBe("bastion → db");
  expect(toggleOf("Route")).toHaveTextContent("2 hops");
});

it("route shows live hop states from the session", () => {
  set({ chain_labels: ["bastion"] });
  const id = useSessions.getState().open({ hostId: "h1" }, "db");
  useSessions
    .getState()
    .applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  useSessions.getState().applyEvent(id, {
    type: "Progress",
    data: { hop_index: 1, label: "db", state: { type: "Failed", data: "refused" } },
  });
  render(<Rail tabId="hosts" hostId="h1" session={useSessions.getState().sessions[id]} />);
  expect(screen.getByText("refused")).toBeInTheDocument();
  expect(toggleOf("Session")).toHaveTextContent("connecting");
  expect(screen.getByText("Connecting")).toBeInTheDocument(); // the body keeps the capital
  expect(screen.getByText("up")).toBeInTheDocument(); // rail wording for an Up hop
});

it("route of a direct connection says Direct with no hop list; multi-hop lists every hop", () => {
  set({});
  const id = useSessions.getState().open({ hostId: "h1" }, "db");
  useSessions
    .getState()
    .applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "db", state: { type: "Up" } } });
  const { unmount } = render(<Rail tabId="t" hostId="h1" session={useSessions.getState().sessions[id]} />);
  // "Direct" is the summary; there is no body, so the card is its header alone.
  expect(toggleOf("Route")).toHaveTextContent("Direct");
  expect(toggleOf("Route")).not.toHaveAttribute("aria-expanded");
  expect(toggleOf("Route")).not.toHaveAttribute("aria-controls");
  expect(screen.getAllByText("Direct")).toHaveLength(1);
  unmount();
  set({ chain_labels: ["bastion"] });
  const s = useSessions.getState();
  s.applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "db", state: { type: "Up" } } });
  render(<Rail tabId="t" hostId="h1" session={useSessions.getState().sessions[id]} />);
  expect(toggleOf("Route")).toHaveTextContent("2 hops");
  const multi = bodyOf("Route");
  expect(
    within(multi)
      .getAllByRole("term")
      .map((t) => t.textContent),
  ).toEqual(["1", "2"]);
  expect(multi).toHaveTextContent("bastion");
});

it("the Session card shows the program title when one is set and the setting is on", () => {
  set({});
  const st = useSessions.getState();
  const id = st.open({ hostId: "h1" }, "db");
  st.markUp(id, "b");
  const view = () => render(<Rail tabId="hosts" hostId="h1" session={useSessions.getState().sessions[id]} />);
  const { unmount } = view();
  expect(within(bodyOf("Session")).queryByText("Title")).toBeNull();
  unmount();
  act(() => st.setOscTitle(id, "vim app.toml"));
  const second = view();
  expect(within(bodyOf("Session")).getByText("Title")).toBeInTheDocument();
  expect(within(bodyOf("Session")).getByText("vim app.toml")).toBeInTheDocument();
  second.unmount();
  setSetting({ programTitles: false });
  view();
  expect(within(bodyOf("Session")).queryByText("Title")).toBeNull();
  setSetting({ programTitles: true });
});

it("a quick connect shows no Route card until its first progress event", () => {
  const id = useSessions.getState().open({ quick: "root@edge" }, "edge");
  const { unmount } = render(<Rail tabId="t" hostId={null} session={useSessions.getState().sessions[id]} />);
  expect(screen.queryByRole("button", { name: /^Route/ })).toBeNull();
  unmount();
  useSessions
    .getState()
    .applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "edge", state: { type: "Up" } } });
  render(<Rail tabId="t" hostId={null} session={useSessions.getState().sessions[id]} />);
  expect(toggleOf("Route")).toHaveTextContent("Direct");
});

it("has no title row or hide button, and renders nothing when closed", () => {
  set({});
  const { container } = render(<Rail tabId="hosts" hostId="h1" />);
  expect(screen.getByRole("complementary", { name: "Rail" })).toBeInTheDocument();
  expect(screen.queryByRole("heading", { name: "Details" })).toBeNull();
  expect(screen.queryByRole("button", { name: /hide details/i })).toBeNull();
  act(() => toggleRail());
  expect(localStorage.getItem("hopkeel.rail.open")).toBe("0");
  expect(container).toBeEmptyDOMElement();
});

// Second pass B-M8: the editor flyover hides the rail without unmounting it, so its cards keep their state (no
// remount, no re-poll) when the flyover closes.
it("the flyover hides the rail in place; its cards are the same nodes when it comes back", () => {
  set({});
  useUi.setState({ railOpen: true, editor: null });
  render(<Rail tabId="hosts" hostId="h1" />);
  const aside = screen.getByRole("complementary", { name: "Rail" });
  const first = aside.querySelector("section");
  act(() => useUi.setState({ editor: { kind: "identity", id: null } }));
  expect(screen.queryByRole("complementary", { name: "Rail" })).toBeNull();
  expect(aside).not.toBeVisible();
  act(() => useUi.setState({ editor: null }));
  expect(screen.getByRole("complementary", { name: "Rail" })).toBe(aside);
  expect(aside.querySelector("section")).toBe(first);
});

it("hints when no host is selected", () => {
  render(<Rail tabId="hosts" hostId={null} />);
  expect(screen.getByText("Select a host to see its details")).toBeInTheDocument();
});

it("migrates the old details key to hopkeel.rail.open once", async () => {
  // oxlint-disable-next-line eslint/no-useless-concat -- split on purpose, see the trailing comment
  const OLD = "hopkeel.details" + ".open"; // split so the rename grep gate only sees the real read
  const store = mem();
  store.setItem(OLD, "0");
  vi.stubGlobal("localStorage", store);
  vi.resetModules();
  const { useUi: fresh } = await import("../../state/ui");
  expect(fresh.getState().railOpen).toBe(false);
  expect(store.getItem("hopkeel.rail.open")).toBe("0");
  expect(store.getItem(OLD)).toBeNull();
});

it("collapse toggles aria-expanded, persists across a remount, and honours defaultCollapsed", () => {
  set({});
  const { unmount } = render(<Rail tabId="hosts" hostId="h1" />);
  expect(toggleOf("Tunnels")).toHaveAttribute("aria-expanded", "false");
  expect(toggleOf("Host")).toHaveAttribute("aria-expanded", "true");
  fireEvent.click(toggleOf("Host"));
  expect(toggleOf("Host")).toHaveAttribute("aria-expanded", "false");
  expect(JSON.parse(localStorage.getItem("hopkeel.rail.cards") ?? "null").collapsed).toEqual({ "core.host": true });
  unmount();
  render(<Rail tabId="hosts" hostId="h1" />);
  expect(toggleOf("Host")).toHaveAttribute("aria-expanded", "false");
  expect(toggleOf("Login")).toHaveAttribute("aria-expanded", "true");
  expect(document.getElementById(toggleOf("Host").getAttribute("aria-controls") ?? "")).toBeInTheDocument();
});

it("Alt+ArrowDown moves a card and persists", () => {
  set({});
  render(<Rail tabId="hosts" hostId="h1" />);
  expect(headers().slice(0, 2)).toEqual(["Host", "Login"]);
  fireEvent.keyDown(toggleOf("Host"), { key: "ArrowDown", altKey: true });
  expect(headers().slice(0, 2)).toEqual(["Login", "Host"]);
  expect(JSON.parse(localStorage.getItem("hopkeel.rail.cards") ?? "null").order.slice(0, 2)).toEqual([
    "core.login",
    "core.host",
  ]);
  fireEvent.keyDown(toggleOf("Host"), { key: "ArrowUp", altKey: true });
  expect(headers().slice(0, 2)).toEqual(["Host", "Login"]);
});

it("ignores an unknown stored id and slots a new card in by order", () => {
  set({});
  useRailPrefs.setState({ order: ["ghost", "core.route", "core.host", "core.login", "core.session", "core.tunnels"] });
  ext();
  render(<Rail tabId="hosts" hostId="h1" />);
  // Disk usage (45) was not stored: it goes before the first stored card with a larger order (Tunnels, 50).
  expect(headers()).toEqual(["Route", "Host", "Login", "Disk usage", "Tunnels"]);
});

it("card menu: provider line, extension settings only for provider cards, hide updates footer", () => {
  set({});
  ext();
  render(<Rail tabId="hosts" hostId="h1" />);
  menuOf("Host");
  expect(screen.getByRole("menu")).toHaveTextContent("Built into Hopkeel");
  expect(screen.getByRole("menuitem", { name: /Move up/ })).toHaveTextContent("Alt+↑");
  expect(screen.queryByRole("menuitem", { name: "Extension settings…" })).toBeNull();
  fireEvent.click(screen.getByRole("menuitem", { name: "Hide card" }));
  expect(screen.queryByRole("button", { name: /^Host/ })).toBeNull();
  expect(screen.getByText("1 hidden card")).toBeInTheDocument();
  menuOf("Disk usage");
  expect(screen.getByRole("menu")).toHaveTextContent("Provided by Host Stats (extension)");
  expect(screen.getByRole("menuitem", { name: "Extension settings…" })).toBeInTheDocument();
});

it("card menu opens from the keyboard, arrows between items, and Escape returns focus to ⋯", async () => {
  set({});
  render(<Rail tabId="hosts" hostId="h1" />);
  const more = screen.getByRole("button", { name: "Actions for Host card" });
  more.focus();
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByRole("menu")).toBeInTheDocument();
  expect(more).toHaveAttribute("data-popup-open");
  const items = screen.getAllByRole("menuitem");
  await userEvent.keyboard("{ArrowDown}");
  await waitFor(() => expect(items.some((i) => i === document.activeElement)).toBe(true));
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await waitFor(() => expect(more).toHaveFocus());
});

const openChecklist = () => {
  fireEvent.click(screen.getByRole("button", { name: "Cards…" }));
  return screen.getByRole("dialog", { name: "Cards in the rail" });
};

it("checklist groups by provider; the group checkbox toggles all and is partially checked when mixed", () => {
  set({});
  ext();
  render(<Rail tabId="hosts" hostId="h1" />);
  const dlg = openChecklist();
  const groups = within(dlg)
    .getAllByRole("group")
    .map((g) => g.getAttribute("aria-label"))
    .filter((n) => n !== "Show");
  expect(groups).toEqual(["Built into Hopkeel", "Host Stats"]);
  expect(dlg).toHaveTextContent("7 of 7 shown");
  const core = within(dlg).getByRole("checkbox", { name: "Built into Hopkeel" });
  fireEvent.click(within(dlg).getByRole("checkbox", { name: "Tunnels" }));
  expect(core).toBePartiallyChecked();
  expect(dlg).toHaveTextContent("5 of 6");
  fireEvent.click(core); // mixed -> show all
  expect(core).toBeChecked();
  fireEvent.click(core); // all -> hide all
  expect(core).not.toBeChecked();
  expect(core).not.toBePartiallyChecked();
  expect(screen.getByText("6 hidden cards")).toBeInTheDocument();
});

it("checklist filter, segmented control and reset", () => {
  set({});
  ext();
  render(<Rail tabId="hosts" hostId="h1" />);
  const dlg = openChecklist();
  fireEvent.change(within(dlg).getByRole("searchbox", { name: "Filter cards" }), { target: { value: "host stats" } });
  expect(within(dlg).queryByRole("checkbox", { name: "Tunnels" })).toBeNull();
  expect(within(dlg).getByRole("checkbox", { name: "Disk usage" })).toBeInTheDocument();
  fireEvent.change(within(dlg).getByRole("searchbox", { name: "Filter cards" }), { target: { value: "zzz" } });
  expect(within(dlg).getByText("No cards match.")).toBeInTheDocument();
  fireEvent.change(within(dlg).getByRole("searchbox", { name: "Filter cards" }), { target: { value: "" } });
  fireEvent.click(within(dlg).getByRole("button", { name: "Built-in" }));
  expect(within(dlg).queryByRole("checkbox", { name: "Disk usage" })).toBeNull();
  fireEvent.click(within(dlg).getByRole("button", { name: "Extensions" }));
  expect(within(dlg).queryByRole("checkbox", { name: "Tunnels" })).toBeNull();
  fireEvent.click(within(dlg).getByRole("button", { name: "All" }));
  fireEvent.click(within(dlg).getByRole("checkbox", { name: "Tunnels" }));
  fireEvent.click(toggleOf("Host"));
  fireEvent.keyDown(toggleOf("Host"), { key: "ArrowDown", altKey: true });
  fireEvent.click(within(dlg).getByRole("button", { name: "Reset order and visibility" }));
  expect(useRailPrefs.getState()).toMatchObject({ collapsed: {}, order: [], hidden: {} });
  expect(headers().slice(0, 2)).toEqual(["Host", "Login"]);
  expect(toggleOf("Tunnels")).toHaveAttribute("aria-expanded", "false");
});

it("Escape closes the checklist and returns focus to Cards…", () => {
  set({});
  render(<Rail tabId="hosts" hostId="h1" />);
  const dlg = openChecklist();
  fireEvent.keyDown(dlg, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("button", { name: "Cards…" })).toHaveFocus();
});

it("with several rails mounted, only the active tab's rail shows a working checklist", () => {
  set({});
  useUi.setState({ active: "s1" });
  render(
    <div hidden>
      <Rail tabId="hosts" hostId="h1" />
    </div>,
  );
  render(<Rail tabId="s1" hostId="h1" />);
  const btn = screen.getByRole("button", { name: "Cards…" }); // the hidden rail's button is not exposed
  fireEvent.click(btn);
  const dlg = screen.getByRole("dialog", { name: "Cards in the rail" });
  const box = within(dlg).getByRole("checkbox", { name: "Tunnels" });
  expect(box).toBeChecked();
  fireEvent.pointerDown(box);
  fireEvent.click(box);
  expect(box).not.toBeChecked();
  expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(1);
  fireEvent.keyDown(dlg, { key: "Escape" });
  expect(btn).toHaveFocus();
});

it("showCards opens the active tab's checklist only, and ignores an id that is not an open tab", () => {
  set({});
  useUi.setState({ railOpen: true, active: "gone", cardsOpen: null });
  act(() => showCards());
  expect(useUi.getState().cardsOpen).toBeNull();
  const s1 = useSessions.getState().open({ quick: "a@b" });
  useUi.setState({ railOpen: true, active: s1 });
  render(
    <div hidden>
      <Rail tabId="hosts" hostId="h1" />
    </div>,
  );
  render(<Rail tabId={s1} hostId="h1" />);
  act(() => showCards());
  expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(1);
});

it.each([
  ["corrupted JSON", "{not json"],
  [
    "wrong shapes",
    JSON.stringify({ collapsed: { "core.host": "yes", "core.login": true }, order: [1, "core.login"], hidden: [] }),
  ],
])("ignores bad stored card prefs: %s", async (_n, raw) => {
  const store = mem();
  store.setItem("hopkeel.rail.cards", raw);
  vi.stubGlobal("localStorage", store);
  vi.resetModules();
  const { useRailPrefs: fresh } = await import("./prefs");
  const p = fresh.getState();
  expect(p.hidden).toEqual({});
  if (raw === "{not json") expect(p).toMatchObject({ collapsed: {}, order: [] });
  else expect(p).toMatchObject({ collapsed: { "core.login": true }, order: ["core.login"] });
});

it("the Tunnels card lists the host's tunnels and its summary follows the running count", () => {
  set({});
  const t = (id: string, state: TunnelDto["state"]) =>
    row({ id, label: id, state, run_id: state === "up" ? id : null });
  useTunnels.setState({ rows: [t("pg", "up"), t("web", "stopped"), { ...t("x", "up"), host_id: "h2" }] });
  render(<Rail tabId="hosts" hostId="h1" />);
  const sum = () => toggleOf("Tunnels").querySelector(".rcard-sum")?.textContent;
  expect(sum()).toBe("1");
  fireEvent.click(toggleOf("Tunnels"));
  expect(within(bodyOf("Tunnels")).getByRole("button", { name: "Stop pg" })).toBeInTheDocument();
  expect(within(bodyOf("Tunnels")).getByRole("button", { name: "Start web" })).toBeInTheDocument();
  act(() => useTunnels.setState({ rows: [t("pg", "up"), t("web", "up")] }));
  expect(sum()).toBe("2");
  act(() => useTunnels.setState({ rows: [] }));
});

it("a card header's right-click and Shift+F10 open its ⋯ menu's items (A-09)", async () => {
  set({});
  ext();
  render(<Rail tabId="hosts" hostId="h1" />);
  menuOf("Disk usage");
  const names = () =>
    within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((i) => i.textContent);
  const dots = names();
  expect(dots).toEqual(["Move upAlt+↑", "Move downAlt+↓", "Hide card", "Extension settings…"]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  const toggle = screen.getByRole("button", { name: /^Disk usage/ });
  fireEvent.contextMenu(toggle);
  await screen.findByRole("menu");
  expect(names()).toEqual(dots);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  toggle.focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await screen.findByRole("menu");
  expect(names()).toEqual(dots);
});

it("the host's details edit in place: Host card its host, Login card its identity, Route card each hop; none read-only", async () => {
  useHosts.setState({
    hosts: [
      { ...base, identity: "ops", identity_id: "i1", chain_labels: ["bastion"], chain_ids: ["b1"] },
      { ...base, id: "b1", label: "bastion", folder: [] },
    ],
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "agent", vault_id: "v" }],
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  render(<Rail tabId="hosts" hostId="h1" />);
  const card = (title: string) => toggleOf(title).closest("section") as HTMLElement;
  await userEvent.click(within(card("Host")).getByRole("button", { name: "Edit db…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  act(() => useUi.setState({ editor: null }));
  await userEvent.click(within(card("Login")).getByRole("button", { name: "Edit identity ops…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  act(() => useUi.setState({ editor: null }));
  // No session yet: the saved route, a pencil per stop.
  expect(card("Route").querySelector(".route-path")?.textContent).toBe("bastion → db");
  await userEvent.click(within(card("Route")).getByRole("button", { name: "Edit bastion…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "b1", folder: [] });
  act(() => useUi.setState({ editor: null }));
  // With a session: each hop row of the live route.
  const s = useSessions.getState().open({ hostId: "h1" }, "db");
  act(() => {
    for (const [hop_index, label] of ["bastion", "db"].entries())
      useSessions.getState().applyEvent(s, { type: "Progress", data: { hop_index, label, state: { type: "Up" } } });
  });
  const { unmount } = render(<Rail tabId={s} hostId="h1" session={useSessions.getState().sessions[s]} />);
  const live = screen.getAllByRole("complementary", { name: "Rail" })[1] as HTMLElement;
  const route = within(live)
    .getByRole("button", { name: /^Route/ })
    .closest("section") as HTMLElement;
  expect(within(route).getByRole("button", { name: "Edit bastion…" })).toBeInTheDocument();
  expect(within(route).getByRole("button", { name: "Edit db…" })).toBeInTheDocument();
  unmount();
  // A read-only vault: no pencils anywhere.
  act(() => useHosts.setState({ vaults: [{ id: "v", role: "owner", read_only: true } as never] })); // why: as above
  expect(screen.queryByRole("button", { name: /^Edit / })).toBeNull();
});

it("a card's menu edits its host; the Login card's edits the identity", async () => {
  set({ identity: "ops", identity_id: "i1" });
  useHosts.setState({
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "agent", vault_id: "v" }],
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  render(<Rail tabId="hosts" hostId="h1" />);
  await userEvent.click(screen.getByRole("button", { name: "Actions for Host card" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  // The flyover hides the rail; it is back once the editor closes.
  act(() => useUi.setState({ editor: null }));
  await userEvent.click(screen.getByRole("button", { name: "Actions for Login card" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit identity…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  // An extension's card (Host Stats' disk usage) edits the host too.
  act(() => {
    useUi.setState({ editor: null });
    ext();
  });
  await userEvent.click(screen.getByRole("button", { name: "Actions for Disk usage card" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
});
