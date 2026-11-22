import { useEffect, useMemo, useState } from "react";
import { commands, type CopyToVaultDto, type CopyToVaultForm } from "../../bindings";
import { errText } from "../../state/hosts";
import type { CopyMove } from "./clipboard";
import type { Along } from "./copyMoveText";

/** Where a copy or move lands: a vault and a folder in it. */
export type Dest = { vault: string; path: readonly string[] };

/** Where it lands: the chosen folder, or a new folder typed under it. */
export const targetOf = (d: Dest, newName: string | null) => [...d.path, ...(newName?.trim() ? [newName.trim()] : [])];

export const formOf = (
  req: CopyMove,
  d: Dest,
  newName: string | null,
  also: readonly string[],
  digest: string | null = null,
): CopyToVaultForm => ({
  from: req.from,
  hosts: [...req.hosts],
  folders: req.folders.map((f) => [...f]),
  also_copy: [...also],
  to: d.vault,
  target: targetOf(d, newName),
  readers_digest: digest,
});

type Ask = { also: readonly string[] | null };

/**
 * The confirm's preview (writes nothing): asked by `start`, again when a jump host is ticked (`toggle`) or after who can
 * open them changed (`again`). The first answer ticks every jump host outside the selection and asks once more with
 * them. While a new answer loads, the last one stays (`dto`), so the confirm never blinks away.
 */
export function useCopyPreview(req: CopyMove, dest: Dest | null, newName: string | null, mode: CopyMove["mode"]) {
  const [ask, setAsk] = useState<Ask | null>(req.dest ? { also: null } : null);
  const [pre, setPre] = useState<{ for: Ask; dto?: CopyToVaultDto; err?: string } | null>(null);
  const [jumps, setJumps] = useState<readonly Along[]>([]);
  // A Paste in another vault opens on the confirm: until its first answer, nothing shows.
  const [first, setFirst] = useState(!!req.dest);
  const f = useMemo(() => (ask && dest ? formOf(req, dest, newName, ask.also ?? []) : null), [ask, dest, newName, req]);
  useEffect(() => {
    if (!ask || !f) return;
    let live = true;
    commands.copyToVault(f, mode === "move" ? "preview_move" : "preview_copy").then(
      (dto) => {
        if (!live) return;
        const js = dto.not_copied.flatMap((x) => (x.kind === "JumpHost" ? [{ id: x.id, label: x.label }] : []));
        if (ask.also === null && js.length) {
          setJumps(js);
          setAsk({ also: js.map((j) => j.id) });
          return;
        }
        setPre({ for: ask, dto });
      },
      (e: unknown) => live && setPre({ for: ask, err: errText(e) }),
    );
    return () => {
      live = false;
    };
  }, [ask, f, mode]);

  const also = ask?.also ?? [];
  return {
    pending: !!ask && pre?.for !== ask,
    /** Asked and answered at least once: the confirm shows (the last answer while a new one loads). */
    dto: ask ? pre?.dto : undefined,
    err: pre?.for === ask ? pre?.err : undefined,
    /** A Paste in another vault before its first answer: nothing shows yet. */
    opening: first && !pre,
    also,
    /** The jump hosts ticked to come along. */
    along: jumps.filter((j) => also.includes(j.id)),
    jumps,
    start: () => {
      setJumps([]);
      setFirst(false);
      setPre(null);
      setAsk({ also: null });
    },
    reset: () => setAsk(null),
    toggle: (id: string, on: boolean) => setAsk({ also: on ? [...also, id] : also.filter((x) => x !== id) }),
    again: () => setAsk({ also }),
  };
}
