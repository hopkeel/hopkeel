import { create } from "zustand";
import { IS_WINDOWS } from "../../app/platform";
import { tabIds, useSessions, type Session } from "../../state/sessions";
import { focusedOf, useRoutePane } from "../panes/panes";
import { useExtVersion } from "../../extensions/prefs";
import { availableViews, listSideViews, type SideViewCtx } from "./views";

export const WIDTH_MIN = 320;
export const WIDTH_MAX = 1040;
export const WIDTH_DEFAULT = 640;
export const SIZE_MIN = 20;
export const SIZE_MAX = 80;

export type Region = { viewId: string; size: number };
export type PaneState = { open: boolean; width: number; regions: Region[]; max: string | null };
type Store = { tabs: Record<string, PaneState> };

// Device-local: the last width, and the views last open per host.
type Prefs = { width: number; views: Record<string, string[]> };
const KEY = "hopkeel.sidepane";
const clamp = (n: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, n));

const readPrefs = (): Prefs => {
  try {
    const raw = localStorage.getItem(KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    if (typeof p !== "object" || p === null) return { width: WIDTH_DEFAULT, views: {} };
    const o = p as Record<string, unknown>; // narrowed field by field below
    const views: Record<string, string[]> = {};
    if (typeof o.views === "object" && o.views !== null)
      for (const [k, v] of Object.entries(o.views))
        if (Array.isArray(v)) views[k] = v.filter((x): x is string => typeof x === "string");
    const width = typeof o.width === "number" && Number.isFinite(o.width) ? o.width : WIDTH_DEFAULT;
    return { width: clamp(width, WIDTH_MIN, WIDTH_MAX), views };
  } catch {
    return { width: WIDTH_DEFAULT, views: {} };
  }
};
const writePrefs = (patch: Partial<Prefs>) => {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...readPrefs(), ...patch }));
  } catch {
    /* not persisted */
  }
};
const rememberViews = (ctx: SideViewCtx, regions: Region[]) => {
  if (!ctx.hostId) return;
  writePrefs({ views: { ...readPrefs().views, [ctx.hostId]: regions.map((r) => r.viewId) } });
};

export const useSidePane = create<Store>(() => ({ tabs: {} }));
export const CLOSED: PaneState = { open: false, width: WIDTH_DEFAULT, regions: [], max: null };
export const usePane = (tabId: string) => useSidePane((s) => s.tabs[tabId] ?? CLOSED);
export const usePaneOpen = (tabId: string) => useSidePane((s) => s.tabs[tabId]?.open ?? false);

// A closed tab takes its pane state with it (closing one of its split panes does not).
useSessions.subscribe((s, prev) => {
  if (s.sessions === prev.sessions) return;
  const now = new Set(tabIds(s.sessions));
  const gone = tabIds(prev.sessions).filter((id) => !now.has(id));
  if (gone.some((id) => id in useSidePane.getState().tabs))
    useSidePane.setState((st) => ({
      tabs: Object.fromEntries(Object.entries(st.tabs).filter(([id]) => !gone.includes(id))),
    }));
});

/** Regions whose view is registered and available here, in order; the others keep their place but render nothing. */
export const shownRegions = (regions: readonly Region[], ctx: SideViewCtx): Region[] => {
  const live = new Map(listSideViews().map((v) => [v.id, v]));
  return regions.filter((r) => {
    const v = live.get(r.viewId);
    return v && (v.available?.(ctx) ?? true);
  });
};
/** The maximized view, only while it is still shown: otherwise the pane and canvas behave as if nothing is maximized. */
export const useMaxView = (ctx: SideViewCtx): string | null => {
  const open = usePaneOpen(ctx.tabId);
  const max = useSidePane((s) => s.tabs[ctx.tabId]?.max ?? null);
  const regions = useSidePane((s) => s.tabs[ctx.tabId]?.regions);
  // Extension views come and go with on/off and "where it runs": the pane and canvas follow their prefs.
  useExtVersion((s) => s.version);
  return open && max && regions && shownRegions(regions, ctx).some((r) => r.viewId === max) ? max : null;
};

/** Pane width that leaves the canvas its minimum: shrinks to WIDTH_MIN before the canvas goes under CANVAS_MIN. */
export const CANVAS_MIN = 240;
const SEPARATOR = 6;
export const fitWidth = (width: number, container: number | null): number =>
  container === null ? width : Math.max(WIDTH_MIN, Math.min(width, container - CANVAS_MIN - SEPARATOR));

const equal = (ids: string[]): Region[] => ids.map((viewId) => ({ viewId, size: 100 / ids.length }));
const patch = (tabId: string, f: (p: PaneState) => Partial<PaneState>) =>
  useSidePane.setState((s) => {
    const p = s.tabs[tabId];
    return p ? { tabs: { ...s.tabs, [tabId]: { ...p, ...f(p) } } } : s;
  });

