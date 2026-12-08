import { useEffect, useState, type FormEvent } from "react";
import { commands, type DeviceDto, type DeviceVaultDto, type RevokedDto, type TokenToReplaceDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { serverName } from "../vaults/serverName";
import { ReplaceToken } from "../vaults/VaultSettings";
import { Modal, TypedField, useTyped } from "../hosts/common";
import { VaultRows } from "./VaultRows";
import { Callout } from "../../app/Callout";
import { toast, toastFailed } from "../../app/toast";
import { SaveButton } from "../../app/useSave";

/** Rotation rows shown before "and N more." (as Remove from vault…). */
const SHOWN = 4;

/** "Personal and Platform team", "A, B and C". */
export const andList = (names: readonly string[]) =>
  names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;

/** Rename… (M3Recovery 6): the name is a label only; every vault that lists the device gets it. */
export function RenameDevice({
  device,
  onClose,
  onDone,
}: Readonly<{ device: DeviceDto; onClose: () => void; onDone: () => void }>) {
  const [name, setName] = useState(device.name);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [failed, setFailed] = useState<DeviceVaultDto[] | null>(null);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !name.trim()) return;
    setBusy(true);
    setErr(null);
    try {
      const rows = await commands.renameDevice(device.id, name.trim());
      onDone();
      if (rows.some((r) => r.error)) setFailed(rows);
      else {
        toast(`Renamed ${device.name} to ${name.trim()}`);
        onClose();
      }
    } catch (x) {
      setErr(toastFailed(`Couldn't rename ${device.name}`, x));
    } finally {
      setBusy(false);
    }
  }
  if (failed)
    return (
      <Modal title={`Renamed ${device.name}`} onClose={onClose}>
        <p>Some vaults didn't take the new name. Rename it again once they're reachable.</p>
        <VaultRows rows={failed} />
        <div className="dlg-actions">
          <button type="button" className="btn btn-primary" onClick={onClose}>
            Close
          </button>
        </div>
      </Modal>
    );
  return (
    <Modal title={`Rename ${device.name}`} onClose={onClose}>
      <form className="dv-form" onSubmit={(e) => void submit(e)}>
        <label>
          Device name
          <input value={name} autoFocus onChange={(e) => setName(e.target.value)} />
        </label>
        <span className="dim small">Other devices see the new name. The key stays the same.</span>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <SaveButton saving={busy} disabled={!name.trim()}>
            Rename
          </SaveButton>
        </div>
      </form>
    </Modal>
  );
}

/** Board UsabilityTokenFollows 3: a team vault's access token the revoked device could open, and how to replace it.
 * The account it signs in as isn't named: Hopkeel doesn't know it without asking the server. */
function TokenToReplace({ who, t }: Readonly<{ who: string; t: TokenToReplaceDto }>) {
  const server = serverName(t.url);
  return (
    <>
      <p>
        {who} could open {t.name}'s access token. Replace the token so {who} can't use it: make a new token on {server},
        revoke the old one there, then enter the new one {t.here ? "here" : `on a device that has ${t.name}`}.
      </p>
      <p className="dim">
        The old token stays valid on {server} until you revoke it there. Every device you keep gets the new token.
      </p>
    </>
  );
}

/** Revoke… (M3Devices B): removes the device from every vault, re-encrypted without it, and lists what it could read
 * to rotate (git history keeps it). If the revoked device set this person's recovery key anywhere, the result leads
 * straight into making a new one. */
