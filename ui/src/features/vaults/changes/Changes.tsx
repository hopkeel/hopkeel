import { useEffect, useRef, useState } from "react";
import { commands, type ChangesDto, type VaultSummaryDto } from "../../../bindings";
import { useItemMenu } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";
import { runSyncNow, useSync } from "../sync";
import { canSync } from "../vaultActions";
import { ChangeCard } from "./ChangeCard";
import { ChangeDiff } from "./ChangeDiff";
import { useChangesRev, useOutcome } from "./actions";
import "./changes.css";

/** Where focus goes once the list has re-rendered: a card's View diff (back from its diff); after an action, the
 * acted card when it is still listed (now Accepted or Endorsed), else the card after it, else the list heading.
 * `rev` is the action's: only a list loaded at or after it counts. */
type Want = { to: "view"; id: string } | { to: "after"; id: string; order: string[]; rev: number };

/** Whether a list reload made at `at` that failed cancels the pending focus move: only a reload made at or after the
 * action stands for it, so a stale one failing late keeps the move the action just asked for. */
export const failedFor = (w: Want | null, at: number) => w?.to === "after" && at >= w.rev;

/** Vault › Changes (M3Review A, C): the changes waiting for review and the recent trusted ones, newest first, beside
 * what this device uses and what it accepted for itself only. View diff opens M3Review B in place. */
export function Changes({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const rev = useChangesRev((s) => s.rev);
  const { status } = useOutcome(vault.id);
  const running = useSync((s) => !!s.running[vault.id]);
  const [loaded, setLoaded] = useState<{ d: ChangesDto; rev: number } | null>(null);
  const data = loaded?.d ?? null;
  const [err, setErr] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [showIgnored, setShowIgnored] = useState(false);
  const menu = useItemMenu();
  const list = useRef<HTMLDivElement>(null);
  const want = useRef<Want | null>(null);
  // Reload after a round (a new state) and after an action here.
  const stamp = `${rev}:${JSON.stringify(vault.state)}:${vault.unverified}`;
  useEffect(() => {
    let live = true;
    const at = useChangesRev.getState().rev;
    commands.listChanges(vault.id, showIgnored).then(
      (d) => live && (setLoaded({ d, rev: at }), setErr(null)),
      // A round has the vault out for a moment (Busy): keep showing the last list. A focus move waiting on this
      // reload is dropped, so a later background reload never takes focus.
      (e: unknown) => {
        if (!live) return;
        setErr(errText(e));
        if (failedFor(want.current, at)) want.current = null;
      },
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- stamp is the trigger: reload after a round or an action
  }, [vault.id, stamp, showIgnored]);

  // Focus after the list re-renders (A-05): DOM work in an effect, through the list's ref.
  useEffect(() => {
    const w = want.current;
    const root = list.current;
    if (!w || open || !loaded || !root) return;
    const card = (id: string) => root.querySelector<HTMLElement>(`[data-change="${id}"]`);
    if (w.to === "view") {
      want.current = null;
      const c = card(w.id);
      (c?.querySelector<HTMLElement>('[data-act="view"]') ?? c)?.focus();
      return;
    }
    if (loaded.rev < w.rev) return; // the list from before the action
    want.current = null;
    const next = w.order.slice(Math.max(0, w.order.indexOf(w.id))).find((id) => card(id));
    (next ? card(next) : root.querySelector<HTMLElement>("h3"))?.focus();
  }, [loaded, open]);

  const after = (id: string): Want => ({
    to: "after",
    id,
    order: data?.changes.map((c) => c.id) ?? [],
    rev: useChangesRev.getState().rev,
  });
  const acted = (id: string) => {
    want.current = after(id);
    // The list may already have reloaded: look again now.
    setLoaded((l) => (l ? { ...l } : l));
  };

  if (open)
    return (
      <ChangeDiff
        vaultId={vault.id}
        id={open}
        short={loaded?.d.changes.find((c) => c.id === open)?.short}
        onBack={(ignored) => {
          want.current = ignored ? after(open) : { to: "view", id: open };
          setOpen(null);
        }}
      />
    );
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
      <Announce vaultId={vault.id} fallback={data ? null : err} />
      <p role="status" className="v-sronly">
        {status}
      </p>
      <div className="ch-cols">
        <div className="ch-list" ref={list}>
          <h3 className="ch-h3" tabIndex={-1}>
            Recent changes, newest first
          </h3>
          {!data && !err && <p className="dim">Loading…</p>}
          {data?.changes.length === 0 && <p className="dim">No changes yet.</p>}
          {data?.changes.map((c) => (
            <ChangeCard
              key={c.id}
              vaultId={vault.id}
              c={c}
              menu={menu}
              onView={() => setOpen(c.id)}
              onActed={() => acted(c.id)}
            />
          ))}
          {data && (data.ignored > 0 || showIgnored) && (
            <p className="ch-meta">
              {showIgnored ? "Showing ignored changes · " : `${data.ignored} ignored · `}
              <button type="button" className="link-btn" onClick={() => setShowIgnored(!showIgnored)}>
                {showIgnored ? "Hide" : "Show"}
              </button>
            </p>
          )}
        </div>
        {data && <Side data={data} />}
      </div>
    </div>
  );
}

/** The last action's error (or the list's, before anything loaded), as an alert. */
function Announce({ vaultId, fallback }: Readonly<{ vaultId: string; fallback: string | null }>) {
  const { err: actErr } = useOutcome(vaultId);
  const text = actErr ?? fallback;
  return text ? (
    <p role="alert" className="err">
      {text}
    </p>
  ) : null;
}

function Side({ data }: Readonly<{ data: ChangesDto }>) {
  return (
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
        {data.accepted.length > 0 && (
          <ul className="ch-ul">
            {data.accepted.map((a) => (
              <li key={a.id}>
                <span className="mono">{a.short}</span> {a.summary}
              </li>
            ))}
          </ul>
        )}
        <span className="ch-meta">
          {data.accepted.length === 0 && "None. "}Accepting is kept on this device and never sent; endorsing makes a
          signed change everyone verifies.
        </span>
      </section>
    </aside>
  );
}
