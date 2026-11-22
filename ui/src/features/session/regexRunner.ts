// Runs /pattern/ rules in a worker, one batch at a time (Task 21 review I-1). A batch that runs past BATCH_MS stops
// the worker: its rule is turned off ("took too long") and a fresh worker takes the next batch. The page never waits.

/** The limit for one batch (one rule over at most BATCH_ROWS rows). */
export const BATCH_MS = 50;
export const BATCH_ROWS = 100;

export type WorkerLike = {
  onmessage: ((e: MessageEvent) => void) | null;
  postMessage: (m: { id: number; source: string; flags: string; rows: string[] }) => void;
  terminate: () => void;
};
type Hits = [number, number][][];
type Job = { rule: string; source: string; flags: string; rows: string[]; done: (hits: Hits) => void };

const isReply = (v: unknown): v is { id: number; hits: Hits } =>
  typeof v === "object" && v !== null && "id" in v && "hits" in v && typeof v.id === "number" && Array.isArray(v.hits);

export class RegexRunner {
  private worker: WorkerLike | null = null;
  private queue: Job[] = [];
  private busy: { id: number; job: Job; timer: ReturnType<typeof setTimeout> } | null = null;
  private seq = 0;
  /** Rules cut off by the limit: their later batches are dropped. */
  private dead = new Set<string>();

  constructor(
    private make: () => WorkerLike,
    private onSlow: (rule: string) => void,
  ) {}

  /** Queues one rule over `rows`; `done` gets each row's [start, length] hits (by its index in `rows`), unless the
   * rule is cut off. */
  run(
    rule: string,
    source: string,
    flags: string,
    rows: readonly string[],
    done: (row: number, hits: Hits[number]) => void,
  ) {
    if (this.dead.has(rule)) return;
    for (let i = 0; i < rows.length; i += BATCH_ROWS) {
      const at = i;
      this.queue.push({
        rule,
        source,
        flags,
        rows: rows.slice(at, at + BATCH_ROWS),
        done: (hits) => hits.forEach((h, k) => done(at + k, h)),
      });
    }
    this.next();
  }
  /** The rule is on again (the user switched it back): it gets its batches again. */
  revive(rule: string) {
    this.dead.delete(rule);
  }

  private next(): void {
    if (this.busy) return;
    const job = this.queue.shift();
    if (!job) return;
    if (this.dead.has(job.rule)) return this.next();
    const w = (this.worker ??= this.start());
    const id = ++this.seq;
    const timer = setTimeout(() => {
      // Still running: stop it here; the rule goes off and its other batches with it.
      w.terminate();
      this.worker = null;
      this.busy = null;
      this.dead.add(job.rule);
      this.queue = this.queue.filter((j) => j.rule !== job.rule);
      this.onSlow(job.rule);
      this.next();
    }, BATCH_MS);
    this.busy = { id, job, timer };
    w.postMessage({ id, source: job.source, flags: job.flags, rows: job.rows });
  }

  private start(): WorkerLike {
    const w = this.make();
    w.onmessage = (e) => {
      const b = this.busy;
      if (!b || !isReply(e.data) || e.data.id !== b.id) return;
      clearTimeout(b.timer);
      this.busy = null;
      b.job.done(e.data.hits);
      this.next();
    };
    return w;
  }

  dispose() {
    if (this.busy) clearTimeout(this.busy.timer);
    this.busy = null;
    this.queue = [];
    this.worker?.terminate();
    this.worker = null;
  }
}

/** The window's one runner (lazily, with the real worker). */
let shared: RegexRunner | null = null;
export function sharedRunner(onSlow: (rule: string) => void): RegexRunner | null {
  if (typeof Worker === "undefined") return null;
  shared ??= new RegexRunner(
    () => new Worker(new URL("./regex.worker.ts", import.meta.url), { type: "module" }),
    onSlow,
  );
  return shared;
}
