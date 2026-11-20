import type { ReactNode } from "react";
import { useHosts } from "../../state/hosts";
import { setSetting, useSettings, type Settings } from "../../state/tabs";

type Flag = "pasteAsk" | "copyOnSelect" | "rightClickPaste" | "ligatures";
const ROWS: readonly [Flag, string, ReactNode][] = [
  [
    "pasteAsk",
    "Ask before pasting multiple lines",
    "Text with a line break or a control character (other than Tab) can run as soon as it lands. A host tagged PROD always asks.",
  ],
  [
    "copyOnSelect",
    "Copy selected text automatically",
    "Copies what you select in a terminal as you release the mouse.",
  ],
  [
    "rightClickPaste",
    "Right-click pastes",
    "Right-click in a terminal pastes. Shift+right-click still opens the terminal's menu.",
  ],
  [
    "ligatures",
    "Font ligatures",
    <>
      Draws sequences such as <code>=&gt;</code> and <code>!=</code> as one symbol where the font has one. Windows may
      ask once for permission to read installed fonts.
    </>,
  ],
];

/** Settings › Terminal's input switches (Task T), and the hosts whose multi-line pastes no longer ask. */
export function TerminalInput() {
  return (
    <>
      {ROWS.map(([flag, label, note]) => (
        <Row key={flag} flag={flag} label={label} note={note} />
      ))}
    </>
  );
}

function Row({ flag, label, note }: Readonly<{ flag: Flag; label: string; note: ReactNode }>) {
  const on = useSettings((s) => s[flag]);
  const flip = () => {
    const patch: Partial<Settings> = {};
    patch[flag] = !on;
    setSetting(patch);
  };
  return (
    <div className={flag === "pasteAsk" ? "set-row set-row-top" : "set-row"}>
      <div className="set-text">
        <span className="set-label">{label}</span>
        <span className="set-note">{note}</span>
        {flag === "pasteAsk" && <PasteSkips />}
      </div>
      <button className="set-switch" role="switch" aria-checked={on} aria-label={label} onClick={flip} />
    </div>
  );
}

function PasteSkips() {
  const skip = useSettings((s) => s.pasteSkip);
  const hosts = useHosts((s) => s.hosts);
  const loaded = useHosts((s) => s.loaded);
  if (!skip.length) return null;
  return (
    <ul className="set-skips" aria-label="Hosts that paste without asking">
      {skip.map((id) => {
        // Missing from a loaded list: deleted. Before it loads (the vault locked), nothing is known yet.
        const label =
          hosts.find((h) => h.id === id)?.label ?? (loaded ? "Deleted host" : "Unknown host (vault locked)");
        return (
          <li key={id}>
            <span>{label}</span>
            <button
              className="btn btn-sm"
              aria-label={`Remove ${label}`}
              onClick={() => setSetting({ pasteSkip: skip.filter((x) => x !== id) })}
            >
              Remove
            </button>
          </li>
        );
      })}
    </ul>
  );
}
