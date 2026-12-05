// Owner R4 (board OwnerTabs, split across vaults): pick sessions from any vault, open a layout, sketch one, reshape
// by dragging, close a pane. The sessions keep their tabs: no terminal ever unmounts (that would end its SSH session).
import { act, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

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
    listHosts: vi.fn(async () => [
      host("h1", "mine", "p"),
      host("h2", "team-db", "t1"),
      host("h3", "team-api", "t1"),
      host("h4", "box4", "p"),
      host("h5", "box5", "p"),
    ]),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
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
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setSetting } from "../state/tabs";
import { useUi } from "../state/ui";
import { useSplit } from "../features/split/split";
import { leaves } from "../features/panes/panes";
import { useUnseen } from "./sessionMarks";
import { Shell } from "./App";
import { IS_MAC } from "./platform";
import { listCommands } from "../features/palette/commands";
import { splitPane, usePanes } from "../features/panes/panes";
import { useSidePane } from "../features/sidepane/useSidePane";
import { FILES_VIEW } from "../features/files/useSftp";

/** Makes `second` a pane beside the tab's first session (an M2 split), without the split guard. */
const splitPaneState = (tab: string, second: string) =>
  usePanes.setState((p) => ({
    trees: {
      ...p.trees,
      [tab]: {
        kind: "split",
        dir: "row",
        ratio: 0.5,
        a: { kind: "leaf", sessionId: tab },
        b: { kind: "leaf", sessionId: second },
      },
    },
  }));

const st = () => useSessions.getState();
const openUp = (hostId: string, title: string) => {
  const id = st().open({ hostId }, title);
  st().markUp(id, `b-${id}`);
  return id;
};
const pickMod = IS_MAC ? { metaKey: true } : { ctrlKey: true };
const tab = (name: RegExp) => screen.getByRole("tab", { name });
const panel = (id: string) => document.getElementById(`panel-${id}`) as HTMLElement;

let mine = "",
  db = "",
  api = "";
beforeEach(async () => {
  mounts.mockReset();
  unmounts.mockReset();
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useSplit.setState({ picked: [], refused: false, tree: null, sketching: false, saved: [], dragging: null });
  useHosts.setState({ navVault: null });
  useUi.setState({ active: "hosts" });
  usePanes.setState({ trees: {}, focused: {} });
  useSidePane.setState({ tabs: {} });
  setSetting({ tabMode: "top", barCollapsed: false, expandOnHover: false, groupByVault: false });
  mine = openUp("h1", "mine");
  db = openUp("h2", "team-db");
  api = openUp("h3", "team-api");
});
const renderLoaded = async () => {
  render(<Shell />);
  await waitFor(() => expect(useHosts.getState().vaults).toHaveLength(2));
};
/** Picks the three tabs (team-db first) and opens "One large, two beside" from the tray. */
const openThree = async () => {
  fireEvent.click(tab(/team-db/), pickMod);
  fireEvent.click(tab(/mine/), pickMod);
  fireEvent.click(tab(/team-api/), pickMod);
  await userEvent.click(screen.getByRole("button", { name: "One large, two beside" }));
};

it("picks tabs from any vault with numbers, offers layouts, refuses a fifth, and Esc clears", async () => {
  const b4 = openUp("h4", "box4");
  const b5 = openUp("h5", "box5");
  await renderLoaded();
  fireEvent.click(tab(/team-db/), pickMod);
  // A pick is not a switch.
  expect(useUi.getState().active).toBe(b5);
  expect(tab(/team-db/)).toHaveAccessibleName(/picked 1/);
  fireEvent.click(tab(/mine/), pickMod);
  const tray = screen.getByRole("region", { name: "Split the screen" });
  expect(within(tray).getByText("2 picked, up to 4")).toBeInTheDocument();
  expect(
    within(tray)
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label") ?? b.textContent),
  ).toEqual(["Side by side", "Stacked", "Sketch your own layout", "Clear"]);
  fireEvent.click(tab(/team-api/), pickMod);
  fireEvent.click(tab(/box4/), pickMod);
  fireEvent.click(tab(/box5/), pickMod);
  expect(within(tray).getByRole("alert")).toHaveTextContent("Up to 4 sessions in one view. Unpick one to add another.");
  expect(useSplit.getState().picked).toEqual([db, mine, api, b4]);
  // Ctrl/⌘+Space on a focused tab picks too (and unpicks).
  tab(/box4/).focus();
  fireEvent.keyDown(tab(/box4/), { key: " ", code: "Space", ctrlKey: true });
  expect(useSplit.getState().picked).toEqual([db, mine, api]);
  // Esc in another field (a search box) leaves the picks; in the tab strip it clears them.
  const search = document.body.appendChild(document.createElement("input"));
  fireEvent.keyDown(search, { key: "Escape" });
  expect(useSplit.getState().picked).toEqual([db, mine, api]);
  search.remove();
  fireEvent.keyDown(tab(/mine/), { key: "Escape" });
  expect(useSplit.getState().picked).toEqual([]);
  expect(screen.queryByRole("region", { name: "Split the screen" })).toBeNull();
});

