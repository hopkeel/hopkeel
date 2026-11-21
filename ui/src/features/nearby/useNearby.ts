import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import { create } from "zustand";
import {
  NEARBY_EVENT,
  commands,
  type NearbyChange,
  type NearbyEvent,
  type NearbyScreen,
  type PairingRequestDto,
} from "../../bindings";
import { isAppError } from "../../app/guards";

/** A nearby session's life in seconds (core's `LIFETIME`): Add device's "stops in" counts down from it. */
export const LIFETIME_S = 600;

/** What a screen's Nearby section shows (M3Nearby). `off`: the setting is off or there is nothing to offer, so
 * nothing nearby shows and nothing opened a socket. `starting`: asked, not yet running (nothing shows yet). */
export type NearbyView =
  | { s: "off" }
  | { s: "starting" }
  | { s: "looking"; peers: number; since: number }
  | { s: "delivered" }
  | { s: "stopped" }
  | { s: "blocked"; reason: string | null }
  | { s: "wrong" }
  | { s: "expired" };

/** `on`: the setting is on (known). `focusAt`: a ref callback for the section (or line) focus returns to after Stop
 * or Try again, whose own button goes away. */
export type Nearby = {
  on: boolean;
  view: NearbyView;
  stop: () => void;
  retry: () => void;
  focusAt: (el: HTMLElement | null) => void;
};
type Hooks = { onPairing?: (r: PairingRequestDto) => void; onDelivered?: () => void };

let last = 0;
/** This window's next session number (u32); a random start, so a reload never reuses a session still ending. */
function nextSession(): number {
  if (last === 0) last = crypto.getRandomValues(new Uint32Array(1))[0] ?? 1;
  last = (last % 0xffff_fff0) + 1;
  return last;
}

/** Join requests that arrived nearby this unlock: their approve card shows "Received over your network". */
const received = new Set<string>();
export const receivedNearby = {
  has: (requestId: string) => received.has(requestId),
  clear: () => received.clear(),
};

type Obj = Record<string, unknown>;
const isObj = (x: unknown): x is Obj => typeof x === "object" && x !== null;
const isStr = (x: unknown): x is string => typeof x === "string";
const isPairing = (r: unknown): r is PairingRequestDto =>
  isObj(r) &&
  [r.request_id, r.digest, r.name, r.os, r.fingerprint].every(isStr) &&
  Array.isArray(r.words) &&
  r.words.every(isStr);
function isChange(c: unknown): c is NearbyChange {
  if (!isObj(c)) return false;
  if (c.type === "Found") return typeof c.peers === "number";
  if (c.type === "Pairing") return isPairing(c.request);
  if (c.type === "Request") return isStr(c.request_id);
  return c.type === "Ended" && isStr(c.why) && (c.reason === null || isStr(c.reason));
}
const isNearbyEvent = (p: unknown): p is NearbyEvent => isObj(p) && typeof p.session === "number" && isChange(p.change);

/** The setting, shared: turning it off in Settings › Devices hides a Nearby section open beside it. */
const useSetting = create<{ on: boolean | null }>(() => ({ on: null }));
/** Settings › Devices saved the setting (or a test resets it to unknown). */
export const setNearbySetting = (on: boolean | null) => useSetting.setState({ on });

/** The setting (Settings › Devices), read again on each mount; `null` until known. */
export function useNearbySetting(): boolean | null {
  const on = useSetting((s) => s.on);
  useEffect(() => {
    let live = true;
    commands.getNearbySetting().then(
      (v) => live && setNearbySetting(v),
      () => live && setNearbySetting(false),
    );
    return () => {
      live = false;
    };
  }, []);
  return on;
}

/** Rejections that mean the network can't carry discovery (frame 6). Anything else (a malformed code, locked) is the
 * screen's own business: nearby shows nothing. */
const NETWORK = new Set(["Unavailable", "Io", "Timeout"]);

