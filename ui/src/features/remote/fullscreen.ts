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

/** Calls `ended` when the window, once in OS full screen, leaves it by other means than ours. Returns the unsubscribe. */
export function onWindowFullscreenEnd(ended: () => void): () => void {
  let seen = false;
  let stop: (() => void) | null = null;
  let gone = false;
  try {
    const w = getCurrentWindow();
    void w
      .onResized(() => {
        void w.isFullscreen().then((now) => {
          // Only after it was seen full screen: the resizes on the way in don't count.
          if (now) seen = true;
          else if (seen) ended();
        });
      })
      .then((un) => {
        if (gone) return un();
        stop = un;
        // Already full screen before the listener was there (G7 review R2-1): its resize came first.
        void w.isFullscreen().then((now) => {
          if (now) seen = true;
        });
      })
      .catch(() => {});
  } catch {
    /* no Tauri window (tests, the visual harness) */
  }
  return () => {
    gone = true;
    stop?.();
  };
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

/** How often a wanted grab is renewed: Rust lets go of one not renewed for 5 s (a hung page holds nothing). */
export const LEASE_RENEW_MS = 2000;

let wanted = false;
/** The wish Rust last got; null forces the next call (a renewal). */
let sent: boolean | null = false;
let busy: Promise<void> | null = null;
let renew: ReturnType<typeof setInterval> | null = null;

function flush() {
  // Nothing to send returns here: a step with nothing to await would clear `busy` before it was set, and stick.
  if (busy || sent === wanted) return;
  busy = (async () => {
    while (sent !== wanted) {
      const want = wanted;
      sent = want;
      // A refusal or a missing window leaves the webview's own capture, which still works.
      const held = await commands.guacGrabKeyboard(want).catch(() => false);
      // Only the answer to the latest wish says what the window holds.
      if (want === wanted) useRemoteTabs.setState({ osGrab: want && held });
    }
  })().finally(() => {
    busy = null;
    // A wish made after the loop's last check and before now found the queue busy (G7 review R3-3).
    if (sent !== wanted) flush();
  });
}

/** Asks Rust to grab (or let go of) the keyboard. Calls go one at a time and only the latest wish is sent, so a quick
 * focus-then-blur never lands as a grab after its release. A wanted grab is renewed every LEASE_RENEW_MS. */
export function grabKeyboard(on: boolean) {
  wanted = on;
  if (on && !renew)
    renew = setInterval(() => {
      sent = null;
      flush();
    }, LEASE_RENEW_MS);
  if (!on && renew) {
    clearInterval(renew);
    renew = null;
  }
  flush();
}
