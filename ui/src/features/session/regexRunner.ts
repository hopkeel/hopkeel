// Runs /pattern/ rules in a worker, one batch at a time (Task 21 review I-1, R1-1, R1-2). A batch that runs past
// BATCH_MS stops the worker: its rule is turned off ("took too long") and a fresh worker takes the next batch. The page
// never waits. A worker's start does not count: the limit runs from its "ready" (START_MS covers a worker that never
// says so), and a timer that fires late (a stalled page) gets one more turn.

/** The limit for one batch (one rule over at most BATCH_ROWS rows), once the worker is ready. */
export const BATCH_MS = 50;
/** The allowance for a fresh worker to load and say it is ready. */
export const START_MS = 1000;
export const BATCH_ROWS = 100;
/** Batches waiting per attachment and rule; past it the oldest go (the newest screen batch stays). */
export const MAX_QUEUED = 4;

export type WorkerLike = {
  onmessage: ((e: MessageEvent) => void) | null;
  /** A worker that fails to load (an older engine, a missing asset). */
  onerror?: ((e: ErrorEvent) => void) | null;
  postMessage: (m: { id: number; source: string; flags: string; rows: string[] }) => void;
  terminate: () => void;
};
type RowHits = [number, number][];
/** One rule over some rows of one attachment (`owner`); `alive` is false once none of its rows is still there,
 * `rowAlive` (when given) says it per row. */
export type Job = {
  owner: object;
  rule: string;
  source: string;
  flags: string;
  rows: readonly string[];
  kind: "screen" | "backlog";
  alive: () => boolean;
  rowAlive?: (row: number) => boolean;
  done: (row: number, hits: RowHits) => void;
};
type Item = { text: string; alive: () => boolean; done: (hits: RowHits) => void };
type Batch = Pick<Job, "owner" | "rule" | "source" | "flags" | "kind"> & { items: Item[] };

const isReply = (v: unknown): v is { id: number; hits: RowHits[] } =>
  typeof v === "object" && v !== null && "id" in v && "hits" in v && typeof v.id === "number" && Array.isArray(v.hits);
const isReady = (v: unknown) => typeof v === "object" && v !== null && "ready" in v && v.ready === true;

export class RegexRunner {
  private worker: WorkerLike | null = null;
  private ready = false;
  private queue: Batch[] = [];
  private busy: { id: number; batch: Batch; timer: ReturnType<typeof setTimeout>; graced: boolean } | null = null;
  private seq = 0;
  /** Rules cut off by the limit: their later batches are dropped until revived. */
  private dead = new Set<string>();
  /** The worker never loaded (or failed): no more pattern work in this window, and no rule is blamed. */
  private unavailable = false;

  constructor(
    private make: () => WorkerLike,
    private onSlow: (rule: string) => void,
    private onUnavailable: () => void = () => {},
  ) {}

  /** Queues `job`, split into batches of at most BATCH_ROWS rows; `done` gets each row's hits by its index in
   * `job.rows`, unless the rule is cut off or the attachment cancelled. */
  run(job: Job) {
    if (this.unavailable || this.dead.has(job.rule)) return;
    const { owner, rule, source, flags, kind } = job;
    const items = job.rows.map((text, i): Item => ({
      text,
      alive: () => job.alive() && (job.rowAlive?.(i) ?? true),
      done: (hits) => job.done(i, hits),
    }));
    for (let i = 0; i < items.length; i += BATCH_ROWS)
      this.queue.push({ owner, rule, source, flags, kind, items: items.slice(i, i + BATCH_ROWS) });
    this.trim(owner, rule);
    this.next();
  }
  /** Keeps at most MAX_QUEUED batches of one attachment and rule: the oldest backlog ones go first. A dropped screen
   * batch's rows that are still there ride on the newest screen batch (the scan asks again only for changed rows). */
  private trim(owner: object, rule: string) {
    const mine = () => this.queue.filter((b) => b.owner === owner && b.rule === rule);
    while (mine().length > MAX_QUEUED) {
      const all = mine();
      const drop = all.find((b) => b.kind === "backlog") ?? all[0];
      if (!drop) return;
      this.queue = this.queue.filter((b) => b !== drop);
      const newest = [...mine()].reverse().find((b) => b.kind === "screen");
      if (drop.kind === "screen" && newest) newest.items.push(...drop.items.filter((it) => it.alive()));
    }
  }
  /** Batches waiting for an attachment (tests and diagnostics). */
  queued(owner: object) {
    return this.queue.filter((b) => b.owner === owner).length;
  }
  /** The attachment stopped (its rules or theme changed, its tab closed): its batches never reach the worker. */
  cancel(owner: object) {
    this.queue = this.queue.filter((b) => b.owner !== owner);
  }
  /** The rule is on again (the user switched it back): it gets its batches again. */
  revive(rule: string) {
    this.dead.delete(rule);
  }

