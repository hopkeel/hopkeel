// Owner R4 (board OwnerTabs, "Pick sessions, any vaults" … "Top tabs: drag a tab into a pane"): picks, layouts by
// count, the sketch, saved layouts and dropping tabs on the view, as pure store logic.
import { beforeEach, expect, it } from "vitest";
import { layout, leaves, type PaneNode } from "../panes/panes";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import {
  LAYOUTS_KEY,
  MAX_PANES,
  PRESETS,
  TOO_MANY,
  startSketch,
  clearPicks,
  dropTab,
  focusViewNeighbor,
  layoutsFor,
  openLayout,
  readLayouts,
  saveLayout,
  sketchShape,
  togglePick,
  unview,
  useSplit,
  zoneAt,
} from "./split";

const open = (n: number) =>
  Array.from({ length: n }, (_, i) => useSessions.getState().open({ hostId: `h${i}` }, `s${i}`));
const picked = () => useSplit.getState().picked;
const tree = () => useSplit.getState().tree;

beforeEach(() => {
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useSplit.setState({ picked: [], refused: false, tree: null, sketching: false, saved: [], dragging: null });
  useUi.setState({ active: "hosts" });
});

it("pick_up_to_four_across_vaults_fifth_refused", () => {
  const ids = open(5);
  ids.slice(0, 4).forEach(togglePick);
  expect(picked()).toEqual(ids.slice(0, 4));
  togglePick(ids[4] as string);
  expect(picked()).toHaveLength(MAX_PANES);
  expect(useSplit.getState().refused).toBe(true);
  expect(TOO_MANY).toBe("Up to 4 sessions in one view. Unpick one to add another.");
  // Unpicking one makes room and clears the refusal; the numbers follow pick order.
  togglePick(ids[1] as string);
  expect(useSplit.getState().refused).toBe(false);
  togglePick(ids[4] as string);
  expect(picked()).toEqual([ids[0], ids[2], ids[3], ids[4]]);
  clearPicks();
  expect(picked()).toEqual([]);
});

it("a_split_tab_brings_each_of_its_sessions_to_the_four", () => {
  const [a, b, c] = open(3) as [string, string, string];
  // Tab a already holds three panes (M2 split): a and b fill the four.
  useSessions.getState().open({ hostId: "h0" }, "s0 two", a);
  useSessions.getState().open({ hostId: "h0" }, "s0 three", a);
  togglePick(a);
  togglePick(b);
  togglePick(c);
  expect(picked()).toEqual([a, b]);
  expect(useSplit.getState().refused).toBe(true);
  openLayout(layoutsFor(2, [])[0]?.shape as PaneNode);
  expect(dropTab(c, b, "right")).toBe(TOO_MANY);
  // Swapping c in for b keeps four.
  expect(dropTab(c, b, "centre")).toBeNull();
  expect(leaves(tree() as PaneNode)).toEqual([a, c]);
});

it("layouts_offered_by_count_usual_first", () => {
  expect(layoutsFor(2, []).map((l) => l.name)).toEqual(["Side by side", "Stacked"]);
  expect(layoutsFor(3, []).map((l) => l.name)).toEqual(["One large, two beside", "Three columns"]);
  expect(layoutsFor(4, []).map((l) => l.name)).toEqual(["Grid", "Four columns"]);
  expect(layoutsFor(1, [])).toEqual([]);
  // Every preset places its slots in reading order, each pane once.
  for (const n of [2, 3, 4])
    for (const l of layoutsFor(n, [])) expect(leaves(l.shape)).toEqual(Array.from({ length: n }, (_, i) => String(i)));
});

