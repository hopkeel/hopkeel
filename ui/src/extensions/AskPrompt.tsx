import { useEffect } from "react";
import { notify } from "../features/notify/store";
import { answerAsk } from "./prefs";
import "./extensions.css";

const shown = new Map<string, number>();

/** "Run Docker on prod-db? Allow · Not here", in place of a card or view body until answered for this host (`answer`:
 * its host id, or `LOCAL_ANSWER` for This device). */
export function AskPrompt({ ext, name, label, answer }: { ext: string; name: string; label: string; answer: string }) {
  // The question waits in the notification panel while it is on screen unanswered (the card may be collapsed or hidden).
  useEffect(() => {
    const key = `ask:${ext}:${answer}`;
    // A card and its collapsed summary can show the same question: it leaves with the last of them.
    shown.set(key, (shown.get(key) ?? 0) + 1);
    const id = notify.post({
      key,
      kind: "action",
      title: `Allow ${name} on ${label}?`,
      source: label,
      meta: [name],
      link: { settings: ["extensions", ext] },
      place: `Settings › Extensions › ${name}`,
      actions: [
        { label: "Allow", run: () => answerAsk(ext, answer, true) },
        { label: "Not here", run: () => answerAsk(ext, answer, false) },
      ],
    });
    return () => {
      const n = (shown.get(key) ?? 1) - 1;
      shown.set(key, n);
      if (!n) notify.resolve(id);
    };
  }, [ext, name, label, answer]);
  return (
    <span className="ext-ask">
      <span>{`Run ${name} on ${label}?`}</span>
      <button className="link-btn" onClick={() => answerAsk(ext, answer, true)}>
        Allow
      </button>
      <span aria-hidden="true">·</span>
      <button className="link-btn" onClick={() => answerAsk(ext, answer, false)}>
        Not here
      </button>
    </span>
  );
}
