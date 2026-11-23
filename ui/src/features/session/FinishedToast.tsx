import { useEffect } from "react";
import { hasTab, useSessions } from "../../state/sessions";
import { markRead } from "../notify/store";
import { TAB_CLOSED, showTab, useFinishedToast } from "./finished";
import "./session.css";

const SHOWN_MS = 10_000;

/** The latest finished notice, bottom right, with Show; it leaves after 10 s (the bell keeps the same entry). */
export function FinishedToast() {
  const t = useFinishedToast((s) => s.toast);
  const open = useSessions((s) => (t ? hasTab(s.sessions, t.tab) : false));
  useEffect(() => {
    if (!t) return;
    const timer = setTimeout(() => useFinishedToast.setState({ toast: null }), SHOWN_MS);
    return () => clearTimeout(timer);
  }, [t]);
  if (!t) return null;
  return (
    <div className="fin-toast" role="status" aria-labelledby="fin-toast-title">
      <b id="fin-toast-title">{t.title}</b>
      <span>{open ? `${t.body}.` : TAB_CLOSED}</span>
      {open && (
        <button
          type="button"
          className="fin-show"
          aria-label={`Show ${t.place}`}
          onClick={() => {
            useFinishedToast.setState({ toast: null });
            // The bell's entry is the same notice: seen now.
            markRead(t.notice);
            showTab(t.tab, t.pane);
          }}
        >
          Show
        </button>
      )}
    </div>
  );
}
