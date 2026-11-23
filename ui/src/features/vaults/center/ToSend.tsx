import { useCallback, useEffect, useId, useState } from "react";
import { commands, type OutgoingDto, type VaultSummaryDto } from "../../../bindings";
import { errText, useHosts } from "../../../state/hosts";
import { Confirm } from "../../hosts/common";
import { useNow } from "../sync";
import { Rail, reachLabel, useReach } from "./chain";
import { useInlineDiff } from "./InlineDiff";
import { changes, sendBlocked, stamp } from "./words";

const DIFF_LABELS = ["Before", "Yours"] as const;

/** One waiting change on the numbered line: its words and when it was saved, then View diff / Discard / Send. */
function Row({
  vaultId,
  o,
  i,
  count,
  now,
  busy,
  blocked,
  reach,
  onSend,
  onDiscard,
}: Readonly<{
  vaultId: string;
  o: OutgoingDto;
  i: number;
  count: number;
  now: number;
  busy: boolean;
  blocked: string | null;
  reach: ReturnType<typeof useReach>;
  onSend: () => void;
  onDiscard: () => void;
}>) {
  const diff = useInlineDiff(vaultId, o.id, DIFF_LABELS);
  const at = stamp(o.time, now);
  const detail = [o.detail, at].filter(Boolean).join(" · ");
  return (
    <li className="sc-row" data-lit={reach.lit(i)} aria-label={`${i + 1}. ${o.text}, ${detail}`}>
      <div className="sc-line">
        <Rail n={i + 1} first={i === 0} last={i === count - 1} />
        <span className="sc-text">
          <b>{o.text}</b>
          <span>{detail}</span>
        </span>
        <span className="sc-acts">
          <button
            type="button"
            className="link-btn"
            aria-expanded={diff.open}
            aria-label={`${diff.open ? "Hide" : "View"} diff ${o.text}`}
            onClick={diff.toggle}
          >
            {diff.open ? "Hide diff" : "View diff"}
          </button>
          <button
            type="button"
            className="link-btn"
            aria-label={`Discard ${o.text}`}
            disabled={busy}
            onClick={onDiscard}
            {...reach.handlers(i, "down")}
          >
            Discard
          </button>
          <button
            type="button"
            className="link-btn sc-go"
            aria-label={i ? `Send ${o.text} and the ${changes(i)} above it` : `Send ${o.text}`}
            title={blocked ?? undefined}
            disabled={busy || !!blocked}
            onClick={onSend}
            {...reach.handlers(i, "up")}
          >
            {reachLabel("Send", i, reach.on(i, "up"))}
          </button>
        </span>
      </div>
      {diff.body}
    </li>
  );
}

/** To send: this device's waiting changes, oldest first (it replaces the Ready to send dialog). Nothing leaves
 * until sent; Send takes the row and every one above it, Discard the row and every one after it. */
export function ToSend({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const refresh = useHosts((s) => s.refresh);
  const now = useNow();
  const reach = useReach();
  const why = useId();
  const [rows, setRows] = useState<readonly OutgoingDto[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [discard, setDiscard] = useState<{ o: OutgoingDto; n: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState("");
  const blocked = sendBlocked(vault);
  const load = useCallback(
    () =>
      commands.readyToSend(vault.id).then(
        (r) => setRows(r),
        (e: unknown) => setErr(errText(e)),
      ),
    [vault.id],
  );
  // Reload when the count moves (a round, a save elsewhere).
  // oxlint-disable-next-line react/exhaustive-effect-dependencies -- the count is the trigger: reload when it moves
  useEffect(() => void load(), [load, vault.ready_to_send]);
  async function send(upto: string, n: number) {
    setBusy(true);
    setErr(null);
    setSent("");
    try {
      const state = await commands.sendChanges(vault.id, upto);
      // Nothing goes out past an unverified change: say where the sent ones wait (owner R2, A-05).
      setSent(
        state.type === "WaitingForReview"
          ? "Sent. They go out once you've reviewed what came in."
          : `Sent ${changes(n)} just now. Teammates get them on their next sync.`,
      );
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
    await Promise.all([load(), refresh()]);
  }
  const last = rows?.[rows.length - 1];
  return (
    <section className="sc-sec" aria-labelledby={`${why}-h`}>
      <div className="sc-sech">
        <div className="sc-shr">
          <h2 id={`${why}-h`}>To send</h2>
          {last && rows && (
            <button
              type="button"
              className="btn btn-sm btn-primary"
              aria-label={`Send all ${changes(rows.length)}`}
              aria-describedby={blocked ? `${why}-b` : undefined}
              disabled={busy || !!blocked}
              onClick={() => void send(last.id, rows.length)}
            >
              Send all
            </button>
          )}
        </div>
        {rows && rows.length > 0 && (
          <p className="sc-hint">
            {blocked ? (
              <span id={`${why}-b`}>{blocked}</span>
            ) : (
              "They go out in order, oldest first, so you send from the top down."
            )}
          </p>
        )}
      </div>
      {/* Always mounted, so what a Send did is announced (A-05). */}
      <p role="status" className="sc-ok" data-testid="send-status">
        {sent}
      </p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {rows?.length === 0 && !sent && <p className="sc-hint">Nothing waiting on this device.</p>}
      {rows && rows.length > 0 && (
        <ul className="sc-list" aria-label="To send" aria-busy={busy || undefined}>
          {rows.map((o, i) => (
            <Row
              key={o.id}
              vaultId={vault.id}
              o={o}
              i={i}
              count={rows.length}
              now={now}
              busy={busy}
              blocked={blocked}
              reach={reach}
              onSend={() => void send(o.id, i + 1)}
              onDiscard={() => setDiscard({ o, n: rows.length - i })}
            />
          ))}
        </ul>
      )}
      {discard && (
        <Confirm
          title={`Discard ${changes(discard.n)} on this computer?`}
          body={
            discard.n > 1
              ? `${discard.o.text}, and the ${changes(discard.n - 1)} made after it, are removed from your vault. A recovery copy stays on this computer.`
              : `${discard.o.text} is removed from your vault. A recovery copy stays on this computer.`
          }
          action="Discard"
          onClose={() => setDiscard(null)}
          onConfirm={async () => {
            try {
              await commands.discardWaiting(vault.id, discard.o.id);
            } catch (e) {
              return errText(e);
            }
            await Promise.all([load(), refresh()]);
            return null;
          }}
        />
      )}
    </section>
  );
}
