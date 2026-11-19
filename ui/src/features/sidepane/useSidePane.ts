import { create } from "zustand";
import { useSessions } from "../../state/sessions";
import { availableViews, type SideViewCtx } from "./views";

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
const KEY = "hopline.sidepane";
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
export const setWidth = (tabId: string, width: number) => {
  const w = clamp(Math.round(width), WIDTH_MIN, WIDTH_MAX);
  patch(tabId, () => ({ width: w }));
  writePrefs({ width: w });
};
/** Moves the boundary between region `i` and `i + 1` by `delta` percent; each keeps 20–80 % of the pair's share. */
export const resizeRegions = (tabId: string, i: number, delta: number) =>
  patch(tabId, (p) => {
    const a = p.regions[i];
    const b = p.regions[i + 1];
    if (!a || !b) return {};
    const pair = a.size + b.size;
    const size = clamp(a.size + delta, Math.min(SIZE_MIN, pair / 2), Math.max(pair - SIZE_MIN, pair / 2));
    return {
      regions: p.regions.map((r, j) => (j === i ? { ...r, size } : j === i + 1 ? { ...r, size: pair - size } : r)),
    };
  });

/** The tab's side pane context: its session's route is `{ Session }` only for an SSH session that is up. */
export const useSideCtx = (tabId: string): SideViewCtx => {
  const hostId = useSessions((s) => s.sessions[tabId]?.hostId ?? null);
  const backendId = useSessions((s) => s.sessions[tabId]?.backendId ?? null);
  const local = useSessions((s) => !!s.sessions[tabId]?.target.local);
  const up = useSessions((s) => s.sessions[tabId]?.state === "up");
  return { tabId, hostId, backendId, route: !local && up && backendId ? { Session: backendId } : null };
};
