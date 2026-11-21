import { create } from "zustand";
import { commands, type ConflictItemDto } from "../../../bindings";
import { requestEditor } from "../../../state/ui";
import { showInHosts } from "../../hosts/reveal";

/** The files each vault holds in conflict (host rows show the icon from here), and the last resolve's outcome, which
 * the Sync footer announces (A-05) since the flyover may have closed. */
export const useConflicts = create<{
  byVault: Readonly<Record<string, readonly ConflictItemDto[]>>;
  status: string | null;
}>(() => ({ byVault: {}, status: null }));

/** Reloads vault `vaultId`'s conflicts; resolves its list (the last one kept when it can't be read, e.g. Busy). */
export async function loadConflicts(vaultId: string): Promise<readonly ConflictItemDto[]> {
  try {
    const list = await commands.listConflicts(vaultId);
    useConflicts.setState((s) => ({ byVault: { ...s.byVault, [vaultId]: list } }));
    return list;
  } catch {
    return useConflicts.getState().byVault[vaultId] ?? [];
  }
}

export const dropConflicts = (vaultId: string) =>
  useConflicts.setState((s) => {
    if (!(vaultId in s.byVault)) return s;
    const { [vaultId]: _gone, ...rest } = s.byVault;
    return { byVault: rest };
  });

/** "hosts/prod/databases/db-1.toml" → ["prod", "databases"]. */
export const folderOf = (path: string): string[] => {
  const parts = path.split("/");
  return parts[0] === "hosts" ? parts.slice(1, -1) : [];
};

/** Resolve…: shows the conflicted host's folder in Hosts and opens the flyover on `path`, else the first file waiting. */
export async function openResolve(vaultId: string, path?: string) {
  const first = path ?? (await loadConflicts(vaultId))[0]?.path;
  if (!first) return;
  showInHosts(vaultId, folderOf(first));
  requestEditor({ kind: "conflict", vaultId, path: first });
}
