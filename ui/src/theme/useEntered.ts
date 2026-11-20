import { useEffect, useState, type RefObject } from "react";

/**
 * True once the element's own entrance animation (motion.css) has ended or been cancelled. Mark the element with
 * data-entered when it is: an animation restarts whenever a hidden tab (display: none) is shown again, and the CSS
 * runs it only on elements not yet entered.
 */
export function useEntered(ref: RefObject<HTMLElement | null>) {
  const [entered, setEntered] = useState(false);
  useEffect(() => {
    const el = ref.current;
    const done = (e: Event) => e.target === el && setEntered(true);
    el?.addEventListener("animationend", done);
    el?.addEventListener("animationcancel", done);
    return () => {
      el?.removeEventListener("animationend", done);
      el?.removeEventListener("animationcancel", done);
    };
  }, [ref]);
  return entered;
}
