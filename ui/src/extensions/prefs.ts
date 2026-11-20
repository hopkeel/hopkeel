import { create } from "zustand";
import type { HostSummary } from "../bindings";
import type { ExtensionPrefs, OptionValue, StoredPrefs, Where } from "./types";

/** Device-local (ruling 5): only what the user changed, by extension id; the rest comes from the manifest. */
const KEY = "hopline.extensions";
export const DEFAULT_PREFS: ExtensionPrefs = { on: true, where: { mode: "all" }, options: {}, views: {}, answers: {} };

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const pick = <T>(v: Record<string, unknown>, ok: (x: unknown) => x is T): Record<string, T> =>
  Object.fromEntries(Object.entries(v).filter((e): e is [string, T] => ok(e[1])));
const isBool = (x: unknown): x is boolean => typeof x === "boolean";
const isOption = (x: unknown): x is OptionValue =>
  typeof x === "string" || typeof x === "boolean" || (typeof x === "number" && Number.isFinite(x));

const where = (v: Record<string, unknown>): Where | undefined => {
  if (v.mode === "all") return { mode: "all" };
  if (v.mode === "ask") return { mode: "ask" };
  if (v.mode === "match") return { mode: "match", tags: strings(v.tags), folders: strings(v.folders) };
  return undefined;
};
/** Keeps each field only when it is present and well formed. */
const one = (v: unknown): StoredPrefs => {
  const p = isRecord(v) ? v : {};
  const out: StoredPrefs = {};
  if (isBool(p.on)) out.on = p.on;
  const w = isRecord(p.where) ? where(p.where) : undefined;
  if (w) out.where = w;
  if (isRecord(p.options)) out.options = pick(p.options, isOption);
  if (isRecord(p.views)) out.views = pick(p.views, isBool);
  if (isRecord(p.answers)) out.answers = pick(p.answers, isBool);
  return out;
};

export const readExtPrefs = (): Record<string, StoredPrefs> => {
  try {
    const raw = localStorage.getItem(KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    return isRecord(p) ? Object.fromEntries(Object.entries(p).map(([id, v]) => [id, one(v)])) : {};
  } catch {
    return {};
  }
};

/** What the user changed, by extension id. Read resolved prefs with `prefsOf`. */
export const useExtStore = create<Record<string, StoredPrefs>>(() => readExtPrefs());
/** Bumped on every change: views that read the (plain Map) registries select this to re-render. */
export const useExtVersion = create<{ version: number }>(() => ({ version: 0 }));

/** The manifest's `defaultOn` / `defaultWhere`, set by `defineExtension`; stored prefs win over them. */
const defaults = new Map<string, Pick<ExtensionPrefs, "on" | "where">>();
export const setDefaults = (id: string, d: Pick<ExtensionPrefs, "on" | "where">) => void defaults.set(id, d);
export const prefsOf = (all: Record<string, StoredPrefs>, id: string): ExtensionPrefs => ({
  ...DEFAULT_PREFS,
  ...defaults.get(id),
  ...all[id],
});

/** Writes only the fields given. Callers that change the registries do so first, so readers re-render on the new state. */
export const savePrefs = (id: string, p: StoredPrefs) => {
  useExtStore.setState((s) => ({ [id]: { ...s[id], ...p } }));
  useExtVersion.setState((v) => ({ version: v.version + 1 }));
  try {
    localStorage.setItem(KEY, JSON.stringify(useExtStore.getState()));
  } catch {
    /* not persisted */
  }
};

const current = (id: string) => prefsOf(useExtStore.getState(), id);
export const setWhere = (id: string, w: Where) => savePrefs(id, { where: w });
export const setOption = (id: string, key: string, v: OptionValue) =>
  savePrefs(id, { options: { ...current(id).options, [key]: v } });
/** The "ask" answer key for the local tab (This device); host answers are keyed by host id. */
export const LOCAL_ANSWER = "this-device";
export const answerAsk = (id: string, hostId: string, allow: boolean) =>
  savePrefs(id, { answers: { ...current(id).answers, [hostId]: allow } });
/** "Forget N host answers": every host asks again. */
export const forgetAnswers = (id: string) => savePrefs(id, { answers: {} });

const bare = (s: string) => s.trim().replace(/^[#/]+|\/+$/g, "");

/** Whether extension `id` may run on `host`: false when off or not matched, "ask" until the user answers
 * for this host. A connection without a saved host (quick connect) runs only where every host is allowed.
 * The local tab (`local`) is this computer, not a host the rule names: an extension that is on runs there. */
export function extensionRunsOn(id: string, host: HostSummary | null, local = false): boolean | "ask" {
  const p = current(id);
  if (!p.on) return false;
  const w = p.where;
  if (local) return w.mode === "ask" ? (p.answers[LOCAL_ANSWER] ?? "ask") : true;
  if (w.mode === "all") return true;
  if (!host) return false;
  if (w.mode === "ask") return p.answers[host.id] ?? "ask";
  const path = host.folder.join("/");
  return (
    w.tags.some((t) => host.tags.includes(bare(t))) ||
    w.folders.map(bare).some((f) => f !== "" && (path === f || path.startsWith(`${f}/`)))
  );
}

/** A folder moved on this device's vault: rewrite the "where it runs" folder entries that name it or a subfolder. */
export function moveFolderPrefs(from: string[], to: string[]) {
  const [f, t] = [from.join("/"), to.join("/")];
  for (const [id, p] of Object.entries(useExtStore.getState())) {
    const w = p.where;
    if (w?.mode !== "match") continue;
    const folders = w.folders.map((x) => {
      const b = bare(x);
      return b === f || b.startsWith(`${f}/`) ? t + b.slice(f.length) : x;
    });
    if (folders.some((x, i) => x !== w.folders[i])) savePrefs(id, { where: { ...w, folders } });
  }
}
