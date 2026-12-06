// Full screen and the OS-level keyboard grab for a remote desktop tab (M3b G7). The window goes full screen through
// Tauri's window API; CSS shows only that tab's desktop over everything else, so nothing remounts and the session
// resizes through its usual path.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { commands } from "../../bindings";
import { setCapture, setNote, useRemoteTabs } from "./tabState";

/** The window's own full screen; failures leave the in-window view, which still shows only the desktop. */
function windowFullscreen(on: boolean) {
  try {
    void getCurrentWindow()
      .setFullscreen(on)
      .catch(() => {});
  } catch {
    /* no Tauri window (tests, the visual harness) */
  }
}

/** Shows only `id`'s desktop, full screen, capturing the keyboard. */
export function enterFullscreen(id: string) {
  setCapture(id, true);
  setNote(id, "hint");
  useRemoteTabs.setState({ fullscreen: id });
  windowFullscreen(true);
}

/** Leaves full screen, if `id` is the tab in it. */
export function exitFullscreen(id: string) {
  if (useRemoteTabs.getState().fullscreen !== id) return;
  useRemoteTabs.setState({ fullscreen: null });
  windowFullscreen(false);
}

let wanted = false;
let sent = false;
let busy: Promise<void> | null = null;

/** Asks Rust to grab (or let go of) the keyboard. Calls go one at a time and only the latest wish is sent, so a quick
 * focus-then-blur never lands as a grab after its release. */
export function grabKeyboard(on: boolean) {
  wanted = on;
  if (busy) return;
  const step = async (): Promise<void> => {
    while (sent !== wanted) {
      const want = wanted;
      sent = want;
      // A refusal or a missing window leaves the webview's own capture, which still works.
      await commands.guacGrabKeyboard(want).catch(() => false);
    }
    busy = null;
  };
  busy = step();
}
