import { useEffect, useRef, useState } from "react";
import { commands } from "../../bindings";
import { useUi } from "../../state/ui";
import { ChangePassphraseDialog } from "./ChangePassphraseDialog";
import { CommitSigning } from "./CommitSigning";
import { RecoverySection } from "./RecoveryKey";
import { TwoStep } from "./TwoStep";

/** Settings › Security: the vault passphrase, the recovery key, two-step unlock and commit signing. */
export function Security() {
  const [open, setOpen] = useState(false);
  // `n` makes a repeated message a new node in the status region, so it is announced again.
  const [toast, setToastState] = useState<{ text: string; n: number } | null>(null);
  const said = useRef(0);
  const setToast = (text: string | null) => setToastState(text === null ? null : { text, n: ++said.current });
  const [days, setDays] = useState<number | null>(null);
  useEffect(() => {
    let live = true;
    void commands.passphraseAgeDays().then(
      // Keep a value set after a change ("today"): this load may resolve after it.
      (d) => live && setDays((cur) => cur ?? d),
      () => {}, // unknown: the sentence is left out
    );
    return () => {
      live = false;
    };
  }, []);
  // The palette's "Change passphrase…" asks for the dialog: open it (adjusted during render), then clear the request.
  const wanted = useUi((s) => s.settingsFocus === "passphrase");
  if (wanted && !open) setOpen(true);
  useEffect(() => {
    if (wanted) useUi.setState({ settingsFocus: null });
  }, [wanted]);
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToastState(null), 3000);
    return () => clearTimeout(t);
  }, [toast]);
  return (
    <section aria-label="Security settings" className="set-page">
      <h2>Security</h2>
      <div>
        <h3>Passphrase</h3>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Vault passphrase</span>
            <span className="set-note">
              Unlocks this device&apos;s key. Changing it re-seals the key on this device only; your vault and other
              devices are not touched.{days === null ? "" : ` Last changed ${ago(days)}.`}
            </span>
          </div>
          <button className="btn" onClick={() => setOpen(true)}>
            Change passphrase…
          </button>
        </div>
      </div>
      <RecoverySection />
      <TwoStep onToast={setToast} />
      <CommitSigning onToast={setToast} />
      {open && (
        <ChangePassphraseDialog
          onClose={() => setOpen(false)}
          onChanged={() => {
            setOpen(false);
            setToast("Passphrase changed");
            setDays(0);
          }}
        />
      )}
      <div className="set-toast toast" role="status">
        {toast && <span key={toast.n}>{toast.text}</span>}
      </div>
    </section>
  );
}

const ago = (d: number) => (d === 0 ? "today" : d === 1 ? "1 day ago" : `${d} days ago`);
