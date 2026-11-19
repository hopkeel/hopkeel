import { create } from "zustand";
import { listRailCards, type RailCard } from "./cards";

type Prefs = { collapsed: Record<string, boolean>; order: string[]; hidden: Record<string, boolean> };
const KEY = "hopline.rail.cards";
const EMPTY: Prefs = { collapsed: {}, order: [], hidden: {} };

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const boolMap = (v: unknown): Record<string, boolean> =>
  isRecord(v)
    ? Object.fromEntries(Object.entries(v).filter((e): e is [string, boolean] => typeof e[1] === "boolean"))
    : {};

const read = (): Prefs => {
  try {
    const raw = localStorage.getItem(KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    if (!isRecord(p)) return EMPTY;
    return {
      collapsed: boolMap(p.collapsed),
      order: Array.isArray(p.order) ? p.order.filter((x): x is string => typeof x === "string") : [],
      hidden: boolMap(p.hidden),
    };
  } catch {
    return EMPTY;
  }
};

export const useRailPrefs = create<Prefs>(() => read());
const save = (p: Partial<Prefs>) => {
  useRailPrefs.setState(p);
  const { collapsed, order, hidden } = useRailPrefs.getState();
  try {
    localStorage.setItem(KEY, JSON.stringify({ collapsed, order, hidden }));
  } catch {
    /* not persisted */
  }
};

export const isCollapsed = (collapsed: Record<string, boolean>, c: RailCard) =>
  collapsed[c.id] ?? c.defaultCollapsed ?? false;
export const setCollapsed = (c: RailCard, v: boolean) =>
  save({ collapsed: { ...useRailPrefs.getState().collapsed, [c.id]: v } });
export const isHidden = (hidden: Record<string, boolean>, c: Pick<RailCard, "id" | "defaultHidden">) =>
  hidden[c.id] ?? c.defaultHidden ?? false;
/** Stores only a choice that differs from the card's default, so a default-hidden card shown stays shown. */
export const setHidden = (ids: string[], v: boolean) => {
  const hidden = { ...useRailPrefs.getState().hidden };
  const cards = new Map(listRailCards().map((c) => [c.id, c]));
  for (const id of ids) {
    if (v === (cards.get(id)?.defaultHidden ?? false)) delete hidden[id];
    else hidden[id] = v;
  }
  save({ hidden });
};
export const resetCards = () => save({ collapsed: {}, order: [], hidden: {} });

/** Stored order first (unknown ids dropped); cards missing from it slot in before the first card with a larger default `order`. */
export const orderCards = (cards: RailCard[], stored: string[]): RailCard[] => {
  const byId = new Map(cards.map((c) => [c.id, c]));
  const out = [...new Set(stored)].flatMap((id) => byId.get(id) ?? []);
  for (const c of cards.filter((card) => !stored.includes(card.id))) {
    const i = out.findIndex((o) => o.order > c.order);
    out.splice(i < 0 ? out.length : i, 0, c);
  }
  return out;
};
export const orderedCards = (order: string[]) => orderCards(listRailCards(), order);

/** Moves `id` to sit before (or after) `target` in the full order, hidden cards included. */
export const moveCard = (id: string, target: string, after = false) => {
  if (id === target) return;
  const ids = orderedCards(useRailPrefs.getState().order)
    .map((c) => c.id)
    .filter((x) => x !== id);
  ids.splice(ids.indexOf(target) + (after ? 1 : 0), 0, id);
  save({ order: ids });
};
/** Alt+arrow: swaps with the neighbouring card among `shown`. */
export const moveBy = (id: string, dir: -1 | 1, shown: string[]) => {
  const t = shown[shown.indexOf(id) + dir];
  if (t) moveCard(id, t, dir === 1);
};
