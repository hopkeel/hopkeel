import type { HostSummary } from "../bindings";
import { answerAsk } from "./prefs";
import "./extensions.css";

/** "Run Docker on prod-db? Allow · Not here", in place of a card or view body until answered for this host. */
export function AskPrompt({ ext, name, host }: { ext: string; name: string; host: HostSummary }) {
  return (
    <span className="ext-ask">
      <span>{`Run ${name} on ${host.label}?`}</span>
      <button className="link-btn" onClick={() => answerAsk(ext, host.id, true)}>
        Allow
      </button>
      <span aria-hidden="true">·</span>
      <button className="link-btn" onClick={() => answerAsk(ext, host.id, false)}>
        Not here
      </button>
    </span>
  );
}
