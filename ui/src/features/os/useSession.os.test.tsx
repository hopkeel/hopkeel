import { act, render } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { OsInfoDto, SessionEvent } from "../../bindings";

type Ch = { onmessage: (ev: SessionEvent) => void };
const channels: Ch[] = [];
const detectArgs: unknown[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("../../bindings", () => ({
  commands: {
    // why: the mocked Channel is the object useSession hands to connect as onEvent.
    connect: (...a: unknown[]) => (detectArgs.push(a[4]), channels.push(a[6] as Ch), new Promise<string>(() => {})),
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionAck: async () => {},
  },
}));
import { useSessions } from "../../state/sessions";
import { useSession } from "../terminal/useSession";
import { useOsCache } from "./osCache";
import { useSettings } from "../../state/tabs";

const OS: OsInfoDto = { id: "alpine", id_like: [], pretty: "Alpine Linux v3.20", kernel: "Linux 6.6", arch: "x86_64" };
const fakeTerm = () => ({
  cols: 80,
  rows: 24,
  reset() {},
  write() {},
  onData: () => ({ dispose() {} }),
  onBinary: () => ({ dispose() {} }),
  onResize: () => ({ dispose() {} }),
});
function Probe({ id }: { id: string }) {
  const [term] = useState(fakeTerm);
  // why: the hook only calls the members fakeTerm provides; a real xterm cannot run in jsdom.
  useSession(id, term as unknown as Parameters<typeof useSession>[1]);
  return null;
}

beforeEach(() => {
  channels.length = 0;
  detectArgs.length = 0;
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useOsCache.setState({ entries: {} });
});

it("OsDetected sets the session's OS and caches it for a saved host only", () => {
  const host = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  const quick = useSessions.getState().open({ quick: "a@b" });
  render(
    <>
      <Probe id={host} />
      <Probe id={quick} />
    </>,
  );
  expect(channels).toHaveLength(2);
  expect(detectArgs).toEqual([true, true]);
  act(() => channels.forEach((c) => c.onmessage({ type: "OsDetected", data: OS })));
  expect(useSessions.getState().sessions[host]?.os).toEqual(OS);
  expect(useSessions.getState().sessions[quick]?.os).toEqual(OS);
  expect(Object.keys(useOsCache.getState().entries)).toEqual(["h1"]);
  expect(useOsCache.getState().entries.h1).toMatchObject(OS);
});

it("with Detect the remote OS off, connect is told so", () => {
  useSettings.setState({ detectOs: false });
  const host = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  render(<Probe id={host} />);
  expect(detectArgs).toEqual([false]);
  useSettings.setState({ detectOs: true });
});
