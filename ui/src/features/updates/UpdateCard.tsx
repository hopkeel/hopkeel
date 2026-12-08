import type { ReactNode } from "react";
import { Icon } from "../../app/icons";
import { remoteText } from "../../app/remoteText";
import { useSessions } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { useEdits } from "../files/useEdits";
import { Notes } from "./Notes";
import { install, later, useUpdates, type InstallStep } from "./updates";
import "./updates.css";

/**
 * "Hopkeel X is ready" (board UpdateReady), bottom right in the toast host until the person chooses: Later hides it
 * for that version, Install and restart is the only way anything installs. While it installs, it shows the steps.
 */
export function UpdateCard() {
  const found = useUpdates((s) => s.found);
  const hidden = useUpdates((s) => s.later);
  const installing = useUpdates((s) => s.installing);
  const error = useUpdates((s) => s.installError);
  // Tabs come back after the restart only when Restore open tabs is on; otherwise the card says nothing about them.
  const restoreTabs = useSettings((s) => s.restoreTabs);
  // The restart would lose unsaved work: an editor with changes, or a file being edited in a local app.
  const dirty = useUi((s) => s.editorDirty);
  const edit = useEdits((s) => Object.values(s.rows)[0]?.name ?? null);
  const unsaved = dirty ?? (edit === null ? null : remoteText(edit));
  const live = useSessions((s) => Object.values(s.sessions).some((x) => x.state === "up" || x.state === "connecting"));
  if (found?.kind !== "Ready" || (hidden === found.version && !installing)) return null;
  const v = found.version;
  return (
    <section className="upd-card" aria-labelledby="upd-title">
      {installing ? (
        <>
          <h2 id="upd-title">Installing Hopkeel {v}</h2>
          <Steps at={installing} />
        </>
      ) : (
        <>
          <h2 id="upd-title">Hopkeel {v} is ready</h2>
          {found.notes.trim() && (
            <>
              <p>You have {APP_VERSION}. Here's what changes:</p>
              <div className="upd-notes notes">
                <Notes md={found.notes} />
              </div>
            </>
          )}
          <p className="upd-small">
            Nothing installs until you choose Install and restart.
            {live && " Open sessions will close."}
            {restoreTabs && " Open tabs reconnect after the restart."}
          </p>
          {unsaved !== null && <p className="upd-err">Save or close {unsaved} first.</p>}
          {error && (
            <p role="alert" className="upd-err">
              {error}
            </p>
          )}
          <div className="dlg-actions">
            <button className="btn" onClick={() => later(v)}>
              Later
            </button>
            <button className="btn btn-primary" disabled={unsaved !== null} onClick={() => void install()}>
              Install and restart
            </button>
          </div>
        </>
      )}
    </section>
  );
}

function Steps({ at }: { readonly at: InstallStep }) {
  const got = at.step !== "downloading";
  return (
    <ol className="upd-steps">
      <Step done={got} label={got ? "Downloaded" : "Downloading"}>
        {at.step === "downloading" && at.percent !== null && (
          <progress className="upd-bar" max={100} value={at.percent} aria-label="Download" />
        )}
      </Step>
      <Step done={got} label={got ? "Checked the signature" : "Checking the signature"} />
      <Step done={false} label="Restarting" />
    </ol>
  );
}

function Step({ done, label, children }: { done: boolean; label: string; children?: ReactNode }) {
  return (
    <li>
      {done ? <Icon name="check" className="upd-ok" /> : <span className="upd-pend" aria-hidden="true" />}
      <div>
        <span>{label}</span>
        {children}
      </div>
    </li>
  );
}