export function RevokeDevice({
  device,
  vaults,
  onClose,
  onDone,
  onRegenerate,
}: Readonly<{
  device: DeviceDto;
  vaults: readonly string[];
  onClose: () => void;
  onDone: () => void;
  onRegenerate: () => void;
}>) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [done, setDone] = useState<RevokedDto | null>(null);
  const [plan, setPlan] = useState<RevokedDto | null>(null);
  const [replacing, setReplacing] = useState<string | null>(null);
  const [replaced, setReplaced] = useState<readonly string[]>([]);
  const refresh = useHosts((s) => s.refresh);
  const who = device.name;
  const typed = useTyped(who);
  // What the revoke will do, before anything changes (M3Devices B).
  useEffect(() => {
    let live = true;
    commands.previewRevokeDevice(device.id).then(
      (p) => live && setPlan(p),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [device.id]);
  async function revoke() {
    setBusy(true);
    setErr(null);
    try {
      setDone(await commands.revokeDevice(device.id));
      onDone();
      // The open vault's footer says a token needs replacing (board UsabilityTokenFollows 3).
      void refresh();
    } catch (x) {
      setErr(errText(x));
    } finally {
      setBusy(false);
    }
  }
  const setBy = done?.vaults.filter((v) => v.recovery_set_by_revoked) ?? [];
  const finish = setBy.length ? onRegenerate : onClose;
  // Cancel or Save comes back here, so another vault's token can be replaced too.
  if (replacing)
    return (
      <ReplaceToken
        vaultId={replacing}
        onSaved={() => setReplaced((r) => [...r, replacing])}
        onClose={() => setReplacing(null)}
      />
    );
  const tokens = (done?.tokens ?? []).filter((t) => !replaced.includes(t.vault_id));
  const here = tokens.filter((t) => t.here);
  if (done)
    return (
      <Modal title={`${who} revoked`} onClose={finish}>
        <VaultRows rows={done.vaults} />
        {done.rotate.length > 0 && (
          <Callout as="div" tone="warn" icon="alert" className="m-rot">
            <div>
              It still has every secret it could read until now: git history keeps the old versions. Rotate these{" "}
              {done.rotate.length} {done.rotate.length === 1 ? "credential" : "credentials"}:
              <ul className="dv-rot">
                {done.rotate.map((r) => (
                  <li key={r.secret} className="mono">
                    {r.label} · {r.kind}
                  </li>
                ))}
              </ul>
            </div>
          </Callout>
        )}
        {tokens.map((t) => (
          <TokenToReplace key={t.vault_id} who={who} t={t} />
        ))}
        {setBy.length > 0 && (
          <Callout tone="warn" icon="alert" role="alert">
            {who} set your recovery key in {andList(setBy.map((v) => v.name))}, so it may know it. Make a new recovery
            key now.
          </Callout>
        )}
        <div className="dlg-actions">
          {setBy.length === 0 && here.length > 0 && (
            <button type="button" className="btn" onClick={onClose}>
              Later
            </button>
          )}
          {here.map((t) => (
            <button
              key={t.vault_id}
              type="button"
              className={setBy.length ? "btn" : "btn btn-primary"}
              aria-label={here.length > 1 ? `Replace ${t.name}'s token…` : undefined}
              onClick={() => setReplacing(t.vault_id)}
            >
              Replace the token…
            </button>
          ))}
          {setBy.length > 0 ? (
            <button type="button" className="btn btn-primary" onClick={onRegenerate}>
              Make a new recovery key…
            </button>
          ) : (
            here.length === 0 && (
              <button type="button" className="btn btn-primary" onClick={onClose}>
                Done
              </button>
            )
          )}
        </div>
      </Modal>
    );
  const ok = plan?.vaults.filter((v) => !v.error) ?? [];
  const failed = plan?.vaults.filter((v) => v.error) ?? [];
  const n = ok.reduce((a, v) => a + v.secrets, 0);
  const limited = ok.some((v) => v.limited);
  const rot = plan?.rotate ?? [];
  // Without the preview (it failed), the confirm still says what revoking does, without figures.
  const what = !plan
    ? ", and the secrets it could read are re-encrypted without it."
    : limited
      ? ", and the secrets it could read are re-encrypted where you may change them; the rest wait for an editor."
      : n > 0
        ? `, and the ${n} ${n === 1 ? "secret" : "secrets"} it could read are re-encrypted without it.`
        : ".";
  return (
    // While the revoke runs, nothing closes: its rows, rotation list and recovery step must show.
    <Modal title={`Revoke ${who}?`} onClose={() => !busy && onClose()}>
      {!plan && !err && <p className="dim">Working out what {who} could read…</p>}
      {(plan || err) && (
        <p>
          {who} is removed from {andList((plan ? ok : []).map((v) => v.name)) || andList(vaults)}
          {what} It can't read anything changed after this.
        </p>
      )}
      {failed.length > 0 && <VaultRows rows={failed} />}
      {(plan || err) && (
        <Callout as="div" tone="warn" icon="alert" className="m-rot">
          <div>
            It still has every secret it could read until now: git history keeps the old versions.
            {rot.length > 0 && (
              <>
                {" "}
                Rotate these {rot.length} {rot.length === 1 ? "credential" : "credentials"}:
                <ul>
                  {rot.slice(0, SHOWN).map((r) => (
                    <li key={r.secret} className="mono">
                      {r.label} · {r.kind}
                    </li>
                  ))}
                </ul>
                {rot.length > SHOWN && <span>and {rot.length - SHOWN} more.</span>}
              </>
            )}
          </div>
        </Callout>
      )}
      <TypedField name={who} value={typed.value} onChange={typed.setValue} disabled={busy} />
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
          className="btn btn-danger"
          disabled={busy || (!plan && !err) || !typed.ok}
          onClick={() => void revoke()}
        >
          {busy ? "Revoking…" : `Revoke ${who}`}
        </button>
      </div>
    </Modal>
  );
}
