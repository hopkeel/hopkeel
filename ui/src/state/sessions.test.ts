import { expect, test } from "vitest";
import { useSessions } from "./sessions";

test("Closed twice is idempotent", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h1" });
  applyEvent(id, { type: "Closed", data: "connection lost" });
  const first = useSessions.getState().sessions[id];
  applyEvent(id, { type: "Closed", data: null });
  const second = useSessions.getState().sessions[id];
  expect(second?.state).toBe("closed");
  expect(second?.reason).toBe("connection lost");
  expect(second).toEqual(first);
});

test("progress persists per hop", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ quick: "a@b" });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Connecting" } } });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Up" } } });
  const s = useSessions.getState().sessions[id];
  expect(s?.progress).toHaveLength(1);
  expect(s?.state).toBe("connecting");
});

test("up only after markUp, not from Progress", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h" });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Up" } } });
  applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "b", state: { type: "Connecting" } } });
  expect(useSessions.getState().sessions[id]?.state).toBe("connecting");
  useSessions.getState().markUp(id);
  expect(useSessions.getState().sessions[id]?.state).toBe("up");
  applyEvent(id, { type: "Closed", data: null });
  useSessions.getState().markUp(id);
  expect(useSessions.getState().sessions[id]?.state).toBe("closed");
});

test("stale attempt events are ignored after reconnect", () => {
  const { open, applyEvent, reconnect } = useSessions.getState();
  const id = open({ hostId: "h" });
  const a0 = useSessions.getState().sessions[id]?.attempt;
  reconnect(id);
  applyEvent(id, { type: "Closed", data: "old" }, a0);
  expect(useSessions.getState().sessions[id]?.state).toBe("connecting");
});

// Task 28: the connection log.
const line = (text: string, at_ms = 5, level: "Info" | "Warn" | "Error" = "Info") =>
  ({ type: "Log", data: { at_ms, hop: 0, level, text } }) as const;

test("log lines collect per attempt and a reconnect starts a new list", () => {
  const { open, applyEvent, reconnect } = useSessions.getState();
  const id = open({ hostId: "h" });
  const before = Date.now();
  applyEvent(id, line("tcp 10.0.0.1:22 connected", 30));
  applyEvent(id, line("auth password · accepted", 40));
  const s = useSessions.getState().sessions[id];
  expect(s?.log.map((l) => l.text)).toEqual(["tcp 10.0.0.1:22 connected", "auth password · accepted"]);
  // The attempt's wall-clock start is taken from the first line: received now, 30 ms in.
  expect(s?.logStart).toBeGreaterThanOrEqual(before - 30);
  expect(s?.logStart).toBeLessThanOrEqual(Date.now() - 30);
  reconnect(id);
  expect(useSessions.getState().sessions[id]?.log).toEqual([]);
  applyEvent(id, line("old attempt"), 0);
  expect(useSessions.getState().sessions[id]?.log).toEqual([]);
  applyEvent(id, line("new attempt"), 1);
  expect(useSessions.getState().sessions[id]?.log.map((l) => l.text)).toEqual(["new attempt"]);
});

test("the log keeps at most 500 lines", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h" });
  for (let i = 0; i < 520; i++) applyEvent(id, line(`l${i}`));
  const log = useSessions.getState().sessions[id]?.log ?? [];
  expect(log).toHaveLength(500);
  expect(log[499]?.text).toBe("l499");
});

test("the log panel opens per session and survives a reconnect", () => {
  const { open, setLogOpen, reconnect } = useSessions.getState();
  const id = open({ hostId: "h" });
  expect(useSessions.getState().sessions[id]?.logOpen).toBe(false);
  setLogOpen(id, true);
  reconnect(id);
  expect(useSessions.getState().sessions[id]?.logOpen).toBe(true);
});
