import { create } from "zustand";
import type { HostSummary } from "../bindings";
import type { ExtensionPrefs, OptionValue, Where } from "./types";

/** Device-local (ruling 5): on/off, where it runs, options, hidden views and "ask" answers, by extension id. */
const KEY = "hopline.extensions";
export const DEFAULT_PREFS: ExtensionPrefs = { on: true, where: { mode: "all" }, options: {}, hidden: [], answers: {} };

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const pick = <T>(v: unknown, ok: (x: unknown) => x is T): Record<string, T> =>
  isRecord(v) ? Object.fromEntries(Object.entries(v).filter((e): e is [string, T] => ok(e[1]))) : {};
const isBool = (x: unknown): x is boolean => typeof x === "boolean";
const isOption = (x: unknown): x is OptionValue =>
  typeof x === "string" || typeof x === "boolean" || (typeof x === "number" && Number.isFinite(x));

const where = (v: unknown): Where => {
  if (!isRecord(v)) return { mode: "all" };
  if (v.mode === "ask") return { mode: "ask" };
  if (v.mode === "match") return { mode: "match", tags: strings(v.tags), folders: strings(v.folders) };
  return { mode: "all" };
};
const one = (v: unknown): ExtensionPrefs => {
  const p = isRecord(v) ? v : {};
  return {
    on: p.on !== false,
    where: where(p.where),
    options: pick(p.options, isOption),
    hidden: strings(p.hidden),
    answers: pick(p.answers, isBool),
  };
};

export const readExtPrefs = (): Record<string, ExtensionPrefs> => {
  try {
    const raw = localStorage.getItem(KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    return isRecord(p) ? Object.fromEntries(Object.entries(p).map(([id, v]) => [id, one(v)])) : {};
  } catch {
    return {};
  }
};

/** Every extension's stored prefs; read with `prefsOf`, change through the setters below or the registry. */
export const useExtStore = create<Record<string, ExtensionPrefs>>(() => readExtPrefs());
export const prefsOf = (all: Record<string, ExtensionPrefs>, id: string) => all[id] ?? DEFAULT_PREFS;

/** Writes `id`'s prefs. Callers that change the registries do so first, so readers re-render on the new state. */
export const savePrefs = (id: string, p: Partial<ExtensionPrefs>) => {
  useExtStore.setState((s) => ({ [id]: { ...prefsOf(s, id), ...p } }));
  try {
    localStorage.setItem(KEY, JSON.stringify(useExtStore.getState()));
  } catch {
    /* not persisted */
  }
};

export const setWhere = (id: string, w: Where) => savePrefs(id, { where: w });
export const setOption = (id: string, key: string, v: OptionValue) =>
  savePrefs(id, { options: { ...prefsOf(useExtStore.getState(), id).options, [key]: v } });
export const answerAsk = (id: string, hostId: string, allow: boolean) =>
  savePrefs(id, { answers: { ...prefsOf(useExtStore.getState(), id).answers, [hostId]: allow } });

const bare = (s: string) => s.trim().replace(/^#/, "").replace(/\/+$/, "");

/** Whether extension `id` may run on `host`: false when off or not matched, "ask" until the user answers
 * for this host. A connection without a saved host (quick connect) runs only where every host is allowed. */
export function extensionRunsOn(id: string, host: HostSummary | null): boolean | "ask" {
  const p = prefsOf(useExtStore.getState(), id);
  if (!p.on) return false;
  const w = p.where;
  if (w.mode === "all") return true;
  if (!host) return false;
  if (w.mode === "ask") return p.answers[host.id] ?? "ask";
  const path = host.folder.join("/");
  return (
    w.tags.some((t) => host.tags.includes(bare(t))) ||
    w.folders.map(bare).some((f) => f !== "" && (path === f || path.startsWith(`${f}/`)))
  );
}
