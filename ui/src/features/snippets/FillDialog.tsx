import { Dialog } from "@base-ui/react/dialog";
import { useState } from "react";
import { DIALOG_MODAL } from "../prompts/dialog";
import "../prompts/prompts.css";
import { useFill, writeText } from "./run";
import { fillTemplate, parseTemplate, varLabel } from "./template";

/** Mounted once in the shell: asks for a pending snippet's variables, then writes it. */
export function FillHost() {
  const pending = useFill((s) => s.pending[0]);
  return pending ? <FillDialog key={pending.snippet.id + pending.backendId} {...pending} /> : null;
}

function FillDialog({ snippet, backendId }: { snippet: { label: string; body: string }; backendId: string }) {
  const { vars } = parseTemplate(snippet.body);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(vars.map((v) => [v.name, v.def ?? ""])),
  );
  const close = () => useFill.setState((f) => ({ pending: f.pending.slice(1) }));
  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg" aria-label={`Run ${snippet.label}`}>
          <Dialog.Title>{snippet.label}</Dialog.Title>
          <form
            className="editor"
            onSubmit={(e) => {
              e.preventDefault();
              void writeText(backendId, fillTemplate(snippet.body, values));
              close();
            }}
          >
            {vars.map((v) => (
              <label key={v.name}>
                {varLabel(v.name)}
                <input
                  value={values[v.name] ?? ""}
                  onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}
                />
              </label>
            ))}
            <div className="dlg-actions">
              <button type="button" className="btn" onClick={close}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary">
                Run
              </button>
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
