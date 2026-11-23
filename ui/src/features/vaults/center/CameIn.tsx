import { useEffect, useId, useState } from "react";
import { commands, type ChangeDto, type ChangesDto, type VaultSummaryDto } from "../../../bindings";
import { ItemMenu, useItemMenu } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";
import { acceptUpTo, menuOf, useChangesRev, useOutcome } from "../changes/actions";
import { useNow } from "../sync";
import { Rail, reachLabel, useReach } from "./chain";
import { useInlineDiff } from "./InlineDiff";
import { changes, stamp } from "./words";

const DIFF_LABELS = ["Trusted", "Incoming"] as const;

/** Why `c` can't be accepted (a file too large for a vault, a blocked fetch), or null. */
const cantAccept = (c: ChangeDto) =>
  c.too_large || !c.can_accept ? (c.accept_reason ?? "This change can't be accepted.") : c.accept_reason;
const signer = (c: ChangeDto) => (c.who ? `signed by ${c.who}` : (c.reason ?? "not signed by a member"));

function Row({
  vaultId,
  c,
  i,
  count,
  now,
  stop,
  reach,
  menu,
  onAccept,
}: Readonly<{
  vaultId: string;
  c: ChangeDto;
  i: number;
  count: number;
  now: number;
  /** The id of the visible reason accepting up to here can't run (this row or one above it can't be accepted). */
  stop: string | null;
  reach: ReturnType<typeof useReach>;
  menu: ReturnType<typeof useItemMenu>;
  onAccept: () => void;
}>) {
  const busy = useChangesRev((s) => s.busy !== null);
  const diff = useInlineDiff(vaultId, c.id, DIFF_LABELS);
  const title = c.summary[0] ?? `Change ${c.short}`;
  const more = c.summary.length > 1 ? ` and ${c.summary.length - 1} more` : "";
  // Ignored changes stay in the chain: accepting past one without seeing it would accept out of order.
  const detail = `${stamp(c.time, now)} · ${signer(c)}${c.ignored ? " · Ignored on this device" : ""}`;
  // Accept is a button on the row, in order only: the menu keeps the other actions (it is the review already).
  const items = menuOf(vaultId, c, diff.toggle, () => {}).filter((m) => m.id !== "review" && m.id !== "view");
  return (
    <li className="sc-row" data-lit={reach.lit(i)} aria-label={`${i + 1}. ${title}${more}, ${detail}`}>
      <div className="sc-line">
        <Rail n={i + 1} first={i === 0} last={i === count - 1} line={reach.line(i)} />
        <span className="sc-text">
          <b>{title}</b>
          <span>
            {more && `${more.trim()} · `}
            {detail}
          </span>
        </span>
        <span className="sc-acts">
          <button
            type="button"
            className="link-btn"
            aria-expanded={diff.open}
            aria-label={`${diff.open ? "Hide" : "View"} diff ${c.short}`}
            onClick={diff.toggle}
          >
            {diff.open ? "Hide diff" : "View diff"}
          </button>
          <button
            type="button"
            className="link-btn sc-go"
            aria-label={i ? `Accept ${c.short} and the ${changes(i)} before it` : `Accept ${c.short}`}
            aria-describedby={stop ?? undefined}
            disabled={busy || stop !== null}
            onClick={onAccept}
            {...reach.handlers(i, "up")}
          >
            {reachLabel("Accept", i, reach.on(i, "up"))}
          </button>
          <ItemMenu m={menu} id={c.id} items={items} label={`More actions for ${c.short}`} />
        </span>
      </div>
      {diff.body}
    </li>
  );
}

/** Came in: unverified incoming changes, oldest first on the numbered line. Accepting goes from the top: "Accept up to
 * here" has core accept that change and every earlier one still waiting, in one step. */
export function CameIn({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const rev = useChangesRev((s) => s.rev);
  const busy = useChangesRev((s) => s.busy !== null);
  const { err, status } = useOutcome(vault.id);
  const now = useNow();
  const reach = useReach();
  const menu = useItemMenu();
  const why = useId();
  const [data, setData] = useState<ChangesDto | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  // Reload after a round (a new state) and after an action.
  const key = `${rev}:${JSON.stringify(vault.state)}:${vault.unverified}`;
  useEffect(() => {
    let live = true;
    commands.listChanges(vault.id, true).then(
      (d) => live && (setData(d), setLoadErr(null)),
      (e: unknown) => live && setLoadErr(errText(e)),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- key is the trigger: reload after a round or an action
  }, [vault.id, key]);
  // The backend lists newest first; the chain reads oldest first.
  const rows = (data?.changes ?? []).filter((c) => c.kind === "unverified").reverse();
  // The newest trusted change a teammate made: never you (review M3).
  const lastIn = data?.changes.find((c) => c.kind !== "unverified" && c.who && !c.mine);
  // The first row that can't be accepted stops every "up to here" at or below it; why is visible text (P88, I4).
  const k = rows.findIndex((c) => cantAccept(c) !== null);
  const stopWhy = k >= 0 ? `Change ${k + 1} can't be accepted: ${cantAccept(rows[k] as ChangeDto)}` : null;
  const stopAt = (i: number) => (k >= 0 && i >= k ? `${why}-stop` : null);
  const newest = rows[rows.length - 1];
  return (
    <section className="sc-sec" aria-labelledby={`${why}-h`}>
      <div className="sc-sech">
        <div className="sc-shr">
          <h2 id={`${why}-h`}>Came in</h2>
          {rows.length > 0 && (
            <button
              type="button"
              className="btn btn-sm btn-primary"
              aria-label={`Accept all ${changes(rows.length)}`}
              aria-describedby={stopAt(rows.length - 1) ?? undefined}
              disabled={busy || stopAt(rows.length - 1) !== null}
              onClick={() => newest && void acceptUpTo(vault.id, newest)}
            >
              Accept all
            </button>
          )}
        </div>
        {rows.length > 0 && (
          <p className="sc-hint">
            Your hosts keep using the version you trust until you accept. They apply in order, oldest first, so you
            accept from the top down.
          </p>
        )}
        {stopWhy && (
          <p className="sc-hint" id={`${why}-stop`}>
            {stopWhy}
          </p>
        )}
        {/* In the sticky row, so it shows wherever the list is scrolled (review M5). */}
        <p role="status" className="sc-ok">
          {status}
        </p>
        {(err ?? (data ? null : loadErr)) && (
          <p role="alert" className="err">
            {err ?? loadErr}
          </p>
        )}
      </div>
      {data && rows.length === 0 && (
        <p className="sc-hint">
          Nothing waiting.
          {lastIn &&
            ` The last change from the team arrived ${stamp(lastIn.time, now)}, from ${lastIn.who?.split(" · ")[0]}.`}
        </p>
      )}
      {rows.length > 0 && (
        <ul className="sc-list" aria-label="Came in">
          {rows.map((c, i) => (
            <Row
              key={c.id}
              vaultId={vault.id}
              c={c}
              i={i}
              count={rows.length}
              now={now}
              stop={stopAt(i)}
              reach={reach}
              menu={menu}
              onAccept={() => void acceptUpTo(vault.id, c)}
            />
          ))}
        </ul>
      )}
    </section>
  );
}
