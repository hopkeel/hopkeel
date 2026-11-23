import { create } from "zustand";
import { setActive, useUi } from "../../../state/ui";

export const SYNC_TAB = "tool:sync";

/** The Sync center (owner 2026-11-23, M3SyncCenter): "all" or the vault it shows, and the tab it was opened from
 * (Escape goes back there). */
export const useSyncCenter = create<{ view: string; back: string | null }>(() => ({ view: "all", back: null }));

/** Opens the Sync center like Settings, at `vaultId` (All vaults when none). */
export function openSyncCenter(vaultId?: string) {
  const { active, openTool } = useUi.getState();
  useSyncCenter.setState((s) => ({ view: vaultId ?? "all", back: active === SYNC_TAB ? s.back : active }));
  openTool(SYNC_TAB);
}

/** Escape or back: the tab it was opened from (the page stays open behind it, as Settings does). */
export function leaveSyncCenter() {
  const back = useSyncCenter.getState().back ?? "hosts";
  setActive(back);
  requestAnimationFrame(() => document.getElementById(`tab-${back}`)?.focus());
}