/**
 * Runs `screen`'s nearby session while it is given and the setting is on (M3-R21): it starts when the screen opens
 * and stops when it closes, changes or the screen presses Stop. Off, no nearby command that opens a socket is called.
 * A screen with its own opt-in (`optedIn`) runs on that instead, when `screen` is given.
 * Events from any other session (a stop and a quick start) are dropped.
 */
export function useNearby(screen: NearbyScreen | null, hooks: Hooks = {}, optedIn = false): Nearby {
  // `optedIn`: the screen's own per-session opt-in (Pair this device's box) stands in for the setting.
  const setting = useNearbySetting();
  const enabled = optedIn || setting;
  const [view, setView] = useState<NearbyView>({ s: "starting" });
  const [halted, setHalted] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const hooksRef = useRef(hooks);
  useEffect(() => {
    hooksRef.current = hooks;
  });
  const focusRef = useRef<HTMLElement | null>(null);
  const focusAt = useCallback((el: HTMLElement | null) => {
    focusRef.current = el;
  }, []);
  // Stop or Try again removed the button that had focus: once the section shows again, focus goes there.
  const refocus = useRef(false);
  useEffect(() => {
    if (refocus.current && focusRef.current) {
      refocus.current = false;
      focusRef.current.focus();
    }
  });
  // The screen as a value (a new object with the same fields is the same session), and which try this is.
  const key = enabled && screen && !halted ? JSON.stringify([attempt, screen]) : null;
  // A new session starts from nothing shown (adjusted during render, R-03).
  const [shownKey, setShownKey] = useState(key);
  if (shownKey !== key) {
    setShownKey(key);
    setView({ s: "starting" });
  }

  useEffect(() => {
    if (!key) return;
    // why: `key` is JSON.stringify([attempt, screen]), just above
    const [, scr] = JSON.parse(key) as [number, NearbyScreen];
    const session = nextSession();
    let live = true;
    const apply = (c: NearbyChange) => {
      switch (c.type) {
        case "Found":
          return setView((v) => (v.s === "looking" ? { ...v, peers: c.peers } : v));
        case "Pairing":
          return hooksRef.current.onPairing?.(c.request);
        case "Request":
          return void received.add(c.request_id);
        case "Ended":
          if (c.why === "delivered") hooksRef.current.onDelivered?.();
          return setView(
            c.why === "delivered"
              ? { s: "delivered" }
              : c.why === "wrong_code"
                ? { s: "wrong" }
                : c.why === "expired"
                  ? { s: "expired" }
                  : { s: "blocked", reason: c.reason },
          );
      }
    };
    // Listening first, so nothing the session says is missed.
    const un = listen<unknown>(NEARBY_EVENT, ({ payload }) => {
      if (live && isNearbyEvent(payload) && payload.session === session) apply(payload.change);
    }).catch(() => null);
    void un
      .then(() => (live ? commands.startNearby(scr, session) : null))
      .then(
        () => live && setView((v) => (v.s === "starting" ? { s: "looking", peers: 0, since: Date.now() } : v)),
        (e: unknown) => {
          if (!live || !isAppError(e)) return;
          // Refused as stopped (a lock, the setting off, or its stop came first): it says it isn't looking.
          if (e.kind === "Conflict") return setView({ s: "stopped" });
          // Off since, nothing to send (a join from before a restart), a bad code: nothing shows.
          setView(NETWORK.has(e.kind) ? { s: "blocked", reason: null } : { s: "off" });
        },
      );
    return () => {
      live = false;
      void un.then((f) => f?.());
      void commands.stopNearby(session).catch(() => {});
    };
  }, [key]);

  const shown: NearbyView = !enabled || !screen ? { s: "off" } : halted ? { s: "stopped" } : view;
  return {
    on: enabled === true,
    view: shown,
    focusAt,
    stop: () => {
      refocus.current = true;
      setHalted(true);
    },
    retry: () => {
      refocus.current = true;
      setHalted(false);
      setAttempt((a) => a + 1);
    },
  };
}
