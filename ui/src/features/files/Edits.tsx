import { useEffect } from "react";
import { stopEdit, useEdits } from "./useEdits";

/** The files this view is editing in a local app; closing the view stops them all (their copies go with them). */
export function Edits({ tabId }: { tabId: string }) {
  const all = useEdits((s) => s.rows);
  const rows = Object.entries(all).filter(([, r]) => r.tabId === tabId);
  useEffect(
    () => () =>
      Object.entries(useEdits.getState().rows)
        .filter(([, r]) => r.tabId === tabId)
        .forEach(([k]) => stopEdit(k)),
    [tabId],
  );
  if (!rows.length) return null;
  return (
    <section aria-label="Editing" className="fv-transfers">
      {rows.map(([k, r]) => (
        <div key={k} className="fv-trow fv-erow">
          <span className="fv-tlabel">Editing {r.name}</span>
          <span className="fv-tdetail">{r.note}</span>
          <span className="fv-tacts">
            <button className="fv-tbtn" aria-label={`Stop editing ${r.name}`} onClick={() => stopEdit(k)}>
              Stop
            </button>
          </span>
        </div>
      ))}
    </section>
  );
}
