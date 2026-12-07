import { useState } from "react";
import { commands } from "../../bindings";
import { Callout } from "../../app/Callout";
import { errText } from "../../state/hosts";
import { Confirm, Modal } from "../hosts/common";
import { afterRestore, useBackups } from "../settings/Backups";
import { backupDate, backupDay, backupTime, restoredNote } from "../settings/backupWhen";

/** The lock screen's way back to a backup (board SafetyRestoreLocked): pick the day, then type "restore". Shown only
 * when there is a backup. */
export function RestoreBackup() {
  const { list } = useBackups();
  const [open, setOpen] = useState(false);
  const [picked, setPicked] = useState<number | null>(null);
  const [sure, setSure] = useState(false);
  if (!list || list.length === 0) return null;
  const close = () => {
    setOpen(false);
    setSure(false);
  };
  return (
    <div className="restore-ask">
      <span className="dim">Something wrong with your data?</span>
      <button
        type="button"
        className="link-btn"
        onClick={() => {
          setPicked(list[0]?.at ?? null);
          setOpen(true);
        }}
      >
        Restore a backup…
      </button>
      {open && !sure && (
        <Modal title="Restore a backup" onClose={close}>
          <p className="dim">
            Pick the day to go back to. Hopkeel copies what you have now first, so you can come back to it.
          </p>
          <div role="radiogroup" aria-label="Backups" className="restore-pick">
            {list.map((b) => (
              <label key={b.at}>
                <input type="radio" name="backup" checked={picked === b.at} onChange={() => setPicked(b.at)} />
                <span>{backupDay(b.at)}</span>
                <span className="dim backup-time">{backupTime(b.at)}</span>
              </label>
            ))}
          </div>
          <div className="dlg-actions">
            <button type="button" className="btn" onClick={close}>
              Cancel
            </button>
            <button type="button" className="btn btn-primary" disabled={picked === null} onClick={() => setSure(true)}>
              Next
            </button>
          </div>
        </Modal>
      )}
      {open && sure && picked !== null && (
        <Confirm
          title={`Restore the backup from ${backupDay(picked)}?`}
          action="Restore"
          typed="restore"
          onClose={close}
          onConfirm={async () => {
            try {
              await commands.restoreBackup(picked);
            } catch (e) {
              return errText(e);
            }
            afterRestore(picked);
            return null;
          }}
          body={
            <p className="dim">
              Hopkeel puts back everything as it was at {backupTime(picked)} that day: vaults, keys and settings. What
              you have now is backed up first, so you can restore it again. Unlock with the passphrase you had on{" "}
              {backupDate(picked)}.
            </p>
          }
        />
      )}
    </div>
  );
}

/** After a restore (board SafetyRestored): which backup is back, and which passphrase opens it. */
export function RestoredNote() {
  const [at] = useState(restoredNote);
  if (at === null) return null;
  return (
    <Callout as="div" icon="check" className="restored" role="status">
      <b>
        Restored the backup from {backupDay(at)} at {backupTime(at)}
      </b>
      <span>
        Unlock with the passphrase you had then. What you had before is the newest backup in Settings › Backups.
      </span>
    </Callout>
  );
}
