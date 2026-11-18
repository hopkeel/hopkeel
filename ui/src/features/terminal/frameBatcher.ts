/**
 * Queues channel chunks and writes at most `maxBytesPerFrame` per animation frame, with at
 * most one write in flight: the next flush is scheduled only after `done` (xterm's write
 * callback), so xterm's own write buffer never grows past one chunk.
 * `write` MUST call `done` exactly once, or output stalls.
 * Memory: the queue itself is unbounded here; it is bounded only by the backend's 64 MiB
 * per-shell cap on unflushed output.
 */
export function createFrameBatcher(write: (chunk: Uint8Array, done: () => void) => void, maxBytesPerFrame = 1_048_576) {
  let queue: Uint8Array[] = [];
  let handle: number | null = null;
  let inFlight = false;
  let dead = false;

  const schedule = () => {
    if (!dead && handle === null && !inFlight && queue.length) handle = requestAnimationFrame(flush);
  };

  const flush = () => {
    handle = null;
    if (dead || inFlight) return;
    const out = new Uint8Array(Math.min(maxBytesPerFrame, queue.reduce((n, c) => n + c.length, 0)));
    let at = 0;
    while (at < out.length) {
      const c = queue[0];
      const take = Math.min(c.length, out.length - at);
      out.set(c.subarray(0, take), at);
      at += take;
      if (take === c.length) queue.shift();
      else queue[0] = c.subarray(take);
    }
    if (!out.length) return;
    inFlight = true;
    let called = false;
    write(out, () => {
      if (called) return;
      called = true;
      inFlight = false;
      schedule();
    });
  };

  return {
    push(chunk: Uint8Array) {
      if (dead || !chunk.length) return;
      queue.push(chunk);
      schedule();
    },
    dispose() {
      dead = true;
      queue = [];
      if (handle !== null) cancelAnimationFrame(handle);
      handle = null;
    },
  };
}
