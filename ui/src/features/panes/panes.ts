// A tab's pane tree (each leaf a session), its focused pane, and broadcast input. The tree is pure data; views key
// each pane by its session id and position it from layout(), so reshaping never remounts a terminal (R-19).
import { create } from "zustand";
import { tabSessions, useSessions, type Target } from "../../state/sessions";
import { useUi } from "../../state/ui";
import type { MenuItem } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

export type PaneNode =
  | { kind: "leaf"; sessionId: string }
  | { kind: "split"; dir: "row" | "column"; ratio: number; a: PaneNode; b: PaneNode };
export type Edge = "left" | "right" | "top" | "bottom";
/** Which child to take at each split, from the root. */
export type PanePath = readonly ("a" | "b")[];

export const RATIO_MIN = 0.15;
export const RATIO_MAX = 0.85;

const leaf = (sessionId: string): PaneNode => ({ kind: "leaf", sessionId });
const mapLeaf = (t: PaneNode, id: string, f: (l: PaneNode) => PaneNode): PaneNode =>
  t.kind === "leaf" ? (t.sessionId === id ? f(t) : t) : { ...t, a: mapLeaf(t.a, id, f), b: mapLeaf(t.b, id, f) };

/** Splits the pane `at` in two: it stays first (left or top), `newId` takes the other half. */
export const split = (tree: PaneNode, at: string, dir: "row" | "column", newId: string): PaneNode =>
  mapLeaf(tree, at, (l) => ({ kind: "split", dir, ratio: 0.5, a: l, b: leaf(newId) }));

/** Removes a pane; its sibling takes the parent's place. Null when it was the only pane. */
export function remove(tree: PaneNode, sessionId: string): PaneNode | null {
  if (tree.kind === "leaf") return tree.sessionId === sessionId ? null : tree;
  const a = remove(tree.a, sessionId);
  const b = remove(tree.b, sessionId);
  if (!a) return b;
  if (!b) return a;
  return a === tree.a && b === tree.b ? tree : { ...tree, a, b };
}

/** Moves pane `from` onto an edge of pane `to`: the two share `to`'s old place, `from` on that edge. */
export function move(tree: PaneNode, from: string, to: string, edge: Edge): PaneNode {
  const rest = from === to || !leaves(tree).includes(from) ? null : remove(tree, from);
  if (!rest || !leaves(rest).includes(to)) return tree;
  const dir = edge === "left" || edge === "right" ? "row" : "column";
  const first = edge === "left" || edge === "top";
  return mapLeaf(rest, to, (l) => ({
    kind: "split",
    dir,
    ratio: 0.5,
    a: first ? leaf(from) : l,
    b: first ? l : leaf(from),
  }));
}

const clamp = (r: number) => Math.min(RATIO_MAX, Math.max(RATIO_MIN, r));
/** Sets the ratio of the split at `path`, clamped to 15–85 %. */
export function setRatio(tree: PaneNode, path: PanePath, ratio: number): PaneNode {
  if (tree.kind === "leaf") return tree;
  const [head, ...rest] = path;
  if (head === undefined) return { ...tree, ratio: clamp(ratio) };
  return { ...tree, [head]: setRatio(tree[head], rest, ratio) };
}

/** Session ids in reading order (left to right, top to bottom). */
export const leaves = (t: PaneNode): string[] => (t.kind === "leaf" ? [t.sessionId] : [...leaves(t.a), ...leaves(t.b)]);

type Box = { x: number; y: number; w: number; h: number };
export type PaneBox = Box & { sessionId: string };
export type SplitBox = Box & { path: PanePath; dir: "row" | "column"; ratio: number };
/** Each pane's box and each split's box, as fractions of the tab's pane area. */
export function layout(tree: PaneNode) {
  const panes: PaneBox[] = [];
  const splitters: SplitBox[] = [];
  const walk = (t: PaneNode, b: Box, path: PanePath) => {
    if (t.kind === "leaf") return void panes.push({ sessionId: t.sessionId, ...b });
    splitters.push({ ...b, path, dir: t.dir, ratio: t.ratio });
    const row = t.dir === "row";
    const [wa, ha] = row ? [b.w * t.ratio, b.h] : [b.w, b.h * t.ratio];
    walk(t.a, { x: b.x, y: b.y, w: wa, h: ha }, [...path, "a"]);
    walk(t.b, row ? { x: b.x + wa, y: b.y, w: b.w - wa, h: b.h } : { x: b.x, y: b.y + ha, w: b.w, h: b.h - ha }, [
      ...path,
      "b",
    ]);
  };
  walk(tree, { x: 0, y: 0, w: 1, h: 1 }, []);
  return { panes, splitters };
}

