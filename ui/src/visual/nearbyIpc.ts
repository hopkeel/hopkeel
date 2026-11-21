// Task 15b UI: the mocked nearby backend for the M3Nearby scenes (visual/nearby.ts). Every scene answers the setting
// (on only in nearby scenes, so the older scenes never show a Nearby section); a nearby scene's start_nearby records
// the session the screen asked for, so the scene can emit that session's events.
import { emit } from "@tauri-apps/api/event";
import { NEARBY_EVENT, type NearbyChange } from "../bindings";
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
/** The M3Nearby scenes. Frame 1 is the setting itself, shown off. */
export const NEARBY = SCENE.includes("nearby");
let session: number | null = null;
const waiters: ((s: number) => void)[] = [];

/** Emits `change` as the running session's, once a screen started one. */
export function emitNearby(change: NearbyChange, then: () => void) {
  const go = (s: number) => void emit(NEARBY_EVENT, { session: s, change }).then(then);
  if (session !== null) go(session);
  else waiters.push(go);
}

export function nearbyResult(cmd: string, args: unknown): unknown {
  if (cmd === "get_nearby_setting") return NEARBY && SCENE !== "devices-nearby";
  if (!NEARBY) return NONE;
  if (cmd === "start_nearby") {
    if (SCENE === "pair-add-nearby-blocked")
      return Promise.reject({ kind: "Unavailable", message: "no network that carries mDNS", details: null });
    const s = typeof args === "object" && args !== null && "session" in args ? args.session : null;
    if (typeof s === "number") {
      session = s;
      waiters.splice(0).forEach((w) => w(s));
    }
    return null;
  }
  if (cmd === "stop_nearby" || cmd === "put_nearby_setting") return null;
  if (cmd === "find_pairing" && SCENE.startsWith("pair-add-nearby")) return [];
  return NONE;
}
