// Owner R4: one view on the screen holding sessions from any tabs and vaults. Sessions keep their own tabs (a
// terminal that moved to another tab's DOM would remount and drop its SSH session); the view is a pane tree whose
// leaves are tab ids, and the Shell places those tabs' panels from it. Picks, saved layouts and the sketch live here.
import type { DragEvent } from "react";
import { create } from "zustand";
import { IS_MAC } from "../../app/platform";
import { leaves, move, remove, neighbor, setSplitGuard, split, type Edge, type PaneNode } from "../panes/panes";
import { tabIds, tabSessions, useSessions } from "../../state/sessions";
import { activateTab } from "../../state/tabs";
import { setActive, useUi } from "../../state/ui";

export const MAX_PANES = 4;
export const TOO_MANY = "Up to 4 sessions in one view. Unpick one to add another.";
/** Why Split is greyed on a tab of a full view (or a full set of picks). */
export const SPLIT_FULL = "Up to 4 sessions in one view.";
export const FILES_NOTE = "Files open in the tab, not in a split view.";
export const RAIL_NOTE = "The rail doesn't show in a split view.";
export const SIDE_NOTE = "The side pane doesn't show in a split view.";
/** The pick key, on every platform (⌘+Space is Spotlight on macOS); ⌘-click still picks there. */
export const PICK_KEY = "Ctrl+Space";
const NAME_MAX = 40;
/** A layout's shape: a pane tree whose leaves are slots "0".."n-1", filled with the picked tabs in pick order. */
export type Layout = { name: string; shape: PaneNode };
export const LAYOUTS_KEY = "hopkeel.layouts.v1";

type Store = {
  /** Picked tab ids, in pick order (the number each tab shows). */
  picked: readonly string[];
  /** A fifth pick was refused: the tray says why until the picks change. */
  refused: boolean;
  /** The view: null when nothing shares the screen. */
  tree: PaneNode | null;
  /** The terminal area is the sketch grid. */
  sketching: boolean;
  /** Layouts saved on this device. */
  saved: readonly Layout[];
  /** The tab being dragged (jsdom and some webviews lack a usable DataTransfer). */
  dragging: string | null;
  /** A refusal said in the split view's status line (A-05), cleared first so the same words are announced again. */
  status: string;
};

const leaf = (id: string): PaneNode => ({ kind: "leaf", sessionId: id });
const node = (dir: "row" | "column", ratio: number, a: PaneNode, b: PaneNode): PaneNode => ({
  kind: "split",
  dir,
  ratio,
  a,
  b,
});
const [s0, s1, s2, s3] = [leaf("0"), leaf("1"), leaf("2"), leaf("3")];
/** The usual layouts for each count, the most usual first. */
export const PRESETS: Readonly<Record<number, readonly Layout[]>> = {
  2: [
    { name: "Side by side", shape: node("row", 0.5, s0, s1) },
    { name: "Stacked", shape: node("column", 0.5, s0, s1) },
  ],
  3: [
    { name: "One large, two beside", shape: node("row", 0.6, s0, node("column", 0.5, s1, s2)) },
    { name: "Three columns", shape: node("row", 1 / 3, s0, node("row", 0.5, s1, s2)) },
  ],
  4: [
    { name: "Grid", shape: node("column", 0.5, node("row", 0.5, s0, s1), node("row", 0.5, s2, s3)) },
    { name: "Four columns", shape: node("row", 0.25, s0, node("row", 1 / 3, s1, node("row", 0.5, s2, s3))) },
  ],
};

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const toShape = (v: unknown, depth = 0): PaneNode | null => {
  if (!isRecord(v) || depth > 8) return null;
  if (v.kind === "leaf") return typeof v.sessionId === "string" ? leaf(v.sessionId) : null;
  if (v.kind !== "split" || (v.dir !== "row" && v.dir !== "column") || typeof v.ratio !== "number") return null;
  const a = toShape(v.a, depth + 1);
  const b = toShape(v.b, depth + 1);
  return a && b && v.ratio > 0 && v.ratio < 1 ? node(v.dir, v.ratio, a, b) : null;
};
/** A shape's slots must be exactly "0".."n-1" for 2–4 panes. */
const validSlots = (shape: PaneNode) => {
  const ids = leaves(shape);
  return ids.length >= 2 && ids.length <= MAX_PANES && [...ids].sort().every((id, i) => id === String(i));
};
const PRESET_NAMES = new Set(Object.values(PRESETS).flatMap((ls) => ls.map((l) => l.name.toLowerCase())));
/** The saved layouts; anything malformed, over-long, a preset's name or a repeat is dropped entry by entry, and an
 * unreadable store reads as none. */
