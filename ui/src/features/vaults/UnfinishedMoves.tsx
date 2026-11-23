import { useEffect, useState } from "react";
import { commands, type PendingMoveDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { useMoves } from "../../state/moves";

/**
 * Unfinished moves between vaults (owner R3 review F2, R1-6), in the Hosts nav footer: "A move to <vault> didn't
 * finish", with why, Finish (remove the originals that haven't changed, if the copy is out) and Keep both (forget it:
 * the copy and the originals both stay). Listed: the app stopped before it could check the copy, removing the
 * originals failed or was held back (something changed since), or the target vault isn't open here. A move whose copy
 * just waits to be sent is the Sync center's. `vaultId`: only the moves into or out of that vault (its Sync center page).
 */
export function UnfinishedMoves({ vaultId }: Readonly<{ vaultId?: string }> = {}) {
  const vaults = useHosts((s) => s.vaults);
  const all = useMoves((s) => s.moves);
  const [msg, setMsg] = useState<{ text: string; err: boolean } | null>(null);
  useEffect(() => {
    // Nothing open (locked): nothing to ask.
    if (vaults.length) void useMoves.getState().load();
  }, [vaults]);
  const open = (id: string) => vaults.some((v) => v.id === id);
  const moves = all.filter(
    (m) => (!m.change || !!m.stuck || !open(m.to)) && (!vaultId || m.to === vaultId || m.from === vaultId),
  );
  const settle = async (m: PendingMoveDto, finish: boolean) => {
    setMsg(null);
    try {
      const note = finish ? await commands.finishMove(m.id) : await commands.pendingMoves(m.id).then(() => null);
      if (note) setMsg({ text: note, err: false });
    } catch (e) {
      setMsg({ text: errText(e), err: true });
    }
    await useMoves.getState().load();
    await useHosts.getState().refresh();
  };
  if (!moves.length && !msg) return null;
  return (
    <>
      {moves.map((m) => {
        const unreadable = !m.to;
        const gone = !unreadable && !open(m.to);
        const why = gone
          ? `${m.to_name} isn't open here. The originals are still in ${m.from_name}.`
          : (m.stuck ?? `Hopkeel stopped before it could check the copy in ${m.to_name}.`);
        const title = unreadable
          ? `A move record in ${m.from_name} can't be read`
          : `A move to ${m.to_name} didn't finish`;
        return (
          <div key={m.id} className="v-loud" data-tone="warn" role="status">
            <span className="v-ls">{title}</span>
            <span className="v-ld">{why}</span>
            <span className="v-lbs">
              {m.change && !gone && !unreadable && (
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
                aria-label={
                  unreadable
                    ? `Keep both: forget the unreadable move record in ${m.from_name}`
                    : `Keep both: the copy in ${m.to_name} and the originals in ${m.from_name}`
                }
                onClick={() => void settle(m, false)}
              >
                Keep both
              </button>
            </span>
          </div>
        );
      })}
      {msg && (
        <p role={msg.err ? "alert" : "status"} className={msg.err ? "err" : "dim small"}>
          {msg.text}
        </p>
      )}
    </>
  );
}
