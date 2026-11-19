import { useSyncExternalStore } from "react";

const QUERY = "(prefers-reduced-motion: reduce)";
const query = () => (typeof matchMedia === "function" ? matchMedia(QUERY) : null);

function subscribe(onChange: () => void) {
  const q = query();
  q?.addEventListener("change", onChange);
  return () => q?.removeEventListener("change", onChange);
}

/** The OS asks for reduced motion. SMIL and other non-CSS motion must check this; CSS uses the media query. */
export const useReducedMotion = () => useSyncExternalStore(subscribe, () => query()?.matches ?? false);
