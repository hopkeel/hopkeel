import { renderHook } from "@testing-library/react";
import { StrictMode } from "react";
import { expect, it, vi } from "vitest";

const chans = vi.hoisted(() => [] as { onmessage: (v: unknown) => void }[]);
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
    constructor() {
      chans.push(this);
    }
  },
}));
const { sessionWrite, next, slow } = vi.hoisted(() => {
  const gate = { on: false, release: () => {} };
  return { sessionWrite: vi.fn(async (..._a: unknown[]) => {}), next: { n: 0 }, slow: gate };
});
vi.mock("../../bindings", () => ({
  commands: {
    connect: async () => `b${++next.n}`,
    sessionWrite,
    sessionAck: async () => {},
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionResize: async () => {},
    listSnippets: async () => {
      if (slow.on) {
        await new Promise<void>((r) => (slow.release = r));
      }
      return [{ id: "s1", label: "S", body: "echo {{x:1}}" }];
    },
  },
}));
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useSession } from "./useSession";

const term = () =>
  ({
    cols: 80,
    rows: 24,
    reset() {},
    write: (_c: unknown, done?: () => void) => done?.(),
    onData: () => ({ dispose() {} }),
    onBinary: () => ({ dispose() {} }),
    onResize: () => ({ dispose() {} }),
  }) as never;
const tick = () => new Promise((r) => setTimeout(r, 20));

it("startup snippet written once per connect", async () => {
  useHosts.setState({ hosts: [{ id: "h1", startup_snippet: "s1" } as never] });
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  const t = term();
  renderHook(() => useSession(id, t), { wrapper: StrictMode });
  await tick();
  // Each attempt creates its data channel, then its event channel; the live StrictMode attempt is the last.
  const live = chans[chans.length - 2];
  expect(sessionWrite).not.toHaveBeenCalled();
  live?.onmessage(new ArrayBuffer(2).slice(0));
  live?.onmessage(new ArrayBuffer(2));
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  const [target, bytes] = sessionWrite.mock.calls[0] as unknown as [string, number[]];
  expect(target).toBe(useSessions.getState().sessions[id]?.backendId);
  expect(new TextDecoder().decode(new Uint8Array(bytes))).toBe("echo 1");
  // Reconnect is a new attempt: runs again.
  useSessions.getState().reconnect(id);
  await tick();
  chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(2);
});

it("a reconnect during the snippet fetch writes nothing for the stale attempt", async () => {
  sessionWrite.mockClear();
  slow.on = true;
  useHosts.setState({ hosts: [{ id: "h1", startup_snippet: "s1" } as never] });
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term()));
  await tick();
  chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
  await tick();
  useSessions.getState().reconnect(id);
  slow.release();
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
});

it("initial input written once instead of the startup snippet, and not again on reconnect", async () => {
  sessionWrite.mockClear();
  slow.on = false;
  useHosts.setState({ hosts: [{ id: "h1", startup_snippet: "s1" } as never] });
  const id = useSessions
    .getState()
    .open({ hostId: "h1" }, "web", undefined, { initialInput: "docker exec -it 'a1' sh\n" });
  renderHook(() => useSession(id, term()), { wrapper: StrictMode });
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
  chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
  await tick();
  const sent = sessionWrite.mock.calls.map((c) => new TextDecoder().decode(new Uint8Array(c[1] as number[])));
  expect(sent).toEqual(["docker exec -it 'a1' sh\n"]);
  expect(useSessions.getState().sessions[id]?.initialInput).toBeUndefined();
  useSessions.getState().reconnect(id);
  await tick();
  chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
  await tick();
  // The reconnect is a plain attempt again: the startup snippet runs, the exec does not.
  expect(sessionWrite).toHaveBeenCalledTimes(2);
  expect(new TextDecoder().decode(new Uint8Array(sessionWrite.mock.calls[1]?.[1] as number[]))).toBe("echo 1");
});
