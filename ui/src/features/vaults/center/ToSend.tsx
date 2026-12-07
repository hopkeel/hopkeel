import { useCallback, useEffect, useId, useRef, useState } from "react";
import { commands, type OutgoingDto, type VaultSummaryDto } from "../../../bindings";
import { ItemMenu, useItemMenu } from "../../../app/ItemMenu";
import { refItems, useEditScope } from "../../../app/editTargets";
import { errText, useHosts } from "../../../state/hosts";
import { Confirm } from "../../hosts/common";
import { useNow } from "../sync";
import { Rail, reachLabel, useReach } from "./chain";
import { useInlineDiff } from "./InlineDiff";
import { changes, sendBlocked, sentLine, stamp } from "./words";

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
  // What it touched that still exists here: the row's ⋯ and context menu (owner, 2026-12-05).
  const menu = useItemMenu();
  useEditScope();
  const edits = refItems(o.edits, vaultId);
  const at = stamp(o.time, now);
  const detail = [o.detail, at].filter(Boolean).join(" · ");
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the row's ⋯ menu, which is a button
    <li
      className="sc-row"
      data-lit={reach.lit(i)}
      aria-label={`${i + 1}. ${o.text}, ${detail}`}
      onContextMenu={edits.length ? menu.onContextMenu() : undefined}
    >
      <div className="sc-line">
        <Rail n={i + 1} first={i === 0} last={i === count - 1} line={reach.line(i)} />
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
          {/* A row with nothing to edit keeps the ⋯ slot, so every row's actions line up. */}
          {edits.length > 0 ? (
            <ItemMenu m={menu} items={edits} label={`More actions for ${o.text}`} />
          ) : (
            <span className="sc-more-gap" aria-hidden="true" />
          )}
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
  // The row Discard was pressed on; how many go is counted from the list as it is now (review M1).
  const [discard, setDiscard] = useState<OutgoingDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState("");
  const blocked = sendBlocked(vault);
  // Each load's number: an older answer arriving after a newer request is dropped (R-07).
  const gen = useRef(0);
  const load = useCallback(() => {
    const mine = ++gen.current;
    return commands.readyToSend(vault.id).then(
      (r) => void (mine === gen.current && setRows(r)),
      (e: unknown) => void (mine === gen.current && setErr(errText(e))),
    );
  }, [vault.id]);
  // Reload when the count moves (a round, a save elsewhere).
  // oxlint-disable-next-line react/exhaustive-effect-dependencies -- the count is the trigger: reload when it moves
  useEffect(() => void load(), [load, vault.ready_to_send]);
  async function send(upto: string, n: number) {
    setBusy(true);
    setErr(null);
    setSent("");
    try {
      // "Sent" only when the round pushed; otherwise where they wait (review I3, A-05).
      setSent(sentLine(await commands.sendChanges(vault.id, upto), n, vault.remote));
    } catch (e) {
      setErr(errText(e));
    }
    // Busy until the list reloads: rows already sent can't be pressed meanwhile (review M2).
    await Promise.all([load(), refresh()]);
    setBusy(false);
  }
  const last = rows?.[rows.length - 1];
  const at = discard && rows ? rows.findIndex((o) => o.id === discard.id) : -1;
  const n = rows && at >= 0 ? rows.length - at : 1;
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
        {/* In the sticky row, so it shows wherever the list is scrolled; always mounted, so it is announced (A-05). */}
        <p role="status" className="sc-ok" data-testid="send-status">
          {sent}
        </p>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
      </div>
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
              onDiscard={() => setDiscard(o)}
            />
          ))}
        </ul>
      )}
      {discard && (
        <Confirm
          title={`Discard ${changes(n)} on this computer?`}
          body={
            n > 1
              ? `${discard.text}, and the ${changes(n - 1)} made after it, are removed from your vault. A recovery copy stays on this computer.`
              : `${discard.text} is removed from your vault. A recovery copy stays on this computer.`
          }
          action="Discard"
          typed={vault.name}
          onClose={() => setDiscard(null)}
          onConfirm={async () => {
            try {
              await commands.discardWaiting(vault.id, discard.id);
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
