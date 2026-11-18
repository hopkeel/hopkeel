import { create } from "zustand";
import { commands, type HostSummary, type IdentitySummary, type KeySummary, type LoadErrorDto, type VaultInfo, type ViewForm } from "../bindings";

type Store = {
  hosts: HostSummary[];
  views: ViewForm[];
  recent: string[];
  identities: IdentitySummary[];
  keys: KeySummary[];
  vault: VaultInfo | null;
  loadErrors: LoadErrorDto[];
  error: string | null;
  /** Host ids being dragged; jsdom and some webviews lack a usable DataTransfer. */
  dragging: string[];
  /** Folder path being dragged (moves every host under it). */
  dragFolder: string[] | null;
  refresh: () => Promise<void>;
};

export const errText = (e: unknown) => (e && typeof e === "object" && "message" in e ? String((e as { message: unknown }).message) : String(e));

export const useHosts = create<Store>((set) => ({
  hosts: [], views: [], recent: [], identities: [], keys: [], vault: null, loadErrors: [], error: null, dragging: [], dragFolder: null,
  // Call after every mutation.
  refresh: async () => {
    try {
      const [hosts, views, recent, identities, keys, vault, loadErrors] = await Promise.all([
        commands.listHosts(), commands.listViews(), commands.recentHosts(), commands.listIdentities(),
        commands.listKeys(), commands.vaultInfo(), commands.vaultLoadErrors(),
      ]);
      set({ hosts, views, recent, identities, keys, vault, loadErrors, error: null });
    } catch (e) {
      set({ error: errText(e) });
    }
  },
}));

/** Runs a mutation, refreshes the store, and returns an error message or null. */
export async function mutate(f: () => Promise<unknown>): Promise<string | null> {
  try { await f(); return null; } catch (e) { return errText(e); } finally { await useHosts.getState().refresh(); }
}
