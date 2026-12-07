import { useEffect, useState } from "react";
import { Callout } from "../../app/Callout";
import { commands, type BackupDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { requestEditor, useUi } from "../../state/ui";
import { Confirm } from "../hosts/common";
import { backupDate, backupDay, backupFullDate, backupTime, datedAhead, markRestored } from "./backupWhen";
import { LossList, useLosses, type Loss } from "./ResetComputer";

/** The backups, newest first; null while loading. `again` reloads after Back up now. */
export function useBackups(): { list: BackupDto[] | null; again: () => void } {
  const [list, setList] = useState<BackupDto[] | null>(null);
  useEffect(() => {
    let live = true;
    commands.listBackups().then(
      (l) => live && setList(l),
      () => live && setList([]),
    );
    return () => {
      live = false;
    };
  }, []);
  return {
    list,
    again: () => void commands.listBackups().then(setList, () => {}),
  };
}

/** Restored: say so on the lock screen, then start the page afresh (what it held belongs to the data now gone). */
export function afterRestore(at: number) {
  markRestored(at);
  window.location.reload();
}

/** Settings › Backups (owner SS-R3, plan 0.2 T3; board SafetyBackups). */
export function Backups() {
  const { list, again } = useBackups();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [restoring, setRestoring] = useState<BackupDto | null>(null);
  const ahead = list && datedAhead(list);
  return (
    <section aria-label="Backups" className="set-page">
      <h2>Backups</h2>
      <div className="backup-intro">
        <p className="set-note">
          Each day, the first time you unlock, Hopkeel copies everything it keeps on this computer: vaults, keys and
          settings. Keys stay locked by your passphrase in the copy. The last 7 are kept.
        </p>
        <p className="set-note">
          They are on this computer&apos;s disk, so losing the computer loses them too. To keep a copy somewhere else,{" "}
          <button type="button" className="link-btn" onClick={() => requestEditor({ kind: "remote" })}>
            back up to a repository
          </button>
          .
        </p>
      </div>
      <div>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Back up now</span>
            <span className="set-note">Makes a copy now, the same as the daily one. Useful before a big change.</span>
          </div>
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              commands.backUpNow().then(
                () => {
                  setErr(null);
                  setBusy(false);
                  again();
                },
                (e: unknown) => {
                  setErr(errText(e));
                  setBusy(false);
                },
              );
            }}
          >
            {busy ? "Backing up…" : "Back up now"}
          </button>
        </div>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        {ahead && (
          <Callout icon="clock" role="note">
            A backup is dated {backupFullDate(ahead)}, later than today: check this computer&apos;s clock.
          </Callout>
        )}
        {list?.length === 0 && <p className="dim">No backups yet. The first is made the next time you unlock.</p>}
        {list && list.length > 0 && (
          <ul className="backup-list" aria-label="Backups">
            {list.map((b) => (
              <li key={b.at} className="set-row">
                <span className="set-label">{backupDay(b.at)}</span>
                <span className="dim backup-time">{backupTime(b.at)}</span>
                <button type="button" className="btn btn-sm" onClick={() => setRestoring(b)}>
                  Restore…
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
      {restoring && <RestoreDialog at={restoring.at} onClose={() => setRestoring(null)} />}
    </section>
  );
}

/** For a restore, a personal vault with no repository loses only what changed since the backup, and that stays in
 * the backup of what you have now. A last admin device is not lost: the restored data is this same device. */
const restoreLosses = (losses: readonly Loss[], at: number): Loss[] =>
  losses
    .filter((l) => !l.key.endsWith(":admin"))
    .map((l) =>
      l.act === "backup"
        ? {
            ...l,
            text: `has no repository. Changes made since ${backupDate(at)} are only on this computer.`,
          }
        : l,
    );

/** Lock and restore (board SafetyRestoreConfirm): what would go, then the typed "restore". */
function RestoreDialog({ at, onClose }: Readonly<{ at: number; onClose: () => void }>) {
  const { losses, again } = useLosses();
  const [err, setErr] = useState<string | null>(null);
  const shown = losses && restoreLosses(losses, at);
  return (
    <Confirm
      title={`Restore the backup from ${backupDay(at)}?`}
      action="Lock and restore"
      typed="restore"
      ready={losses !== null}
      onClose={onClose}
      onConfirm={async () => {
        try {
          await commands.restoreBackup(at);
        } catch (e) {
          // A refused swap still locked the app (nothing changed): show the lock screen, not a dead Settings page.
          const st = await commands.appStatus().catch(() => null);
          if (st !== "Unlocked") useUi.getState().onLocked();
          return errText(e);
        }
        afterRestore(at);
        return null;
      }}
      body={
        <>
          <p className="dim">
            Hopkeel locks, then puts back everything as it was at {backupTime(at)} that day: vaults, keys and settings.
            What you have now is backed up first, so you can restore it again.
          </p>
          {losses === null && <p className="dim">Checking what only this computer holds…</p>}
          {shown && shown.length > 0 && (
            <>
              <p className="reset-lead">Lost unless you send them first:</p>
              <LossList losses={shown} onClose={onClose} again={again} onError={setErr} />
            </>
          )}
          <p className="dim">
            Team vaults catch up from their repositories at the next sync. Unlock with the passphrase you had on{" "}
            {backupDate(at)}.
          </p>
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
        </>
      }
    />
  );
}
