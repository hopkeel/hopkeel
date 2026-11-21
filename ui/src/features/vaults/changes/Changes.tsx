import { useEffect, useState } from "react";
import { commands, type ChangesDto, type VaultSummaryDto } from "../../../bindings";
import { useItemMenu } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";
import { runSyncNow, useSync } from "../sync";
import { canSync } from "../vaultActions";
import { ChangeCard } from "./ChangeCard";
import { ChangeDiff } from "./ChangeDiff";
import { useChangesRev } from "./actions";
import "./changes.css";

/** Vault › Changes (M3Review A, C): the changes waiting for review and the recent trusted ones, newest first, beside
 * what this device uses and what it accepted for itself only. View diff opens M3Review B in place. */
export function Changes({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const rev = useChangesRev((s) => s.rev);
  const actErr = useChangesRev((s) => s.err);
  const running = useSync((s) => !!s.running[vault.id]);
  const [data, setData] = useState<ChangesDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const menu = useItemMenu();
  // Reload after a round (a new state) and after an action here.
  const stamp = `${rev}:${JSON.stringify(vault.state)}:${vault.unverified}`;
  useEffect(() => {
    let live = true;
    commands.listChanges(vault.id).then(
      (d) => live && (setData(d), setErr(null)),
      // A round has the vault out for a moment: keep showing the last list.
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- stamp is the trigger: reload after a round or an action
  }, [vault.id, stamp]);

  if (open) return <ChangeDiff vaultId={vault.id} id={open} onBack={() => setOpen(null)} />;
  const accepted = data?.changes.filter((c) => c.kind === "accepted") ?? [];
  return (
    <div className="ch-page">
      <div className="ch-ph">
        <h2>Changes</h2>
        <span className="ch-sp" />
        {data && <span className="ch-meta">{data.me}</span>}
        <button
          type="button"
          className="btn btn-sm"
          disabled={!canSync(vault) || running}
          onClick={() => void runSyncNow(vault.id)}
        >
          {running ? "Syncing…" : "Sync now"}
        </button>
      </div>
      {(actErr ?? (data ? null : err)) && (
        <p role="alert" className="err">
          {actErr ?? err}
        </p>
      )}
      <div className="ch-cols">
        <div className="ch-list">
          <h3 className="ch-h3">Recent changes, newest first</h3>
          {!data && !err && <p className="dim">Loading…</p>}
          {data?.changes.length === 0 && <p className="dim">No changes yet.</p>}
          {data?.changes.map((c) => (
            <ChangeCard key={c.id} vaultId={vault.id} c={c} menu={menu} onView={() => setOpen(c.id)} />
          ))}
        </div>
        {data && (
          <aside className="ch-side" aria-label="Trust on this device">
            <section className="ch-card ch-pad" aria-label="You're using">
              <h3 className="ch-h3">You&apos;re using</h3>
              <span className="ch-using">
                <span className="mono ch-head">{data.trusted ?? "—"}</span>
                <span className="ch-tag" data-kind="verified">
                  Trusted
                </span>
              </span>
              <span className="ch-meta">
                Everything you connect to comes from this version.{" "}
                {data.waiting === 0
                  ? "Nothing waits for review."
                  : `${data.waiting} newer ${data.waiting === 1 ? "change waits" : "changes wait"} for review.`}
              </span>
            </section>
            <section className="ch-card ch-pad" aria-label="Accepted for you only">
              <h3 className="ch-h3">Accepted for you only</h3>
              {accepted.length > 0 && (
                <ul className="ch-ul">
                  {accepted.map((c) => (
                    <li key={c.id}>
                      <span className="mono">{c.short}</span> {c.summary[0] ?? ""}
                    </li>
                  ))}
                </ul>
              )}
              <span className="ch-meta">
                {accepted.length === 0 && "None. "}Accepting is kept on this device and never committed; endorsing makes
                a signed commit everyone verifies.
              </span>
            </section>
          </aside>
        )}
      </div>
    </div>
  );
}
