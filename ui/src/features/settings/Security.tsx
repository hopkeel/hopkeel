import { useEffect, useState } from "react";
import { useUi } from "../../state/ui";
import { ChangePassphraseDialog } from "./ChangePassphraseDialog";

/** Settings › Security: the vault passphrase. Task 31 adds Two-step unlock below it. */
export function Security() {
  const [open, setOpen] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  // The palette's "Change passphrase…" asks for the dialog: open it (adjusted during render), then clear the request.
  const wanted = useUi((s) => s.settingsFocus === "passphrase");
  if (wanted && !open) setOpen(true);
  useEffect(() => {
    if (wanted) useUi.setState({ settingsFocus: null });
  }, [wanted]);
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 3000);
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
              devices are not touched.
            </span>
          </div>
          <button className="btn" onClick={() => setOpen(true)}>
            Change passphrase…
          </button>
        </div>
      </div>
      {open && (
        <ChangePassphraseDialog
          onClose={() => setOpen(false)}
          onChanged={() => {
            setOpen(false);
            setToast("Passphrase changed");
          }}
        />
      )}
      <div className="set-toast" role="status">
        {toast}
      </div>
    </section>
  );
}