it("sketch_assigns_panes_in_pick_order_and_saves_layout", () => {
  const ids = open(3);
  ids.forEach(togglePick);
  // Pane 1 down the left half, panes 2 and 3 stacked on the right; the untouched cell (3,2) joins pane 3.
  const shape = sketchShape([
    { c0: 0, r0: 0, c1: 2, r1: 3 },
    { c0: 2, r0: 0, c1: 4, r1: 1 },
    { c0: 2, r0: 1, c1: 3, r1: 3 },
  ]) as PaneNode;
  expect(shape).not.toBeNull();
  const boxes = layout(shape).panes;
  expect(boxes.map((b) => b.sessionId)).toEqual(["0", "1", "2"]);
  expect(boxes[0]).toMatchObject({ x: 0, w: 0.5, h: 1 });
  expect(boxes[2]).toMatchObject({ x: 0.5, w: 0.5 });
  saveLayout("GPU watch", shape);
  expect(readLayouts()).toEqual([{ name: "GPU watch", shape }]);
  openLayout(shape);
  expect(leaves(tree() as PaneNode)).toEqual(ids);
  expect(picked()).toEqual([]);
  expect(useUi.getState().active).toBe(ids[0]);
  // A pinwheel has no straight cut: no shape, so Open stays disabled.
  expect(
    sketchShape([
      { c0: 0, r0: 0, c1: 3, r1: 1 },
      { c0: 3, r0: 0, c1: 4, r1: 2 },
      { c0: 1, r0: 2, c1: 4, r1: 3 },
      { c0: 0, r0: 1, c1: 1, r1: 3 },
    ]),
  ).toBeNull();
});

it("saved_layout_offered_for_its_count", () => {
  const two = sketchShape([
    { c0: 0, r0: 0, c1: 1, r1: 3 },
    { c0: 1, r0: 0, c1: 4, r1: 3 },
  ]) as PaneNode;
  saveLayout("Narrow left", two);
  const { saved } = useSplit.getState();
  expect(layoutsFor(2, saved).map((l) => l.name)).toEqual(["Side by side", "Stacked", "Narrow left"]);
  expect(layoutsFor(3, saved).map((l) => l.name)).not.toContain("Narrow left");
  // Kept on this device: a junk entry next to it is dropped on read, the good one survives.
  localStorage.setItem(LAYOUTS_KEY, JSON.stringify([{ name: "x", shape: { kind: "leaf" } }, ...saved, 7]));
  expect(readLayouts().map((l) => l.name)).toEqual(["Narrow left"]);
  localStorage.setItem(LAYOUTS_KEY, "{not json");
  expect(readLayouts()).toEqual([]);
});

it("drag_tab_to_pane_edge_splits_centre_swaps", () => {
  const [a, b, c] = open(3) as [string, string, string];
  togglePick(a);
  togglePick(b);
  openLayout(layoutsFor(2, [])[0]?.shape as PaneNode);
  const r = { left: 0, top: 0, width: 100, height: 100 };
  expect(zoneAt(r, 50, 50)).toBe("centre");
  expect(zoneAt(r, 50, 95)).toBe("bottom");
  expect(zoneAt(r, 3, 50)).toBe("left");
  // c from outside onto b's bottom edge: b's place is split, c below it.
  expect(dropTab(c, b, "bottom")).toBeNull();
  expect(layout(tree() as PaneNode).panes.map((p) => p.sessionId)).toEqual([a, b, c]);
  expect(layout(tree() as PaneNode).panes[2]).toMatchObject({ x: 0.5, y: 0.5 });
  expect(useUi.getState().active).toBe(c);
  // a onto c's centre: they swap.
  dropTab(a, c, "centre");
  expect(leaves(tree() as PaneNode)).toEqual([c, b, a]);
});

it("view_never_exceeds_four_panes", () => {
  const ids = open(5) as [string, string, string, string, string];
  ids.slice(0, 4).forEach(togglePick);
  openLayout(layoutsFor(4, [])[0]?.shape as PaneNode);
  expect(dropTab(ids[4], ids[0], "right")).toBe(TOO_MANY);
  expect(leaves(tree() as PaneNode)).toHaveLength(4);
  // A centre drop swaps in from outside, so the count holds.
  dropTab(ids[4], ids[0], "centre");
  expect(leaves(tree() as PaneNode)).toEqual([ids[4], ids[1], ids[2], ids[3]]);
  // Moving a pane already in the view is not a fifth.
  expect(dropTab(ids[1], ids[3], "bottom")).toBeNull();
  expect(leaves(tree() as PaneNode)).toHaveLength(4);
});