const EPS = 1e-6;
/** The pane next to `from` towards `edge` (Alt+arrow): the nearest one that overlaps it across, null at the edge. */
export function neighbor(tree: PaneNode, from: string, edge: Edge): string | null {
  const { panes } = layout(tree);
  const r = panes.find((p) => p.sessionId === from);
  if (!r) return null;
  const horizontal = edge === "left" || edge === "right";
  const overlap = (p: Box) =>
    horizontal
      ? Math.min(r.y + r.h, p.y + p.h) - Math.max(r.y, p.y)
      : Math.min(r.x + r.w, p.x + p.w) - Math.max(r.x, p.x);
  const gap = (p: Box) =>
    ({ left: r.x - (p.x + p.w), right: p.x - (r.x + r.w), top: r.y - (p.y + p.h), bottom: p.y - (r.y + r.h) })[edge];
  const best = panes
    .filter((p) => p.sessionId !== from && gap(p) > -EPS && overlap(p) > EPS)
    .sort((p, q) => gap(p) - gap(q) || overlap(q) - overlap(p))[0];
  return best?.sessionId ?? null;
}

/** The edge of a pane's rect nearest the pointer: where a dragged pane lands. */
export function edgeAt(r: Pick<DOMRect, "left" | "top" | "width" | "height">, x: number, y: number): Edge {
  const dx = (x - r.left) / (r.width || 1);
  const dy = (y - r.top) / (r.height || 1);
  const d: [Edge, number][] = [
    ["left", dx],
    ["right", 1 - dx],
    ["top", dy],
    ["bottom", 1 - dy],
  ];
  return d.reduce((m, e) => (e[1] < m[1] ? e : m))[0];
}

type Store = {
  /** Only split tabs have an entry; a tab without one is its single session. */
  trees: Record<string, PaneNode>;
  focused: Record<string, string>;
  /** Target session ids; empty or absent = off. */
  broadcast: Record<string, readonly string[]>;
  /** The tab whose Broadcast… checklist is open. */
  picking: string | null;
  /** The pane whose session the side pane's route uses; it outlasts focus moves between panes on the same host. */
  route: Record<string, string>;
  setBroadcast: (tab: string, ids: readonly string[]) => void;
};
export const usePanes = create<Store>((set) => ({
  trees: {},
  focused: {},
  broadcast: {},
  picking: null,
  route: {},
  // Broadcast needs two panes: fewer turns it off.
  setBroadcast: (tab, ids) =>
    set((s) => {
      const { [tab]: _, ...rest } = s.broadcast;
      return { broadcast: ids.length >= 2 ? { ...rest, [tab]: ids } : rest };
    }),
}));

/** The tab's tree: its split layout, else its one session as a leaf; null for a tab that is gone. */
export function treeFor(tab: string): PaneNode | null {
  const t = usePanes.getState().trees[tab];
  if (t) return t;
  const [only] = tabSessions(useSessions.getState().sessions, tab);
  return only ? leaf(only) : null;
}
/** The tab's focused pane: the one last focused while it still exists, else its first. */
export function focusedOf(tab: string): string | null {
  const f = usePanes.getState().focused[tab];
  const t = treeFor(tab);
  if (!t) return null;
  const ids = leaves(t);
  return f && ids.includes(f) ? f : (ids[0] ?? null);
}
/** Hook form of focusedOf; re-renders when the focus or the tab's sessions change. */
export function useFocused(tab: string): string | null {
  usePanes((s) => s.focused[tab]);
  usePanes((s) => s.trees[tab]);
  useSessions((s) => tabSessions(s.sessions, tab).join());
  return focusedOf(tab);
}

const patchTree = (tab: string, tree: PaneNode, focus?: string) =>
  usePanes.setState((s) => ({
    trees: { ...s.trees, [tab]: tree },
    focused: focus ? { ...s.focused, [tab]: focus } : s.focused,
  }));

/** Why the tab can't take another pane now (null: it can). The split view (owner R4) sets it; it imports this module. */
let splitGuard: (tab: string) => string | null = () => null;
export const setSplitGuard = (guard: (tab: string) => string | null) => void (splitGuard = guard);
/** Why Split is refused for the tab right now, for greying its menu items and commands; null when it isn't. */
/** Why a remote desktop tab can't take a second pane: its display fills the tab (M3b G5). */
export const REMOTE_NO_SPLIT = "A remote desktop tab holds one desktop. Open another connection in its own tab.";
const isRemoteTab = (tab: string) => {
  const at = focusedOf(tab) ?? tab;
  return !!useSessions.getState().sessions[at]?.target.remote;
};
export const splitRefusal = (tab: string) => (isRemoteTab(tab) ? REMOTE_NO_SPLIT : splitGuard(tab));

/** Splits the tab's focused pane: a new session to the same target (or `target`) opens beside it and takes focus.
 * Returns "" when it is refused (splitRefusal says why). */
