import { act, renderHook } from "@testing-library/react";
import { Terminal } from "@xterm/xterm";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useUnseen } from "../../app/sessionMarks";
import { useSessions } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { setActive } from "../../state/ui";
import { useNotices } from "../notify/store";
import { flushProgress, onOsc133, useFinishedToast, useTasks } from "./finished";
import { useTaskWatch } from "./useTermWatch";

let a = "";
let b = "";
const T0 = new Date("2026-11-22T10:00:00Z").getTime();
const at = (ms: number) => vi.setSystemTime(T0 + ms);
const task = (id: string) => useTasks.getState().tasks[id];

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(T0);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  useSessions.setState({ sessions: {} });
  useTasks.setState({ tasks: {} });
  useNotices.setState({ items: [] });
  useUnseen.setState({ tabs: [] });
  useFinishedToast.setState({ toast: null });
  setSetting({ finishedNotices: true });
  a = useSessions.getState().open({ quick: "me@alpha" }, "alpha");
  b = useSessions.getState().open({ quick: "me@bravo" }, "bravo");
  useSessions.getState().markUp(a, "b-a");
  useSessions.getState().markUp(b, "b-b");
  setActive(a);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function watched(id: string) {
  const term = new Terminal({ rows: 10, cols: 60, allowProposedApi: true });
  const hook = renderHook(() => useTaskWatch(id, term));
  const write = (s: string) => act(() => new Promise<void>((r) => term.write(s, r)));
  return { term, hook, write };
}

it("OSC 133 and 9;4 reach the task through xterm; Enter starts a run, but not on the alternate screen", async () => {
  const { term, hook, write } = watched(b);
  await write("\x1b]9;4;1;42\x07");
  expect(task(b)?.progress).toMatchObject({ state: 1, percent: 42 });
  await write("\x1b]9;4;0\x07\x1b]133;C;cmdline=make all\x07");
  act(() => flushProgress());
  expect(task(b)?.progress).toBeNull();
  expect(task(b)?.run?.command).toBe("make all");
  at(20_000);
  await write("\x1b]133;D;2\x07");
  expect(task(b)?.done).toMatchObject({ exit: 2, command: "make all" });
  // Without marks (a fresh session): Enter starts a run; on the alternate screen it is the program's.
  const c = watched(a);
  await c.write("\x1b[?1049h");
  act(() => c.term.input("\r"));
  expect(task(a)?.run ?? null).toBeNull();
  await c.write("\x1b[?1049l");
  act(() => c.term.input("\r"));
  expect(task(a)?.run).not.toBeNull();
  // Unmounted: nothing more reaches the store.
  hook.unmount();
  await write("\x1b]9;4;1;10\x07");
  act(() => flushProgress());
  expect(task(b)?.progress ?? null).toBeNull();
  term.dispose();
});

it("command text is cleaned: no controls, bidi or zero-width characters, one line, at most 80 characters", () => {
  onOsc133(b, "C;cmdline=deploy‮​ --now\x1b[31m");
  expect(task(b)?.run?.command).toBe("deploy --now[31m");
  onOsc133(b, "C;cmdline_url=echo%0Ahi%20there");
  expect(task(b)?.run?.command).toBe("echo hi there");
  onOsc133(b, "C;cmdline_url=bad%E0%A4%A");
  expect(task(b)?.run?.command).toBeNull();
  onOsc133(b, `C;cmdline=${"x".repeat(500)}`);
  expect(task(b)?.run?.command?.length).toBeLessThanOrEqual(80);
  // A huge payload is cut before it is decoded or cleaned.
  const t0 = performance.now();
  onOsc133(b, `C;cmdline_url=${"%41".repeat(3_000_000)}`);
  expect(performance.now() - t0).toBeLessThan(200);
  expect(task(b)?.run?.command).toMatch(/^A+$/);
});

it("finishing again and again in one session leaves one bell entry and one toast", () => {
  for (let i = 1; i <= 5; i++) {
    onOsc133(b, "C");
    at(i * 60_000);
    onOsc133(b, `D;${i}`);
  }
  expect(useNotices.getState().items).toHaveLength(1);
  expect(useNotices.getState().items[0]?.source).toMatch(/exited 5$/);
  expect(useFinishedToast.getState().toast?.body).toMatch(/exited 5$/);
});