export function readLayouts(): Layout[] {
  try {
    const raw = localStorage.getItem(LAYOUTS_KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    if (!Array.isArray(p)) return [];
    const seen = new Set(PRESET_NAMES);
    return p.flatMap((x) => {
      const shape = isRecord(x) ? toShape(x.shape) : null;
      const name = isRecord(x) && typeof x.name === "string" ? x.name.trim() : "";
      if (!name || name.length > NAME_MAX || seen.has(name.toLowerCase()) || !shape || !validSlots(shape)) return [];
      seen.add(name.toLowerCase());
      return [{ name, shape }];
    });
  } catch {
    return [];
  }
}

export const useSplit = create<Store>(() => ({
  picked: [],
  refused: false,
  tree: null,
  sketching: false,
  saved: readLayouts(),
  dragging: null,
  status: "",
}));

export const slotCount = (shape: PaneNode) => leaves(shape).length;
/** The layouts offered for `n` picks: the presets, then this device's saved ones for that count. */
export const layoutsFor = (n: number, saved: readonly Layout[]): Layout[] => [
  ...(PRESETS[n] ?? []),
  ...saved.filter((l) => slotCount(l.shape) === n),
];

const mapIds = (t: PaneNode, f: (id: string) => string): PaneNode =>
  t.kind === "leaf" ? leaf(f(t.sessionId)) : { ...t, a: mapIds(t.a, f), b: mapIds(t.b, f) };
/** The shape with slot i holding ids[i]. */
export const fill = (shape: PaneNode, ids: readonly string[]) => mapIds(shape, (slot) => ids[Number(slot)] ?? slot);

export const inView = (tree: PaneNode | null, tab: string) => !!tree && leaves(tree).includes(tab);
/** On screen: the active tab, or a pane of the view while it shows. */
export function isOnScreen(tab: string) {
  const { active } = useUi.getState();
  const { tree } = useSplit.getState();
  return tab === active || (inView(tree, active) && inView(tree, tab));
}
/** The view is on screen (the active tab is one of its panes). */
export const viewShown = () => inView(useSplit.getState().tree, useUi.getState().active);
/** A pane of the view while it shows: such a tab's rail, side pane and maximized view don't apply. */
export function useInShownView(tab: string) {
  const active = useUi((u) => u.active);
  return useSplit((s) => inView(s.tree, active) && inView(s.tree, tab));
}
/** Says a refusal in the split view's status line (A-05). */
export function announce(text: string) {
  useSplit.setState({ status: "" });
  requestAnimationFrame(() => useSplit.setState({ status: text }));
}
/** Hook form of isOnScreen. */
export function useOnScreen(tab: string) {
  const active = useUi((u) => u.active);
  const tree = useSplit((s) => s.tree);
  return tab === active || (inView(tree, active) && inView(tree, tab));
}

/** How many sessions the tabs hold: a tab already split into panes brings each of them to the view. */
const sessionCount = (tabs: readonly string[]) => {
  const { sessions } = useSessions.getState();
  return tabs.reduce((n, t) => n + Math.max(1, tabSessions(sessions, t).length), 0);
};

/** Picks or unpicks a session tab; a pick past 4 sessions is refused. */
export function togglePick(tab: string) {
  useSplit.setState((s) => {
    if (s.picked.includes(tab)) return { picked: s.picked.filter((t) => t !== tab), refused: false };
    if (sessionCount([...s.picked, tab]) > MAX_PANES) return { refused: true };
    return { picked: [...s.picked, tab], refused: false };
  });
}
export const clearPicks = () => useSplit.setState({ picked: [], refused: false, sketching: false });

/** Split is refused on a tab of a view (or of the picks) that already holds four sessions. */
setSplitGuard((tab) => {
  const { tree, picked } = useSplit.getState();
  const group = tree && inView(tree, tab) ? leaves(tree) : picked.includes(tab) ? picked : null;
  return group && sessionCount(group) >= MAX_PANES ? SPLIT_FULL : null;
});

/** Opens the picked tabs in `shape`; the first pick takes focus, and idle restored tabs connect (they are on screen). */
export function openLayout(shape: PaneNode) {
  const ids = useSplit.getState().picked;
  if (ids.length !== slotCount(shape)) return;
  // Sessions can join a picked tab after it was picked: the four is checked again.
  if (sessionCount(ids) > MAX_PANES) return void useSplit.setState({ refused: true });
  useSplit.setState({ tree: fill(shape, ids), picked: [], refused: false, sketching: false });
  for (const id of [...ids.slice(1), ...ids.slice(0, 1)]) activateTab(id);
  // The tray's button goes with the picks: the keys go to the first pane (Alt+arrow then moves between them).
  const [first] = ids;
  if (first) requestAnimationFrame(() => focusTerminal(first));
}
export const focusTerminal = (tab: string) =>
  document.querySelector<HTMLElement>(`[id="panel-${CSS.escape(tab)}"] .xterm-helper-textarea`)?.focus();

export const startSketch = () => useSplit.setState({ sketching: true });
export const cancelSketch = () => useSplit.setState({ sketching: false });
/** Saves a layout on this device (a saved name used again is replaced); a preset's name is refused (returns why). */
export function saveLayout(name: string, shape: PaneNode): string | null {
  const n = name.trim().slice(0, NAME_MAX);
  if (PRESET_NAMES.has(n.toLowerCase())) return "That name is taken";
  if (!n || !validSlots(shape)) return null;
  const saved = [
    ...useSplit.getState().saved.filter((l) => l.name.toLowerCase() !== n.toLowerCase()),
    { name: n, shape },
  ];
  useSplit.setState({ saved });
  try {
    localStorage.setItem(LAYOUTS_KEY, JSON.stringify(saved));
  } catch {
    /* kept for this run only */
  }
  return null;
}

/** The sketch grid. */
export const COLS = 4;
export const ROWS = 3;
/** A pane drawn on the grid: columns c0..c1 and rows r0..r1, end exclusive. */
export type Rect = { c0: number; r0: number; c1: number; r1: number };
export const overlaps = (a: Rect, b: Rect) => a.c0 < b.c1 && b.c0 < a.c1 && a.r0 < b.r1 && b.r0 < a.r1;
/**
 * The drawn panes as a shape (leaf i = rect i), by cutting the grid along lines no pane crosses. Unused cells go to
 * the neighbouring pane. Null when no such cut exists (a pinwheel).
 */
export function sketchShape(rects: readonly Rect[]): PaneNode | null {
  const cut = (idx: readonly number[], b: Rect): PaneNode | null => {
    const [only] = idx;
    if (idx.length === 1 && only !== undefined) return leaf(String(only));
    // why: every index in `idx` comes from rects.keys().
    const r = (i: number) => rects[i] as Rect;
    for (const dir of ["row", "column"] as const) {
      const [lo, hi] = dir === "row" ? [b.c0, b.c1] : [b.r0, b.r1];
      for (let x = lo + 1; x < hi; x++) {
        const a = idx.filter((i) => (dir === "row" ? r(i).c1 : r(i).r1) <= x);
        const z = idx.filter((i) => (dir === "row" ? r(i).c0 : r(i).r0) >= x);
        if (!a.length || !z.length || a.length + z.length !== idx.length) continue;
        const ta = cut(a, dir === "row" ? { ...b, c1: x } : { ...b, r1: x });
        const tz = cut(z, dir === "row" ? { ...b, c0: x } : { ...b, r0: x });
        if (ta && tz) return node(dir, (x - lo) / (hi - lo), ta, tz);
      }
    }
    return null;
  };
  return rects.length ? cut([...rects.keys()], { c0: 0, r0: 0, c1: COLS, r1: ROWS }) : null;
}

/** Where a dragged tab lands on a pane: the centre swaps, an edge splits. */
export type Zone = Edge | "centre";
export function zoneAt(r: Pick<DOMRect, "left" | "top" | "width" | "height">, x: number, y: number): Zone {
  const dx = (x - r.left) / (r.width || 1);
  const dy = (y - r.top) / (r.height || 1);
  const d: [Edge, number][] = [
    ["left", dx],
    ["right", 1 - dx],
    ["top", dy],
    ["bottom", 1 - dy],
  ];
  const [edge, dist] = d.reduce((m, e) => (e[1] < m[1] ? e : m));
  return dist > 0.25 ? "centre" : edge;
}

/** Drops tab `tab` on the view's pane `on`: an edge splits it, the centre swaps them (a tab from outside the view
 * takes the pane's place, which goes back to being a normal tab). Returns why it was refused, or null. */
export function dropTab(tab: string, on: string, zone: Zone): string | null {
  const { tree } = useSplit.getState();
  if (!tree || !inView(tree, on) || tab === on) return null;
  const inside = inView(tree, tab);
  const kept = leaves(tree).filter((id) => zone !== "centre" || id !== on);
  if (!inside && sessionCount([...kept, tab]) > MAX_PANES) return TOO_MANY;
  let next: PaneNode;
  if (zone === "centre") next = mapIds(tree, (id) => (id === on ? tab : inside && id === tab ? on : id));
  else if (inside) next = move(tree, tab, on, zone);
  else next = move(split(tree, on, "row", tab), tab, on, zone);
  useSplit.setState({ tree: next });
  activateTab(tab);
  return null;
}

/** Takes a tab out of the view (it is a normal tab again); one pane left ends the view. Focus stays in the view. */
export function unview(tab: string) {
  const { tree } = useSplit.getState();
  if (!tree || !inView(tree, tab)) return;
  const wasShown = inView(tree, useUi.getState().active);
  const near = (["right", "left", "bottom", "top"] as const).map((e) => neighbor(tree, tab, e)).find(Boolean);
  const rest = remove(tree, tab);
  useSplit.setState({ tree: rest && rest.kind === "split" ? rest : null });
  if (wasShown && near && useUi.getState().active === tab) setActive(near);
}

/** Alt+arrow past a tab's own panes: the view's neighbouring pane, focused; false when there is none. */
export function focusViewNeighbor(tab: string, edge: Edge): boolean {
  const { tree } = useSplit.getState();
  const to = tree && inView(tree, tab) ? neighbor(tree, tab, edge) : null;
  if (!to) return false;
  setActive(to);
  focusTerminal(to);
  return true;
}

// Closed tabs (and lock) leave the picks and the view.
useSessions.subscribe((st, prev) => {
  if (st.sessions === prev.sessions) return;
  const open = new Set(tabIds(st.sessions));
  const { picked, tree } = useSplit.getState();
  const gone = [...new Set([...picked, ...(tree ? leaves(tree) : [])])].filter((t) => !open.has(t));
  if (!gone.length) return;
  const rest = gone.reduce<PaneNode | null>((t, id) => t && remove(t, id), tree);
  useSplit.setState({
    picked: picked.filter((t) => open.has(t)),
    tree: rest && rest.kind === "split" ? rest : null,
  });
});

/** Ctrl-click (⌘-click on macOS) picks a tab or row instead of opening it. */
export const isPickClick = (e: { ctrlKey: boolean; metaKey: boolean }) => (IS_MAC ? e.metaKey : e.ctrlKey);
/** Ctrl+Space on a focused tab or row (on macOS too: ⌘+Space is Spotlight). */
export const isPickKey = (e: { key: string; ctrlKey: boolean; metaKey: boolean }) =>
  e.key === " " && e.ctrlKey && !e.metaKey;

/** Drag payload: the dragged tab's id. */
export const TAB_MIME = "application/x-hopkeel-tab";
/** Marks a drag that started on a view pane's title: only that one leaves the view when dropped on the tabs. */
export const TITLE_MIME = "application/x-hopkeel-view-title";
/** A tab, row or view title that drags onto the view's panes (a title also back to the tabs). */
export const tabDrag = (tab: string, title = false) => ({
  draggable: true,
  onDragStart: (e: DragEvent) => {
    e.dataTransfer.setData(TAB_MIME, tab);
    if (title) e.dataTransfer.setData(TITLE_MIME, tab);
    e.dataTransfer.effectAllowed = "move";
    useSplit.setState({ dragging: tab });
  },
  onDragEnd: () => useSplit.setState({ dragging: null }),
});
export const isTabDrag = (e: DragEvent) => e.dataTransfer.types.includes(TAB_MIME);
export const draggedTab = (e: DragEvent) => e.dataTransfer.getData(TAB_MIME) || useSplit.getState().dragging;
/** The tab strip and the left bar: a view pane's title dropped back on them takes it out of the view (a lit tab
 * dragged and let go on the strip stays). */
const titleDrag = (e: DragEvent) => {
  const t = draggedTab(e);
  return e.dataTransfer.types.includes(TITLE_MIME) && t && inView(useSplit.getState().tree, t) ? t : null;
};
export const stripDrop = {
  onDragOver: (e: DragEvent) => {
    if (!titleDrag(e)) return;
    // Ours: the document's guard against stray drops must not veto it.
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "move";
  },
  onDrop: (e: DragEvent) => {
    const t = titleDrag(e);
    if (!t) return;
    e.preventDefault();
    e.stopPropagation();
    useSplit.setState({ dragging: null });
    unview(t);
  },
};

// The sketch draws for the picks it opened with: any change to them ends it.
useSplit.subscribe((s, prev) => {
  if (s.sketching && s.picked !== prev.picked) useSplit.setState({ sketching: false });
});
