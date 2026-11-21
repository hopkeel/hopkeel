import type { ReactNode } from "react";
import type { VaultOverviewDto } from "../../bindings";
import { ReencryptCard } from "./members/ReencryptCard";
import { LATER_WHY } from "./store";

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

const later = (label: string) => (
  <button type="button" className="btn btn-sm" disabled title={LATER_WHY}>
    {label}
  </button>
);

/** The Vault tab's Overview: what needs review, the trusted version in use, members and the vault's own facts. */
export function Overview({ o }: Readonly<{ o: VaultOverviewDto }>) {
  const { summary: s } = o;
  return (
    <div className="v-cards">
      {/* Members & access (Task 14) takes this card; until then it leads the Overview. */}
      <ReencryptCard vaultId={s.id} />
      {s.unverified > 0 && (
        <Card title="Needs review" warn action={later("Review")}>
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
          <button type="button" className="btn btn-sm" disabled title={LATER_WHY}>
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
