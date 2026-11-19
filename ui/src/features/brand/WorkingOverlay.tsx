import { useDelayedBusy } from "../../app/useDelayedBusy";
import { useBusy } from "../../state/busy";
import { LogoMotion } from "./LogoMotion";

/** The logo's working loop over the app while a tracked operation has run for more than 400 ms. */
export function WorkingOverlay() {
  const busy = useBusy((s) => s.pending > 0);
  const show = useDelayedBusy(busy, 400);
  return (
    <div className="working" role="status" hidden={!show}>
      {show && (
        <div className="working-card">
          <LogoMotion mode="working" size={56} />
          <span>Working…</span>
        </div>
      )}
    </div>
  );
}
