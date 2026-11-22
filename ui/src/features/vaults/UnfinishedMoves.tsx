import { useEffect, useState } from "react";
import { commands, type PendingMoveDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";

/** A move the person must settle: Hopkeel stopped before it could check the copy, or removing the originals failed.
 * Moves whose copy just waits to be sent are not listed: Ready to send says those. */
const unfinished = (m: PendingMoveDto) => !m.change || !!m.stuck;

/**
 * Unfinished moves between vaults (owner R3 review F2), in the Hosts nav footer: "A move to <vault> didn't finish",
 * with Finish (remove the originals, if the copy is out) and Keep both (forget it: the copy and the originals both
 * stay). Asked again whenever the vault list changes (after unlock, a sync round, a move).
 */
export function UnfinishedMoves() {
  const vaults = useHosts((s) => s.vaults);
  const [moves, setMoves] = useState<readonly PendingMoveDto[]>([]);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    // Nothing open (locked): nothing to ask. Any failure lists none; the next change of the vault list asks again.
    if (!vaults.length) return;
    Promise.resolve()
      .then(() => commands.pendingMoves(null))
      .then(
        (ms) => live && setMoves(ms.filter(unfinished)),
        () => live && setMoves([]),
      );
    return () => {
      live = false;
    };
  }, [vaults]);
  const settle = async (m: PendingMoveDto, finish: boolean) => {
    setErr(null);
    try {
      if (finish) await commands.finishMove(m.id);
      setMoves((await commands.pendingMoves(finish ? null : m.id)).filter(unfinished));
    } catch (e) {
      setErr(errText(e));
    }
    await useHosts.getState().refresh();
  };
  if (!moves.length) return null;
  return (
    <>
      {moves.map((m) => (
        <div key={m.id} className="v-loud" data-tone="warn" role="status">
          <span className="v-ls">A move to {m.to_name} didn't finish</span>
          <span className="v-ld">{m.stuck ?? `Hopkeel stopped before it could check the copy in ${m.to_name}.`}</span>
          <span className="v-lbs">
            {m.change && (
              <button
                type="button"
                className="btn v-lb"
                aria-label={`Finish the move to ${m.to_name}`}
                onClick={() => void settle(m, true)}
              >
                Finish
              </button>
            )}
            <button
              type="button"
              className="btn v-lb"
              aria-label={`Keep both: the copy in ${m.to_name} and the originals in ${m.from_name}`}
              onClick={() => void settle(m, false)}
            >
              Keep both
            </button>
          </span>
        </div>
      ))}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </>
  );
}
