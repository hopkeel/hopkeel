import { useEffect, useState } from "react";
import { commands, type ActivityGroupDto, type RefusedKind, type VaultSummaryDto } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { serverName } from "../serverName";
import { useNow } from "../sync";
import { stamp } from "./words";

const TITLE: Record<RefusedKind, string> = {
  outside: "A change from someone outside this vault was refused",
  not_admin: "A change to who is in this vault, by someone who isn't an admin, was refused",
  not_allowed: "A change no member may make was refused",
};

/** Board M3SimpleTeam 3: a change a team vault refused (never applied, never reviewed), said plainly, with details on
 * request and Dismiss (this device). A fill, no outline, as the problem block. */
export function Refused({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const now = useNow();
  const r = v.refused;
  if (!r?.changes.length) return null;
  const dismiss = () =>
    void commands.dismissRefused(v.id).then(
      () => useHosts.getState().refresh(),
      () => {},
    );
  return (
    <section className="sc-prob" aria-label="Refused change">
      <b>{TITLE[r.kind]}</b>
      <span>
        {r.kind === "outside"
          ? `It was signed by a key that isn't a member's, so nothing in your vault changed. Someone with access to ${serverName(v.remote)} may be trying to add changes; tell an admin.`
          : "Nothing in your vault changed. Tell an admin."}
      </span>
      <span className="sc-pb">
        <details className="sc-det">
          <summary>Show details</summary>
          <ul className="sc-refl">
            {r.changes.map((c) => (
              <li key={c.id}>{`${c.short} · ${c.why} · ${stamp(c.at, now)}`}</li>
            ))}
          </ul>
        </details>
        <button type="button" className="btn btn-sm" onClick={dismiss}>
          Dismiss
        </button>
      </span>
    </section>
  );
}

/** The most recent changes "From the team" lists. */
const SHOWN = 10;

/** Board M3SimpleTeam 3: members' changes apply on their own, so the page lists what came in, newest first, with
 * when; there is nothing to accept. Read from Vault › Activity's log, reloaded after a round. */
export function FromTeam({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const now = useNow();
  const [groups, setGroups] = useState<readonly ActivityGroupDto[]>([]);
  const at = JSON.stringify(v.state);
  useEffect(() => {
    let live = true;
    commands.listActivity(v.id).then(
      (a) =>
        live &&
        setGroups(
          a.rounds
            .flatMap((r) => r.groups)
            .sort((x, y) => y.time - x.time)
            .slice(0, SHOWN),
        ),
      () => live && setGroups([]),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- at is the trigger: reload after a round
  }, [v.id, at]);
  return (
    <section className="sc-sec" aria-labelledby="sc-team-h">
      <div className="sc-sech">
        <div className="sc-shr">
          <h2 id="sc-team-h">From the team</h2>
        </div>
        <p className="sc-hint">Changes from members apply on their own; there is nothing to review.</p>
      </div>
      {groups.length > 0 && (
        <ul className="sc-list" aria-label="From the team">
          {groups.map((g) => (
            <li key={g.id} className="sc-row">
              <div className="sc-line">
                <span className="sc-text">
                  <b>{g.text}</b>
                  <span>{` · ${stamp(g.time, now)}`}</span>
                </span>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
