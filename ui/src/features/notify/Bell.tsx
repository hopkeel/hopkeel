import { useCallback, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../../app/icons";
// oxlint-disable-next-line import/no-unassigned-import -- starts the watchers that post to the panel
import "./sources";
import { Panel } from "./Panel";
import { pending, pendingCount, useNotices } from "./store";
import { TokenChoice } from "../vaults/TokenChoice";

/** Title bar, beside Views: the bell with the count of action items, and its panel. The polite live region holds one
 * line per pending action item, so each new one is announced and notices (and answered items) are not. */
export function Bell() {
  const items = useNotices((s) => s.items);
  const n = pendingCount(items);
  const [right, setRight] = useState<number | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => {
    setRight(null);
    btn.current?.focus();
  }, []);
  return (
    <>
      <button
        ref={btn}
        type="button"
        className="bar-btn bell"
        aria-label={`Notifications, ${n ? `${n} need an answer` : "none need an answer"}`}
        aria-haspopup="dialog"
        aria-expanded={right !== null}
        aria-controls="notif-panel"
        title="Notifications"
        onClick={() =>
          setRight(right === null ? window.innerWidth - (btn.current?.getBoundingClientRect().right ?? 0) : null)
        }
      >
        <Icon name="bell" size={16} />
        {n > 0 && (
          <span className="bell-badge" aria-hidden="true">
            {n}
          </span>
        )}
      </button>
      <div className="sr" role="status" aria-live="polite" aria-relevant="additions">
        {pending(items).map((x) => (
          <p key={x.id}>{`Needs an answer: ${x.source}, ${x.title}`}</p>
        ))}
      </div>
      {/* Out of the bar: it is not one of its actions, and it floats over the panels. */}
      {right !== null && createPortal(<Panel right={right} anchor={btn} onClose={close} />, document.body)}
      <TokenChoice />
    </>
  );
}