it("opens three sessions from two vaults side by side, titled by host and vault, the tabs lit", async () => {
  await renderLoaded();
  await openThree();
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, mine, api]);
  expect(useUi.getState().active).toBe(db);
  for (const id of [db, mine, api]) expect(panel(id)).toBeVisible();
  expect(panel(db)).toHaveAccessibleName("Pane 1 of 3: team-db, Platform team");
  expect(panel(mine)).toHaveAccessibleName("Pane 2 of 3: mine, Personal");
  expect(panel(db)).toHaveAttribute("data-focused");
  expect(panel(db).style.width).toMatch(/60%/);
  for (const n of [/team-db/, /mine/, /team-api/]) {
    expect(tab(n).parentElement).toHaveAttribute("data-lit");
    expect(tab(n)).toHaveAccessibleName(/, in split view$/);
  }
  // Clicking a lit tab focuses its pane; the view stays.
  await userEvent.click(tab(/mine/));
  expect(useUi.getState().active).toBe(mine);
  expect(panel(db)).toBeVisible();
  expect(panel(mine)).toHaveAttribute("data-focused");
  // Another tab leaves the view on its own; a lit tab brings it back.
  await userEvent.click(screen.getByRole("tab", { name: "Hosts" }));
  expect(panel(db)).not.toBeVisible();
  await userEvent.click(tab(/team-api/));
  expect(panel(db)).toBeVisible();
  expect(unmounts).not.toHaveBeenCalled();
});

it("closing_a_pane_returns_the_session_to_a_tab", async () => {
  await renderLoaded();
  await openThree();
  await userEvent.click(screen.getByRole("button", { name: "Close pane, keep mine as a tab" }));
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, api]);
  expect(st().sessions[mine]?.state).toBe("up");
  expect(tab(/mine/).parentElement).not.toHaveAttribute("data-lit");
  // Its tab shows it alone again.
  await userEvent.click(tab(/mine/));
  expect(panel(mine)).toBeVisible();
  expect(panel(db)).not.toBeVisible();
  expect(panel(mine)).not.toHaveAttribute("data-view");
  expect(unmounts).not.toHaveBeenCalled();
});

/** A DataTransfer stand-in: jsdom has none. */
const transfer = () => {
  const data = new Map<string, string>();
  return {
    types: [] as string[],
    setData: (k: string, v: string) => void data.set(k, v),
    getData: (k: string) => data.get(k) ?? "",
    effectAllowed: "",
    dropEffect: "",
  };
};
/** jsdom has no DragEvent, so its init drops clientX/Y: they are set on the event itself. */
const dragAt = (kind: "dragOver" | "drop", el: HTMLElement, dataTransfer: object, x: number, y: number) => {
  const ev = createEvent[kind](el, { dataTransfer });
  Object.defineProperties(ev, { clientX: { value: x }, clientY: { value: y } });
  fireEvent(el, ev);
};
const rect = (el: HTMLElement) =>
  vi
    .spyOn(el, "getBoundingClientRect")
    .mockReturnValue({ left: 0, top: 0, width: 100, height: 100, right: 100, bottom: 100, x: 0, y: 0 } as DOMRect);

