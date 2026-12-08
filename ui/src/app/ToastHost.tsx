import { useEffect, type ReactNode } from "react";
import { IconButton } from "./icons";
import { FAIL_MS, OK_MS, clearSaved, dismissToast, useToasts, type Toast } from "./toast";
import "./toast.css";

/** The one toast host, bottom right: the finished toast (`children`) above the save toasts, newest at the bottom.
 * A polite live region that never takes focus; an edit in a form (not the terminal) clears the successes. */
export function ToastHost({ children }: { children?: ReactNode }) {
  const list = useToasts((s) => s.list);
  useEffect(() => {
    const onInput = (e: Event) => {
      if (e.target instanceof Element && e.target.closest(".xterm")) return;
      clearSaved();
    };
    document.addEventListener("input", onInput, true);
    return () => document.removeEventListener("input", onInput, true);
  }, []);
  return (
    <div className="toasts">
      {children}
      <div className="save-toasts" role="status" aria-live="polite">
        {list.map((t) => (
          <ToastRow key={t.id} t={t} />
        ))}
      </div>
    </div>
  );
}

function ToastRow({ t }: { t: Toast }) {
  useEffect(() => {
    const timer = setTimeout(() => dismissToast(t.id), t.failed ? FAIL_MS : OK_MS);
    return () => clearTimeout(timer);
  }, [t]);
  return (
    <div className="save-toast" data-failed={t.failed || undefined}>
      <span>{t.text}</span>
      <IconButton icon="close" label={`Dismiss ${t.text}`} className="st-x" onClick={() => dismissToast(t.id)} />
    </div>
  );
}
