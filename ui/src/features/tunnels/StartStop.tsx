import type { TunnelDto } from "../../bindings";
import { isLive, startTunnel, stopTunnel } from "./store";
import { IconButton } from "../../app/icons";
import type { MenuItem } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

/** The row's Start, Stop or Retry as a menu item: the same verb as its button (A-09). */
export function startStopItem(r: TunnelDto): MenuItem {
  const live = isLive(r.state);
  const label = live ? "Stop" : r.state === "error" ? "Retry" : "Start";
  const icon = live ? MENU_ICON.stop : r.state === "error" ? MENU_ICON.retry : MENU_ICON.start;
  return { id: "startstop", label, icon, onClick: () => void (live ? stopTunnel(r) : startTunnel(r)) };
}

/** Start, Stop or Retry for one row, as on the boards. `row`: a list row outside a dialog, where Start and Retry
 * are icons (A-08 rule 5); Stop disconnects live forwards, so it stays text (rule 2), as does all of it in a dialog. */
export function StartStop({ r, row }: { r: TunnelDto; row?: boolean }) {
  const live = isLive(r.state);
  const label = live ? "Stop" : r.state === "error" ? "Retry" : "Start";
  if (row && !live)
    return (
      <IconButton
        icon={label === "Retry" ? "refresh" : "play"}
        label={`${label} ${r.label}`}
        onClick={() => void startTunnel(r)}
      />
    );
  return (
    <button
      type="button"
      className={`btn btn-sm ${live ? "tun-stop" : "tun-start"}`}
      aria-label={`${label} ${r.label}`}
      onClick={() => void (live ? stopTunnel(r) : startTunnel(r))}
    >
      {label}
    </button>
  );
}

const STATE_TEXT = { starting: "Starting", up: "Up", error: "Error", stopped: "Stopped" } as const;
export const stateText = (r: TunnelDto) => STATE_TEXT[r.state];
