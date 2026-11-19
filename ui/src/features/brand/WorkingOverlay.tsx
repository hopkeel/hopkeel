import { useDelayedBusy } from "../../app/useDelayedBusy";
import { useBusy } from "../../state/busy";
import { hasTab, useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { LogoMotion } from "./LogoMotion";

/** The logo's working loop over the app while a tracked operation has run for more than 400 ms (never over a terminal). */
export function WorkingOverlay() {
  const busy = useBusy((s) => s.pending > 0);
  // Never over a terminal: if a session tab is showing, the operation's own view is not in sight anyway.
  const active = useUi((x) => x.active);
  const onTerminal = useSessions((x) => hasTab(x.sessions, active));
  const show = useDelayedBusy(busy, 400) && !onTerminal;
  return (
    <>
      <div className="sr" role="status">
        {show ? "Working…" : ""}
      </div>
      <div className="working" hidden={!show} aria-hidden="true">
        {show && (
          <div className="working-card">
            <LogoMotion mode="working" size={56} />
            <span>Working…</span>
          </div>
        )}
      </div>
    </>
  );
}
