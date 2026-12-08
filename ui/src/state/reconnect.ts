import { useSessions } from "./sessions";
import { useSettings } from "./tabs";

/** Wait before each automatic try, in order; after the last one fails the session stays closed ("gave up"). */
export const DELAYS = [2000, 4000, 8000, 16000, 30000, 30000];
/**
 * Connect errors a retry cannot fix and should not repeat: auth rejected, a host key that changed or was refused,
 * a prompt the user cancelled, an unusable key, a locked vault, and a route that cannot be built (a host or key
 * that is gone, a reference to nothing, a jump cycle), and a vault whose secrets aren't sealed to this device yet.
 */
const PERMANENT = new Set([
  "AuthFailed",
  "HostKeyMismatch",
  "HostKeyRejected",
  "Cancelled",
  "InvalidKey",
  "Locked",
  "NotFound",
  "DanglingRef",
  "JumpCycle",
  "NotInVault",
]);

const timers = new Map<string, ReturnType<typeof setTimeout>>();
/** Tries scheduled so far in the current run, per session (absent: no run). */
const tries = new Map<string, number>();
/** The session whose timer is calling reconnect() right now, so the store change is not taken for a manual one. */
let firing: string | null = null;

/** Stops the run for `id`: no pending timer, no count, no countdown. Safe for a session that is gone. */
export function cancelReconnect(id: string) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  tries.delete(id);
  const s = useSessions.getState();
  if (s.sessions[id]?.retry) s.setRetry(id, null);
}

/** The Cancel control: stops the run and abandons a try that is dialing, leaving the session closed (brief R gap 3). */
export function stopReconnect(id: string) {
  // The run ends first, so the abandoned try's close is not taken for a failed try.
  cancelReconnect(id);
  useSessions.getState().abandon(id);
}

/** Schedules the next automatic try for a closed session, or records that it gave up after the last. */
export function scheduleReconnect(id: string) {
  const n = tries.get(id) ?? 0;
  const delay = DELAYS[n];
  const { setRetry, reconnect } = useSessions.getState();
  if (delay === undefined) {
    tries.delete(id);
    return setRetry(id, { n, at: 0 });
  }
  tries.set(id, n + 1);
  setRetry(id, { n: n + 1, at: Date.now() + delay });
  timers.set(
    id,
    setTimeout(() => {
      timers.delete(id);
      firing = id;
      try {
        reconnect(id);
      } finally {
        firing = null;
      }
    }, delay),
  );
}

// One place decides: a session that was up and was dropped starts a run (never a remote desktop tab, which makes its
// one automatic try itself, M3b G5); a failed automatic try continues or ends it;
// anything else (up again, manual reconnect, idle, closed tab, lock) cancels it.
useSessions.subscribe((s, prev) => {
  for (const id of Object.keys(prev.sessions)) if (!s.sessions[id]) cancelReconnect(id);
  for (const [id, x] of Object.entries(s.sessions)) {
    const was = prev.sessions[id]?.state;
    if (!was || was === x.state) continue;
    if (x.state === "closed") {
      if (!useSettings.getState().autoReconnect) continue;
      if (was === "up" && x.dropped && !x.target.local && !x.target.remote) {
        tries.delete(id);
        scheduleReconnect(id);
      } else if (was === "connecting" && tries.has(id)) {
        if (x.error && PERMANENT.has(x.error.kind)) cancelReconnect(id);
        else scheduleReconnect(id);
      }
    } else if (x.state !== "connecting" || firing !== id) cancelReconnect(id);
  }
});

// Turning the setting off ends every run, including pending timers.
useSettings.subscribe((s, prev) => {
  if (prev.autoReconnect && !s.autoReconnect) for (const id of [...timers.keys(), ...tries.keys()]) cancelReconnect(id);
});