export function splitPane(tab: string, dir: "row" | "column", target?: Partial<Target>, title?: string): string {
  if (splitRefusal(tab)) return "";
  const at = focusedOf(tab);
  const s = at ? useSessions.getState().sessions[at] : undefined;
  const tree = treeFor(tab);
  if (!at || !s || !tree) return "";
  const id = useSessions.getState().open(target ?? s.target, target ? title : s.title, tab);
  patchTree(tab, split(tree, at, dir, id), id);
  return id;
}

export function movePane(tab: string, from: string, to: string, edge: Edge) {
  const t = treeFor(tab);
  if (t) patchTree(tab, move(t, from, to, edge));
}

export function setPaneRatio(tab: string, path: PanePath, ratio: number) {
  const t = treeFor(tab);
  if (t) patchTree(tab, setRatio(t, path, ratio));
}

/** Why a pane action (Broadcast…, Close pane) is greyed in a tab that is not split. */
export const ONE_PANE = "The tab has one pane; split it first.";

/** Closes one pane. The last pane closes the tab, through the same path as Ctrl+W (pinned rule, close prompt). */
export function closePane(tab: string, id: string) {
  const t = treeFor(tab);
  const rest = t && remove(t, id);
  if (!rest) return useUi.getState().closeTab(tab);
  const near = (["right", "left", "bottom", "top"] as const).map((e) => neighbor(t, id, e)).find(Boolean);
  if (focusedOf(tab) === id) patchTree(tab, rest, near ?? leaves(rest)[0]);
  // The store subscription below drops it from the tree and broadcast.
  useSessions.getState().close(id);
}

/** `keep` can stand in for `pane` as the side pane's route: it is up and on the same saved host. */
function sameHostUp(keep: string, pane: string) {
  const { sessions } = useSessions.getState();
  const k = sessions[keep];
  const p = sessions[pane];
  return keep === pane || (!!k && !!p && k.tab === p.tab && k.state === "up" && !!k.hostId && k.hostId === p.hostId);
}
/**
 * The pane whose session the side pane uses: the focused pane, unless the last route's pane is on the same host and
 * still up. Moving focus between panes on one host then keeps Files' SFTP session; a host change or a drop switches it.
 */
export function routePaneOf(tab: string): string | null {
  const f = focusedOf(tab);
  const keep = usePanes.getState().route[tab];
  return f && keep && sameHostUp(keep, f) ? keep : f;
}
/** Hook form of routePaneOf. */
export function useRoutePane(tab: string): string | null {
  useFocused(tab);
  const keep = usePanes((s) => s.route[tab]);
  // The kept pane's state decides whether it still stands in.
  useSessions((s) => (keep ? `${s.sessions[keep]?.state}|${s.sessions[keep]?.hostId}` : ""));
  return routePaneOf(tab);
}

/** Where a pane in `scope` (a CSS selector) takes keys: its terminal's input, or a remote desktop's display. */
export const paneInput = (scope: string) =>
  document.querySelector<HTMLElement>(`${scope} .xterm-helper-textarea, ${scope} .rd-display`);

/** Focuses a pane: the store, and its terminal's input when `dom`. */
export function focusPane(tab: string, id: string, dom = false) {
  if (usePanes.getState().focused[tab] !== id) {
    const was = routePaneOf(tab);
    const route = was && sameHostUp(was, id) ? was : id;
    usePanes.setState((s) => ({ focused: { ...s.focused, [tab]: id }, route: { ...s.route, [tab]: route } }));
  }
  if (dom) paneInput(`[data-pane="${CSS.escape(id)}"]`)?.focus();
}

/** Alt+arrow from a pane's terminal: moves focus to the neighbouring pane; false when there is none. */
export function focusNeighbor(sessionId: string, edge: Edge): boolean {
  const tab = useSessions.getState().sessions[sessionId]?.tab;
  const t = tab ? usePanes.getState().trees[tab] : undefined;
  const to = t && tab ? neighbor(t, sessionId, edge) : null;
  if (!to || !tab) return false;
  focusPane(tab, to, true);
  return true;
}

const MOVES: readonly [Edge, string][] = [
  ["left", "Move left"],
  ["right", "Move right"],
  ["top", "Move up"],
  ["bottom", "Move down"],
];
/** A pane's Move items, for its header's ⋯ menu and its terminal's menu; a move with no pane on that side is left
 * out (A-09). Read when a menu opens, so it is current without subscribing to the tree. */
export function paneMoves(tabId: string, sessionId: string): MenuItem[] {
  const t = treeFor(tabId);
  return MOVES.flatMap(([e, label]) => {
    const to = t ? neighbor(t, sessionId, e) : null;
    return to ? [{ id: e, label, icon: MENU_ICON.movePane, onClick: () => movePane(tabId, sessionId, to, e) }] : [];
  });
}

