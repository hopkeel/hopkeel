import { useState } from "react";
import { Modal } from "../hosts/common";
import { answerPaste, pastePreview, usePasteAsk, type PasteAsk } from "./pasteGuard";
import "./terminal.css";

/** The multi-line paste warning (Task T). Mounted once in the shell; a new ask remounts it. */
export function PasteDialog() {
  const ask = usePasteAsk((s) => s.ask);
  return ask ? <Ask key={ask.id} ask={ask} /> : null;
}

function Ask({ ask }: Readonly<{ ask: PasteAsk }>) {
  const [remember, setRemember] = useState(false);
  // Read once: the text is held outside the store and does not change while this ask is shown.
  const [preview] = useState(pastePreview);
  const lines = `${ask.n} ${ask.n === 1 ? "line" : "lines"}`;
  const into = ask.panes > 1 ? `${ask.panes} panes` : ask.label;
  return (
    <Modal
      title={`Paste ${lines} into ${into}?`}
      onClose={() => answerPaste(false, false)}
      // Back to the source terminal: the ask may have opened from the palette, which is gone by now.
      finalFocus={() =>
        document.querySelector<HTMLElement>(`[data-pane="${CSS.escape(ask.from)}"] .xterm-helper-textarea`) ?? true
      }
    >
      {ask.prod && (
        <p className="paste-prod">
          <span className="env" data-env="PROD">
            PROD
          </span>
          <span>{ask.panes > 1 ? "A host it goes to is tagged PROD." : "This host is tagged PROD."}</span>
        </p>
      )}
      <pre className="paste-preview">{preview}</pre>
      {!ask.prod && ask.hostId && ask.panes === 1 && (
        <label className="paste-skip">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          Don&apos;t ask again for this host
        </label>
      )}
      <div className="dlg-actions">
        <button className="btn" onClick={() => answerPaste(false, false)}>
          Cancel
        </button>
        <button className="btn btn-primary" onClick={() => answerPaste(true, remember)}>
          Paste {lines}
        </button>
      </div>
    </Modal>
  );
}
