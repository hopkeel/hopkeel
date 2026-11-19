import { useSyncExternalStore } from "react";

const QUERY = "(prefers-reduced-motion: reduce)";
const query = () => (typeof matchMedia === "function" ? matchMedia(QUERY) : null);

// One media listener for the whole app (P-04), however many routes and logos are mounted.
const subscribers = new Set<() => void>();
let unlisten: (() => void) | null = null;
const notify = () => subscribers.forEach((f) => f());

function subscribe(onChange: () => void) {
  subscribers.add(onChange);
  if (!unlisten) {
    const q = query();
    q?.addEventListener("change", notify);
    unlisten = () => q?.removeEventListener("change", notify);
  }
  return () => {
    subscribers.delete(onChange);
    if (subscribers.size === 0) {
      unlisten?.();
      unlisten = null;
    }
  };
}

/** The OS asks for reduced motion. SMIL and other non-CSS motion must check this; CSS uses the media query. */
export const useReducedMotion = () => useSyncExternalStore(subscribe, () => query()?.matches ?? false);
