import { useState } from "react";
import { Modal } from "../hosts/common";

const WHO = ["Owner", "Group", "Other"] as const;
const WHAT = [
  ["read", 4, "r"],
  ["write", 2, "w"],
  ["execute", 1, "x"],
] as const;
const bit = (w: number, v: number) => v << (3 * (2 - w));

/** 0o44 → "044": three digits at least, so a mode below 0o100 is still valid in the field. */
const octalOf = (m: number) => m.toString(8).padStart(3, "0");
/** 0o755 → "rwxr-xr-x" (the permission bits only). */
export const modeText = (mode: number) =>
  WHO.map((_, w) => WHAT.map(([, v, c]) => (mode & bit(w, v) ? c : "-")).join("")).join("");

/** Permissions…: an rwx grid for owner, group and other, and the octal field, kept in sync. Special bits are kept. */
export function ChmodDialog({
  name,
  mode: start,
  onApply,
  onClose,
}: {
  name: string;
  mode: number;
  onApply: (mode: number) => Promise<string | null>;
  onClose: () => void;
}) {
  const [mode, setMode] = useState(start & 0o7777);
  const [octal, setOctal] = useState(octalOf(mode));
  const [err, setErr] = useState<string | null>(null);
  const set = (m: number) => {
    setMode(m);
    setOctal(octalOf(m));
  };
  const valid = /^[0-7]{3,4}$/.test(octal);
  return (
    <Modal title={`Permissions: ${name}`} onClose={onClose}>
      <form
        className="editor"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!valid) return;
          const failed = await onApply(mode);
          if (failed) setErr(failed);
          else onClose();
        }}
      >
        <table className="fv-chmod">
          <thead>
            <tr>
              <th>
                <span className="sr">Who</span>
              </th>
              {WHAT.map(([what]) => (
                <th key={what}>{what[0]?.toUpperCase() + what.slice(1)}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {WHO.map((who, w) => (
              <tr key={who}>
                <th scope="row">{who}</th>
                {WHAT.map(([what, v]) => (
                  <td key={what}>
                    <input
                      type="checkbox"
                      aria-label={`${who} ${what}`}
                      checked={(mode & bit(w, v)) !== 0}
                      onChange={() => set(mode ^ bit(w, v))}
                    />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
        <label>
          Octal
          <input
            className="mono"
            value={octal}
            inputMode="numeric"
            maxLength={4}
            aria-invalid={!valid}
            onChange={(e) => {
              setOctal(e.target.value);
              if (/^[0-7]{3,4}$/.test(e.target.value)) setMode(parseInt(e.target.value, 8));
            }}
          />
        </label>
        <p className="dim mono">{modeText(mode)}</p>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions fv-dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={!valid}>
            Apply
          </button>
        </div>
      </form>
    </Modal>
  );
}
