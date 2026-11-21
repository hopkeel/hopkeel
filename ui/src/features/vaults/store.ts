import { create } from "zustand";
import type { VaultSummaryDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { setActive, useUi } from "../../state/ui";

export type VaultSection = "overview" | "changes" | "activity" | "members" | "settings";
export const SECTIONS: readonly { id: VaultSection; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "changes", label: "Changes" },
  { id: "activity", label: "Activity" },
  { id: "members", label: "Members & access" },
  { id: "settings", label: "Vault settings" },
];
/** Until their tasks land: shown greyed with this reason (P88), never hidden. */
export const LATER: ReadonlySet<VaultSection> = new Set(["changes", "activity", "members"]);
export const LATER_WHY = "Arrives in a later update";

type Store = {
  /** The vault the Vault tab shows, and its section. */
  tab: { id: string; section: VaultSection };
  /** A clone or create in progress, for the nav's "Setting up…" row (the board's first-sync state). */
  setup: { label: string } | null;
};
export const useVaultTab = create<Store>(() => ({ tab: { id: "", section: "overview" }, setup: null }));
export const setSetup = (setup: Store["setup"]) => useVaultTab.setState({ setup });

/** Opens the Vault tab on `id` at `section`. */
export function openVault(id: string, section: VaultSection = "overview") {
  useVaultTab.setState({ tab: { id, section: LATER.has(section) ? "overview" : section } });
  useUi.getState().openTool("tool:vault");
  setActive("tool:vault");
}

/** Personal first (the owner's vault), then team vaults in opening order (P107). */
export const teamVaults = (vaults: readonly VaultSummaryDto[]) => vaults.filter((v) => v.role !== "owner");
export const useTeamVaults = () => {
  const vaults = useHosts((s) => s.vaults);
  return teamVaults(vaults);
};
