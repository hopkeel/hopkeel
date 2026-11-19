import { create } from "zustand";

/** Slow-operation candidates in flight (import, vault saves, key generation); WorkingOverlay shows past 400 ms. */
export const useBusy = create<{ pending: number }>(() => ({ pending: 0 }));

/** Runs `f`, counting it as in flight until it settles. */
export async function tracked<T>(f: () => Promise<T>): Promise<T> {
  useBusy.setState((s) => ({ pending: s.pending + 1 }));
  try {
    return await f();
  } finally {
    useBusy.setState((s) => ({ pending: s.pending - 1 }));
  }
}
