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

const CAP = 1_048_576;

test("frameBatcher coalesces chunks into one write per frame", () => {
  const writes: Uint8Array[] = [];
  const b = createFrameBatcher((c, done) => {
    writes.push(c);
    done();
  });
  b.push(new Uint8Array([1, 2]));
  b.push(new Uint8Array([3]));
  expect(writes).toHaveLength(0);
  step();
  expect(writes).toHaveLength(1);
  expect([...(writes[0] ?? [])]).toEqual([1, 2, 3]);
});

test("frameBatcher caps bytes per frame and carries remainder", () => {
  const got: number[] = [];
  const sizes: number[] = [];
  const b = createFrameBatcher((c, done) => {
    sizes.push(c.length);
    for (const x of c) got.push(x);
    done();
  });
  const data = new Uint8Array(3_000_000).map((_, i) => i % 251);
  // push in odd-sized chunks so carry-over splits chunks
  for (let o = 0; o < data.length; o += 700_001) b.push(data.subarray(o, o + 700_001));
  for (let i = 0; i < 6; i++) step();
  expect(sizes.every((n) => n <= CAP)).toBe(true);
  expect(got.length).toBe(3_000_000);
  expect(got.every((x, i) => x === i % 251)).toBe(true);
  expect(frames).toHaveLength(0);
});

test("frameBatcher never has more than one write in flight", () => {
  let inFlight = 0,
    max = 0,
    writes = 0;
  const dones: (() => void)[] = [];
  const b = createFrameBatcher((_c, done) => {
    writes++;
    inFlight++;
    max = Math.max(max, inFlight);
    dones.push(() => {
      inFlight--;
      done();
    });
  });
  b.push(new Uint8Array(3 * CAP));
  step();
  step();
  step();
  expect(writes).toBe(1); // consumer has not finished
  dones.shift()!();
  step();
  expect(writes).toBe(2);
  dones.shift()!();
  step();
  dones.shift()!();
  step();
  expect(writes).toBe(3);
  expect(max).toBe(1);
});

test("frameBatcher ignores push after dispose", () => {
  const writes: Uint8Array[] = [];
  const b = createFrameBatcher((c, done) => {
    writes.push(c);
    done();
  });
  b.dispose();
  b.push(new Uint8Array([1]));
  step();
  expect(writes).toHaveLength(0);
  expect(frames).toHaveLength(0);
});

test("frameBatcher acks each write's byte count once xterm is done with it", () => {
  const acks: number[] = [];
  const dones: (() => void)[] = [];
  const b = createFrameBatcher(
    (_c, done) => {
      dones.push(done);
    },
    CAP,
    (n) => acks.push(n),
  );
  b.push(new Uint8Array(2 * CAP + 5));
  step();
  expect(acks).toEqual([]); // written, not yet parsed
  dones.shift()!();
  step();
  expect(acks).toEqual([CAP]);
  dones.shift()!();
  step();
  dones.shift()!();
  expect(acks).toEqual([CAP, CAP, 5]);
});

test("frameBatcher keeps going if a write throws", () => {
  const acks: number[] = [];
  let first = true;
  const b = createFrameBatcher(
    (_c, done) => {
      if (first) {
        first = false;
        throw new Error("boom");
      }
      done();
    },
    CAP,
    (n) => acks.push(n),
  );
  b.push(new Uint8Array([1]));
  step();
  b.push(new Uint8Array([2, 3]));
  step();
  expect(acks).toEqual([1, 2]);
});
