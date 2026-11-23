import { useState } from "react";
import { IconButton } from "../../app/icons";
import { setSetting, useSettings } from "../../state/tabs";
import {
  COLOUR_HEX,
  COLOUR_NAME,
  HIGHLIGHT_COLOURS,
  SLOW_NOTE,
  UNAVAILABLE_NOTE,
  WORD_NOTE,
  addRule,
  removeRule,
  setRuleOn,
  useHighlights,
  type HighlightColour,
} from "../session/highlight";
import { askNoticePermission } from "../session/finished";
import "../session/session.css";

const FINISHED_LABEL = "Tell me when a long command finishes in a tab I'm not looking at";

/** Settings › Terminal: Highlighting (word or /pattern/, colour, switch) and the command-finished notice (Task 21). */
export function Highlighting() {
  const rules = useHighlights((s) => s.rules);
  const unavailable = useHighlights((s) => !!s.unavailable);
  const finished = useSettings((s) => s.finishedNotices);
  const [pattern, setPattern] = useState("");
  const [colour, setColour] = useState<HighlightColour>("red");
  const [error, setError] = useState<string | null>(null);
  const add = () => {
    const why = addRule(pattern, colour);
    setError(why);
    if (!why) setPattern("");
  };
  return (
    <>
      <div>
        <h3>Highlighting</h3>
        <p className="set-note">Words or /patterns/ to colour in every terminal on this device.</p>
        {unavailable && rules.some((r) => r.pattern.startsWith("/")) && (
          <p className="hl-note" role="status">
            {UNAVAILABLE_NOTE}
          </p>
        )}
        {rules.length > 0 && (
          <ul className="hl-list" aria-label="Highlights">
            {rules.map((r) => (
              <li key={r.id} className="hl-row">
                <span className="hl-sw" style={{ background: COLOUR_HEX[r.colour] }} aria-hidden="true" />
                <code>{r.pattern}</code>
                <span className="hl-note">{r.off === "slow" ? SLOW_NOTE : ""}</span>
                <IconButton icon="remove" label={`Remove ${r.pattern}`} onClick={() => removeRule(r.id)} />
                <button
                  className="set-switch"
                  role="switch"
                  aria-checked={r.enabled}
                  aria-label={`${r.pattern}, ${COLOUR_NAME[r.colour].toLowerCase()}`}
                  onClick={() => setRuleOn(r.id, !r.enabled)}
                />
              </li>
            ))}
          </ul>
        )}
        <form
          className="hl-add"
          onSubmit={(e) => {
            e.preventDefault();
            add();
          }}
        >
          <input
            className="set-input"
            aria-label="Word or /pattern/"
            placeholder="Word or /pattern/"
            value={pattern}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? "hl-err hl-how" : "hl-how"}
            onChange={(e) => {
              setPattern(e.target.value);
              setError(null);
            }}
          />
          <select
            className="ext-inp ext-select"
            aria-label="Colour"
            value={colour}
            onChange={(e) => setColour(HIGHLIGHT_COLOURS.find((c) => c === e.target.value) ?? "red")}
          >
            {HIGHLIGHT_COLOURS.map((c) => (
              <option key={c} value={c}>
                {COLOUR_NAME[c]}
              </option>
            ))}
          </select>
          <button type="submit" className="hl-add-btn">
            Add a highlight
          </button>
          {error && (
            <p className="hl-err" id="hl-err" role="alert">
              {error}
            </p>
          )}
          <p className="set-note hl-how" id="hl-how">
            {WORD_NOTE}
          </p>
        </form>
      </div>
      <div>
        <h3>When a command finishes</h3>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">{FINISHED_LABEL}</span>
            <span className="set-note">Commands that ran at least 10 seconds.</span>
          </div>
          <button
            className="set-switch"
            role="switch"
            aria-checked={finished}
            aria-label={FINISHED_LABEL}
            onClick={() => {
              // Turning it on is the gesture that may ask for desktop notifications (never on start).
              if (!finished) askNoticePermission();
              setSetting({ finishedNotices: !finished });
            }}
          />
        </div>
      </div>
    </>
  );
}
