import { useEffect, useId, useRef, useState } from "react";
import { toAppError } from "../../app/guards";
import { visible } from "../../app/remoteText";
import { commands } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { dropAsk, useStartupAsk, writeText, type StartupAskEntry } from "./run";
import { fillTemplate, parseTemplate, varLabel } from "./template";
import "./run.css";

/** Who set it when history can't name a verified member with confidence. */
export const SOMEONE = "someone else";

/** "A snippet that needs input asks first", and a teammate's Run on connect asks once per version (owner 2026-11-22):
 * a small card over session `sessionId`'s terminal. Skip opens the shell without it; Run types it once. */
export function StartupAsk({ sessionId }: Readonly<{ sessionId: string }>) {
  const ask = useStartupAsk((s) => s.asks[sessionId]);
  return ask ? <AskCard key={ask.backendId} sessionId={sessionId} {...ask} /> : null;
}

/** The pane's terminal input, which takes the keyboard back when the card goes. */
const terminalInput = (sessionId: string) =>
  document.querySelector<HTMLElement>(`[data-pane="${CSS.escape(sessionId)}"] .xterm-helper-textarea`);

function AskCard({ sessionId, hostId, backendId, run }: { sessionId: string } & StartupAskEntry) {
  const id = useId();
  const card = useRef<HTMLFormElement>(null);
  const { vars } = parseTemplate(run.body);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(vars.map((v) => [v.name, v.def ?? ""])),
  );
  const command = fillTemplate(run.body, values);
  // The keyboard comes to the card only from its own pane (or from nowhere): a split pane connecting beside the one
  // being typed in never takes it.
  useEffect(() => {
    const at = document.activeElement;
    const pane = card.current?.closest("[data-pane]");
    if (at && at !== document.body && !pane?.contains(at)) return;
    card.current?.querySelector<HTMLElement>("input, button[type=submit]")?.focus();
  }, []);
  const done = () => {
    dropAsk(sessionId);
    terminalInput(sessionId)?.focus();
  };
  const runIt = () => {
    done();
    void writeText(backendId, command);
  };
  const always = async (version: string) => {
    try {
      await commands.trustRunOnConnect(hostId, version);
    } catch (e) {
      done();
      useSessions
        .getState()
        .applyEvent(sessionId, { type: "Warning", data: `Run on connect didn't run: ${toAppError(e).message}` });
      return;
    }
    runIt();
  };
  return (
    <form
      ref={card}
      role="dialog"
      aria-labelledby={id}
      className="startup-ask"
      onSubmit={(e) => {
        e.preventDefault();
        runIt();
      }}
    >
      <b id={id}>Run on connect: {run.label}</b>
      {run.ask && <p className="startup-by">Set by {run.ask.by ?? SOMEONE}</p>}
      {vars.map((v) => (
        <label key={v.name}>
          {varLabel(v.name)}
          <input
            className="mono"
            value={values[v.name] ?? ""}
            onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}
            // Esc is Skip, as Cancel is in a dialog.
            onKeyDown={(e) => e.key === "Escape" && done()}
          />
        </label>
      ))}
      {/* The whole command as it will be typed, control and invisible characters shown, never hidden. */}
      {run.ask && (
        <pre className="startup-cmd" aria-label="Command">
          {visible(command)}
        </pre>
      )}
      {/* The terminal under the card takes no keys meanwhile (useSession): say so. */}
      <p className="startup-paused" role="status">
        Typing is paused until you choose Run or Skip.
      </p>
      <div className="startup-ask-acts">
        <button type="button" className="btn" onClick={done}>
          Skip
        </button>
        {run.ask && (
          <button type="button" className="btn" onClick={() => void always(run.ask?.version ?? "")}>
            Always run this version
          </button>
        )}
        <button type="submit" className="btn btn-primary">
          Run
        </button>
      </div>
    </form>
  );
}
