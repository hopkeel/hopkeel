import { commands } from "../../bindings";
import { isAppError } from "../../app/guards";
import { moveFolderPrefs } from "../../extensions/prefs";
import { bulk, errText, useHosts } from "../../state/hosts";
import { editorFolderMoved, editorHostMoved } from "../../state/ui";
import { parseViewQuery } from "./viewQuery";

/**
 * Moves folder `from` (hosts, settings and tunnels with it) under `toParent`. Returns a notice: the error,
 * or that a saved view still names the old path (views are not rewritten); null on a quiet success.
 */
export async function moveFolderTo(from: string[], toParent: string[]): Promise<{ msg: string | null; to?: string[] }> {
  const old = from.join("/").toLowerCase();
  const named = useHosts
    .getState()
    .views.filter((v) =>
      parseViewQuery(v.query).some(
        (t) => t.k === "folder" && (t.v.toLowerCase() === old || t.v.toLowerCase().startsWith(`${old}/`)),
      ),
    );
  const to = [...toParent, ...from.slice(-1)];
  try {
    await commands.moveFolder(from, toParent);
  } catch (e) {
    // NotFound: nothing is stored in the folder yet (it only exists in the tab), so the move is a rename here.
    if (isAppError(e) && e.kind === "NotFound") {
      editorFolderMoved(from, to);
      return { msg: null, to };
    }
    // A failed commit leaves the move on disk: show what is there.
    await useHosts.getState().refresh();
    return { msg: errText(e) };
  }
  moveFolderPrefs(from, to);
  editorFolderMoved(from, to);
  await useHosts.getState().refresh();
  const msg = named.length
    ? `Moved. ${named.map((v) => v.label).join(", ")} still filters on ${from.join("/")}.`
    : null;
  return { msg, to };
}

/** Whether `p` is `base` or inside it. */
export const within = (p: string[], base: string[]) => base.every((x, i) => p[i] === x);

/** Moves hosts into `target` (a drop or a Cut-paste); an editor open on one of them follows it (P83). A host already
 * there is left alone, so its editor is not told it moved. */
export function moveHostsTo(ids: string[], target: string[]) {
  const { hosts } = useHosts.getState();
  const moving = ids.filter((id) => hosts.find((h) => h.id === id)?.folder.join("/") !== target.join("/"));
  return bulk(moving, (id) => commands.moveHost(id, target).then(() => editorHostMoved(id, target)));
}
