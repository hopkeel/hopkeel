import { useEffect, useState } from "react";
import { create } from "zustand";
import { tracked } from "./busy";
import {
  type AdminOnlyProbe,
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
  return v?.read_only ? "This vault is read-only for you" : null;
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

/** Why a member may not add, change or remove a key or password in a vault (core refuses with the same words). */
export const ADMIN_ONLY_SECRETS = "Only admins can add, change or remove keys and passwords in this vault.";

/** Why this person can't add, change or remove a key or password in vault `id` (the admin-only rule), null when
 * they can. */
export function secretBlock(vaults: readonly VaultSummaryDto[], id: string | null | undefined): string | null {
  const v = vaults.find((x) => x.id === id);
  return v?.admin_only_secrets && v.role !== "admin" && v.role !== "owner" ? ADMIN_ONLY_SECRETS : null;
}

/** [`secretBlock`] for vault `id`, as a hook (owner R2 I2; every credential since 2026-11-22). */
export function useSecretBlock(id: string | null | undefined): string | null {
  return useHosts((s) => secretBlock(s.vaults, id));
}

/**
 * Under the admin-only rule, why core would refuse each of `probes` in vault `id` (null: it wouldn't), judged by core
 * read-only (re-review N2/N3), so a control is greyed exactly when its edit would be refused. Nothing is asked when
 * the rule doesn't hold this person back; while an answer is pending nothing is greyed (core still decides on save).
 */
export function useAdminOnlyProbes(
  id: string | null | undefined,
  probes: readonly AdminOnlyProbe[],
): (string | null)[] {
  const held = useSecretBlock(id);
  // Asked again after every refresh: a sync or a grant can change the answer (round 2 M-2).
  const rev = useHosts((s) => s.rev);
  const key = held && id ? `${rev}|${JSON.stringify(probes)}` : "";
  const [got, setGot] = useState<{ key: string; out: (string | null)[] }>({ key: "", out: [] });
  useEffect(() => {
    if (!key || !id) return;
    let live = true;
    // The key is this hook's own JSON of `probes`.
    const list = JSON.parse(key.slice(key.indexOf("|") + 1)) as AdminOnlyProbe[];
    void Promise.all(list.map((p) => commands.adminOnlyProbe(id, p).catch(() => null))).then((out) => {
      if (live) setGot({ key, out });
    });
    return () => {
      live = false;
    };
  }, [key, id]);
  return got.key === key && key ? got.out : probes.map(() => null);
}

/** Why deleting `hosts` is held back: one holds a key or password that deleting it would remove. */
export function deleteBlock(vaults: readonly VaultSummaryDto[], hosts: readonly HostSummary[]): string | null {
  for (const h of hosts) {
    const why = h.holds_secrets ? secretBlock(vaults, h.vault_id) : null;
    if (why) return why;
  }
  return null;
}

/** Why a create into vault `id` cannot go ahead now (null: it can), as a hook for a target that is not the open one. */
export function useBlockFor(id: string | null | undefined): string | null {
  useHosts((s) => s.vault);
  useHosts((s) => s.vaults);
  return blockFor(id ?? null);
}

/** Runs a mutation, refreshes the store, and returns an error message or null. */
export async function mutate(f: () => Promise<unknown>): Promise<string | null> {
  try {
    await tracked(f);
    return null;
  } catch (e) {
    return errText(e);
  } finally {
    await useHosts.getState().refresh();
  }
}

/** Runs `f` for every host id, refreshes once, and returns null or which hosts failed. */
export async function bulk(ids: string[], f: (id: string) => Promise<unknown>): Promise<string | null> {
  const results = await Promise.allSettled(ids.map(f));
  await useHosts.getState().refresh();
  const label = (id: string) => useHosts.getState().hosts.find((h) => h.id === id)?.label ?? id;
  const failed = ids.flatMap((id, i) => {
    const r = results[i];
    return r?.status === "rejected" ? [`${label(id)} (${errText(r.reason)})`] : [];
  });
  return failed.length ? `${failed.length} of ${ids.length} failed: ${failed.join(", ")}` : null;
}