/** Each pane's xterm paste (its own bracketed-paste mode), registered by TerminalView. */
const pasters = new Map<string, (text: string) => void>();
export function registerPaster(id: string, paste: (text: string) => void) {
  pasters.set(id, paste);
  return () => void (pasters.get(id) === paste && pasters.delete(id));
}
/** Pastes into exactly `ids`, those still up, each through its own terminal (its own bracketed-paste mode): a paste
 * the user agreed to reaches only the panes it named. */
export function pasteTo(ids: readonly string[], text: string) {
  const { sessions } = useSessions.getState();
  for (const id of ids) if (sessions[id]?.state === "up") pasters.get(id)?.(text);
}
/** The tab's other broadcast targets whose session is up, when `from` is a target; else none. */
export function otherTargets(from: string): string[] {
  const { sessions } = useSessions.getState();
  const tab = sessions[from]?.tab;
  const targets = (tab && usePanes.getState().broadcast[tab]) || [];
  return targets.includes(from) ? targets.filter((t) => t !== from && sessions[t]?.state === "up") : [];
}

/** Each connected terminal's writer (its own ordered chain to the backend), registered by useSession. */
const writers = new Map<string, (bytes: number[]) => void>();
export function registerWriter(id: string, write: (bytes: number[]) => void) {
  writers.set(id, write);
  return () => void (writers.get(id) === write && writers.delete(id));
}
/**
 * What the user typed, pasted or composed, as opposed to what the terminal answers by itself (cursor-position and
 * device reports, focus and mouse reports), which arrive through the same xterm onData. Only the user's input is
 * broadcast. The view marks it just before xterm handles the event, and xterm emits its data synchronously, so a
 * mark lasts until the current task's microtasks run.
 */
const typing = new Set<string>();
/** `endsComposition` false for the IME's own key events (WebKit sends a keyCode 229 keydown after compositionend,
 * and every keyup): they must not drop the commit match before xterm emits the committed text. */
export function markUserInput(id: string, endsComposition = true) {
  if (endsComposition) composed.delete(id); // a real key after a composition ends any pending commit match
  if (typing.has(id)) return;
  typing.add(id);
  queueMicrotask(() => typing.delete(id));
}
/**
 * An `input` event (emoji picker, dictation): the browser runs microtasks between the capture listener that marks it
 * and xterm's listener on its textarea, so this mark is held until a listener registered after xterm's releases it.
 */
const held = new Set<string>();
export const holdUserInput = (id: string) => void held.add(id);
export const releaseUserInput = (id: string) => void held.delete(id);
/** An IME's committed text: xterm emits it after compositionend, on a timer, so it is matched by its text (1 s). */
const composed = new Map<string, string>();
export function markComposed(id: string, text: string) {
  if (!text) return;
  composed.set(id, text);
  setTimeout(() => composed.get(id) === text && composed.delete(id), 1000);
}
/** Whether `data`, just emitted by `id`'s terminal, came from the user (consumes a matching composition). */
export function isUserInput(id: string, data: string): boolean {
  if (typing.has(id) || held.has(id)) return true;
  if (composed.get(id) !== data) return false;
  composed.delete(id);
  return true;
}

/**
 * Input from `from`'s terminal: written to it and, when it is the user's (typed, pasted or composed) while broadcast
 * is on and `from` is a target, to every other target whose session is up. Closed or reconnecting targets are skipped
 * silently and stay in the list. The terminal's own replies stay with their pane.
 */
export function sendInput(from: string, bytes: number[], user = true) {
  writers.get(from)?.(bytes);
  if (user) for (const t of otherTargets(from)) writers.get(t)?.(bytes);
}

// Sessions that go (pane closed, tab closed, lock) leave the trees, focus and broadcast lists.
useSessions.subscribe((st, prev) => {
  if (st.sessions === prev.sessions) return;
  const gone = Object.keys(prev.sessions).filter((id) => !(id in st.sessions));
  if (!gone.length) return;
  usePanes.setState((s) => {
    const keep = <V>(r: Record<string, V>, f: (tab: string, v: V) => V | null) =>
      Object.fromEntries(
        Object.entries(r).flatMap(([tab, v]) => {
          const n = f(tab, v);
          return n === null ? [] : [[tab, n]];
        }),
      );
    return {
      trees: keep(s.trees, (_, t) => gone.reduce<PaneNode | null>((x, id) => x && remove(x, id), t)),
      focused: keep(s.focused, (_, f) => (gone.includes(f) ? null : f)),
      broadcast: keep(s.broadcast, (_, b) => {
        const left = b.filter((id) => !gone.includes(id));
        return left.length >= 2 ? left : null;
      }),
      route: keep(s.route, (_, r) => (gone.includes(r) ? null : r)),
      picking: s.picking && Object.values(st.sessions).some((x) => x.tab === s.picking) ? s.picking : null,
    };
  });
});