it("drag_tab_to_pane_edge_splits_centre_swaps", async () => {
  const b4 = openUp("h4", "box4");
  await renderLoaded();
  fireEvent.click(tab(/team-db/), pickMod);
  fireEvent.click(tab(/mine/), pickMod);
  await userEvent.click(screen.getByRole("button", { name: "Side by side" }));
  // box4 dragged from the strip onto mine's bottom edge: the edge lights with words, the drop splits.
  const dt = transfer();
  fireEvent.dragStart(tab(/box4/), { dataTransfer: dt });
  dt.types = ["application/x-hopkeel-tab"];
  rect(panel(mine));
  dragAt("dragOver", panel(mine), dt, 50, 95);
  expect(within(panel(mine)).getByText("Drop to put box4 below")).toBeInTheDocument();
  dragAt("drop", panel(mine), dt, 50, 95);
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, mine, b4]);
  expect(panel(b4)).toBeVisible();
  // team-db onto box4's centre: they swap.
  rect(panel(b4));
  const dt2 = transfer();
  fireEvent.dragStart(tab(/team-db/), { dataTransfer: dt2 });
  dt2.types = ["application/x-hopkeel-tab"];
  dragAt("dragOver", panel(b4), dt2, 50, 50);
  dragAt("drop", panel(b4), dt2, 50, 50);
  expect(leaves(useSplit.getState().tree as never)).toEqual([b4, mine, db]);
  const strip = screen.getByRole("tablist", { name: "Tabs" });
  // A lit tab dragged a little and let go on the strip stays in the view (a sloppy click).
  const sloppy = transfer();
  fireEvent.dragStart(tab(/mine/), { dataTransfer: sloppy });
  sloppy.types = ["application/x-hopkeel-tab"];
  // The document's guard against stray drops must not reach a drop the strip takes.
  expect(fireEvent.dragOver(strip, { dataTransfer: sloppy })).toBe(true);
  fireEvent.drop(strip, { dataTransfer: sloppy });
  expect(leaves(useSplit.getState().tree as never)).toEqual([b4, mine, db]);
  // A pane's title dragged back to the strip takes it out of the view.
  const dt3 = transfer();
  fireEvent.dragStart(within(panel(mine)).getByTitle(/Drag onto a pane/), { dataTransfer: dt3 });
  dt3.types = ["application/x-hopkeel-tab", "application/x-hopkeel-view-title"];
  const guard = vi.fn();
  document.addEventListener("dragover", guard);
  expect(fireEvent.dragOver(strip, { dataTransfer: dt3 })).toBe(false);
  document.removeEventListener("dragover", guard);
  expect(guard).not.toHaveBeenCalled();
  fireEvent.drop(strip, { dataTransfer: dt3 });
  expect(leaves(useSplit.getState().tree as never)).toEqual([b4, db]);
  expect(unmounts).not.toHaveBeenCalled();
});

it("view_never_exceeds_four_panes", async () => {
  const b4 = openUp("h4", "box4");
  const b5 = openUp("h5", "box5");
  await renderLoaded();
  for (const n of [/team-db/, /mine/, /team-api/, /box4/]) fireEvent.click(tab(n), pickMod);
  await userEvent.click(screen.getByRole("button", { name: "Grid" }));
  rect(panel(db));
  const dt = transfer();
  fireEvent.dragStart(tab(/box5/), { dataTransfer: dt });
  dt.types = ["application/x-hopkeel-tab"];
  dragAt("drop", panel(db), dt, 98, 50);
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, mine, api, b4]);
  expect(screen.getByRole("alert")).toHaveTextContent("Up to 4 sessions in one view.");
  expect(panel(b5)).not.toBeVisible();
});

it("sketches panes in pick order, saves the layout, and offers it next time", async () => {
  await renderLoaded();
  for (const n of [/team-db/, /mine/]) fireEvent.click(tab(n), pickMod);
  await userEvent.click(screen.getByRole("button", { name: "Sketch your own layout" }));
  const grid = screen.getByRole("region", { name: "Drawing on the screen" });
  const cell = (c: number, r: number) => grid.querySelector(`[data-cell="${c},${r}"]`) as HTMLElement;
  const open = () => within(grid).getByRole("button", { name: /^Open/ });
  expect(open()).toBeDisabled();
  // Drag across the left column: pane 1, team-db, in its vault's colour.
  fireEvent.pointerDown(cell(0, 0));
  fireEvent.pointerEnter(cell(0, 2));
  fireEvent.pointerUp(cell(0, 2));
  expect(within(grid).getByText("team-db")).toBeInTheDocument();
  expect(open()).toBeDisabled();
  // A second pane over the rest; Undo takes it back, then draw it again.
  fireEvent.pointerDown(cell(1, 0));
  fireEvent.pointerEnter(cell(3, 2));
  fireEvent.pointerUp(cell(3, 2));
  await userEvent.click(within(grid).getByRole("button", { name: "Undo" }));
  expect(within(grid).queryByText("mine")).toBeNull();
  fireEvent.pointerDown(cell(1, 0));
  fireEvent.pointerEnter(cell(3, 2));
  fireEvent.pointerUp(cell(3, 2));
  expect(open()).toHaveTextContent("Open 2 panes");
  await userEvent.click(within(grid).getByRole("button", { name: "Save as a layout" }));
  await userEvent.type(within(grid).getByRole("textbox", { name: "Layout name" }), "Narrow left{Enter}");
  await userEvent.click(open());
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, mine]);
  expect(panel(db).style.width).toMatch(/25%/);
  // Next time two are picked, the saved layout follows the presets.
  fireEvent.click(tab(/team-api/), pickMod);
  fireEvent.click(tab(/mine/), pickMod);
  expect(screen.getByRole("button", { name: "Narrow left" })).toBeInTheDocument();
  expect(unmounts).not.toHaveBeenCalled();
});

