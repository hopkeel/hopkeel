import { beforeEach, expect, it, vi } from "vitest";

// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the store module imports
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../bindings", () => ({ commands: {} }));
import { useSessions } from "../../state/sessions";
import { flushTabs, readTabs, restoreTabs, TABS_KEY, tabOrder } from "../../state/tabs";
import { setActive, useUi } from "../../state/ui";
import { useHosts } from "../../state/hosts";
import { useFiles } from "../files/useSftp";
import { CLOSED, useSidePane } from "../sidepane/useSidePane";
import { openLocal } from "../local/local";
import {
  closePane,
  layout,
  leaves,
  move,
  neighbor,
  remove,
  setRatio,
  split,
  splitPane,
  treeFor,
  usePanes,
  type PaneNode,
} from "./panes";

const leaf = (sessionId: string): PaneNode => ({ kind: "leaf", sessionId });

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {} });
  useUi.setState({ active: "hosts", closeTab: () => {} });
  localStorage.clear();
});

it("split then remove restores single leaf", () => {
  const t = split(leaf("a"), "a", "row", "b");
  expect(t).toEqual({ kind: "split", dir: "row", ratio: 0.5, a: leaf("a"), b: leaf("b") });
  expect(remove(t, "b")).toEqual(leaf("a"));
  expect(remove(leaf("a"), "a")).toBeNull();
  // A nested split collapses to its sibling.
  const t3 = split(t, "b", "column", "c");
  expect(leaves(t3)).toEqual(["a", "b", "c"]);
  expect(remove(remove(t3, "c") as PaneNode, "b")).toEqual(leaf("a"));
});

it("move to edge rebuilds tree", () => {
  // a | b, then b under c split: a | (b / c)
  const t = split(split(leaf("a"), "a", "row", "b"), "b", "column", "c");
  // Drop c onto a's left edge: (c | a) | b
  expect(move(t, "c", "a", "left")).toEqual({
    kind: "split",
    dir: "row",
    ratio: 0.5,
    a: { kind: "split", dir: "row", ratio: 0.5, a: leaf("c"), b: leaf("a") },
    b: leaf("b"),
  });
  // Drop a onto b's bottom edge: a leaves the root, and b's leaf becomes (b / a).
  expect(move(t, "a", "b", "bottom")).toEqual({
    kind: "split",
    dir: "column",
    ratio: 0.5,
    a: { kind: "split", dir: "column", ratio: 0.5, a: leaf("b"), b: leaf("a") },
    b: leaf("c"),
  });
  // Onto itself: unchanged.
  expect(move(t, "a", "a", "top")).toBe(t);
  // A pane that is not in the tree: unchanged (no duplicate leaf).
  expect(move(t, "zz", "a", "left")).toBe(t);
});

it("ratio clamps", () => {
  const t = split(split(leaf("a"), "a", "row", "b"), "b", "column", "c");
  expect(setRatio(t, [], 0.01)).toMatchObject({ ratio: 0.15 });
  expect(setRatio(t, [], 0.99)).toMatchObject({ ratio: 0.85 });
  expect(setRatio(t, ["b"], 0.3)).toMatchObject({ ratio: 0.5, b: { ratio: 0.3 } });
});

it("layout gives each leaf its box, and Alt+arrow neighbours follow it", () => {
  const t = setRatio(split(split(leaf("a"), "a", "row", "b"), "b", "column", "c"), [], 0.4);
  const { panes, splitters } = layout(t);
  expect(panes).toEqual([
    { sessionId: "a", x: 0, y: 0, w: 0.4, h: 1 },
    { sessionId: "b", x: 0.4, y: 0, w: 0.6, h: 0.5 },
    { sessionId: "c", x: 0.4, y: 0.5, w: 0.6, h: 0.5 },
  ]);
  expect(splitters.map((s) => s.path)).toEqual([[], ["b"]]);
  expect(neighbor(t, "a", "right")).toBe("b");
  expect(neighbor(t, "c", "left")).toBe("a");
  expect(neighbor(t, "b", "bottom")).toBe("c");
  expect(neighbor(t, "a", "top")).toBeNull();
});

