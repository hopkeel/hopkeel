import { expect, test } from "vitest";
import { useSessions } from "./sessions";

test("Closed twice is idempotent", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h1" });
  applyEvent(id, { type: "Closed", data: "connection lost" });
  const first = useSessions.getState().sessions[id];
  applyEvent(id, { type: "Closed", data: null });
  const second = useSessions.getState().sessions[id];
  expect(second.state).toBe("closed");
  expect(second.reason).toBe("connection lost");
  expect(second).toEqual(first);
});

test("progress persists per hop", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ quick: "a@b" });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Connecting" } } });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Up" } } });
  const s = useSessions.getState().sessions[id];
  expect(s.progress).toHaveLength(1);
  expect(s.state).toBe("up");
});
