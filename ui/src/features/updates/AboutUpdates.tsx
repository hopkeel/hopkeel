import { useEffect, useState } from "react";
import { IS_MAC, IS_WINDOWS } from "../../app/platform";
import { checkNow, install, unsavedText, useUnsaved, useUpdates } from "./updates";
import { openWhatsNew } from "./whatsNewState";

const OS = IS_MAC ? "macOS" : IS_WINDOWS ? "Windows" : "Linux";

/** "today at 09:14", "on 7 December at 09:14", or "just now" within the minute. */
export function checkedWhen(at: number, now: number): string {
  if (now - at < 60_000) return "Checked just now.";
  const d = new Date(at);
  const time = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  const today = new Date(now).toDateString() === d.toDateString();
  const day = today ? "today" : `on ${d.getDate()} ${d.toLocaleString("en-GB", { month: "long" })}`;
  return `Last checked ${day} at ${time}.`;
}

/** Settings › About (board UpdateReady): the version, a waiting update, What's new and Check for updates. */
export function AboutUpdates() {
  const found = useUpdates((s) => s.found);
  const checkedAt = useUpdates((s) => s.checkedAt);
  const checking = useUpdates((s) => s.checking);
  const checkError = useUpdates((s) => s.checkError);
  const installing = useUpdates((s) => s.installing);
  const installError = useUpdates((s) => s.installError);
  const unsaved = useUnsaved();
  const notSetUp = found?.kind === "NotSetUp";
  // "Checked just now" turns into "Last checked today at …" while the page stays open.
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);
  return (
    <div className="upd-about">
      <div className="set-row">
        <div className="set-text">
          <span className="set-label">Hopkeel {APP_VERSION}</span>
          <span className="set-note">{OS}</span>
        </div>
        <span />
      </div>
      {found?.kind === "Ready" ? (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Hopkeel {found.version} is ready</span>
            <span className="set-note">Checked at launch and once a day.</span>
            {installError && (
              <span role="alert" className="set-note upd-err">
                {installError}
              </span>
            )}
            {unsaved !== null && !installing && <span className="set-note upd-err">{unsavedText(unsaved)}</span>}
          </div>
          <button
            className="btn btn-primary"
            disabled={!!installing || unsaved !== null}
            onClick={() => void install()}
          >
            {installing ? "Installing…" : "Install and restart"}
          </button>
        </div>
      ) : found?.kind === "UpToDate" ? (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Hopkeel {APP_VERSION} is the newest version</span>
            <span className="set-note">Checked at launch and once a day.</span>
          </div>
          <span />
        </div>
      ) : notSetUp ? (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Updates</span>
            <span className="set-note">{found.message}</span>
          </div>
          <span />
        </div>
      ) : null}
      <div className="set-row">
        <div className="set-text">
          <span className="set-label">What's new</span>
          <span className="set-note">What changed in each version.</span>
        </div>
        <button className="btn" onClick={openWhatsNew}>
          What's new
        </button>
      </div>
      {!notSetUp && (
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Check for updates</span>
            <span className="set-note">
              {checking
                ? "Checking…"
                : checkedAt !== null
                  ? checkedWhen(checkedAt, Math.max(now, checkedAt))
                  : "Not checked yet."}
            </span>
            {checkError && !checking && (
              <span role="alert" className="set-note upd-err">
                Couldn't check: {checkError}
              </span>
            )}
          </div>
          <button className="btn" disabled={checking || !!installing} onClick={() => void checkNow(true)}>
            Check now
          </button>
        </div>
      )}
    </div>
  );
}
