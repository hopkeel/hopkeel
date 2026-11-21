import { useEffect } from "react";
import { notify } from "../features/notify/store";
import { answerAsk } from "./prefs";
import "./extensions.css";

/** "Run Docker on prod-db? Allow · Not here", in place of a card or view body until answered for this host (`answer`:
 * its host id, or `LOCAL_ANSWER` for This device). */
export function AskPrompt({ ext, name, label, answer }: { ext: string; name: string; label: string; answer: string }) {
  // The question also waits in the notification panel. Unmounting (a tab switch, a collapsed card) does not answer it:
  // it leaves on the answer, or when the extension stops asking (features/notify/sources.ts).
  useEffect(() => {
    notify.post({
      key: `ask:${ext}:${answer}`,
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