/** The first open of a tab starts from the views last used on its host that are still available. */
const ensure = (ctx: SideViewCtx) => {
  if (useSidePane.getState().tabs[ctx.tabId]) return;
  const ok = new Set(availableViews(ctx).map((v) => v.id));
  const last = (ctx.hostId ? readPrefs().views[ctx.hostId] : null) ?? [];
  const tab: PaneState = {
    open: false,
    width: readPrefs().width,
    regions: equal(last.filter((id) => ok.has(id))),
    max: null,
  };
  useSidePane.setState((s) => ({ tabs: { ...s.tabs, [ctx.tabId]: tab } }));
};

export const togglePane = (ctx: SideViewCtx) => {
  ensure(ctx);
  patch(ctx.tabId, (p) => ({ open: !p.open }));
};
export const addView = (ctx: SideViewCtx, viewId: string) => {
  ensure(ctx);
  patch(ctx.tabId, (p) => {
    const ids = p.regions.map((r) => r.viewId);
    if (ids.includes(viewId)) return { open: true };
    const regions = equal([...ids, viewId]);
    rememberViews(ctx, regions);
    return { open: true, regions };
  });
};
export const closeView = (ctx: SideViewCtx, viewId: string) =>
  patch(ctx.tabId, (p) => {
    const regions = equal(p.regions.filter((r) => r.viewId !== viewId).map((r) => r.viewId));
    rememberViews(ctx, regions);
    return { regions, open: p.open && regions.length > 0, max: p.max === viewId ? null : p.max };
  });
export const closeAll = (ctx: SideViewCtx) => {
  rememberViews(ctx, []);
  patch(ctx.tabId, () => ({ regions: [], open: false, max: null }));
};
export const setMax = (tabId: string, max: string | null) => patch(tabId, () => ({ max }));
/** `persist` false while dragging: the device default is written once, when the drag ends. */
export const setWidth = (tabId: string, width: number, persist = true) => {
  const w = clamp(Math.round(width), WIDTH_MIN, WIDTH_MAX);
  patch(tabId, () => ({ width: w }));
  if (persist) writePrefs({ width: w });
};
export const persistWidth = (tabId: string) => {
  const p = useSidePane.getState().tabs[tabId];
  if (p) writePrefs({ width: p.width });
};
/** Region `a`'s share (%) of the pair it makes with its shown neighbour `b`. */
export const pairShare = (aSize: number, bSize: number) => (aSize / (aSize + bSize)) * 100;
/** Moves the boundary between shown neighbours `a` and `b` by `delta`; `a` keeps 20–80 % of the pair. */
export const resizeRegions = (tabId: string, aId: string, bId: string, delta: number) =>
  patch(tabId, (p) => {
    const a = p.regions.find((r) => r.viewId === aId);
    const b = p.regions.find((r) => r.viewId === bId);
    if (!a || !b) return {};
    const pair = a.size + b.size;
    const size = clamp(a.size + delta, (pair * SIZE_MIN) / 100, (pair * SIZE_MAX) / 100);
    return { regions: p.regions.map((r) => (r === a ? { ...r, size } : r === b ? { ...r, size: pair - size } : r)) };
  });

/** The tab's side pane context: its route is `{ Session }` only for an SSH session that is up. */
type RouteInfo = Pick<Session, "hostId" | "backendId" | "state" | "target">;
export const sideCtxFor = (tabId: string, s: RouteInfo | undefined): SideViewCtx => {
  const backendId = s?.backendId ?? null;
  const up = s?.state === "up" && backendId !== null;
  const route = up && backendId && !s?.target.local ? { Session: backendId } : null;
  // Only set when true, so a remote tab's context is unchanged.
  const local = up && !!s?.target.local && !IS_WINDOWS;
  return { tabId, hostId: s?.hostId ?? null, backendId, route, ...(local ? { local } : {}) };
};
/**
 * The tab's context, from its focused pane's session (P1), or from another pane on the same host that is still up and
 * was the route before, so Files keeps its SFTP session while focus moves between such panes. Primitive selectors, so a tab's bar and pane re-render only
 * when the context's own inputs change (R-11).
 */
export const useSideCtx = (tabId: string): SideViewCtx => {
  const id = useRoutePane(tabId) ?? "";
  const target = useSessions((s) => s.sessions[id]?.target);
  const hostId = useSessions((s) => s.sessions[id]?.hostId ?? null);
  const backendId = useSessions((s) => s.sessions[id]?.backendId ?? null);
  const state = useSessions((s) => s.sessions[id]?.state);
  return sideCtxFor(tabId, target && state ? { target, hostId, backendId, state } : undefined);
};

/** Moves focus into the tab's terminal (its focused pane), e.g. before the focused pane control unmounts. */
export const focusTerminal = (tabId: string) => {
  const pane = focusedOf(tabId);
  const sel = pane ? `[data-pane="${CSS.escape(pane)}"]` : `[id="panel-${tabId}"]`;
  document.querySelector<HTMLElement>(`${sel} .xterm-helper-textarea`)?.focus();
};
