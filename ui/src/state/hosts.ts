import { useState } from "react";
import { create } from "zustand";
import { tracked } from "./busy";
import { readOnlyWhy } from "../features/vaults/readOnly";
import {
  commands,
  type HostSummary,
  type IdentitySummary,
  type KeySummary,
  type LoadErrorDto,
  type VaultInfo,
  type VaultSummaryDto,
  type ViewForm,
} from "../bindings";

type Store = {
  hosts: HostSummary[];
  views: ViewForm[];
  recent: string[];
  identities: IdentitySummary[];
  keys: KeySummary[];
  vault: VaultInfo | null;
  /** Every open vault, personal (role owner) first, then teams in opening order. */
  vaults: VaultSummaryDto[];
  /** The open vault (the vault tab's): a team vault's id, null for the personal vault. Hosts and Keychain show only
   * its entries, and creates go here. */
  navVault: string | null;
  loadErrors: LoadErrorDto[];
  error: string | null;
  /** Host ids being dragged; jsdom and some webviews lack a usable DataTransfer. */
  dragging: string[];
  /** The host list has loaded at least once since unlock (tab restore waits for it; lock resets it). */
  loaded: boolean;
  /** Counts refreshes (after every mutation and sync round): answers about the vault asked before one are stale. */
  rev: number;
  refresh: () => Promise<void>;
};

export const errText = (e: unknown) => (e && typeof e === "object" && "message" in e ? String(e.message) : String(e));

const LOADERS = {
  hosts: commands.listHosts,
  views: commands.listViews,
  recent: commands.recentHosts,
  identities: commands.listIdentities,
  keys: commands.listKeys,
  vault: commands.vaultInfo,
  vaults: commands.listVaults,
  loadErrors: commands.vaultLoadErrors,
};
let generation = 0;

export const useHosts = create<Store>((set) => ({
  hosts: [],
  views: [],
  recent: [],
  identities: [],
  keys: [],
  vault: null,
  vaults: [],
  navVault: null,
  loadErrors: [],
  error: null,
  dragging: [],
  loaded: false,
  rev: 0,
  // Call after every mutation.
  // A refresh started later always wins; a failed field keeps its last good value.
  refresh: async () => {
    const mine = ++generation;
    // why: Object.keys widens to string[]; LOADERS is a literal object with exactly these keys.
    const names = Object.keys(LOADERS) as (keyof typeof LOADERS)[];
    const results = await Promise.allSettled(names.map((n) => LOADERS[n]()));
    if (mine !== generation) return;
    const patch: Record<string, unknown> = {};
    const errors = new Set<string>();
    results.forEach((r, i) => {
      const name = names[i];
      if (r.status === "rejected") errors.add(errText(r.reason));
      else if (name !== undefined) patch[name] = r.value;
    });
    if (results[names.indexOf("hosts")]?.status === "fulfilled") patch.loaded = true;
    // why: each patch[name] is LOADERS[name]'s result, which has the type of Store[name].
    set((s) => ({ ...(patch as Partial<Store>), error: errors.size ? [...errors].join("; ") : null, rev: s.rev + 1 }));
  },
}));

/** The personal vault's id; throws while the vault info is not loaded ("Choose a vault"). */
export function personalVaultId(): string {
  const id = useHosts.getState().vault?.id;
  if (!id) throw new Error("Choose a vault");
  return id;
}

/**
 * The vault a create goes in: the Hosts nav's team section, else the personal vault. Null while that vault is unknown
 * (not loaded yet, or the section's vault is gone): Create stays disabled with `createBlock`'s reason, and no create
 * ever falls back to a vault the user is not in.
 */
export function createVaultId(): string | null {
  const { navVault, vault, vaults } = useHosts.getState();
  if (navVault === null) return vault?.id ?? null;
  return vaults.some((v) => v.id === navVault) ? navVault : null;
}

/** Ids of the team vaults (everything not the personal vault). */
export const teamIds = (vaults: readonly VaultSummaryDto[]): ReadonlySet<string> =>
  new Set(vaults.filter((v) => v.role !== "owner").map((v) => v.id));
/** Whether `h` belongs to nav vault `vault` (undefined or null: the personal vault, i.e. any host outside the teams). */
export const inVault = (h: { vault_id: string }, vault: string | null | undefined, teams: ReadonlySet<string>) =>
  vault ? h.vault_id === vault : !teams.has(h.vault_id);

/**
 * A filter for editor pickers: only entities of `vaultId`'s own vault (null, or a vault that is not a team: the personal
 * vault). A reference across vaults would not load, so no picker offers one.
 */
