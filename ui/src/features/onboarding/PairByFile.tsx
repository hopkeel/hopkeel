import type { PairingFileRefusal } from "../../bindings";

/** "14:42": a Unix time as this computer's clock shows it. */
export function clock(unix: number): string {
  const d = new Date(unix * 1000);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

/** The pairing file's own name, from the path the dialog gave. */
export const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

export const NOTHING_TRUSTED = "Nothing was trusted on this computer.";

/** Open pairing file (board PairByFile 5): the checks it passed, then the words to compare. Nothing is trusted until
 * They match, which confirms the approver shown (the same step as the repository's reverse check). */
export function OpenedFile({
  file,
  name,
  until,
  words,
  busy,
  err,
  onCancel,
  onMatch,
}: Readonly<{
  file: string;
  name: string;
  until: number;
  words: readonly string[];
  busy: boolean;
  err?: string;
  onCancel: () => void;
  onMatch: () => void;
}>) {
  return (
    <section className="card pair-card" aria-labelledby="pair-file-h">
      <h1 id="pair-file-h">Open pairing file</h1>
      <p className="mono">{file}</p>
      <ul className="pair-checks" aria-label="Checks">
        <li>Made for this computer's request</li>
        <li>Signed by {name}, one of your devices</li>
        <li>Still valid, until {clock(until)}</li>
      </ul>
      <p>Do these words match {name}'s screen?</p>
      <span className="pair-words mono" aria-label="Words to compare">
        {words.join(" · ")}
      </span>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="row pair-end">
        <button className="btn" type="button" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
        <button className="btn btn-primary" type="button" disabled={busy} onClick={onMatch}>
          They match
        </button>
      </div>
    </section>
  );
}

const REFUSED: Record<PairingFileRefusal, { t: string; line: (approver: string, until: string) => string }> = {
  other_computer: {
    t: "This pairing file is for another computer",
    line: (a) => `It was saved for a different pairing request. On ${a}, save a new pairing file for this computer.`,
  },
  expired: {
    t: "This pairing file has expired",
    line: (a, until) => `It worked until ${until}. Show a new code here, then save a new file on ${a}.`,
  },
  changed: {
    t: "This pairing file was changed",
    line: (a) => `It doesn't match what ${a} signed. Don't use it. Save a new one on ${a}.`,
  },
};

/** A refused pairing file (board PairByFile 6): why, what to do, and that nothing was trusted. A refused file names no
 * device (nothing in it is believed), so the line says "your other device". */
export function RefusedFile({
  why,
  until,
  onBack,
  onNewCode,
}: Readonly<{ why: PairingFileRefusal; until: number | null; onBack: () => void; onNewCode?: () => void }>) {
  const r = REFUSED[why];
  return (
    <section className="card pair-card" aria-labelledby="pair-refused-h">
      <h1 id="pair-refused-h">{r.t}</h1>
      <p role="alert">
        {r.line("your other device", until === null ? "it expired" : clock(until))} {NOTHING_TRUSTED}
      </p>
      <div className="row">
        {why === "expired" && onNewCode && (
          <button className="btn btn-primary" type="button" onClick={onNewCode}>
            Show a new code
          </button>
        )}
        <button className="btn" type="button" onClick={onBack}>
          Back
        </button>
      </div>
    </section>
  );
}
