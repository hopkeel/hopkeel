import { useId, useState } from "react";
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
  const [busy, setBusy] = useState(false);
  const id = useId();
  const pick = (c: GuacClipboard) => {
    if (c === value || busy) return;
    setBusy(true);
    void onPick(c).finally(() => setBusy(false));
  };
  return (
    <div className="rds-opt">
      <div className="set-text">
        <span className="set-label" id={id}>
          Share the clipboard
        </span>
        <span className="set-note">{NOTES[value]}</span>
      </div>
      <div className="seg" role="radiogroup" aria-labelledby={id}>
        {CHOICES.map(([c, label]) => (
          <button
            key={c}
            type="button"
            role="radio"
            aria-checked={value === c}
            // One Tab stop (A-03): the chosen one.
            tabIndex={value === c ? 0 : -1}
            disabled={busy}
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