export function useSameVault(vaultId: string | null | undefined): (e: { vault_id: string }) => boolean {
  const vaults = useHosts((s) => s.vaults);
  const teams = teamIds(vaults);
  const scope = vaultId && teams.has(vaultId) ? vaultId : undefined;
  return (e) => inVault(e, scope, teams);
}

/** A filter for the open vault's entries (Hosts, Keychain): one vault in view. */
export function useInView(): (e: { vault_id: string }) => boolean {
  const nav = useHosts((s) => s.navVault);
  const vaults = useHosts((s) => s.vaults);
  const teams = teamIds(vaults);
  return (e) => inVault(e, nav, teams);
}

/** Why a create into vault `id` cannot go ahead now (null: it can). */
function blockFor(id: string | null): string | null {
  if (!id) return "Choose a vault";
  const { vault, vaults } = useHosts.getState();
  const v = vaults.find((x) => x.id === id);
  if (!v && id !== vault?.id) return "This vault is no longer open";
  return readOnlyWhy(v);
}

/** Why a create cannot go ahead now (null: it can). */
export const createBlock = (): string | null => blockFor(createVaultId());

/** Re-renders when the create target changes: the live target, for what offers a create (toolbars, menus). */
export const useCreateVault = (): { id: string | null; block: string | null } => {
  useHosts((s) => s.navVault);
  useHosts((s) => s.vault);
  useHosts((s) => s.vaults);
  return { id: createVaultId(), block: createBlock() };
};

/**
 * The vault an open create saves into: taken when its editor or dialog opened (the first known target, while the
 * vaults load), so switching the open vault meanwhile never moves the save (owner R1 review F1).
 *
 * `follow`: a form that stays mounted (the Snippets tab's new-snippet form) follows the open vault while it is
 * untouched, and takes the target at its first edit (owner R1 review round 2, R1-1).
 */
export function useCreateTarget(follow = false): { id: string | null; block: string | null } {
  useHosts((s) => s.navVault);
  useHosts((s) => s.vault);
  useHosts((s) => s.vaults);
  const now = createVaultId();
  const [id, setId] = useState<string | null>(follow ? null : now);
  // Adjusted during render (R-03): following, nothing is held; held, the first known target is kept.
  if (follow && id !== null) setId(null);
  if (!follow && id === null && now !== null) setId(now);
  const target = follow ? now : (id ?? now);
  return { id: target, block: blockFor(target) };
}

/** Why a create into vault `id` cannot go ahead now (null: it can), as a hook for a target that is not the open one. */
export function useBlockFor(id: string | null | undefined): string | null {
  useHosts((s) => s.vault);
  useHosts((s) => s.vaults);
  return blockFor(id ?? null);
}

/** Runs a mutation, refreshes the store, and returns an error message or null. */
export async function mutate(f: () => Promise<unknown>): Promise<string | null> {
  const r = await attempt(f);
  return r && errText(r.error);
}

/** As `mutate`, but keeps what was thrown, so a save's toast can tell a refused value from a failure. `overlay` false:
 * the button already says Saving…, so the Working… overlay stays away (one indicator). */
export async function attempt(f: () => Promise<unknown>, overlay = true): Promise<{ error: unknown } | null> {
  try {
    await (overlay ? tracked(f) : f());
    return null;
  } catch (error) {
    return { error };
  } finally {
    await useHosts.getState().refresh();
  }
}

/** Runs `f` for every host id, refreshes once, and returns null or which hosts failed. */
export async function bulk(ids: string[], f: (id: string) => Promise<unknown>): Promise<string | null> {
  return (await settle(ids, f)).notice;
}

/** As `bulk`, keeping which ids failed and why, for a toast that names only those. */
export async function settle(
  ids: string[],
  f: (id: string) => Promise<unknown>,
): Promise<{ failed: { id: string; reason: unknown }[]; notice: string | null }> {
  const results = await Promise.allSettled(ids.map(f));
  await useHosts.getState().refresh();
  const label = (id: string) => useHosts.getState().hosts.find((h) => h.id === id)?.label ?? id;
  const failed = ids.flatMap((id, i) => {
    const r = results[i];
    return r?.status === "rejected" ? [{ id, reason: r.reason as unknown }] : [];
  });
  const notice = failed.length
    ? `${failed.length} of ${ids.length} failed: ${failed.map((x) => `${label(x.id)} (${errText(x.reason)})`).join(", ")}`
    : null;
  return { failed, notice };
}
