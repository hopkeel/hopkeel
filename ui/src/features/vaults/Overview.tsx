import { useState, type ReactNode } from "react";
import { commands, type VaultOverviewDto, type VaultSummaryDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { Confirm } from "../hosts/common";
import { openJoin } from "./join/JoinVault";
import { useRotationLists } from "./members/CredentialsToRotate";
import { leftText } from "./members/rotationText";
import { NoticeRow } from "./NoticeRow";
import { pushMine, runSyncNow } from "./sync";
import { openVault } from "./store";

const ROLE: Record<string, string> = { owner: "Owner", admin: "Admin", member: "Member" };
const when = (secs: number) =>
  new Date(secs * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });

function Card({
  title,
  warn,
  action,
  children,
}: Readonly<{ title: string; warn?: boolean; action?: ReactNode; children: ReactNode }>) {
  return (
    <section className={warn ? "v-card warn" : "v-card"} aria-label={title}>
      <div className="v-ch">
        <h3 className="v-h3">{title}</h3>
        {action}
      </div>
      {children}
    </section>
  );
}

/** While someone's removal leaves credentials to change, a line that leads to them (Members & access). */
function ToRotate({ s }: Readonly<{ s: VaultSummaryDto }>) {
  const { lists } = useRotationLists(s);
  if (!lists?.length) return null;
  const left = lists.reduce((n, l) => n + l.left, 0);
  return (
    <Card
      title="Credentials to rotate"
      warn
      action={
        <button type="button" className="btn btn-sm" onClick={() => openVault(s.id, "members")}>
          Show
        </button>
      }
    >
      <span className="dim small">
        {lists.map((l) => `${leftText(l)}.`).join(" ")} {left === 1 ? "1 credential" : `${left} credentials`} they could
        read still {left === 1 ? "needs" : "need"} changing.
      </span>
    </Card>
  );
}

