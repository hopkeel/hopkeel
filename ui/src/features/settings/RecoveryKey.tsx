import { useEffect, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { commands, type KeyBundleDto, type ListedVaultDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { errText, useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { Regenerate, UpdateRecovery } from "./Regenerate";
import "./devices.css";

/** Settings › Security › Recovery key (F13: moved from Devices, M3Recovery 5): the key's fingerprint, Regenerate…,
 * and the vaults still on the previous key. The palette's Recovery key… and Make a new recovery key… (and a
 * recovery-key notice's Make new key…) come here; the second opens the confirm. */
export function RecoverySection() {
  const [checkRev, setCheckRev] = useState(0);
  const [open, setOpen] = useState(false);
  const vaults = useHosts(useShallow((s) => s.vaults.map((v) => v.name)));
  const asked = useUi((s) =>
    s.settingsFocus === "security" || s.settingsFocus === "regenerate" ? s.settingsFocus : null,
  );
  if (asked === "regenerate" && !open) setOpen(true);
  useEffect(() => {
    if (asked) useUi.setState({ settingsFocus: null });
  }, [asked]);
  // The recovery check syncs the personal vault first: only on open and after Regenerate or an update.
  const recheck = () => setCheckRev((r) => r + 1);
  return (
    <>
      <RecoveryKey key={checkRev} onRegenerate={() => setOpen(true)} onUpdated={recheck} />
      {open && (
        <Regenerate
          vaults={vaults.length}
          onClose={() => {
            setOpen(false);
            recheck();
          }}
        />
      )}
    </>
  );
}

/** The recovery key's row and the vaults still on the previous key, checked on mount: the check syncs the personal
 * vault first (another device may have made the key), so the page remounts this only after Regenerate or an update. */
function RecoveryKey({ onRegenerate, onUpdated }: Readonly<{ onRegenerate: () => void; onUpdated: () => void }>) {
  const [mine, setMine] = useState<KeyBundleDto | null>(null);
  const [pending, setPending] = useState<ListedVaultDto[]>([]);
  const [check, setCheck] = useState<"running" | "done" | { err: string }>("running");
  useEffect(() => {
    let live = true;
    commands.myKeys().then(
      (b) => live && setMine(b),
      () => {}, // the fingerprint line stays empty; the page still works
    );
    commands.pendingRecoveryUpdates().then(
      (p) => live && (setPending(p), setCheck("done")),
      (e: unknown) => live && setCheck({ err: errText(e) }),
    );
    return () => {
      live = false;
    };
  }, []);
  return (
    <section aria-labelledby="dv-rk">
      <h3 id="dv-rk">Recovery key</h3>
      <div className="dv-rk">
        <span className="dv-rk-t">
          <span className="mono">{mine?.recovery ?? ""}</span>
          <span className="set-note">
            Opens your vaults if you forget your passphrase or lose every device. A new one replaces it in each vault;
            the old one stops working once every vault is updated.
          </span>
        </span>
        <button type="button" className="btn btn-sm" onClick={onRegenerate}>
          Make a new recovery key…
        </button>
      </div>
      {check === "running" && (
        <p role="status" className="set-note">
          Checking your vaults…
        </p>
      )}
      {typeof check === "object" && (
        <p role="alert" className="err small">
          Couldn't check your vaults' recovery keys: {check.err}
        </p>
      )}
      {pending.length > 0 && (
        <ul className="dv-rows" aria-label="Vaults on the old recovery key">
          {pending.map((p) => (
            <li key={p.id}>
              <Icon name="alert" />
              <span className="dv-rn">{p.name}</span>
              <span className="dv-rd dim small">Still on your previous recovery key.</span>
              <UpdateRecovery row={{ vault_id: p.id, name: p.name }} onDone={onUpdated} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
