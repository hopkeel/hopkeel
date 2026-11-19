import { act, renderHook } from "@testing-library/react";
import { StrictMode } from "react";
import { expect, it, vi } from "vitest";

const { connect, sessionClose, cancelConnect, pending } = vi.hoisted(() => {
  const waiting: ((id: string) => void)[] = [];
  return {
    pending: waiting,
    connect: vi.fn(() => new Promise<string>((r) => waiting.push(r))),
    sessionClose: vi.fn(async (_id: string) => {}),
    cancelConnect: vi.fn(async (_attempt: string) => null),
  };
});
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
  },
}));
vi.mock("../prompts/dismiss", () => ({ dismissAttempt: vi.fn() }));
vi.mock("../../bindings", () => ({
  commands: {
    connect,
    sessionClose,
    cancelConnect,
    sessionAck: async () => {},
    sessionWrite: async () => {},
    sessionResize: async () => {},
  },
}));
import { stopReconnect } from "../../state/reconnect";
import { useSessions } from "../../state/sessions";
import { dismissAttempt } from "../prompts/dismiss";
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

it("Cancel (stopReconnect) cancels the backend dial of that attempt and closes its prompts (task R fix 1)", async () => {
  connect.mockClear();
  cancelConnect.mockClear();
  const id = useSessions.getState().open({ quick: "a@b" }, "h");
  const { unmount } = renderHook(() =>
    useSession(
      id,
      term(() => {}),
    ),
  );
  await tick();
  const attempt = (connect.mock.calls[0] as unknown as unknown[])[7];
  expect(typeof attempt).toBe("string");
  act(() => stopReconnect(id));
  expect(cancelConnect).toHaveBeenCalledWith(attempt);
  expect(dismissAttempt).toHaveBeenCalledWith(attempt);
  // The abandoned attempt is not cancelled a second time when the view goes.
  unmount();
  expect(cancelConnect).toHaveBeenCalledTimes(1);
});

it("closing the tab mid-dial cancels the dial; closing a live one does not", async () => {
  connect.mockClear();
  cancelConnect.mockClear();
  const a = useSessions.getState().open({ quick: "a@b" }, "h");
  const dialing = renderHook(() =>
    useSession(
      a,
      term(() => {}),
    ),
  );
  await tick();
  dialing.unmount();
  expect(cancelConnect).toHaveBeenCalledTimes(1);
  const b = useSessions.getState().open({ quick: "a@b" }, "h");
  const live = renderHook(() =>
    useSession(
      b,
      term(() => {}),
    ),
  );
  await tick();
  await act(async () => pending.pop()?.("b9"));
  live.unmount();
  expect(cancelConnect).toHaveBeenCalledTimes(1);
});

it("a StrictMode double mount leaves exactly one live dial (task R fix 2)", async () => {
  connect.mockClear();
  cancelConnect.mockClear();
  const id = useSessions.getState().open({ quick: "a@b" }, "h");
  renderHook(
    () =>
      useSession(
        id,
        term(() => {}),
      ),
    { wrapper: StrictMode },
  );
  await tick();
  const attempts = connect.mock.calls.map((c) => (c as unknown as unknown[])[7]);
  expect(attempts).toHaveLength(2);
  expect(attempts[0]).not.toBe(attempts[1]);
  // The first mount's dial is cancelled (the backend refuses it even if this arrives first); the second stays.
  expect(cancelConnect.mock.calls).toEqual([[attempts[0]]]);
});
