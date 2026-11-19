import { useDelayedBusy } from "../../app/useDelayedBusy";
import { LogoMotion } from "../brand/LogoMotion";

/** The gate screens' logo: the launch motion on first paint, the working loop while the vault call is slow. */
export function GateMark({ busy }: { busy: boolean }) {
  const working = useDelayedBusy(busy, 400);
  return (
    <div className="gate-mark">
      <LogoMotion mode={working ? "working" : "launch"} size={72} />
    </div>
  );
}