  private next(): void {
    while (!this.busy) {
      const batch = this.queue.shift();
      if (!batch) return;
      if (this.unavailable || this.dead.has(batch.rule)) continue;
      batch.items = batch.items.filter((it) => it.alive());
      if (!batch.items.length) continue;
      const w = (this.worker ??= this.start());
      const id = ++this.seq;
      this.busy = { id, batch, timer: this.arm(id, this.ready ? BATCH_MS : START_MS), graced: false };
      w.postMessage({ id, source: batch.source, flags: batch.flags, rows: batch.items.map((it) => it.text) });
    }
  }

  private arm(id: number, ms: number) {
    const due = performance.now() + ms;
    return setTimeout(() => this.expired(id, due), ms);
  }

  private expired(id: number, due: number) {
    const b = this.busy;
    if (!b || b.id !== id) return;
    if (!b.graced) {
      // One more turn: a full one if this timer fired late (the page was stalled), else just long enough for an
      // answer already waiting behind it to land.
      b.graced = true;
      b.timer = this.arm(id, performance.now() - due > BATCH_MS / 2 ? BATCH_MS : 0);
      return;
    }
    // Never said it was ready: the worker, not the rule, is at fault.
    if (!this.ready) return this.giveUp();
    // Still running: stop it here; the rule goes off and its other batches with it.
    this.worker?.terminate();
    this.worker = null;
    this.ready = false;
    this.busy = null;
    const { rule } = b.batch;
    this.dead.add(rule);
    this.queue = this.queue.filter((j) => j.rule !== rule);
    this.onSlow(rule);
    this.next();
  }

  /** Pattern highlighting is unavailable in this window: stop, drop the queue, tell once; rules stay as they are. */
  private giveUp() {
    if (this.busy) clearTimeout(this.busy.timer);
    this.busy = null;
    this.queue = [];
    this.worker?.terminate();
    this.worker = null;
    if (this.unavailable) return;
    this.unavailable = true;
    this.onUnavailable();
  }

  private start(): WorkerLike {
    const w = this.make();
    this.ready = false;
    w.onerror = () => {
      if (w === this.worker) this.giveUp();
    };
    w.onmessage = (e) => {
      if (w !== this.worker) return;
      const b = this.busy;
      if (isReady(e.data)) {
        this.ready = true;
        // The batch waiting on the start now gets the normal limit.
        if (b) {
          clearTimeout(b.timer);
          b.timer = this.arm(b.id, BATCH_MS);
        }
        return;
      }
      if (!b || !isReply(e.data) || e.data.id !== b.id) return;
      // An answer means it was ready, whether or not the ready message was seen.
      this.ready = true;
      clearTimeout(b.timer);
      this.busy = null;
      e.data.hits.forEach((h, k) => b.batch.items[k]?.done(h));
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
export function sharedRunner(onSlow: (rule: string) => void, onUnavailable: () => void): RegexRunner | null {
  if (typeof Worker === "undefined") return null;
  shared ??= new RegexRunner(
    () => new Worker(new URL("./regex.worker.ts", import.meta.url), { type: "module" }),
    onSlow,
    onUnavailable,
  );
  return shared;
}
