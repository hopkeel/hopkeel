/**
 * Queues channel chunks and writes at most `maxBytesPerFrame` once per animation frame,
 * carrying the remainder to the next frame.
 * shortcut: the queue is unbounded. The backend already caps unflushed output at 64 MiB
 * per shell, so memory here is bounded by that; add backpressure if that cap is raised.
 */
export function createFrameBatcher(write: (chunk: Uint8Array) => void, maxBytesPerFrame = 1_048_576) {
  let queue: Uint8Array[] = [];
  let handle: number | null = null;

  const flush = () => {
    handle = null;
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
    if (out.length) write(out);
    if (queue.length) handle = requestAnimationFrame(flush);
  };

  return {
    push(chunk: Uint8Array) {
      if (!chunk.length) return;
      queue.push(chunk);
      if (handle === null) handle = requestAnimationFrame(flush);
    },
    dispose() {
      queue = [];
      if (handle !== null) cancelAnimationFrame(handle);
      handle = null;
    },
  };
}