it("picks rows on the left with Ctrl/⌘-click and Ctrl/⌘+Space, the tray at the bottom of the bar", async () => {
  setSetting({ tabMode: "left" });
  await renderLoaded();
  const bar = screen.getByRole("navigation", { name: "Session tabs" });
  fireEvent.click(within(bar).getByRole("tab", { name: /team-db/ }), pickMod);
  const row = within(bar).getByRole("tab", { name: /mine/ });
  row.focus();
  fireEvent.keyDown(row, { key: " ", code: "Space", ctrlKey: true });
  expect(useSplit.getState().picked).toEqual([db, mine]);
  const tray = within(bar).getByRole("region", { name: "Split the screen" });
  await userEvent.click(within(tray).getByRole("button", { name: "Stacked" }));
  expect(panel(db)).toHaveAccessibleName("Pane 1 of 2: team-db, Platform team");
  expect(within(bar).getByRole("tab", { name: /mine/ }).closest(".lb-wrap")).toHaveAttribute("data-lit");
});

it("with the left bar collapsed the tray drops over the terminal instead", async () => {
  setSetting({ tabMode: "left", barCollapsed: true });
  await renderLoaded();
  const bar = screen.getByRole("navigation", { name: "Session tabs" });
  fireEvent.click(within(bar).getByRole("tab", { name: /team-db/ }), pickMod);
  fireEvent.click(within(bar).getByRole("tab", { name: /mine/ }), pickMod);
  const tray = screen.getByRole("region", { name: "Split the screen" });
  expect(bar).not.toContainElement(tray);
  expect(within(tray).getByRole("button", { name: "Side by side" })).toBeVisible();
});

it("a session that finishes on screen in the view is not marked unseen", async () => {
  useUnseen.setState({ tabs: [] });
  await renderLoaded();
  await openThree();
  act(() => st().applyEvent(api, { type: "Exit", data: 0 }));
  expect(useUnseen.getState().tabs).not.toContain(api);
});

it("ctrl_w_in_a_view_closes_that_pane_and_stays_in_the_view", async () => {
  await renderLoaded();
  await openThree();
  expect(useUi.getState().active).toBe(db);
  fireEvent.keyDown(window, { key: "w", ...pickMod });
  expect(st().sessions[db]).toBeUndefined();
  expect(leaves(useSplit.getState().tree as never)).toEqual([mine, api]);
  // Focus moves to a neighbouring pane, never to Hosts: the rest of the view stays on screen and lit.
  expect([mine, api]).toContain(useUi.getState().active);
  expect(panel(mine)).toBeVisible();
  expect(panel(api)).toBeVisible();
  expect(tab(/mine/).parentElement).toHaveAttribute("data-lit");
  expect(unmounts).toHaveBeenCalledTimes(1);
});

it("closing_an_unfocused_view_pane_leaves_focus_where_it_is", async () => {
  await renderLoaded();
  await openThree();
  // The focused pane's terminal input (the mocked view has none of its own).
  const input = panel(db).appendChild(document.createElement("textarea"));
  input.className = "xterm-helper-textarea";
  const close = screen.getByRole("button", { name: "Close mine" });
  close.focus();
  await userEvent.click(close);
  await new Promise((r) => requestAnimationFrame(r));
  expect(st().sessions[mine]).toBeUndefined();
  expect(useUi.getState().active).toBe(db);
  expect(input).not.toHaveFocus();
});

