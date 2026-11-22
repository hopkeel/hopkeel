import { useEffect, useId, useRef, useState } from "react";
import type { SnippetDto } from "../../bindings";
import { dropAsk, useStartupAsk, writeText } from "./run";
import { fillTemplate, parseTemplate } from "./template";
import "./run.css";

/** "A snippet that needs input asks first": a small card over session `sessionId`'s terminal while its Run on connect
 * snippet waits for its blanks. Skip opens the shell without it; Run types it once. */
export function StartupAsk({ sessionId }: Readonly<{ sessionId: string }>) {
  const ask = useStartupAsk((s) => s.asks[sessionId]);
  return ask ? <AskCard key={ask.backendId} sessionId={sessionId} {...ask} /> : null;
}

function AskCard({ sessionId, snippet, backendId }: { sessionId: string; snippet: SnippetDto; backendId: string }) {
  const id = useId();
  const first = useRef<HTMLInputElement>(null);
  const { vars } = parseTemplate(snippet.body);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(vars.map((v) => [v.name, v.def ?? ""])),
  );
  // Asks before anything is typed into the shell, so the blank takes the keyboard.
  useEffect(() => first.current?.focus(), []);
  return (
    <form
      role="dialog"
      aria-labelledby={id}
      className="startup-ask"
      onSubmit={(e) => {
        e.preventDefault();
        dropAsk(sessionId);
        void writeText(backendId, fillTemplate(snippet.body, values));
      }}
    >
      <b id={id}>Run on connect: {snippet.label}</b>
      {vars.map((v, i) => (
        <label key={v.name}>
          {v.name}
          <input
            ref={i === 0 ? first : undefined}
            className="mono"
            value={values[v.name] ?? ""}
            onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}
            // Esc is Skip, as Cancel is in a dialog.
            onKeyDown={(e) => e.key === "Escape" && dropAsk(sessionId)}
          />
        </label>
      ))}
      <div className="startup-ask-acts">
        <button type="button" className="btn" onClick={() => dropAsk(sessionId)}>
          Skip
        </button>
        <button type="submit" className="btn btn-primary">
          Run
        </button>
      </div>
    </form>
  );
}
