import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { BATCH_MS, MAX_QUEUED, START_MS, RegexRunner, type Job, type WorkerLike } from "./regexRunner";
import { regexHits } from "./regexHits";

/** A stand-in worker: says it is ready after `boot` ms, then answers like the real one, or never (a pattern that
 * would never finish). */
class Fake implements WorkerLike {
  static made: Fake[] = [];
  onmessage: ((e: MessageEvent) => void) | null = null;
  terminated = false;
  posted: string[] = [];
  private ready = false;
  private held: { id: number; source: string; flags: string; rows: string[] }[] = [];
  constructor(
    private hang: (source: string) => boolean,
    boot = 0,
  ) {
    Fake.made.push(this);
    setTimeout(() => {
      this.ready = true;
      this.onmessage?.({ data: { ready: true } } as MessageEvent);
      this.held.splice(0).forEach((m) => this.answer(m));
    }, boot);
  }
  postMessage(m: { id: number; source: string; flags: string; rows: string[] }) {
    this.posted.push(m.rows.join("|"));
    if (this.ready) this.answer(m);
    else this.held.push(m);
  }
  private answer(m: { id: number; source: string; flags: string; rows: string[] }) {
    if (this.hang(m.source)) return;
    queueMicrotask(() =>
      this.onmessage?.({ data: { id: m.id, hits: regexHits(m.source, m.flags, m.rows) } } as MessageEvent),
    );
  }
  terminate() {
    this.terminated = true;
  }
}

const owner = {};
const job = (rule: string, source: string, rows: string[], done: Job["done"], extra: Partial<Job> = {}): Job => ({
  owner,
  rule,
  source,
  flags: "",
  rows,
  kind: "screen",
  alive: () => true,
  done,
  ...extra,
});

beforeEach(() => {
  vi.useFakeTimers();
  Fake.made = [];
});
afterEach(() => vi.useRealTimers());