it("splitting opens a new session to the same target in the same tab, without leaving the tab", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  const b = splitPane(a, "row");
  const s = useSessions.getState().sessions;
  expect(s[b]).toMatchObject({ tab: a, title: "prod-db", target: { hostId: "h1", quick: null } });
  expect(useUi.getState().active).toBe(a);
  expect(tabOrder(s)).toEqual([a]);
  expect(leaves(treeFor(a) as PaneNode)).toEqual([a, b]);
  expect(usePanes.getState().focused[a]).toBe(b);
});

it("closing last pane closes tab", () => {
  const closeTab = vi.fn();
  useUi.setState({ closeTab });
  const a = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  const b = splitPane(a, "row");
  // Not the last: only that pane's session goes, no tab close (and so no close prompt).
  closePane(a, a);
  expect(closeTab).not.toHaveBeenCalled();
  expect(Object.keys(useSessions.getState().sessions)).toEqual([b]);
  // The tab keeps its id after its first pane closed.
  expect(tabOrder(useSessions.getState().sessions)).toEqual([a]);
  expect(treeFor(a)).toEqual(leaf(b));
  closePane(a, b);
  expect(closeTab).toHaveBeenCalledWith(a);
});

it("saved tabs list each pane separately", () => {
  useHosts.setState({ loaded: true, hosts: [] });
  restoreTabs(); // turns saving on (nothing saved yet)
  const a = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  useSessions.getState().setPinned(a, true);
  splitPane(a, "column", { hostId: "h2" }, "bastion");
  const c = useSessions.getState().open({ quick: "me@box" });
  splitPane(c, "row");
  setActive(a);
  flushTabs();
  expect(JSON.parse(localStorage.getItem(TABS_KEY) ?? "")).toEqual({
    tabs: [
      { kind: "host", hostId: "h1", pinned: true },
      // Only the tab's first pane carries pinned.
      { kind: "host", hostId: "h2", pinned: false },
      { kind: "quick", target: "me@box", pinned: false },
      { kind: "quick", target: "me@box", pinned: false },
    ],
    // The active tab's focused pane (the split focuses the new one).
    active: 1,
  });
  expect(readTabs().tabs).toHaveLength(4);
});

it("closing a split tab's first pane keeps the tab's side pane and transfers; closing the tab drops them", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  splitPane(a, "row");
  useSidePane.setState({ tabs: { [a]: { ...CLOSED, open: true } } });
  useFiles.setState({ tabs: {}, rows: { r1: { tabId: a } as never }, closing: null });
  closePane(a, a);
  expect(useSidePane.getState().tabs[a]?.open).toBe(true);
  expect(useFiles.getState().rows.r1).toBeDefined();
  useSessions.getState().closeTab(a);
  expect(useSessions.getState().sessions).toEqual({});
  expect(useSidePane.getState().tabs[a]).toBeUndefined();
  expect(useFiles.getState().rows.r1).toBeUndefined();
  expect(usePanes.getState().trees[a]).toBeUndefined();
});

it("a tab keeps its place in the strip when its first pane closes", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  const b = useSessions.getState().open({ hostId: "h2" }, "bastion");
  splitPane(a, "row");
  closePane(a, a);
  expect(tabOrder(useSessions.getState().sessions)).toEqual([a, b]);
});

it("Open local terminal finds a local pane of a split tab and shows that tab", () => {
  const a = useSessions.getState().open({ local: true }, "This device");
  const b = splitPane(a, "row");
  closePane(a, a);
  setActive("hosts");
  expect(openLocal()).toBe(a);
  expect(useUi.getState().active).toBe(a);
  expect(Object.keys(useSessions.getState().sessions)).toEqual([b]);
});
