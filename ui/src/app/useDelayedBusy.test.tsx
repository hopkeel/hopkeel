import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useDelayedBusy } from "./useDelayedBusy";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

it("a flag shows only after the delay, and hides at once when it ends", () => {
  const { result, rerender } = renderHook(({ busy }) => useDelayedBusy(busy, 400), { initialProps: { busy: false } });
  expect(result.current).toBe(false);
  rerender({ busy: true });
  act(() => vi.advanceTimersByTime(399));
  expect(result.current).toBe(false);
  act(() => vi.advanceTimersByTime(1));
  expect(result.current).toBe(true);
  rerender({ busy: false });
  expect(result.current).toBe(false);
  // A new busy spell waits the full delay again.
  rerender({ busy: true });
  expect(result.current).toBe(false);
  act(() => vi.advanceTimersByTime(400));
  expect(result.current).toBe(true);
});

it("a fast operation never shows", () => {
  const { result, rerender } = renderHook(({ busy }) => useDelayedBusy(busy, 400), { initialProps: { busy: true } });
  act(() => vi.advanceTimersByTime(200));
  rerender({ busy: false });
  act(() => vi.advanceTimersByTime(1000));
  expect(result.current).toBe(false);
});

it("a promise counts as busy until it settles, rejected or not", async () => {
  let reject: (e: unknown) => void = () => {};
  const p = new Promise((_, r) => (reject = r));
  const { result } = renderHook(() => useDelayedBusy(p, 400));
  act(() => vi.advanceTimersByTime(400));
  expect(result.current).toBe(true);
  await act(async () => {
    reject(new Error("x"));
    await p.catch(() => {});
  });
  expect(result.current).toBe(false);
});

it("null is idle", () => {
  const { result } = renderHook(() => useDelayedBusy(null));
  act(() => vi.advanceTimersByTime(1000));
  expect(result.current).toBe(false);
});
