import { useEffect, useState } from "react";
import { commands } from "../../bindings";
import { errText, personalVaultId } from "../../state/hosts";

const PAUSE_MS = 250;

/**
 * Why core would refuse these folder names, asked as the user types: after a pause, for the latest names only. Null
 * while allowed, unknown or empty. The rules stay in core. With `parent` (a new folder) it is core's whole new-folder
 * rule (`check_new_folder`: also a case-only clash with a sibling); without (a rename) the strict name rule
 * (`check_folder_name`), since a rename may change only its own name's case.
 */
export function useFolderNameCheck(
  names: readonly string[],
  parent?: readonly string[],
  vaultId?: string,
): string | null {
  const key = names.join("/");
  const under = parent?.join("/");
  const [res, setRes] = useState<{ key: string; why: string | null } | null>(null);
  useEffect(() => {
    const segs = key ? key.split("/") : [];
    if (segs.length === 0) return;
    let live = true;
    const t = setTimeout(() => {
      const ask =
        under === undefined
          ? Promise.all(segs.map((s) => commands.checkFolderName(s)))
          : Promise.resolve().then(() =>
              commands.checkNewFolder(vaultId ?? personalVaultId(), [...(under ? under.split("/") : []), ...segs]),
            );
      ask.then(
        () => live && setRes({ key, why: null }),
        (e: unknown) => live && setRes({ key, why: errText(e) }),
      );
    }, PAUSE_MS);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [key, under, vaultId]);
  return res?.key === key ? res.why : null;
}
