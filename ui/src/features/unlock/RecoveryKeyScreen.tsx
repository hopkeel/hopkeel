import { useState } from "react";
import { copyText } from "../../app/clipboard";
import "./unlock.css";

export function RecoveryKeyScreen({ recoveryKey, onDone }: { recoveryKey: string; onDone: () => void }) {
  const [ok, setOk] = useState(false);
  const [note, setNote] = useState("");

  // M4 adds clipboard auto-clear; until then the key stays on the clipboard.
  const copy = () =>
    copyText(recoveryKey).then(
      () => setNote("Copied."),
      () => setNote("Copy failed."),
    );
  // Blob download: the dialog plugin's save permission is not granted.
  const save = () => {
    const url = URL.createObjectURL(new Blob([recoveryKey + "\n"], { type: "text/plain" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = "hopkeel-recovery-key.txt";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000); // revoking at once can cancel the download
  };

  return (
    <main className="gate">
      <section className="card" aria-labelledby="rk-h">
        <h1 id="rk-h">Your recovery key</h1>
        <p>This is shown once. Without it and without your passphrase, your data cannot be recovered.</p>
        <pre className="key" aria-label="Recovery key">
          {recoveryKey}
        </pre>
        <div className="row">
          <button className="btn" type="button" onClick={copy}>
            Copy
          </button>
          <button className="btn" type="button" onClick={save}>
            Save to file
          </button>
          <span role="status" aria-live="polite">
            {note}
          </span>
        </div>
        <p>If saving doesn't work, use Copy and paste the key into a password manager.</p>
        <label className="check">
          <input type="checkbox" checked={ok} onChange={(e) => setOk(e.target.checked)} />I stored it somewhere safe
        </label>
        <button className="btn btn-primary" type="button" disabled={!ok} onClick={onDone}>
          Continue
        </button>
      </section>
    </main>
  );
}
