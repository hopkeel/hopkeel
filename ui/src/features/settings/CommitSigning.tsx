import { useEffect, useState } from "react";
import { copyText } from "../../app/clipboard";
import { IconButton } from "../../app/icons";
import { commands, type CommitSigningDto } from "../../bindings";
import { openVault } from "../vaults/store";

/** "SHA256:a9TmWq4L…" → "SHA256:a9Tm Wq4L …": the hash in groups of four, easier to compare by eye. */
export const grouped = (fp: string) => {
  const [alg, hash] = fp.includes(":") ? [fp.slice(0, fp.indexOf(":") + 1), fp.slice(fp.indexOf(":") + 1)] : ["", fp];
  return alg + (hash.match(/.{1,4}/g) ?? []).join(" ");
};

/** Settings › Security › Commit signing (board M3Signing): this device's signing key (public half only), the
 * always-on "Sign every commit" switch with its reason, and each team vault's trusted admins (the admin devices this
 * device pinned on first use) with a way to Members & access. Copy is announced through `onToast`. */
export function CommitSigning({ onToast }: { readonly onToast: (text: string) => void }) {
  const [info, setInfo] = useState<CommitSigningDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    void commands.commitSigning().then(
      (d) => live && setInfo(d),
      () => {}, // unknown: the section shows no key
    );
    return () => {
      live = false;
    };
  }, []);
  const copy = (fp: string) =>
    void copyText(fp).then(
      () => {
        setErr(null);
        onToast("Signing key fingerprint copied");
      },
      () => setErr("The fingerprint couldn't be copied."),
    );
  return (
    <div>
      <h3>Change signing</h3>
      {info && (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">This device&apos;s signing key</span>
            <span className="set-note">{info.algorithm} · made on this device; the private half never leaves it.</span>
          </div>
          <span className="cs-key">
            <span className="cs-fp">{grouped(info.fingerprint)}</span>
            <IconButton icon="copy" label="Copy signing key fingerprint" onClick={() => copy(info.fingerprint)} />
          </span>
          {err && (
            <p role="alert" className="set-err cs-err">
              {err}
            </p>
          )}
        </div>
      )}
      <div className="set-row">
        <div className="set-text">
          <span className="set-label">Sign every change</span>
          <span className="set-note" id="cs-sign-why">
            Always on: members verify every change by its signature, so it can&apos;t be turned off.
          </span>
        </div>
        <button
          type="button"
          className="set-switch cs-locked"
          role="switch"
          aria-checked="true"
          aria-disabled="true"
          aria-label="Sign every change"
          aria-describedby="cs-sign-why"
        />
      </div>
      {info && info.vaults.length === 0 && (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Trusted admins</span>
            <span className="set-note">No team vaults yet.</span>
          </div>
        </div>
      )}
      {info?.vaults.map((v) => (
        <div key={v.vault_id} className="set-row">
          <div className="set-text">
            <span className="set-label">Trusted admins</span>
            <span className="set-note" id={`cs-admins-${v.vault_id}`}>
              {v.vault}: {v.admins}. Changed only by an admin&apos;s signed change.
            </span>
          </div>
          <button
            type="button"
            className="btn"
            aria-describedby={`cs-admins-${v.vault_id}`}
            onClick={() => openVault(v.vault_id, "members")}
          >
            Members &amp; access
          </button>
        </div>
      ))}
    </div>
  );
}