it("split_refused_past_four_on_every_path_with_the_reason", async () => {
  const b4 = openUp("h4", "box4");
  await renderLoaded();
  for (const n of [/team-db/, /mine/, /team-api/, /box4/]) fireEvent.click(tab(n), pickMod);
  // Picked and full: splitting a picked tab before Open would make five.
  expect(splitPane(db, "row")).toBe("");
  await userEvent.click(screen.getByRole("button", { name: "Grid" }));
  expect(leaves(useSplit.getState().tree as never)).toEqual([db, mine, api, b4]);
  const before = Object.keys(st().sessions).length;
  expect(splitPane(db, "row")).toBe("");
  expect(Object.keys(st().sessions)).toHaveLength(before);
  const split = listCommands().find((c) => c.id === "pane.split.right");
  expect(split?.disabled?.()).toBe(true);
  expect(split?.note?.()).toBe("Up to 4 sessions in one view.");
  fireEvent.contextMenu(tab(/team-db/));
  const item = await screen.findByRole("menuitem", { name: "Split right" });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveAccessibleDescription("Up to 4 sessions in one view.");
});

it("a_view_pane_shows_its_terminals_even_with_a_maximized_side_view", async () => {
  await renderLoaded();
  useSidePane.setState({
    tabs: { [db]: { open: true, width: 640, regions: [{ viewId: FILES_VIEW, size: 100 }], max: FILES_VIEW } },
  });
  await openThree();
  const panes = panel(db).querySelector(".panes") as HTMLElement;
  expect(panes).not.toHaveAttribute("hidden");
  // Files and the rail don't show in a view pane: greyed with the reason, and the keys say so.
  const files = listCommands().find((c) => c.id === "files.browse");
  expect(files?.disabled?.()).toBe(true);
  expect(files?.note?.()).toBe("Files open in the tab, not in a split view.");
  const rail = listCommands().find((c) => c.id === "rail.toggle");
  expect(rail?.disabled?.()).toBe(true);
  expect(rail?.note?.()).toBe("The rail doesn't show in a split view.");
  expect(screen.getByRole("button", { name: "Rail" })).toBeDisabled();
  const railWas = useUi.getState().railOpen;
  fireEvent.keyDown(window, IS_MAC ? { key: "i", metaKey: true } : { key: "i", ctrlKey: true, altKey: true });
  expect(useUi.getState().railOpen).toBe(railWas);
  await waitFor(() =>
    expect(document.querySelector(".split-status")).toHaveTextContent("The rail doesn't show in a split view."),
  );
  expect(document.querySelector(".split-status")).toHaveAttribute("role", "status");
});

it("pick_for_split_view_from_the_tab_menu_and_the_palette", async () => {
  await renderLoaded();
  fireEvent.contextMenu(tab(/mine/));
  await userEvent.click(await screen.findByRole("menuitem", { name: /Pick for split view/ }));
  expect(useSplit.getState().picked).toEqual([mine]);
  const pick = listCommands().find((c) => c.id === "split.pick");
  expect(pick?.shortcut).toBe("Ctrl+Space");
  act(() => useUi.setState({ active: db }));
  await act(async () => void (await pick?.run()));
  expect(useSplit.getState().picked).toEqual([mine, db]);
  fireEvent.contextMenu(tab(/mine/));
  expect(await screen.findByRole("menuitem", { name: /Unpick from split view/ })).toBeInTheDocument();
});

it("the tray counts sessions, so a split tab counts its panes", async () => {
  st().open({ hostId: "h2" }, "team-db 2", db);
  await renderLoaded();
  fireEvent.click(tab(/team-db/), pickMod);
  expect(screen.getByRole("region", { name: "Split the screen" })).toHaveTextContent("2 picked, up to 4");
});

it("a pane header dragged onto another tab's view pane is no drop target", async () => {
  const two = st().open({ hostId: "h2" }, "team-db 2", db);
  splitPaneState(db, two);
  await renderLoaded();
  fireEvent.click(tab(/team-db/), pickMod);
  fireEvent.click(tab(/mine/), pickMod);
  await userEvent.click(screen.getByRole("button", { name: "Side by side" }));
  const grip = document.querySelector(`[data-pane="${two}"] .pane-grip`) as HTMLElement;
  const dt = transfer();
  fireEvent.dragStart(grip, { dataTransfer: dt });
  dt.types = ["application/x-hopkeel-pane"];
  const target = document.querySelector(`[data-pane="${mine}"]`) as HTMLElement;
  // Not prevented: the browser shows "no drop" instead of feedback for a move that would do nothing.
  expect(fireEvent.dragOver(target, { dataTransfer: dt })).toBe(true);
  // Its own tab's pane still takes it.
  expect(fireEvent.dragOver(document.querySelector(`[data-pane="${db}"]`) as HTMLElement, { dataTransfer: dt })).toBe(
    false,
  );
});
