import { useState } from "react";
import { Modal } from "../hosts/common";

/** New folder and Rename: one name inside the current folder. `onSubmit` returns an error to show, or null. */
export function NameDialog({
  title,
  action,
  initial = "",
  onSubmit,
  onClose,
}: {
  title: string;
  action: string;
  initial?: string;
  onSubmit: (name: string) => Promise<string | null>;
  onClose: () => void;
}) {
  const [name, setName] = useState(initial);
  const [err, setErr] = useState<string | null>(null);
  const t = name.trim();
  // A name, not a path: the server would read "/" or ".." as somewhere else.
  const bad = !t || t === "." || t === ".." || t.includes("/");
  return (
    <Modal title={title} onClose={onClose}>
      <form
        className="editor"
        onSubmit={async (e) => {
          e.preventDefault();
          if (bad) return;
          const failed = await onSubmit(t);
          if (failed) setErr(failed);
          else onClose();
        }}
      >
        <label>
          Name
          {/* oxlint-disable-next-line jsx-a11y/no-autofocus -- the dialog exists to take this one value */}
          <input autoFocus value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions fv-dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={bad}>
            {action}
          </button>
        </div>
      </form>
    </Modal>
  );
}
