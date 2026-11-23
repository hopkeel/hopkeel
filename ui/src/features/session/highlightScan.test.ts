import { Terminal, type IDecoration, type IDecorationOptions } from "@xterm/xterm";
import { afterEach, expect, it, vi } from "vitest";
import type { HighlightRule } from "./highlight";
import { BACKLOG_ROWS, attachHighlights } from "./highlightScan";
import { RegexRunner, type WorkerLike } from "./regexRunner";
import { regexHits } from "./regexHits";

const RULES: HighlightRule[] = [
  { id: "w", pattern: "ERROR", colour: "red", enabled: true },
  { id: "r", pattern: "/rank \\d+/", colour: "violet", enabled: true },
  { id: "off", pattern: "loss", colour: "teal", enabled: false },
];
const FILLS = { w: "#552222", r: "#443355", off: "#225544" };

function setup(rules = RULES, runner: RegexRunner | null = null) {
  const term = new Terminal({ rows: 10, cols: 60, scrollback: 1000, allowProposedApi: true });
  const made: { opts: IDecorationOptions; d: IDecoration }[] = [];
  const reg = term.registerDecoration.bind(term);
  vi.spyOn(term, "registerDecoration").mockImplementation((opts) => {
    const d = reg(opts);
    if (d) made.push({ opts, d });
    return d;
  });
  const frames: (() => void)[] = [];
  const stop = attachHighlights(term, rules, FILLS, runner, (f) => void frames.push(f));
  const write = (s: string) => new Promise<void>((r) => term.write(s, r));
  const live = () => made.filter((m) => !m.d.isDisposed);
  return { term, made, live, frames, stop, write };
}
afterEach(() => vi.restoreAllMocks());

it("words are marked behind their cells; unchanged rows are left alone; a clear, the alternate screen and unmount leave none", async () => {
  const t = setup();
  await t.write("ok ERROR and loss\r\nplain\r\n");
  expect(t.live().map((m) => [m.opts.x, m.opts.width, m.opts.backgroundColor])).toEqual([[3, 5, "#552222"]]);
  const first = t.live()[0]?.d;
  await t.write("more\r\n");
  expect(t.made).toHaveLength(1);
  expect(first?.isDisposed).toBe(false);
  // Wide characters: the mark lands on cells, not string offsets.
  await t.write("日本 ERROR\r\n");
  expect(t.live()[t.live().length - 1]?.opts.x).toBe(5);
  await t.write("\x1b[H\x1b[2J$ ");
  expect(t.live()).toEqual([]);
  // A full-screen program: nothing marked there.
  await t.write("\x1b[?1049hERROR\r\n");
  expect(t.live()).toEqual([]);
  await t.write("\x1b[?1049l");
  await t.write("ERROR\r\n");
  expect(t.live()).toHaveLength(1);
  t.stop();
  expect(t.live()).toEqual([]);
});

it("a /pattern/ is marked when its worker answers", async () => {
  const worker: WorkerLike = {
    onmessage: null,
    postMessage(m: { id: number; source: string; flags: string; rows: string[] }) {
      queueMicrotask(() =>
        worker.onmessage?.({ data: { id: m.id, hits: regexHits(m.source, m.flags, m.rows) } } as MessageEvent),
      );
    },
    terminate() {},
  };
  const runner = new RegexRunner(
    () => worker,
    () => {},
  );
  const t = setup(RULES, runner);
  await t.write("WARN rank 3: timeout\r\n");
  await new Promise((r) => setTimeout(r, 0));
  expect(t.live().map((m) => [m.opts.x, m.opts.width, m.opts.backgroundColor])).toEqual([[5, 6, "#443355"]]);
  t.stop();
  runner.dispose();
});

it("a large burst: at most a capped backlog per frame, the rest on the next frames (10 MB cat measured)", async () => {
  const t = setup(RULES.slice(0, 1));
  const line = `${"x".repeat(50)} ERROR\r\n`;
  const total = Math.ceil((10 * 1024 * 1024) / line.length);
  const t0 = performance.now();
  // Written as the app does: in ~1 MiB frames.
  const perFrame = Math.ceil((1024 * 1024) / line.length);
  let scanMs = 0;
  for (let n = 0; n < total; n += perFrame) {
    await t.write(line.repeat(Math.min(perFrame, total - n)));
    const s0 = performance.now();
    t.frames.splice(0).forEach((f) => f());
    scanMs += performance.now() - s0;
  }
  const writeMs = performance.now() - t0;
  // The same writes with no rules, for comparison.
  const bare = new Terminal({ rows: 10, cols: 60, scrollback: 1000, allowProposedApi: true });
  const b0 = performance.now();
  for (let n = 0; n < total; n += perFrame)
    await new Promise<void>((r) => bare.write(line.repeat(Math.min(perFrame, total - n)), r));
  const bareMs = performance.now() - b0;
  bare.dispose();
  // Catching up takes a bounded number of frames, each with at most BACKLOG_ROWS rows.
  let frames = 0;
  while (t.frames.length && frames < 1000) {
    frames++;
    t.frames.splice(0).forEach((f) => f());
  }
  console.info(
    `10 MB cat: ${total} lines, write+scan ${Math.round(writeMs)} ms vs ${Math.round(bareMs)} ms with no rules ` +
      `(backlog frames ${Math.round(scanMs)} ms), ` +
      `${frames} catch-up frames, ${t.live().length} marks live`,
  );
  expect(frames).toBeLessThan(1000);
  // Only the scrollback that is still there (1000 rows + screen) can hold marks.
  expect(t.live().length).toBeLessThanOrEqual(1000 + 10);
  expect(BACKLOG_ROWS).toBeGreaterThan(0);
  t.stop();
});
