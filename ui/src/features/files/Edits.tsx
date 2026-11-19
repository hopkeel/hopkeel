import { useState } from "react";
import { Confirm } from "../hosts/common";
import { IconButton } from "../../app/icons";
import { stopEdit, useEdits } from "./useEdits";
import { remoteText } from "../../app/remoteText";

/** The files this tab is editing in a local app. Stopping, or closing the view (see `useEdits`, P52), saves what
 * changed first; changes that cannot be saved are asked about (a row left unresolved stays here for when the view
 * opens again). Unmounting this list ends nothing: edits live in the store. */
export function Edits({ tabId }: { tabId: string }) {
  const all = useEdits((s) => s.rows);
  const rows = Object.entries(all).filter(([, r]) => r.tabId === tabId);
  const [ask, setAsk] = useState<string | null>(null);
  const stop = async (k: string) => {
    if ((await stopEdit(k)) === "unsaved") setAsk(k);
  };
  const asked = ask ? all[ask] : undefined;
  return (
    <>
      {rows.length > 0 && (
        <section aria-label="Editing" className="fv-transfers">
          {rows.map(([k, r]) => (
            <div key={k} className="fv-trow fv-erow">
              <span className="fv-tlabel">Editing {remoteText(r.name)}</span>
              <span className="fv-tdetail">
                {[r.stopping ? "saving…" : "", remoteText(r.note)].filter(Boolean).join(" · ")}
              </span>
              <span className="fv-tacts">
                <IconButton
                  icon="stop"
                  label={`Stop editing ${remoteText(r.name)}`}
                  disabled={r.stopping}
                  onClick={() => void stop(k)}
                />
              </span>
            </div>
          ))}
        </section>
      )}
      {ask && asked && (
        <Confirm
          actionsClass="fv-dlg-actions"
          title={`Discard your unsaved changes to ${remoteText(asked.name)}?`}
          body={asked.note}
          action="Discard"
          cancel="Keep editing"
          onConfirm={async () => {
            const r = await stopEdit(ask, true);
            return r === "ok" ? null : r;
          }}
          onClose={() => setAsk(null)}
        />
      )}
    </>
  );
}
