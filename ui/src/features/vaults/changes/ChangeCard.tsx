import { useId } from "react";
import type { ChangeDto } from "../../../bindings";
import { Icon } from "../../../app/icons";
import { ItemMenu, isMenuKey, type useItemMenu } from "../../../app/ItemMenu";
import { ACT_LABEL, TAG, act, actionsOf, blockedWhy, menuOf, useChangesRev, when, type Act } from "./actions";

/** A change's tag: Unverified (amber), Verified, Accepted for you, or Endorsed (queued for the team). */
export function KindTag({ kind }: Readonly<{ kind: ChangeDto["kind"] }>) {
  return (
    <span className="ch-tag" data-kind={kind}>
      <Icon name={kind === "verified" || kind === "endorsed" ? "shieldOk" : "shieldAlert"} size={14} />
      {TAG[kind]}
    </span>
  );
}

export const titleOf = (c: ChangeDto) => c.reason ?? c.who ?? "Signed change";

/** The card's (and the diff page's) action buttons, in the card's order; a greyed one says why as text under the row
 * (P88). `onActed` runs once an action went through. */
export function ChangeActions({
  vaultId,
  c,
  onActed,
}: Readonly<{ vaultId: string; c: ChangeDto; onActed?: (a: Act) => void }>) {
  const busy = useChangesRev((s) => s.busy);
  const why = useId();
  const acts = actionsOf(c);
  const reasons = [...new Set(acts.map((a) => blockedWhy(c, a)).filter((r) => r !== null))];
  return (
    <>
      {acts.map((a) => {
        const blocked = blockedWhy(c, a);
        return (
          <button
            key={a}
            type="button"
            data-act={a}
            className={a === "endorse" ? "btn btn-sm btn-primary" : "btn btn-sm"}
            disabled={blocked !== null || busy !== null}
            aria-describedby={blocked ? `${why}-${reasons.indexOf(blocked)}` : undefined}
            onClick={() => void act(vaultId, c, a).then((ok) => ok && onActed?.(a))}
          >
            {ACT_LABEL[a]}
          </button>
        );
      })}
      {reasons.map((r, i) => (
        <span key={r} id={`${why}-${i}`} className="ch-why">
          {r}
        </span>
      ))}
    </>
  );
}

/** The card's box: each file with changed security-relevant values as "prod/api-1" then "address 10.20.1.5 →
 * 10.20.1.50"; every other file as its summary line. */
function ValueLines({ c }: Readonly<{ c: ChangeDto }>) {
  const files = [...new Set(c.values.map((v) => v.file))];
  const shown = (line: string) => files.some((f) => line.startsWith(`${f} · `));
  return (
    <>
      {files.map((f) => (
        <div key={f}>
          <div className="dim">{f}</div>
          {c.values
            .filter((v) => v.file === f)
            .map((v) => (
              <div key={v.field}>
                {v.field} <span className="ch-del">{v.before || "—"}</span> →{" "}
                <span className="ch-add">{v.after || "—"}</span>
              </div>
            ))}
        </div>
      ))}
      {c.summary
        .filter((l) => !shown(l))
        .map((l) => (
          <div key={l}>{l}</div>
        ))}
    </>
  );
}

/** One change on Vault › Changes (M3Review A, C). */
export function ChangeCard({
  vaultId,
  c,
  menu,
  onView,
  onActed,
}: Readonly<{
  vaultId: string;
  c: ChangeDto;
  menu: ReturnType<typeof useItemMenu>;
  onView: () => void;
  onActed: (a: Act) => void;
}>) {
  const stamp = `${c.short} · ${when(c.time)}`;
  const pending = c.kind !== "verified";
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the card's ⋯ menu, which Shift+F10 on the card's buttons opens
    <article
      className={c.kind === "unverified" ? "ch-card warn" : "ch-card"}
      aria-label={`${TAG[c.kind]}: ${titleOf(c)}`}
      data-change={c.id}
      tabIndex={-1}
      onContextMenu={menu.onContextMenu(c.id)}
      onKeyDown={(e) => isMenuKey(e) && menu.onKey(c.id, e)}
    >
      <div className="ch-h">
        <KindTag kind={c.kind} />
        <h3>{titleOf(c)}</h3>
        {c.ignored && <span className="ch-stamp">Ignored on this device</span>}
        <span className="ch-stamp mono">{stamp}</span>
        <ItemMenu m={menu} id={c.id} items={menuOf(vaultId, c, onView, onActed)} label={`More actions for ${stamp}`} />
      </div>
      <div className="ch-b">
        {c.note && <span className="ch-note">{c.note}</span>}
        {pending ? (
          <div className="ch-box mono">
            <ValueLines c={c} />
            {c.security.map((s) => (
              <div key={s} className="ch-flag">
                <Icon name="warn" />
                Security-relevant: {s}
              </div>
            ))}
          </div>
        ) : (
          <ul className="ch-ul">
            {c.summary.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ul>
        )}
        {pending && (
          <div className="ch-acts">
            <button type="button" className="btn btn-sm" data-act="view" onClick={onView}>
              View diff
            </button>
            <span className="ch-sp" />
            <ChangeActions vaultId={vaultId} c={c} onActed={onActed} />
          </div>
        )}
      </div>
    </article>
  );
}
