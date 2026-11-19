import { useEffect, useState } from "react";

/**
 * True once `work` (a flag, or a promise until it settles) has been pending for `delay` ms, and false again as soon
 * as it ends, so fast operations never flash a busy indicator.
 */
export function useDelayedBusy(work: boolean | PromiseLike<unknown> | null | undefined, delay = 400): boolean {
  const [settled, setSettled] = useState<PromiseLike<unknown> | null>(null);
  const [late, setLate] = useState(false);
  const pending = typeof work === "boolean" ? work : work != null && settled !== work;

  useEffect(() => {
    if (typeof work === "boolean" || work == null) return;
    let live = true;
    const done = () => live && setSettled(work);
    work.then(done, done);
    return () => {
      live = false;
    };
  }, [work]);

  useEffect(() => {
    if (!pending) return;
    const t = setTimeout(() => setLate(true), delay);
    return () => {
      clearTimeout(t);
      setLate(false);
    };
  }, [pending, delay]);

  return pending && late;
}