/** The Vault tab's Overview: what needs review, the trusted version in use, members and the vault's own facts. */
export function Overview({ o }: Readonly<{ o: VaultOverviewDto }>) {
  const { summary: s } = o;
  return (
    <div className="v-cards">
      <Recovered s={s} />
      {s.replace_remote && <ReplaceRemote s={s} />}
      {s.joining && (
        <Card
          title={s.joining === "waiting" ? "Waiting for approval" : "Not approved"}
          warn={s.joining === "declined"}
          action={
            <button type="button" className="btn btn-sm" onClick={() => openJoin({ vaultId: s.id })}>
              Show join
            </button>
          }
        >
          <span className="dim small">
            {s.joining === "waiting"
              ? `You asked to join with an invite. Nothing is readable until an admin approves; Hopkeel finishes joining on its own.`
              : `Your request was declined, or its invite was revoked or ran out. Ask the admin for a new invite.`}
          </span>
        </Card>
      )}
      {o.not_shared > 0 && (
        <Card title="Not shared with this device yet">
          <span className="dim small">
            {`${o.not_shared === 1 ? "1 saved password or key isn't" : `${o.not_shared} saved passwords and keys aren't`} shared with ${o.device_name} yet. An admin's Hopkeel can share them.`}
          </span>
        </Card>
      )}
      <ToRotate s={s} />
      {s.admin_only_outdated && s.role === "admin" && <OlderRule s={s} />}
      {s.unverified > 0 && (
        <Card
          title="Needs review"
          warn
          action={
            <button type="button" className="btn btn-sm" onClick={() => openVault(s.id, "changes")}>
              Review
            </button>
          }
        >
          <span className="v-ls">
            {s.unverified} unverified {s.unverified === 1 ? "change" : "changes"}
          </span>
          <span className="dim small">Hosts keep using the trusted version until you review.</span>
        </Card>
      )}
      {o.trusted_head && (
        <Card title="You're using">
          <span>
            <span className="v-fp mono">{o.trusted_head.id}</span> <span className="v-tag">Trusted</span>
          </span>
          <span className="dim small">
            {[o.trusted_head.by, when(o.trusted_head.time)].filter(Boolean).join(" · ")}
          </span>
        </Card>
      )}
      <Card
        title="Members"
        action={
          <button type="button" className="btn btn-sm" onClick={() => openVault(s.id, "members")}>
            Members &amp; access
          </button>
        }
      >
        {o.members.length === 0 && <span className="dim small">No members listed.</span>}
        <ul className="v-list">
          {o.members.map((m) => (
            <li key={`${m.name}/${m.role}`}>
              <span>{m.name}</span>
              <span className="v-tag" data-role={m.role}>
                {ROLE[m.role] ?? m.role}
              </span>
              <span className="dim small">
                {m.devices} {m.devices === 1 ? "device" : "devices"}
              </span>
            </li>
          ))}
        </ul>
      </Card>
      <Card title="This vault">
        <dl className="v-kv">
          <dt>Remote</dt>
          <dd className="mono">{s.remote ?? "None"}</dd>
          <dt>Hosts</dt>
          <dd>
            {o.hosts} in {o.folders} {o.folders === 1 ? "folder" : "folders"}
          </dd>
          <dt>Secrets</dt>
          <dd>{o.secrets}</dd>
          <dt>Format</dt>
          <dd>{o.format}</dd>
        </dl>
      </Card>
    </div>
  );
}

/** M3Recovery 3: a team vault this device can't read since it was recovered, with why and what to do. */
function Recovered({ s }: Readonly<{ s: VaultSummaryDto }>) {
  const [gone, setGone] = useState(false);
  const r = s.read_only_reason;
  if (gone || r?.type !== "Recovered") return null;
  return (
    <NoticeRow
      actions={
        <>
          <button type="button" className="link-btn" onClick={() => requestEditor({ kind: "share" })}>
            Share my keys…
          </button>
          <button type="button" className="link-btn plain" onClick={() => setGone(true)}>
            Dismiss
          </button>
        </>
      }
    >
      {r.message}
    </NoticeRow>
  );
}

/** After a recovery the personal vault starts again here; the remote still holds the old history until the person
 * confirms replacing it ("Push my version", never automatic). Push needs a round that saw the rewritten history. */
function ReplaceRemote({ s }: Readonly<{ s: VaultSummaryDto }>) {
  const [ask, setAsk] = useState(false);
  const seen = s.state.type === "HistoryRewritten";
  return (
    <Card
      title="Replace the remote's history"
      warn
      action={
        seen ? (
          <button type="button" className="btn btn-sm" onClick={() => setAsk(true)}>
            Send my version…
          </button>
        ) : (
          <button type="button" className="btn btn-sm" onClick={() => void runSyncNow(s.id)}>
            Sync now
          </button>
        )
      }
    >
      <span className="dim small">
        {seen
          ? "Your vault started again on this computer. The remote still holds the old history until you replace it."
          : "Your vault started again on this computer. Sync once so Hopkeel can check the remote, then replace its history."}
      </span>
      {ask && (
        <Confirm
          title="Replace the remote's history with this computer's?"
          body="The old history on the remote is overwritten; a copy stays on this computer. Devices still on the old history stop syncing until they're paired again."
          action="Replace history"
          onClose={() => setAsk(false)}
          onConfirm={() => pushMine(s.id)}
        />
      )}
    </Card>
  );
}

/** A v1 admin-only rule (re-review N6): admins are told what it doesn't cover, and update it in one click. */
function OlderRule({ s }: Readonly<{ s: VaultSummaryDto }>) {
  const [err, setErr] = useState<string | null>(null);
  return (
    <Card
      title="Admin-only rule"
      action={
        <button
          type="button"
          className="btn btn-sm"
          onClick={() =>
            void commands.setAdminOnlySecrets(s.id, true).then(
              () => useHosts.getState().refresh(),
              (e: unknown) => setErr(errText(e)),
            )
          }
        >
          Update the rule
        </button>
      }
    >
      <span className="dim small">
        This vault uses the older admin-only rule: members can still change and remove saved passwords and keys.
      </span>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </Card>
  );
}
