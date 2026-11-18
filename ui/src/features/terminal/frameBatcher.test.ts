import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFrameBatcher } from "./frameBatcher";

let frames: FrameRequestCallback[] = [];
const step = () => frames.splice(0).forEach((f) => f(0));
beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => frames.push(f));
  vi.stubGlobal("cancelAnimationFrame", () => {});
});
afterEach(() => vi.unstubAllGlobals());

test("frameBatcher coalesces chunks into one write per frame", () => {
  const writes: Uint8Array[] = [];
  const b = createFrameBatcher((c) => writes.push(c));
  b.push(new Uint8Array([1, 2]));
  b.push(new Uint8Array([3]));
  expect(writes).toHaveLength(0);
  step();
  expect(writes).toHaveLength(1);
  expect([...writes[0]]).toEqual([1, 2, 3]);
});

test("frameBatcher caps bytes per frame and carries remainder", () => {
  const writes: Uint8Array[] = [];
  const b = createFrameBatcher((c) => writes.push(c));
  const MB = 1024 * 1024;
  b.push(new Uint8Array(3 * 1_000_000));
  for (let i = 0; i < 3; i++) step();
  expect(writes.every((w) => w.length <= MB)).toBe(true);
  expect(writes.reduce((n, w) => n + w.length, 0)).toBe(3_000_000);
  expect(frames).toHaveLength(0); // queue empty, nothing scheduled
});
