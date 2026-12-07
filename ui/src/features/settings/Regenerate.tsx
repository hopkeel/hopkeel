import { useState } from "react";
import { commands, type DeviceVaultDto } from "../../bindings";
import { copyText } from "../../app/clipboard";
import { isAppError } from "../../app/guards";
import { Icon } from "../../app/icons";
import { errText } from "../../state/hosts";
import { Modal, TypedField, useTyped } from "../hosts/common";
import { VaultRows } from "./VaultRows";

const CLEAR_MS = 60_000;
/** The key in groups of four, to read and write down (recovery ignores the spaces). */
const groups = (key: string) => key.replace(/\s+/g, "").match(/.{1,4}/g) ?? [];

type Shown = { key: string; rows: DeviceVaultDto[]; saved: boolean };

/** "Update recovery key in <vault>": writes the current key into a vault a regenerate missed (no new key). */
export function UpdateRecovery({
  row,
  onDone,
}: Readonly<{ row: { vault_id: string; name: string }; onDone: () => void }>) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  return (
    <span className="dv-retry">
      <button
        type="button"
        className="link-btn"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          setErr(null);
          commands.retryRecoveryUpdate(row.vault_id).then(
            (r) => (r.error ? setErr(r.error) : onDone(), setBusy(false)),
            (e: unknown) => (setErr(errText(e)), setBusy(false)),
          );
        }}
      >
        Update recovery key in {row.name}
      </button>
      {err && (
        <span role="alert" className="err small">
          {err}
        </span>
      )}
    </span>
  );
}

/** SS-R1: a recovery key has no name, so the word typed is the button's. */
const REGENERATE_WORD = "new key";

/** Regenerate… (M3Recovery 5a, 5b): confirm, then the new key once. The key lives only in this component's state: it
 * goes when the panel closes, unmounts, or the app locks (the Shell unmounts). */
export function Regenerate({ vaults, onClose }: Readonly<{ vaults: number; onClose: () => void }>) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const [shown, setShown] = useState<Shown | null>(null);
  const typed = useTyped(REGENERATE_WORD);
  async function make(confirmPending: boolean) {
    setBusy(true);
    setErr(null);
    try {
      const r = await commands.regenerateRecovery(confirmPending);
      setShown({ key: r.recovery_key, rows: r.vaults, saved: r.key_file_saved });
    } catch (e) {
      if (isAppError(e) && e.kind === "PendingRecoveryUpdate") setPending(e.message);
      else setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }
  if (shown) return <ShowOnce shown={shown} onClose={onClose} />;
  return (
    // While the key is being made it is already committed: closing now would lose it, so nothing closes.
    <Modal title="Make a new recovery key?" onClose={() => !busy && onClose()}>
      <p>
        Your old recovery key stops working once every vault is updated ({vaults} {vaults === 1 ? "vault" : "vaults"}).
      </p>
      <p className="v-note v-note-i m-note">
        <Icon name="info" />
        <span>The new key is shown once. Have somewhere safe ready.</span>
      </p>
      {pending && (
        <p role="alert" className="v-note warn m-note">
          <Icon name="alert" />
          <span>{pending} Making another key leaves those vaults on the oldest one until you update them.</span>
        </p>
      )}
      <TypedField name={REGENERATE_WORD} value={typed.value} onChange={typed.setValue} disabled={busy} />
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        <button type="button" className="btn" disabled={busy} onClick={onClose}>
          Cancel
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy || !typed.ok}
          onClick={() => void make(!!pending)}
        >
          {pending ? "Make new key anyway" : "Make new key"}
        </button>
      </div>
    </Modal>
  );
}

function ShowOnce({ shown, onClose }: Readonly<{ shown: Shown; onClose: () => void }>) {
  const [ok, setOk] = useState(false);
  const [note, setNote] = useState("");
  const [rows, setRows] = useState(shown.rows);
  const failed = rows.filter((r) => r.error);
  const update = async (r: DeviceVaultDto) => {
    const next = await commands
      .retryRecoveryUpdate(r.vault_id)
      .catch((e: unknown): DeviceVaultDto => ({ ...r, error: errText(e) }));
    setRows((xs) => xs.map((x) => (x.vault_id === r.vault_id ? next : x)));
  };
  return (
    // Closing any other way than Done is held back until the box is ticked: the key is never shown again.
    <Modal title="Your new recovery key" onClose={() => ok && onClose()}>
      <p className="dim">Shown once. Write it down or print it. Anyone with it can read your vaults.</p>
      <div className="dv-key mono" aria-label="New recovery key" role="group">
        {groups(shown.key).map((g, i) => (
          <span key={i}>{g}</span>
        ))}
      </div>
      <div className="dv-copy">
        <button
          type="button"
          className="link-btn"
          onClick={() =>
            copyText(shown.key, CLEAR_MS).then(
              () => setNote("Copied. The clipboard clears in 60 s."),
              () => setNote("Copy failed."),
            )
          }
        >
          Copy
        </button>
        <span role="status" className="dim small">
          {note}
        </span>
      </div>
      {!shown.saved && (
        <p role="alert" className="v-note warn m-note">
          <Icon name="alert" />
          <span>This computer couldn't save the new key's public part. It takes it at the next unlock.</span>
        </p>
      )}
      {failed.length > 0 && (
        <>
          <p>These vaults still use the old key:</p>
          <VaultRows rows={failed} retry={{ label: (r) => `Update recovery key in ${r.name}`, run: update }} />
        </>
      )}
      <label className="dv-check">
        <input type="checkbox" checked={ok} onChange={(e) => setOk(e.target.checked)} />I saved it somewhere safe
      </label>
      <div className="dlg-actions">
        <button type="button" className="btn btn-primary" disabled={!ok} onClick={onClose}>
          Done
        </button>
      </div>
    </Modal>
  );
}
