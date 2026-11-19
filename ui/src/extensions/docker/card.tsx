import type { Session } from "../../state/sessions";
import type { ExtRailCard } from "../types";
import { snapshotOf, useDocker } from "./useDocker";

const keyOf = (s: Session | undefined) => (s && s.state === "up" && !s.target.local ? s.backendId : null);

/** Running, stopped and unhealthy counts; polls like the view (shared, so the two never double up). */
function Body({ session }: { session: Session }) {
  const snap = useDocker(keyOf(session), session.tab);
  if (!snap) return <p className="dim">Reading…</p>;
  if (snap.kind === "missing") return <p className="dim">No Docker on this host</p>;
  if (snap.kind === "error")
    return (
      <p className="warn-text" role="status">
        {snap.message}
      </p>
    );
  const cs = snap.containers;
  const running = cs.filter((c) => c.running).length;
  const sick = cs.filter((c) => c.health === "unhealthy").length;
  return (
    <dl className="kvs">
      <div className="kv">
        <dt>Running</dt>
        <dd>{running}</dd>
      </div>
      <div className="kv">
        <dt>Stopped</dt>
        <dd>{cs.length - running}</dd>
      </div>
      {sick > 0 && (
        <div className="kv">
          <dt>Unhealthy</dt>
          <dd className="warn-text">{sick}</dd>
        </div>
      )}
    </dl>
  );
}

export const containersCard: ExtRailCard = {
  id: "containers",
  title: "Containers",
  order: 70,
  defaultHidden: true,
  summary: ({ session }) => {
    const s = snapshotOf(keyOf(session));
    return s?.kind === "ok" ? `${s.containers.filter((c) => c.running).length} running` : null;
  },
  render: ({ session }) => keyOf(session) !== null && session && <Body session={session} />,
};
