import { useEffect, useState } from "react";
import {
  commands,
  type ActivityGroupDto,
  type RefusedKind,
  type RemovePreviewDto,
  type VaultSummaryDto,
} from "../../../bindings";
import { errText, useHosts } from "../../../state/hosts";
import { toast, toastFailed } from "../../../app/toast";
import { ItemMenu, useItemMenu } from "../../../app/ItemMenu";
import { refItems, useEditScope } from "../../../app/editTargets";
import { Confirm } from "../../hosts/common";
import { serverName } from "../serverName";
import { useNow } from "../sync";
import { stamp } from "./words";

/** How many refused changes a list shows before "and N more." (N5): every one still counts. */
const LISTED = 20;

const TITLE: Record<RefusedKind, string> = {
  outside: "A change from someone outside this vault was refused",
  not_admin: "A change to who is in this vault, by someone who isn't an admin, was refused",
  not_allowed: "A change no member may make was refused",
  stale: "A change signed before its signer's access changed was refused",
  waiting: "A change built on a refused change was refused",
};

/** Board M3SimpleTeam 3 (review I5): every change a team vault refused (never applied, never reviewed), said
 * plainly, each in Show details with why, matching what the footer counts. While some are still on the server,
 * nothing past them applies: an admin may remove them (confirmed, kept under a ref); a member is told to ask one.
 * Once removed, Dismiss hides them on this device. A fill, no outline, as the problem block. */
export function Refused({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const now = useNow();
  const [removing, setRemoving] = useState(false);
  const r = v.refused;
  if (!r?.changes.length) return null;
  const reload = () => void useHosts.getState().refresh();
  const dismiss = () => void commands.dismissRefused(v.id).then(reload, () => {});
  const admin = v.role === "admin" && !v.read_only;
  return (
    <section className="sc-prob" aria-label="Refused change">
      <b>{TITLE[r.kind]}</b>
      <span>
        {r.kind === "outside"
          ? `It was signed by a key that isn't a member's, so nothing in your vault changed. Someone with access to ${serverName(v.remote)} may be trying to add changes; tell an admin.`
          : "Nothing in your vault changed."}
        {r.waiting && " Nothing after it applies until it's removed from the server."}
      </span>
      <span className="sc-pb">
        <details className="sc-det">
          <summary>Show details</summary>
          <ul className="sc-refl">
            {r.changes.slice(0, LISTED).map((c) => (
              <li key={c.id}>{`${c.short} · ${c.why} · ${stamp(c.at, now)}${c.removed ? " · removed" : ""}`}</li>
            ))}
          </ul>
          {r.changes.length > LISTED && <span className="dim small">and {r.changes.length - LISTED} more.</span>}
        </details>
        {r.waiting && admin && (
          <button type="button" className="btn btn-sm" onClick={() => setRemoving(true)}>
            Remove refused changes…
          </button>
        )}
        {r.waiting && !admin && <span className="dim small">Ask an admin to remove them.</span>}
        {!r.waiting && (
          <button type="button" className="btn btn-sm" onClick={dismiss}>
            Dismiss
          </button>
        )}
      </span>
      {removing && <RemoveRefused v={v} onClose={() => setRemoving(false)} onDone={reload} />}
    </section>
  );
}

/** Remove refused changes… (admins, review I5): what goes (how many, who signed each or no member, when), then the
 * removal, leased on exactly the server state shown; the changes are kept under a ref there and here. */
function RemoveRefused({
  v,
  onClose,
  onDone,
}: Readonly<{ v: VaultSummaryDto; onClose: () => void; onDone: () => void }>) {
  const now = useNow();
  const [plan, setPlan] = useState<RemovePreviewDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.previewRemoveRefused(v.id).then(
      (p) => live && setPlan(p),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [v.id]);
  const n = plan?.changes.length ?? 0;
  return (
    <Confirm
      title={`Remove ${n === 1 ? "the refused change" : `${n} refused changes`} from ${serverName(v.remote)}?`}
      action="Remove"
      typed={v.name}
      ready={!!plan}
      body={
        <>
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
          {!plan && !err && <p className="dim">Reading the refused changes…</p>}
          {plan && (
            <>
              <p>
                Your vault goes back to what the team trusts, with your own changes. What goes is kept on the server
                under a separate name, so nothing is lost.
              </p>
              <ul className="sc-rml">
                {plan.changes.slice(0, LISTED).map((c) => (
                  <li key={c.id}>
                    <span className="mono">{c.short}</span>
                    {` · `}
                    <b>{c.by ?? "no member"}</b>
                    {` · ${c.why} · ${stamp(c.at, now)}`}
                  </li>
                ))}
              </ul>
              {plan.changes.length > LISTED && (
                <span className="dim small">and {plan.changes.length - LISTED} more.</span>
              )}
            </>
          )}
        </>
      }
      onClose={onClose}
      onConfirm={async () => {
        if (!plan) return null;
        const what = n === 1 ? "the refused change" : `${n} refused changes`;
        try {
          await commands.removeRefusedChanges(v.id, plan.tip, true);
        } catch (e) {
          return toastFailed(`Couldn't remove ${what}`, e);
        }
        toast(`Removed ${what}`);
        onDone();
        return null;
      }}
    />
  );
}

/** The most recent changes "From the team" lists. */
const SHOWN = 10;

/** Board M3SimpleTeam 3: members' changes apply on their own, so the page lists what came in, newest first, with
 * when; there is nothing to accept. Read from Vault › Activity's log; the parent remounts it after each round
 * (`key` on the vault's state). */
export function FromTeam({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const now = useNow();
  const [groups, setGroups] = useState<readonly ActivityGroupDto[]>([]);
  // A row whose change touched things that still exist edits them from its ⋯ and context menu (owner, 2026-12-05).
  const menu = useItemMenu();
  useEditScope();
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
  }, [v.id]);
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
          {groups.map((g) => {
            const edits = refItems(g.edits, v.id);
            return (
              // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the row's ⋯ menu, which is a button
              <li key={g.id} className="sc-row" onContextMenu={edits.length ? menu.onContextMenu(g.id) : undefined}>
                <div className="sc-line">
                  <span className="sc-text">
                    <b>{g.text}</b>
                    <span>{` · ${stamp(g.time, now)}`}</span>
                  </span>
                  {edits.length > 0 && (
                    <span className="sc-acts">
                      <ItemMenu m={menu} id={g.id} items={edits} label={`More actions for ${g.text}`} />
                    </span>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
