import { useCallback, useRef, useState, type ButtonHTMLAttributes } from "react";

/** Busy: a second `run` while one is pending; it does nothing. */
export const BUSY = Symbol("busy");

/** A save in flight: `saving` while `run`'s work is pending. A second `run` before it settles does nothing and
 * resolves BUSY, so a double click or a second Enter never submits twice. Wrap only the command, not a prompt the
 * user answers first, so the button says Saving… only while the save itself runs. */
export function useSave(): { saving: boolean; run: <T>(work: () => Promise<T>) => Promise<T | typeof BUSY> } {
  const busy = useRef(false);
  const [saving, setSaving] = useState(false);
  const run = useCallback(async <T,>(work: () => Promise<T>): Promise<T | typeof BUSY> => {
    if (busy.current) return BUSY;
    busy.current = true;
    setSaving(true);
    try {
      return await work();
    } finally {
      busy.current = false;
      setSaving(false);
    }
  }, []);
  return { saving, run };
}

/** A form's Save: "Saving…" and disabled while `saving`. */
export function SaveButton({
  saving,
  children = "Save",
  disabled,
  type = "submit",
  className = "btn btn-primary",
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { saving: boolean }) {
  return (
    <button {...rest} type={type} className={className} disabled={saving || disabled}>
      {saving ? "Saving…" : children}
    </button>
  );
}
