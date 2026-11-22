import type { CSSProperties } from "react";
import type { VaultSummaryDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { setSetting, useSettings } from "../../state/tabs";

/** The personal vault's colour, and the team palette in the order teams take it (board OwnerVaultFocus I1). */
export const PERSONAL_COLOUR = "#8b95a5";
export const TEAM_COLOURS = ["#c4b5fd", "#7dd3fc", "#f9a8d4", "#bef264", "#e7c9a0"] as const;

/**
 * `map` with a colour for every vault in `vaults` that has none yet: grey for the personal vault, else the first
 * palette colour no team holds (cycling once all are taken), in join order. The same object when nothing is new.
 */
export function assignColours(
  vaults: readonly Pick<VaultSummaryDto, "id" | "role">[],
  map: Readonly<Record<string, string>>,
): Readonly<Record<string, string>> {
  const next: Record<string, string> = { ...map };
  let changed = false;
  for (const v of vaults) {
    if (next[v.id]) continue;
    const taken = Object.values(next);
    const free = TEAM_COLOURS.find((c) => !taken.includes(c));
    const teams = taken.filter((c) => c !== PERSONAL_COLOUR).length;
    next[v.id] =
      v.role === "owner" ? PERSONAL_COLOUR : (free ?? TEAM_COLOURS[teams % TEAM_COLOURS.length] ?? PERSONAL_COLOUR);
    changed = true;
  }
  return changed ? next : map;
}

/** Gives each newly seen vault its colour, saved on this device (the Shell runs it while unlocked). */
export function watchVaultColours() {
  const run = () => {
    const { vaults } = useHosts.getState();
    const map = useSettings.getState().vaultColours;
    const next = assignColours(vaults, map);
    if (next !== map) setSetting({ vaultColours: next });
  };
  run();
  return useHosts.subscribe(run);
}

/** The vault a host lives in; local and quick sessions (no saved host) are the personal vault's. */
export const useVaultOf = (hostId: string | null | undefined) =>
  useHosts((h) => (hostId ? h.hosts.find((x) => x.id === hostId)?.vault_id : undefined) ?? h.vault?.id ?? null);

/** A vault's colour (grey until it has one) and its short name: "ARIA Team Vault" → "ARIA". */
export function useVaultLook(vaultId: string | null) {
  const colour = useSettings((s) => (vaultId ? s.vaultColours[vaultId] : undefined)) ?? PERSONAL_COLOUR;
  const name = useHosts((h) => h.vaults.find((v) => v.id === vaultId)?.name ?? h.vault?.name ?? "Personal");
  return { colour, name, short: shortName(name) };
}
/** A vault colour for CSS (`.vault-ink`, `.vdot`): the pastel as is on dark, darkened on light to keep 3:1. */
// why: a custom property; CSSProperties has no index for it.
export const vaultInk = (colour: string) => ({ "--vault": colour }) as CSSProperties;
export const shortName = (name: string) => name.replace(/\s+(team\s+vault|team|vault)$/i, "") || name;
