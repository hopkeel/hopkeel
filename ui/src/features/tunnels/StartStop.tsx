import type { TunnelDto } from "../../bindings";
import { isLive, startTunnel, stopTunnel } from "./store";

/** Start, Stop or Retry for one row, as on the boards. */
export function StartStop({ r }: { r: TunnelDto }) {
  const live = isLive(r.state);
  const label = live ? "Stop" : r.state === "error" ? "Retry" : "Start";
  return (
    <button
      type="button"
      className={`btn btn-sm ${live ? "tun-stop" : "tun-start"}`}
      onClick={() => void (live ? stopTunnel(r) : startTunnel(r))}
    >
      {label}
    </button>
  );
}

const STATE_TEXT = { starting: "Starting", up: "Up", error: "Error", stopped: "Stopped" } as const;
export const stateText = (r: TunnelDto) => STATE_TEXT[r.state];
