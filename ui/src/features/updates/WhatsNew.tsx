import { Dialog } from "@base-ui/react/dialog";
import { Fragment } from "react";
import { DIALOG_MODAL } from "../prompts/dialog";
import { longDate } from "./changelog";
import { Notes } from "./Notes";
import { closeWhatsNew, useWhatsNew } from "./whatsNewState";
import "../prompts/prompts.css";
import "./updates.css";

/**
 * What's new (board WhatsNew): on the first launch after an update, every version since the one last run, newest
 * first; from Settings › About, this version and the earlier ones. The notes are CHANGELOG.md, built in.
 */
export function WhatsNew() {
  const view = useWhatsNew((s) => s.view);
  if (!view) return null;
  const launch = view.mode === "launch";
  return (
    <Dialog.Root open modal={DIALOG_MODAL} onOpenChange={(o) => !o && closeWhatsNew()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg wn-dlg">
          <Dialog.Title>{launch ? "What's new in Hopkeel" : `What's new in Hopkeel ${APP_VERSION}`}</Dialog.Title>
          {(!launch || view.since) && (
            <Dialog.Description>
              {launch
                ? `Since you last opened Hopkeel, on ${view.since}.`
                : "This version first, then the earlier ones below it."}
            </Dialog.Description>
          )}
          <div className="wn-notes notes">
            {view.releases.map((r) => (
              <Fragment key={r.version}>
                <h3>
                  {r.version}
                  {r.date && <span>{longDate(r.date)}</span>}
                </h3>
                <Notes md={r.notes} />
              </Fragment>
            ))}
          </div>
          <div className="dlg-actions">
            {launch && <span className="wn-hint">Open it again from Settings › About › What's new.</span>}
            <Dialog.Close className="btn btn-primary">Close</Dialog.Close>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
