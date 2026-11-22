import { create } from "zustand";
import { commands, type ConflictItemDto } from "../../../bindings";
import { requestEditor } from "../../../state/ui";
import { showInHosts } from "../../hosts/reveal";

/** The files each vault holds in conflict (host rows show the icon from here), and the last resolve's outcome, which
 * the Sync footer announces (A-05) since the flyover may have closed. */
export const useConflicts = create<{
  byVault: Readonly<Record<string, readonly ConflictItemDto[]>>;
  status: string;
}>(() => ({ byVault: {}, status: "" }));

/** Each vault's newest list request: an older answer arriving after it is dropped (R-07). */
const gen = new Map<string, number>();
const bump = (vaultId: string) => {
  const n = (gen.get(vaultId) ?? 0) + 1;
  gen.set(vaultId, n);
  return n;
};

/** Reloads vault `vaultId`'s conflicts; resolves its list (the last one kept when it can't be read, e.g. Busy). An
 * answer overtaken by a newer request is dropped, so a resolved host's icon never comes back. */
export async function loadConflicts(vaultId: string): Promise<readonly ConflictItemDto[]> {
  const mine = bump(vaultId);
  try {
    const list = await commands.listConflicts(vaultId);
    if (gen.get(vaultId) === mine) useConflicts.setState((s) => ({ byVault: { ...s.byVault, [vaultId]: list } }));
    return list;
  } catch {
    return useConflicts.getState().byVault[vaultId] ?? [];
  }
}

export const dropConflicts = (vaultId: string) => {
  bump(vaultId);
  useConflicts.setState((s) => {
    if (!(vaultId in s.byVault)) return s;
    const { [vaultId]: _gone, ...rest } = s.byVault;
    return { byVault: rest };
  });
};

/** Announces a resolve's outcome in the footer's status region (A-05): cleared first, so the same words said again
 * are announced again. */
export function announceResolved(text: string) {
  useConflicts.setState({ status: "" });
  requestAnimationFrame(() => useConflicts.setState({ status: text }));
}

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
