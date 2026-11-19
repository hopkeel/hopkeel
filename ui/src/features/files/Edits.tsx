import { useEffect, useState } from "react";
import { Confirm } from "../hosts/common";
import { stopEdit, useEdits } from "./useEdits";

/** The files this view is editing in a local app. Stopping, or closing the view, saves what changed first; changes
 * that cannot be saved are asked about (a row left unresolved stays here for when the view opens again). */
export function Edits({ tabId }: { tabId: string }) {
  const all = useEdits((s) => s.rows);
  const rows = Object.entries(all).filter(([, r]) => r.tabId === tabId);
  const [ask, setAsk] = useState<string | null>(null);
  useEffect(
    () => () =>
      Object.entries(useEdits.getState().rows)
        .filter(([, r]) => r.tabId === tabId)
        .forEach(([k]) => void stopEdit(k)),
    [tabId],
  );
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
              <span className="fv-tlabel">Editing {r.name}</span>
              <span className="fv-tdetail">{r.note}</span>
              <span className="fv-tacts">
                <button
                  className="fv-tbtn"
                  aria-label={`Stop editing ${r.name}`}
                  disabled={r.stopping}
                  onClick={() => void stop(k)}
                >
                  {r.stopping ? "saving…" : "Stop"}
                </button>
              </span>
            </div>
          ))}
        </section>
      )}
      {ask && asked && (
        <Confirm
          title={`Discard your unsaved changes to ${asked.name}?`}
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
