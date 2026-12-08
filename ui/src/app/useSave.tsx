import { useCallback, useRef, useState, type ButtonHTMLAttributes } from "react";

/** A save in flight: `saving` while `run`'s work is pending. A second `run` before it settles does nothing, so a
 * double click or a second Enter never submits twice. */
export function useSave(): { saving: boolean; run: (work: () => Promise<unknown>) => Promise<void> } {
  const busy = useRef(false);
  const [saving, setSaving] = useState(false);
  const run = useCallback(async (work: () => Promise<unknown>) => {
    if (busy.current) return;
    busy.current = true;
    setSaving(true);
    try {
      await work();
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
