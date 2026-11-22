import { create } from "zustand";
import type { VaultSummaryDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { setSetting } from "../../state/tabs";
import { setActive, useUi } from "../../state/ui";

export type VaultSection = "overview" | "changes" | "activity" | "members" | "settings";
export const SECTIONS: readonly { id: VaultSection; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "changes", label: "Changes" },
  { id: "activity", label: "Activity" },
  { id: "members", label: "Members & access" },
  { id: "settings", label: "Vault settings" },
];

type Store = {
  /** The vault the Vault tab shows, its section, and the change a link points at (Activity outlines it). */
  tab: { id: string; section: VaultSection; change?: string };
  /** A clone or create in progress, for the nav's "Setting up…" row (the board's first-sync state). */
  setup: { label: string } | null;
};
export const useVaultTab = create<Store>(() => ({ tab: { id: "", section: "overview" }, setup: null }));
export const setSetup = (setup: Store["setup"]) => useVaultTab.setState({ setup });

/** Opens the Vault tab on `id` at `section`; `change`: the change a link points at. */
export function openVault(id: string, section: VaultSection = "overview", change?: string) {
  useVaultTab.setState({ tab: change ? { id, section, change } : { id, section } });
  useUi.getState().openTool("tool:vault");
  setActive("tool:vault");
}

/** Opens vault `id` in view (the vault tab): Hosts and Keychain switch to it and creates go there. Sessions stay. */
export function showVault(id: string) {
  const { vaults } = useHosts.getState();
  const navVault = vaults.some((v) => v.id === id && v.role !== "owner") ? id : null;
  useHosts.setState({ navVault });
  // Only a choice is remembered: lock and a removed vault change the view, never the memory.
  setSetting({ lastVault: navVault });
}

/** Personal first (the owner's vault), then team vaults in opening order (P107). */
export const teamVaults = (vaults: readonly VaultSummaryDto[]) => vaults.filter((v) => v.role !== "owner");
export const useTeamVaults = () => {
  const vaults = useHosts((s) => s.vaults);
  return teamVaults(vaults);
};
