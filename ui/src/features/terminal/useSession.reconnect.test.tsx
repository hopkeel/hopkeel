import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";

const { connect, sessionClose, pending } = vi.hoisted(() => {
  const waiting: ((id: string) => void)[] = [];
  return {
    pending: waiting,
    connect: vi.fn(() => new Promise<string>((r) => waiting.push(r))),
    sessionClose: vi.fn(async (_id: string) => {}),
  };
});
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
  },
}));
vi.mock("../../bindings", () => ({
  commands: {
    connect,
    sessionClose,
    sessionAck: async () => {},
    sessionWrite: async () => {},
    sessionResize: async () => {},
  },
}));
import { useSessions } from "../../state/sessions";
import { useSession } from "./useSession";

const term = (reset: () => void) =>
  ({
    cols: 80,
    rows: 24,
    reset,
    write: (_c: unknown, done?: () => void) => done?.(),
    onData: () => ({ dispose() {} }),
    onBinary: () => ({ dispose() {} }),
    onResize: () => ({ dispose() {} }),
  }) as never;
const tick = () => new Promise((r) => setTimeout(r, 20));

it("a reconnect keeps the last output until the new try has output or is up (brief R: dimmed output behind)", async () => {
  const reset = vi.fn();
  const id = useSessions.getState().open({ quick: "a@b" }, "h");
  renderHook(() => useSession(id, term(reset)));
  await act(async () => pending.shift()?.("b1"));
  expect(reset).toHaveBeenCalledTimes(1);
  act(() => useSessions.getState().applyEvent(id, { type: "Closed", data: { reason: "lost", hop: 0 } }));
  act(() => useSessions.getState().reconnect(id));
  await tick();
  expect(connect).toHaveBeenCalledTimes(2);
  // Dialing: the old output stays behind the overlay.
  expect(reset).toHaveBeenCalledTimes(1);
  await act(async () => pending.shift()?.("b2"));
  expect(reset).toHaveBeenCalledTimes(2);
});

it("Cancel abandons the dial: no new dial, and the session it later yields is closed (brief R gap 3)", async () => {
  connect.mockClear();
  sessionClose.mockClear();
  const id = useSessions.getState().open({ quick: "a@b" }, "h");
  renderHook(() =>
    useSession(
      id,
      term(() => {}),
    ),
  );
  await tick();
  expect(connect).toHaveBeenCalledTimes(1);
  act(() => useSessions.getState().abandon(id));
  await tick();
  expect(connect).toHaveBeenCalledTimes(1);
  expect(useSessions.getState().sessions[id]?.state).toBe("closed");
  await act(async () => pending.shift()?.("late"));
  expect(sessionClose).toHaveBeenCalledWith("late");
  expect(useSessions.getState().sessions[id]?.state).toBe("closed");
});
