import { useState, type Ref } from "react";
import { copyText } from "../../../app/clipboard";
import type { VaultSummaryDto } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useSettings } from "../../../state/tabs";
import { Confirm } from "../../hosts/common";
import { PERSONAL_COLOUR, vaultInk } from "../colours";
import { openResolve, useConflicts } from "../conflicts/store";
import { openVault } from "../store";
import { discardLocal, runSyncNow, setPaused, useNow, useSync } from "../sync";
import { UnfinishedMoves } from "../UnfinishedMoves";
import { canSync } from "../vaultActions";
import { CameIn } from "./CameIn";
import { FromTeam, Refused } from "./Team";
import { ToSend } from "./ToSend";
import { needs, problemOf, serverLine, stateLine, type FixId, type SignInKey } from "./words";

/** The SSH key vault `v` signs in with through a Keychain identity: the key's name and fingerprint, else the identity's
 * label. */
function useSignInKey(v: VaultSummaryDto): SignInKey | undefined {
  const id = v.sign_in?.type === "Identity" ? v.sign_in.value : null;
  const key = useHosts((s) => (id ? s.keys.find((k) => k.used_by.includes(id)) : undefined));
  const identity = useHosts((s) => (id ? s.identities.find((i) => i.id === id) : undefined));
  if (key) return { name: key.label, fingerprint: key.fingerprint };
  return identity ? { name: identity.label } : undefined;
}

/** When sync can't finish: what happened, what is safe, the one fix, and the details on request. A fill, no outline. */
function ProblemBlock({ v, onDiscard }: Readonly<{ v: VaultSummaryDto; onDiscard: () => void }>) {
  // Which words were copied, so a note for another refusal's words never shows.
  const [copied, setCopied] = useState<{ said: string; ok: boolean } | null>(null);
  const p = problemOf(v, useSignInKey(v));
  if (!p) return null;
  const copy = (said: string) =>
    copyText(said).then(
      () => setCopied({ said, ok: true }),
      () => setCopied({ said, ok: false }),
    );
  const run: Record<FixId, () => void> = {
    sync: () => void runSyncNow(v.id),
    settings: () => openVault(v.id, "settings"),
    resume: () => void setPaused(v.id, false),
    resolve: () => void openResolve(v.id),
    discard: onDiscard,
    overview: () => openVault(v.id, "overview"),
  };
  return (
    <section className="sc-prob" aria-label="Sync problem">
      <b>{p.title}</b>
      <span>{p.safe}</span>
      {p.said && <span className="sc-said">The server said: {p.said}</span>}
      {(p.fix || p.details) && (
        <span className="sc-pb">
          {p.fix && (
            <button type="button" className="btn btn-sm btn-primary" onClick={run[p.fix.id]}>
              {p.fix.label}
            </button>
          )}
          {p.said && (
            <button type="button" className="btn btn-sm" onClick={() => void copy(p.said ?? "")}>
              Copy the server&apos;s message
            </button>
          )}
          {p.said && p.fix?.id !== "sync" && (
            <button type="button" className="btn btn-sm" onClick={run.sync}>
              Sync now
            </button>
          )}
          {p.details && (
            <details className="sc-det">
              <summary>Show details</summary>
              <span>{p.details}</span>
            </details>
          )}
          {p.said && (
            <span role="status" className="sc-copied">
              {copied?.said === p.said && (copied.ok ? "Copied" : "Couldn't copy")}
            </span>
          )}
        </span>
      )}
    </section>
  );
}

/** Files in conflict, each with Resolve… (shown only when there are some). */
function Conflicts({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const items = useConflicts((s) => s.byVault[v.id]);
  if (!v.conflicts || !items?.length) return null;
  return (
    <section className="sc-sec" aria-label="Conflicts">
      <div className="sc-sech">
        <div className="sc-shr">
          <h2>Conflicts</h2>
        </div>
        <p className="sc-hint">The rest synced. Pick a side, field by field, to finish.</p>
      </div>
      <ul className="sc-list" aria-label="Conflicts">
        {items.map((c) => (
          <li key={c.path} className="sc-row">
            <div className="sc-line">
              <span className="sc-text">
                <b>{c.label}</b>
                <span>{c.path}</span>
              </span>
              <span className="sc-acts">
                <button
                  type="button"
                  className="link-btn sc-go"
                  aria-label={`Resolve the conflict in ${c.label}`}
                  onClick={() => void openResolve(v.id, c.path)}
                >
                  Resolve…
                </button>
              </span>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** One vault in the Sync center: its header (name, state, server, Sync now, Pause), the problem first when sync can't
 * finish, then (team) the refused change, To send and From the team, or (personal) Came in, and conflicts or unfinished moves when there are some. */
export function VaultView({ v, heading }: Readonly<{ v: VaultSummaryDto; heading: Ref<HTMLHeadingElement> }>) {
  const colour = useSettings((s) => s.vaultColours[v.id] ?? PERSONAL_COLOUR);
  const running = useSync((s) => !!s.running[v.id]);
  const lastAt = useSync((s) => s.lastAt[v.id]);
  const now = useNow();
  const [ask, setAsk] = useState(false);
  const paused = v.state.type === "Paused";
  const loud = needs(v) > 0 || problemOf(v) !== null;
  const team = v.role !== "owner";
  return (
    <>
      <div className="sc-vh">
        <span className="vdot sc-big" style={vaultInk(colour)} aria-hidden="true" />
        <span className="sc-vht">
          <h1 ref={heading} tabIndex={-1}>
            {v.name}
          </h1>
          <span className="sc-vhs" data-loud={loud || undefined}>
            {stateLine(v)}
          </span>
          <span className="sc-sub">{serverLine(v, lastAt, now)}</span>
        </span>
        {v.remote && (
          <span className="sc-vhb">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={!canSync(v) || running}
              onClick={() => void runSyncNow(v.id)}
            >
              {running ? "Syncing…" : "Sync now"}
            </button>
            <button type="button" className="btn btn-sm btn-ghost" onClick={() => void setPaused(v.id, !paused)}>
              {paused ? "Resume" : "Pause"}
            </button>
          </span>
        )}
      </div>
      <ProblemBlock v={v} onDiscard={() => setAsk(true)} />
      {team && <Refused v={v} />}
      {/* Without a server, the header's "This vault lives on this computer." says it all. */}
      {team ? <ToSend vault={v} /> : v.remote && <p className="sc-hint">Changes in {v.name} go out on their own.</p>}
      {/* A team vault reviews nothing (owner 2026-11-23); a personal vault with a server is reviewed: someone with
          write access could push to it (review I5). */}
      {team ? <FromTeam key={JSON.stringify(v.state)} v={v} /> : v.remote && <CameIn vault={v} />}
      <Conflicts v={v} />
      <UnfinishedMoves vaultId={v.id} />
      {ask && v.state.type === "LocalChangesRefused" && (
        <Confirm
          title={`Discard ${v.state.count} ${v.state.count === 1 ? "change" : "changes"} on this computer?`}
          body="They're removed from your vault and kept in a recovery copy on this computer."
          action="Discard"
          typed={v.name}
          onClose={() => setAsk(false)}
          onConfirm={() => discardLocal(v.id)}
        />
      )}
    </>
  );
}
