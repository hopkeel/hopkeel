import { answerAsk } from "./prefs";
import "./extensions.css";

/** "Run Docker on prod-db? Allow · Not here", in place of a card or view body until answered for this host (`answer`:
 * its host id, or `LOCAL_ANSWER` for This device). */
export function AskPrompt({ ext, name, label, answer }: { ext: string; name: string; label: string; answer: string }) {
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