it("a /pattern/ that runs past the batch limit stops its worker, turns off and the next one still runs", async () => {
  const slow = vi.fn();
  const runner = new RegexRunner(() => new Fake((s) => s.startsWith("(a")), slow);
  const done: string[] = [];
  runner.run(job("r-slow", "(a|b)c", ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!"], () => done.push("slow")));
  runner.run(job("r-ok", "rank \\d+", ["rank 3"], (row, hits) => done.push(`${row}:${JSON.stringify(hits)}`)));
  // The page is never blocked: the hung pattern is in the worker; after the limit (and one grace step) it is cut off.
  await vi.advanceTimersByTimeAsync(BATCH_MS * 3);
  expect(slow).toHaveBeenCalledWith("r-slow");
  expect(Fake.made[0]?.terminated).toBe(true);
  // A fresh worker took the next batch.
  await vi.advanceTimersByTimeAsync(1);
  expect(Fake.made).toHaveLength(2);
  expect(done).toEqual(["0:[[0,6]]"]);
  // A later batch for the turned-off rule is dropped; others go on.
  runner.run(job("r-slow", "(a|b)c", ["x"], () => done.push("again")));
  await vi.advanceTimersByTimeAsync(BATCH_MS * 3);
  expect(done).not.toContain("again");
  // Switched back on by the user: it runs again.
  runner.revive("r-slow");
  runner.run(job("r-slow", "x", ["x"], () => done.push("revived")));
  await vi.advanceTimersByTimeAsync(1);
  expect(done).toContain("revived");
  runner.dispose();
  expect(Fake.made[1]?.terminated).toBe(true);
});

it("a worker that is slow to start does not count against the limit: no rule is turned off", async () => {
  const slow = vi.fn();
  const runner = new RegexRunner(() => new Fake(() => false, START_MS / 2), slow);
  const done: number[] = [];
  runner.run(job("r1", "rank \\d+", ["rank 3"], (row) => done.push(row)));
  runner.run(job("r2", "err\\w*", ["errno"], (row) => done.push(row)));
  await vi.advanceTimersByTimeAsync(START_MS / 2 + 1);
  expect(slow).not.toHaveBeenCalled();
  expect(done).toEqual([0, 0]);
  expect(Fake.made).toHaveLength(1);
  runner.dispose();
});

it("a timer that fires late (a stalled page) gets one more turn before it cuts a rule off", async () => {
  const slow = vi.fn();
  const held: { answer?: () => void } = {};
  const runner = new RegexRunner(() => {
    const w: WorkerLike = {
      onmessage: null,
      postMessage: (m) => {
        // The answer is ready but its message only lands after the timer's task (a stall).
        held.answer = () => w.onmessage?.({ data: { id: m.id, hits: [[]] } } as MessageEvent);
      },
      terminate: () => {},
    };
    queueMicrotask(() => w.onmessage?.({ data: { ready: true } } as MessageEvent));
    return w;
  }, slow);
  const now = vi.spyOn(performance, "now");
  let t = 0;
  now.mockImplementation(() => t);
  runner.run(job("r1", "x", ["x"], () => {}));
  await vi.advanceTimersByTimeAsync(0);
  // The page was stalled for 400 ms: the timer fires far past its time.
  t = 400;
  await vi.advanceTimersByTimeAsync(BATCH_MS);
  expect(slow).not.toHaveBeenCalled();
  held.answer?.();
  await vi.advanceTimersByTimeAsync(BATCH_MS * 3);
  expect(slow).not.toHaveBeenCalled();
  now.mockRestore();
  runner.dispose();
});

it("cancel drops an attachment's queued batches; dead rows are skipped; the queue stays bounded in a burst", async () => {
  const runner = new RegexRunner(
    () => new Fake(() => false, 10),
    () => {},
  );
  const a = {};
  const b = {};
  const done: string[] = [];
  for (let i = 0; i < 50; i++) {
    runner.run(job("r", "x", [`a${i}`], () => done.push(`a${i}`), { owner: a, kind: i % 5 ? "backlog" : "screen" }));
    runner.run(job("r", "x", [`b${i}`], () => done.push(`b${i}`), { owner: b, kind: "backlog" }));
  }
  // Per attachment and rule, the queue never holds more than MAX_QUEUED batches; the newest screen batch is kept.
  expect(runner.queued(a)).toBeLessThanOrEqual(MAX_QUEUED);
  expect(runner.queued(b)).toBeLessThanOrEqual(MAX_QUEUED);
  // Stopped (its rules changed or its tab closed): nothing of it reaches the worker.
  runner.cancel(b);
  runner.run(job("r", "x", ["gone"], () => done.push("gone"), { owner: a, alive: () => false }));
  await vi.advanceTimersByTimeAsync(100);
  const posted = Fake.made[0]?.posted ?? [];
  expect(posted.some((r) => r.startsWith("b"))).toBe(false);
  expect(posted).not.toContain("gone");
  expect(done.filter((d) => d.startsWith("b"))).toEqual([]);
  // The newest screen batch (a45) made it through.
  expect(done).toContain("a45");
  runner.dispose();
});

it("a dropped screen batch's live rows ride on the newest screen batch, so visible rows still get their marks", async () => {
  const runner = new RegexRunner(
    () => new Fake(() => false, 10),
    () => {},
  );
  const a = {};
  const done: string[] = [];
  for (let i = 0; i < 8; i++)
    runner.run(job("r", "x", [`s${i}`], () => done.push(`s${i}`), { owner: a, kind: "screen" }));
  expect(runner.queued(a)).toBeLessThanOrEqual(MAX_QUEUED);
  await vi.advanceTimersByTimeAsync(100);
  expect(done.sort()).toEqual(["s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7"]);
  runner.dispose();
});

it("a worker that never loads (or fails) turns no rule off: pattern highlighting is unavailable in this window", async () => {
  const slow = vi.fn();
  const gone = vi.fn();
  // Never ready, never answers.
  const silent = new RegexRunner(() => ({ onmessage: null, postMessage: () => {}, terminate: () => {} }), slow, gone);
  silent.run(job("r1", "x", ["x"], () => {}));
  silent.run(job("r2", "y", ["y"], () => {}));
  await vi.advanceTimersByTimeAsync(START_MS * 3);
  expect(slow).not.toHaveBeenCalled();
  expect(gone).toHaveBeenCalledTimes(1);
  // A worker that fails to load: the same, and nothing more is tried in this window.
  let made = 0;
  const failing = new RegexRunner(
    () => {
      made++;
      const w: WorkerLike = { onmessage: null, onerror: null, postMessage: () => {}, terminate: () => {} };
      queueMicrotask(() => w.onerror?.(new ErrorEvent("error")));
      return w;
    },
    slow,
    gone,
  );
  failing.run(job("r1", "x", ["x"], () => {}));
  await vi.advanceTimersByTimeAsync(1);
  failing.run(job("r2", "y", ["y"], () => {}));
  await vi.advanceTimersByTimeAsync(START_MS * 3);
  expect(slow).not.toHaveBeenCalled();
  expect(gone).toHaveBeenCalledTimes(2);
  expect(made).toBe(1);
});
