import { useState } from "react";
import { Modal } from "../common";
import { type EnvRow, type Merged, mergePaste, previewText } from "./envRows";
import { parseEnvText } from "./envText";

/**
 * Paste .env… (P101): .env text in, a live preview of what it adds, updates and seals (the same parse and auto-seal
 * as a paste into a cell), unreadable lines listed by number and left out.
 */
export function EnvPasteDialog({
  rows,
  onAdd,
  onClose,
}: Readonly<{ rows: readonly EnvRow[]; onAdd: (m: Merged) => void; onClose: () => void }>) {
  const [text, setText] = useState("");
  const m = mergePaste(rows, parseEnvText(text));
  const n = m.added + m.updated;
  return (
    <Modal title="Paste .env" onClose={onClose}>
      <form
        className="editor env-paste"
        onSubmit={(e) => {
          e.preventDefault();
          if (n > 0) onAdd(m);
        }}
      >
        <label>
          .env text, one NAME=value per line
          <textarea
            className="mono"
            spellCheck={false}
            // oxlint-disable-next-line jsx-a11y/no-autofocus -- the user just chose Paste .env…
            autoFocus
            rows={8}
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
        </label>
        <p role="status" className="env-preview">
          {previewText(m)}
        </p>
        {m.bad.length > 0 && (
          <ul className="env-badlines" aria-label="Lines that can't be read (not added)">
            {m.bad.map((b) => (
              <li key={b.line}>
                Line {b.line}: {b.reason}
              </li>
            ))}
          </ul>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={n === 0}>
            Add {n} {n === 1 ? "variable" : "variables"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
