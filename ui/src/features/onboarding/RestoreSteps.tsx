import { useState } from "react";
import type { RecentDeviceDto, RestoredDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { Callout } from "../../app/Callout";
import { TypedField, useTyped } from "../hosts/common";

/** The typed word that replaces the history: the personal vault's name, as Replace the repository's history types it. */
export const REPLACE_WORD = "Personal";

/** "2 days ago", "3 hours ago", "just now": when a device last changed the vault. */
export function syncedAgo(secs: number, nowMs: number): string {
  const h = Math.floor((nowMs / 1000 - secs) / 3600);
  if (h < 1) return "just now";
  if (h < 24) return h === 1 ? "an hour ago" : `${h} hours ago`;
  const d = Math.floor(h / 24);
  return d === 1 ? "yesterday" : `${d} days ago`;
}

/** RestoreFromRepo 3: a device of this person's synced recently. Pairing from it loses nothing; replacing cuts it off. */
export function RecentDevices({
  devices,
  busy,
  onPair,
  onReplace,
}: Readonly<{ devices: readonly RecentDeviceDto[]; busy: boolean; onPair: () => void; onReplace: () => void }>) {
  const typed = useTyped(REPLACE_WORD);
  const [now] = useState(() => Date.now());
  return (
    <section className="card fr-start" aria-labelledby="rr-recent-h">
      <h1 id="rr-recent-h">A device of yours synced recently</h1>
      <ul className="rr-teams rr-devs" aria-label="Your devices that synced recently">
        {devices.map((d) => (
          <li key={d.name}>
            <Icon name="lock" />
            <span>
              {d.name} synced {syncedAgo(d.last_change, now)}.
            </span>
          </li>
        ))}
      </ul>
      <p>{devices.length === 1 ? "Can it add this computer instead?" : "Can one of them add this computer instead?"}</p>
      <button className="btn btn-primary" type="button" autoFocus onClick={onPair}>
        I already use Hopkeel
      </button>
      <p className="dim">None of them works? Then, to replace its history:</p>
      <TypedField name={REPLACE_WORD} value={typed.value} onChange={typed.setValue} disabled={busy} />
      <div className="row rec-end">
        <button className="btn btn-danger" type="button" disabled={busy || !typed.ok} onClick={onReplace}>
          {busy ? "Restoring…" : "None of them works"}
        </button>
      </div>
    </section>
  );
}

/** RestoreFromRepo 5: each step the backend names, done until the last, which runs. */
export function Restoring({ at, steps }: Readonly<{ at: string; steps: readonly string[] }>) {
  return (
    <section className="card fr-start" aria-labelledby="rr-run-h">
      <h1 id="rr-run-h">Restore</h1>
      <p className="mono dim small">{at}</p>
      <ol className="rr-steps" aria-live="polite">
        {steps.map((s, i) => (
          <li key={s} data-state={i < steps.length - 1 ? "done" : "current"}>
            {i < steps.length - 1 ? <Icon name="check" /> : <span className="pair-ring" aria-hidden="true" />}
            {s}
          </li>
        ))}
      </ol>
    </section>
  );
}

/** RestoreFromRepo 6: the personal vault is open; each team vault as the restore left it; what didn't open. */
export function Restored({ r, onContinue }: Readonly<{ r: RestoredDto; onContinue: () => void }>) {
  return (
    <section className="card fr-start" aria-labelledby="rr-done-h">
      <h1 id="rr-done-h">Your personal vault is back on {r.device}</h1>
      {r.teams.length > 0 && (
        <>
          <p>Hosts appear as it unlocks. Your team vaults are added from their own repositories:</p>
          <ul className="rr-teams" aria-label="Team vaults">
            {r.teams.map((t) => (
              <li key={t.name}>
                <b>{t.name}</b>
                <span className="dim">
                  {t.added
                    ? `Added. Read-only until ${t.approvers.join(" or ") || "an admin"} approves ${r.device}.`
                    : t.note}
                </span>
                <span className="mono dim small">{t.server}</span>
              </li>
            ))}
          </ul>
        </>
      )}
      {r.teams.length === 0 && <p>Hosts appear as it unlocks.</p>}
      {r.unopened.map((u) => (
        <Callout key={`${u.label} ${u.kind}`} tone="warn" icon="alert" role="alert">
          {u.label} {u.kind}, in Personal, didn't open with the recovery key. Open it on a device that still has it, or
          enter it again.
        </Callout>
      ))}
      {!r.replaced && (
        <p className="dim">
          The repository still holds the old history. Replace it from the personal vault's page when you're online.
        </p>
      )}
      <button className="btn btn-primary" type="button" autoFocus onClick={onContinue}>
        Continue
      </button>
    </section>
  );
}
