import { commands } from "../../bindings";
import { isAppError } from "../../app/guards";
import { names, oneLine, partly, toast, toastFailed } from "../../app/toast";
import { moveFolderPrefs } from "../../extensions/prefs";
import { errText, inVault, personalVaultId, settle, teamIds, useHosts } from "../../state/hosts";
import { editorFolderMoved, editorHostMoved } from "../../state/ui";
import { parseViewQuery } from "./viewQuery";

/**
 * Moves folder `from` (hosts, settings and tunnels with it) under `toParent`. Returns a notice: the error,
 * or that a saved view still names the old path (views are not rewritten); null on a quiet success.
 */
export function moveFolderTo(
  from: string[],
  toParent: string[],
  vaultId?: string,
): Promise<{ msg: string | null; to?: string[] }> {
  return relocate(
    from,
    [...toParent, ...from.slice(-1)],
    () => commands.moveFolder(vaultId ?? personalVaultId(), from, toParent),
    "Moved",
    ["move", `Moved ${from[from.length - 1] ?? ""} to ${placeName(toParent)}`],
  );
}

/** Renames folder `from` to `name` in its parent, as `moveFolderTo` moves it (same notices). */
export function renameFolderTo(
  from: string[],
  name: string,
  vaultId?: string,
): Promise<{ msg: string | null; to?: string[] }> {
  return relocate(
    from,
    [...from.slice(0, -1), name],
    () => commands.renameFolder(vaultId ?? personalVaultId(), from, name),
    "Renamed",
    ["rename", `Renamed ${from[from.length - 1] ?? ""} to ${name}`],
  );
}

async function relocate(
  from: string[],
  to: string[],
  call: () => Promise<unknown>,
  done: string,
  [verb, ok]: [string, string],
): Promise<{ msg: string | null; to?: string[] }> {
  const old = from.join("/").toLowerCase();
  const named = useHosts
    .getState()
    .views.filter((v) =>
      parseViewQuery(v.query).some(
        (t) => t.k === "folder" && (t.v.toLowerCase() === old || t.v.toLowerCase().startsWith(`${old}/`)),
      ),
    );
  try {
    await call();
  } catch (e) {
    // NotFound: nothing is stored in the folder yet (it only exists in the tab), so the move happens only here.
    if (isAppError(e) && e.kind === "NotFound") {
      editorFolderMoved(from, to);
      toast(ok);
      return { msg: null, to };
    }
    // A failed commit leaves the move on disk: show what is there.
    await useHosts.getState().refresh();
    const fail = `Couldn't ${verb} ${from[from.length - 1] ?? ""}`;
    // A rename's taken name is its field's own check (inline); a drag has no field, so a move always says so.
    if (verb === "rename") return { msg: toastFailed(fail, e) };
    toast(`${fail}: ${oneLine(errText(e))}`, true);
    return { msg: errText(e) };
  }
  toast(ok);
  moveFolderPrefs(from, to);
  editorFolderMoved(from, to);
  await useHosts.getState().refresh();
  const msg = named.length
    ? `${done}. ${named.map((v) => v.label).join(", ")} still filters on ${from.join("/")}.`
    : null;
  return { msg, to };
}

/** Whether `p` is `base` or inside it. */
export const within = (p: string[], base: string[]) => base.every((x, i) => p[i] === x);

/** A drag never crosses vaults (one vault is in view; a host's secrets and references live in its own vault): between
 * vaults the confirm does it, from Copy to… / Move to… or a Paste (owner R3). */
export const CROSS_VAULT = "Hosts aren't dragged between vaults. Use Copy to… or Move to…, or Cut and Paste.";

/** Whether dragging or pasting `ids` into a folder of `targetVault` (absent: personal) would cross vaults. */
export function crossesVaults(ids: readonly string[], targetVault?: string): boolean {
  const { hosts, vaults } = useHosts.getState();
  const teams = teamIds(vaults);
  return ids.some((id) => {
    const h = hosts.find((x) => x.id === id);
    return !!h && !inVault(h, targetVault, teams);
  });
}

/** Whether a folder of `vault` (absent: personal) takes dropped rows at all: a team vault's folders take none, as moves
 * stay inside the personal vault. The tree's folders and the host list's folder rows share this rule. */
export const takesDrops = (vault?: string) => !vault;

/** Whether host rows `ids` (being dragged; none for a folder drag) may land in a folder of `vault`. */
export const hostsMayLand = (ids: readonly string[], vault?: string) => takesDrops(vault) && !crossesVaults(ids, vault);

/** Moves hosts into `target` (a drop or a Cut-paste); an editor open on one of them follows it (P83). A host already
 * there is left alone, so its editor is not told it moved. */
export async function moveHostsTo(ids: string[], target: string[], targetVault?: string): Promise<string | null> {
  // move_host resolves the host's own vault, so a cross-vault move would commit the folder into the wrong repository.
  if (crossesVaults(ids, targetVault)) return CROSS_VAULT;
  const { hosts } = useHosts.getState();
  const moving = ids.filter((id) => hosts.find((h) => h.id === id)?.folder.join("/") !== target.join("/"));
  if (!moving.length) return null;
  // Named before the move: the refresh after it may drop a host from view.
  const label = new Map(moving.map((id) => [id, hosts.find((h) => h.id === id)?.label ?? id]));
  const named = (xs: readonly string[]) => xs.map((id) => label.get(id) ?? id);
  const r = await settle(moving, (id) => commands.moveHost(id, target).then(() => editorHostMoved(id, target)));
  const first = r.failed[0];
  if (first) toast(partly("Moved", "move", moving.length, named(r.failed.map((x) => x.id)), first.reason), true);
  else toast(`Moved ${names(named(moving))} to ${placeName(target)}`);
  return r.notice;
}

/** A folder path's name in a toast: its last segment, or the vault's top level. */
const placeName = (path: string[]) => path[path.length - 1] ?? "the top level";