it("saved_layout_names_never_repeat_a_preset_or_each_other", () => {
  const grid = PRESETS[4]?.[0]?.shape as PaneNode;
  expect(saveLayout("Grid", grid)).toBe("That name is taken");
  expect(useSplit.getState().saved).toEqual([]);
  // A hand-edited store: a duplicate, a preset's name and an over-long name are dropped on read.
  localStorage.setItem(
    LAYOUTS_KEY,
    JSON.stringify([
      { name: "Mine", shape: grid },
      { name: "Mine", shape: grid },
      { name: "Stacked", shape: PRESETS[2]?.[1]?.shape },
      { name: "x".repeat(41), shape: grid },
    ]),
  );
  expect(readLayouts().map((l) => l.name)).toEqual(["Mine"]);
});

it("saving_a_layout_name_again_in_other_case_replaces_it", () => {
  const grid = PRESETS[4]?.[0]?.shape as PaneNode;
  expect(saveLayout("grid", grid)).toBe("That name is taken");
  saveLayout("gpu", grid);
  saveLayout("GPU", grid);
  expect(useSplit.getState().saved.map((l) => l.name)).toEqual(["GPU"]);
  expect(readLayouts().map((l) => l.name)).toEqual(["GPU"]);
});

it("the_sketch_closes_when_the_picks_change", () => {
  const [a, b, c] = open(3) as [string, string, string];
  togglePick(a);
  togglePick(b);
  startSketch();
  togglePick(c);
  expect(useSplit.getState().sketching).toBe(false);
  startSketch();
  useSessions.getState().closeTab(c);
  expect(useSplit.getState().sketching).toBe(false);
});

it("open_layout_rechecks_the_four", () => {
  const [a, b] = open(2) as [string, string];
  togglePick(a);
  togglePick(b);
  // Sessions joined a picked tab some other way after it was picked.
  for (const n of [1, 2, 3]) useSessions.getState().open({ hostId: "h0" }, `extra ${n}`, a);
  openLayout(PRESETS[2]?.[0]?.shape as PaneNode);
  expect(tree()).toBeNull();
  expect(useSplit.getState().refused).toBe(true);
});

it("alt_arrow_moves_focus_between_view_panes", () => {
  const [a, b] = open(2) as [string, string];
  togglePick(a);
  togglePick(b);
  openLayout(layoutsFor(2, [])[0]?.shape as PaneNode);
  expect(focusViewNeighbor(a, "right")).toBe(true);
  expect(useUi.getState().active).toBe(b);
  expect(focusViewNeighbor(b, "right")).toBe(false);
  expect(focusViewNeighbor(b, "left")).toBe(true);
  expect(useUi.getState().active).toBe(a);
});

it("unview_returns_the_tab_and_one_pane_left_ends_the_view", () => {
  const [a, b, c] = open(3) as [string, string, string];
  [a, b, c].forEach(togglePick);
  openLayout(layoutsFor(3, [])[1]?.shape as PaneNode);
  useUi.setState({ active: b });
  unview(b);
  expect(leaves(tree() as PaneNode)).toEqual([a, c]);
  // Focus stays in the view, on a neighbour.
  expect([a, c]).toContain(useUi.getState().active);
  // A closed tab leaves the view too; one pane left is just a tab.
  useSessions.getState().closeTab(c);
  expect(tree()).toBeNull();
  // The sessions themselves were never closed by unview.
  expect(Object.keys(useSessions.getState().sessions)).toEqual([a, b]);
});
