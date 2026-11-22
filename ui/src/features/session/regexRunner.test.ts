import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { BATCH_MS, RegexRunner, type WorkerLike } from "./regexRunner";
import { regexHits } from "./regexHits";

/** A stand-in worker: answers like the real one, or never (a pattern that would never finish). */
class Fake implements WorkerLike {
  static made: Fake[] = [];
  onmessage: ((e: MessageEvent) => void) | null = null;
  terminated = false;
  constructor(private hang: (source: string) => boolean) {
    Fake.made.push(this);
  }
  postMessage(m: { id: number; source: string; flags: string; rows: string[] }) {
    if (this.hang(m.source)) return;
    queueMicrotask(() =>
      this.onmessage?.({ data: { id: m.id, hits: regexHits(m.source, m.flags, m.rows) } } as MessageEvent),
    );
  }
  terminate() {
    this.terminated = true;
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  Fake.made = [];
});
afterEach(() => vi.useRealTimers());

it("a /pattern/ that runs past the batch limit stops its worker, turns off and the next one still runs", async () => {
  const slow = vi.fn();
  const runner = new RegexRunner(() => new Fake((s) => s.startsWith("(a")), slow);
  const done: string[] = [];
  runner.run("r-slow", "(a|b)c", "", ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!"], () => done.push("slow"));
  runner.run("r-ok", "rank \\d+", "", ["rank 3"], (row, hits) => done.push(`${row}:${JSON.stringify(hits)}`));
  // The page is never blocked: the hung pattern is in the worker; after the limit it is cut off.
  await vi.advanceTimersByTimeAsync(BATCH_MS + 1);
  expect(slow).toHaveBeenCalledWith("r-slow");
  expect(Fake.made[0]?.terminated).toBe(true);
  // A fresh worker took the next batch.
  expect(Fake.made).toHaveLength(2);
  expect(done).toEqual(["0:[[0,6]]"]);
  // A later batch for the turned-off rule is dropped; others go on.
  runner.run("r-slow", "(a|b)c", "", ["x"], () => done.push("again"));
  await vi.advanceTimersByTimeAsync(BATCH_MS + 1);
  expect(done).not.toContain("again");
  // Switched back on by the user: it runs again.
  runner.revive("r-slow");
  runner.run("r-slow", "x", "", ["x"], () => done.push("revived"));
  await vi.advanceTimersByTimeAsync(1);
  expect(done).toContain("revived");
  runner.dispose();
  expect(Fake.made[1]?.terminated).toBe(true);
});
