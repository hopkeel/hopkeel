import type { Session } from "../../state/sessions";
import { LOCAL_NOT_YET, notYetHere, runKey as keyOf } from "../session";
import type { ExtRailCard } from "../types";
import { DENIED, MISSING, snapshotOf, useDocker } from "./useDocker";

/** Running, stopped and unhealthy counts; polls like the view (shared, so the two never double up). */
function Body({ session }: { session: Session }) {
  const snap = useDocker(keyOf(session), session.tab, true, !!session.target.local);
  if (!snap) return <p className="dim">Reading…</p>;
  if (snap.kind === "missing") return <p className="dim">{MISSING}</p>;
  if (snap.kind === "denied")
    return (
      <p className="warn-text" role="status">
        {DENIED}
      </p>
    );
  if (snap.kind === "error")
    return (
      <p className="warn-text" role="status">
        {snap.message}
      </p>
    );
  const cs = snap.containers;
  const running = cs.filter((c) => c.running).length;
  const sick = cs.filter((c) => c.health === "unhealthy").length;
  const n = snap.images?.length;
  return (
    <>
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
      {n !== undefined && (
        <p className="dk-card-images">
          {n} image{n === 1 ? "" : "s"}
        </p>
      )}
    </>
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
  render: ({ session }) =>
    notYetHere(session) && session?.state === "up" ? (
      <p className="dim">{LOCAL_NOT_YET}</p>
    ) : (
      keyOf(session) !== null && session && <Body session={session} />
    ),
};
