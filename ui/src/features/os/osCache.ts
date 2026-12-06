// Device-local cache of each saved host's detected OS (never the vault, no secrets). Quick-connect targets are not cached.
import { create } from "zustand";
import { useHosts } from "../../state/hosts";
import { cleanTitle } from "../terminal/programTitle";
import type { OsInfo } from "./osShape";

export const OS_KEY = "hopkeel.os.v1";
export type CachedOs = OsInfo & { readonly detectedAt: number };
type Stored = {
  id: string;
  idLike: string[];
  pretty: string;
  kernel: string | null;
  arch: string | null;
  detectedAt: number;
};

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isId = (v: unknown): v is string => typeof v === "string" && v.length <= 32 && /^[a-z0-9._-]*$/.test(v);
// Counted in code points, as the core caps them.
const isText = (v: unknown, max: number): v is string => typeof v === "string" && [...v].length <= max;
const isOptText = (v: unknown, max: number): v is string | null => v === null || isText(v, max);

const PRETTY_MAX = 80;
const KERNEL_MAX = 64;
const ARCH_MAX = 32;
// Anyone who can write the profile can write this store: clean the text again, as the core did (empty means unknown).
const optClean = (v: string | null, max: number) => (v === null ? null : cleanTitle(v, max) || null);

/** One stored entry, or null when anything about it is off (the same caps the core applies). */
function toEntry(v: unknown): CachedOs | null {
  if (!isRecord(v)) return null;
  const { id, idLike, pretty, kernel, arch, detectedAt } = v;
  if (!isId(id) || !Array.isArray(idLike) || idLike.length > 8 || !idLike.every(isId)) return null;
  if (!isText(pretty, PRETTY_MAX) || !isOptText(kernel, KERNEL_MAX) || !isOptText(arch, ARCH_MAX)) return null;
  if (typeof detectedAt !== "number" || !Number.isFinite(detectedAt)) return null;
  return {
    id,
    id_like: idLike,
    pretty: cleanTitle(pretty, PRETTY_MAX),
    kernel: optClean(kernel, KERNEL_MAX),
    arch: optClean(arch, ARCH_MAX),
    detectedAt,
  };
}

/** The saved map; malformed entries are dropped one by one, and an unreadable store reads as empty. */
export function readOs(): Record<string, CachedOs> {
  try {
    const raw = localStorage.getItem(OS_KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    if (!isRecord(p)) return {};
    return Object.fromEntries(
      Object.entries(p).flatMap(([k, v]) => {
        const e = toEntry(v);
        return e ? [[k, e]] : [];
      }),
    );
  } catch {
    return {};
  }
}

export const useOsCache = create<{ entries: Record<string, CachedOs> }>(() => ({ entries: readOs() }));

function persist(entries: Record<string, CachedOs>) {
  useOsCache.setState({ entries });
  const out: Record<string, Stored> = {};
  for (const [k, e] of Object.entries(entries))
    out[k] = {
      id: e.id,
      idLike: e.id_like,
      pretty: e.pretty,
      kernel: e.kernel,
      arch: e.arch,
      detectedAt: e.detectedAt,
    };
  try {
    localStorage.setItem(OS_KEY, JSON.stringify(out));
  } catch {
    /* not persisted */
  }
}

/** Each successful connect refreshes the host's entry. */
export function rememberOs(hostId: string, os: OsInfo, now = Date.now()) {
  persist({ ...useOsCache.getState().entries, [hostId]: { ...os, detectedAt: now } });
}

/** A saved host's cached OS (undefined: not detected yet, or no host). */
export const useHostOs = (hostId: string | null | undefined) =>
  useOsCache((s) => (hostId ? s.entries[hostId] : undefined));

// Lazy prune: only against a loaded host list, so the empty list before load or after lock never wipes the cache.
useHosts.subscribe((s, prev) => {
  if (!s.loaded || (s.hosts === prev.hosts && prev.loaded)) return;
  const ids = new Set(s.hosts.map((h) => h.id));
  const entries = useOsCache.getState().entries;
  const kept = Object.fromEntries(Object.entries(entries).filter(([k]) => ids.has(k)));
  if (Object.keys(kept).length !== Object.keys(entries).length) persist(kept);
});
