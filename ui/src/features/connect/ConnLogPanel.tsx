import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { LogEntry } from "../../state/sessions";

const pad = (n: number, w = 2) => String(n).padStart(w, "0");
/** Local wall-clock time with milliseconds, e.g. 10:02:04.112. */
export const stamp = (ms: number) => {
  const d = new Date(ms);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
};

/** The log as plain text, one timestamped line per step: what Copy puts on the clipboard. */
export const logText = (log: readonly LogEntry[], start: number) =>
  log.map((l) => `${stamp(start + l.at_ms)}  ${l.text}`).join("\n");

/** The connection log side panel (Connecting board): this attempt only, in memory, never persisted. */
export function ConnLogPanel({
  id,
  title,
  log,
  start,
  onClose,
}: {
  id: string;
  title: string;
  log: readonly LogEntry[];
  start: number;
  onClose: () => void;
}) {
  const body = useRef<HTMLDivElement>(null);
  const [note, setNote] = useState<string | null>(null);
  // Opening moves focus into the log, so Esc (handled here, never on the window) closes it.
  useEffect(() => body.current?.focus(), []);
  // Focus goes back to the toggle that opened the panel, else to the terminal under it, never to <body>.
  const close = () => {
    const toggle = document.querySelector<HTMLElement>(`[aria-controls="${id}"]`);
    const term = body.current?.closest(".tv-body")?.querySelector<HTMLElement>(".xterm-helper-textarea");
    onClose();
    (toggle ?? term)?.focus();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    close();
  };
  const copy = () => {
    const done = (n: string) => setNote(n);
    if (!navigator.clipboard) return done("Copy failed.");
    navigator.clipboard.writeText(logText(log, start)).then(
      () => done("Copied."),
      () => done("Copy failed."),
    );
  };
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- Esc closes the panel from any control inside it (bubbled), not from the window
    <section id={id} className="clog" aria-label="Connection log" onKeyDown={onKeyDown}>
      <div className="clog-head">
        <span className="clog-title">Connection log</span>
        <span className="clog-sub">{title} · this attempt</span>
        <span className="clog-grow" />
        <span className="clog-note" role="status">
          {note}
        </span>
        <button type="button" className="clog-btn" aria-label="Copy log" title="Copy log" onClick={copy}>
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            <rect x="4.5" y="4.5" width="8" height="8" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
            <path
              d="M9.5 4.5V2.8c0-.7-.6-1.3-1.3-1.3H2.8c-.7 0-1.3.6-1.3 1.3v5.4c0 .7.6 1.3 1.3 1.3h1.7"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.3"
            />
          </svg>
        </button>
        <button type="button" className="clog-btn" aria-label="Close log" title="Close log" onClick={close}>
          ×
        </button>
      </div>
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- a scrollable log must be reachable to scroll by keyboard */}
      <div ref={body} className="clog-body" role="log" tabIndex={0} aria-label={`Connection log for ${title}`}>
        {log.length === 0 && <span className="clog-empty">No steps yet.</span>}
        {log.map((l, i) => (
          // Append-only for an attempt (a reconnect replaces the list), so the position is the line's identity.
          <span key={`${i}-${l.at_ms}`} className="clog-line" data-level={l.level}>
            <span className="clog-t">{stamp(start + l.at_ms)} </span> {l.text}
          </span>
        ))}
      </div>
      <div className="clog-foot">Secrets are never logged. Kept for this session only; Copy for a bug report.</div>
    </section>
  );
}
