import { useId, useRef, useState } from "react";
import type { GuacClipboard } from "../../bindings";

const CHOICES: readonly [GuacClipboard, string][] = [
  ["Off", "Off"],
  ["ToThisComputer", "To this computer"],
  ["ToRemote", "To the remote"],
  ["Both", "Both ways"],
];
const STEP: Readonly<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

const NOTES: Readonly<Record<GuacClipboard, string>> = {
  Off: "Nothing is shared.",
  ToThisComputer: "Text you copy on the remote desktop can be pasted here. Nothing goes from here to the remote.",
  ToRemote: "Text you copy here can be pasted on the remote desktop. Nothing comes back.",
  Both: "Text you copy here can be pasted on the remote desktop, and the other way round.",
};

/** A server's "Share the clipboard" choice (M3b-R7, G7): which way text passes, one radio group. */
export function ClipboardChoice({
  value,
  onPick,
}: Readonly<{ value: GuacClipboard; onPick: (c: GuacClipboard) => Promise<void> }>) {
  // The pick shows at once; saves go one at a time, the latest last. No option is ever disabled, so the focused one
  // keeps focus while it saves (G7 review M4, A-03).
  const [pending, setPending] = useState<GuacClipboard | null>(null);
  const shown = pending ?? value;
  const saving = useRef(false);
  const queued = useRef<GuacClipboard | null>(null);
  const id = useId();
  const pick = (c: GuacClipboard) => {
    if (c === shown) return;
    setPending(c);
    queued.current = c;
    if (saving.current) return;
    saving.current = true;
    void (async () => {
      for (let c2 = queued.current; c2 !== null; c2 = queued.current) {
        queued.current = null;
        await onPick(c2).catch(() => {});
      }
      saving.current = false;
      setPending(null);
    })();
  };
  return (
    <div className="rds-opt">
      <div className="set-text">
        <span className="set-label" id={id}>
          Share the clipboard
        </span>
        <span className="set-note">{NOTES[shown]}</span>
      </div>
      <div className="seg" role="radiogroup" aria-labelledby={id}>
        {CHOICES.map(([c, label]) => (
          <button
            key={c}
            type="button"
            role="radio"
            aria-checked={shown === c}
            // One Tab stop (A-03): the chosen one.
            tabIndex={shown === c ? 0 : -1}
            data-pick={c}
            onClick={() => pick(c)}
            onKeyDown={(e) => {
              const step = STEP[e.key];
              if (!step) return;
              e.preventDefault();
              const at = CHOICES.findIndex(([x]) => x === c);
              const next = CHOICES[(at + step + CHOICES.length) % CHOICES.length]?.[0] ?? c;
              pick(next);
              e.currentTarget.parentElement?.querySelector<HTMLElement>(`[data-pick="${next}"]`)?.focus();
            }}
          >
            {label}
          </button>
        ))}
      </div>
    </div>
  );
}
