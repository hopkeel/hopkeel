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
const { sessionWrite, next } = vi.hoisted(() => ({ sessionWrite: vi.fn(async () => {}), next: { n: 0 } }));
vi.mock("../../bindings", () => ({
  commands: {
    connect: async () => `b${++next.n}`,
    sessionWrite,
    sessionAck: async () => {},
    sessionClose: async () => {},
    sessionResize: async () => {},
    listSnippets: async () => [{ id: "s1", label: "S", body: "echo {{x:1}}" }],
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
  live?.onmessage(new ArrayBuffer(2).slice(0));
  live?.onmessage(new ArrayBuffer(2));
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  // Reconnect is a new attempt: runs again.
  useSessions.getState().reconnect(id);
  await tick();
  chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(2);
});
