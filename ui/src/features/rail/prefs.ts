import { create } from "zustand";
import { listRailCards, type RailCard } from "./cards";

type Prefs = { collapsed: Record<string, boolean>; order: string[]; hidden: Record<string, boolean> };
const KEY = "hopline.rail.cards";
const EMPTY: Prefs = { collapsed: {}, order: [], hidden: {} };

const read = (): Prefs => {
  try {
    const p = JSON.parse(localStorage.getItem(KEY) ?? "null");
    if (!p || typeof p !== "object") return EMPTY;
    return {
      collapsed: p.collapsed && typeof p.collapsed === "object" ? p.collapsed : {},
      order: Array.isArray(p.order) ? p.order.filter((x: unknown) => typeof x === "string") : [],
      hidden: p.hidden && typeof p.hidden === "object" ? p.hidden : {},
    };
  } catch { return EMPTY; }
};

export const useRailPrefs = create<Prefs>(() => read());
const save = (p: Partial<Prefs>) => {
  useRailPrefs.setState(p);
  const { collapsed, order, hidden } = useRailPrefs.getState();
  try { localStorage.setItem(KEY, JSON.stringify({ collapsed, order, hidden })); } catch { /* not persisted */ }
};

export const isCollapsed = (p: Prefs, c: RailCard) => p.collapsed[c.id] ?? c.defaultCollapsed ?? false;
export const setCollapsed = (c: RailCard, v: boolean) => save({ collapsed: { ...useRailPrefs.getState().collapsed, [c.id]: v } });
export const setHidden = (ids: string[], v: boolean) => {
  const hidden = { ...useRailPrefs.getState().hidden };
  for (const id of ids) { if (v) hidden[id] = true; else delete hidden[id]; }
  save({ hidden });
};
export const resetCards = () => save({ collapsed: {}, order: [], hidden: {} });

/** Stored order first (unknown ids dropped); cards missing from it slot in before the first card with a larger default `order`. */
export const orderCards = (cards: RailCard[], stored: string[]): RailCard[] => {
  const byId = new Map(cards.map((c) => [c.id, c]));
  const out = [...new Set(stored)].flatMap((id) => byId.get(id) ?? []);
  for (const c of cards.filter((c) => !stored.includes(c.id))) {
    const i = out.findIndex((o) => o.order > c.order);
    out.splice(i < 0 ? out.length : i, 0, c);
  }
  return out;
};
export const orderedCards = (p: Prefs) => orderCards(listRailCards(), p.order);

/** Moves `id` to sit before (or after) `target` in the full order, hidden cards included. */
export const moveCard = (id: string, target: string, after = false) => {
  if (id === target) return;
  const ids = orderedCards(useRailPrefs.getState()).map((c) => c.id).filter((x) => x !== id);
  ids.splice(ids.indexOf(target) + (after ? 1 : 0), 0, id);
  save({ order: ids });
};
/** Alt+arrow: swaps with the neighbouring card among `shown`. */
export const moveBy = (id: string, dir: -1 | 1, shown: string[]) => {
  const t = shown[shown.indexOf(id) + dir];
  if (t) moveCard(id, t, dir === 1);
};
