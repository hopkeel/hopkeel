import { act, render, renderHook, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
  },
}));
const { sessionWrite, next } = vi.hoisted(() => ({
  sessionWrite: vi.fn(async (..._a: unknown[]) => {}),
  next: { n: 0 },
}));
vi.mock("../../bindings", () => ({
  commands: {
    connect: async () => `back${++next.n}`,
    sessionWrite,
    sessionAck: async () => {},
    sessionClose: async () => {},
    sessionResize: async () => {},
  },
}));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { useSession } from "../terminal/useSession";
import { BroadcastBar, BroadcastDialog } from "./Broadcast";
import { splitPane, usePanes } from "./panes";

/** A stand-in xterm that hands back its onData listener so the test can type into it. */
const term = () => {
  const t = {
    type: (_d: string) => {},
    cols: 80,
    rows: 24,
    reset() {},
    write: (_c: unknown, done?: () => void) => done?.(),
    onData: (cb: (d: string) => void) => {
      t.type = cb;
      return { dispose() {} };
    },
    onBinary: () => ({ dispose() {} }),
    onResize: () => ({ dispose() {} }),
  };
  return t;
};
const tick = () => act(() => new Promise((r) => setTimeout(r, 0)));

beforeEach(() => {
  sessionWrite.mockClear();
  next.n = 0;
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null });
  useUi.setState({ active: "hosts" });
});

/** One tab with three panes, each connected through its own useSession (backends back1..back3). */
async function threePanes() {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  const c = splitPane(a, "column");
  const terms = [a, b, c].map((id) => {
    const t = term();
    renderHook(() => useSession(id, t as never));
    return t;
  });
  await tick();
  return { a, b, c, terms };
}
const written = () => sessionWrite.mock.calls.map((c) => c[0]);

it("broadcast writes to up targets only", async () => {
  const { a, b, c, terms } = await threePanes();
  // Off: a keystroke goes to its own pane only.
  terms[0]?.type("x");
  await tick();
  expect(written()).toEqual(["back1"]);

  sessionWrite.mockClear();
  act(() => usePanes.getState().setBroadcast(a, [a, b, c]));
  // c dropped: it stays a target, and is skipped silently.
  act(() => useSessions.getState().applyEvent(c, { type: "Closed", data: null }));
  terms[1]?.type("ls\r");
  await tick();
  expect(written().sort()).toEqual(["back1", "back2"]);
  expect(sessionWrite).toHaveBeenCalledWith("back1", [108, 115, 13]);
  expect(usePanes.getState().broadcast[a]).toEqual([a, b, c]);

  // A pane that is not a target types only into itself.
  sessionWrite.mockClear();
  act(() => usePanes.getState().setBroadcast(a, [a, b]));
  terms[2]?.type("q");
  await tick();
  expect(written()).toEqual(["back3"]); // its own write only (the view disables stdin once closed)
  sessionWrite.mockClear();
  terms[0]?.type("q");
  await tick();
  expect(written().sort()).toEqual(["back1", "back2"]);
});

it("broadcast bar visible while on and Stop clears targets", async () => {
  const user = userEvent.setup();
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  render(
    <>
      <BroadcastBar tabId={a} />
      <BroadcastDialog />
    </>,
  );
  expect(screen.queryByText(/Typing goes to/)).toBeNull();

  // Broadcast… opens a checklist of the tab's panes; Start turns it on for the checked ones.
  act(() => usePanes.setState({ picking: a }));
  const boxes = await screen.findAllByRole("checkbox");
  expect(boxes).toHaveLength(2);
  for (const box of boxes) await user.click(box);
  await user.click(screen.getByRole("button", { name: "Start" }));
  expect(usePanes.getState().broadcast[a]).toEqual([a, b]);

  expect(screen.getByRole("status")).toHaveTextContent("Typing goes to 2 panes · Stop");
  await user.click(screen.getByRole("button", { name: "Stop" }));
  expect(usePanes.getState().broadcast[a] ?? []).toEqual([]);
  expect(screen.queryByText(/Typing goes to/)).toBeNull();
});
