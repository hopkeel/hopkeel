import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { cancelReconnect, DELAYS, stopReconnect } from "./reconnect";
import { useSessions } from "./sessions";
import { setSetting } from "./tabs";

const st = () => useSessions.getState();
const sess = (id: string) => st().sessions[id];

/** A session that was up and then lost its connection. */
function drop(reason: string | null = "connection lost") {
  const id = st().open({ hostId: "h1" });
  st().markUp(id, "b");
  st().applyEvent(id, { type: "Closed", data: reason === null ? null : { reason, hop: null } });
  return id;
}
const fail = (id: string, kind: string) => st().fail(id, { kind, message: kind });

beforeEach(() => {
  vi.useFakeTimers();
  useSessions.setState({ sessions: {} });
  setSetting({ autoReconnect: true });
});
afterEach(() => {
  vi.useRealTimers();
});

test("retries with backoff after a drop", () => {
  const id = drop();
  expect(sess(id)?.retry).toMatchObject({ n: 1 });
  expect(sess(id)?.retry?.at).toBe(Date.now() + 2000);
  vi.advanceTimersByTime(1999);
  expect(sess(id)?.state).toBe("closed");
  vi.advanceTimersByTime(1);
  expect(sess(id)?.state).toBe("connecting");
  expect(sess(id)?.attempt).toBe(1);
  fail(id, "Io");
  expect(sess(id)?.retry?.n).toBe(2);
  vi.advanceTimersByTime(3999);
  expect(sess(id)?.state).toBe("closed");
  vi.advanceTimersByTime(1);
  expect(sess(id)?.attempt).toBe(2);
});

test("a successful retry ends the run and a later drop starts again at 2 s", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  st().markUp(id, "b2");
  expect(sess(id)?.retry).toBeNull();
  st().applyEvent(id, { type: "Closed", data: { reason: "lost", hop: null } });
  expect(sess(id)?.retry?.n).toBe(1);
  expect(vi.getTimerCount()).toBe(1);
});

test("no_auto_reconnect_after_auth_failure", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  fail(id, "AuthFailed");
  expect(sess(id)?.retry).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
  vi.advanceTimersByTime(120_000);
  expect(sess(id)?.state).toBe("closed");
  expect(sess(id)?.attempt).toBe(1);
});

test("no retry after host key mismatch or rejection, or a route that cannot be built (ui-a M5)", () => {
  for (const kind of ["HostKeyMismatch", "HostKeyRejected", "Cancelled", "NotFound", "DanglingRef", "JumpCycle"]) {
    const id = drop();
    vi.advanceTimersByTime(2000);
    fail(id, kind);
    expect(vi.getTimerCount()).toBe(0);
    expect(sess(id)?.attempt).toBe(1);
  }
});

test("no retry when this device isn't in the host's vault yet: only an admin adding it helps", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  fail(id, "NotInVault");
  expect(vi.getTimerCount()).toBe(0);
  expect(sess(id)?.attempt).toBe(1);
});

test("close cancels pending retry", () => {
  const id = drop();
  st().close(id);
  expect(vi.getTimerCount()).toBe(0);
  vi.advanceTimersByTime(60_000);
  expect(sess(id)).toBeUndefined();
});

test("lock cancels pending retry", () => {
  drop();
  useSessions.setState({ sessions: {} });
  expect(vi.getTimerCount()).toBe(0);
});

test("manual reconnect and Cancel stop the run", () => {
  const a = drop();
  st().reconnect(a);
  expect(vi.getTimerCount()).toBe(0);
  expect(sess(a)?.retry).toBeNull();
  const b = drop();
  cancelReconnect(b);
  expect(vi.getTimerCount()).toBe(0);
  expect(sess(b)?.retry).toBeNull();
  expect(sess(b)?.state).toBe("closed");
});

test("gives up after 6", () => {
  const id = drop();
  for (let i = 0; i < DELAYS.length; i++) {
    expect(sess(id)?.retry).toMatchObject({ n: i + 1 });
    vi.advanceTimersByTime(DELAYS[i] ?? 0);
    expect(sess(id)?.attempt).toBe(i + 1);
    fail(id, "Timeout");
  }
  expect(sess(id)?.retry).toEqual({ n: 6, at: 0 });
  expect(vi.getTimerCount()).toBe(0);
  vi.advanceTimersByTime(120_000);
  expect(sess(id)?.attempt).toBe(6);
});

test("a clean exit, a failed first connect, the setting off and the local shell never retry", () => {
  const exit = st().open({ hostId: "h1" });
  st().markUp(exit, "b");
  st().applyEvent(exit, { type: "Exit", data: 0 });
  const never = st().open({ hostId: "h1" });
  fail(never, "Io");
  const local = st().open({ local: true });
  st().markUp(local, "b");
  st().applyEvent(local, { type: "Closed", data: null });
  expect(vi.getTimerCount()).toBe(0);
  setSetting({ autoReconnect: false });
  vi.clearAllTimers(); // the settings save debounce
  const off = drop();
  expect(sess(off)?.retry).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

test("turning the setting off cancels a pending retry", () => {
  const id = drop();
  expect(sess(id)?.retry?.n).toBe(1);
  setSetting({ autoReconnect: false });
  vi.advanceTimersByTime(60_000);
  expect(sess(id)?.attempt).toBe(0);
  expect(sess(id)?.retry).toBeNull();
});

test("a split tab's second pane reconnects on its own after a drop", () => {
  const tab = st().open({ hostId: "h1" });
  const pane = st().open({ hostId: "h1" }, "web", tab);
  st().markUp(tab, "b1");
  st().markUp(pane, "b2");
  st().applyEvent(pane, { type: "Closed", data: { reason: "lost", hop: null } });
  expect(sess(pane)?.retry?.n).toBe(1);
  expect(sess(tab)?.retry).toBeNull();
  vi.advanceTimersByTime(2000);
  expect(sess(pane)).toMatchObject({ state: "connecting", attempt: 1, tab });
  expect(sess(tab)?.state).toBe("up");
});

test("the try count stays visible while that try is dialing (brief R gap 2)", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  expect(sess(id)).toMatchObject({ state: "connecting", retry: { n: 1 } });
  fail(id, "Io");
  vi.advanceTimersByTime(4000);
  expect(sess(id)).toMatchObject({ state: "connecting", retry: { n: 2 } });
});

test("Cancel during a try abandons the dial and leaves the closed state, with no further tries (brief R gap 3)", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  const attempt = sess(id)?.attempt ?? 0;
  stopReconnect(id);
  // A new attempt number: the dialing attempt's events and result are dropped, and the dial is not restarted.
  expect(sess(id)).toMatchObject({ state: "closed", retry: null, attempt: attempt + 1 });
  expect(vi.getTimerCount()).toBe(0);
  // A late failure of the abandoned try does not restart the run.
  st().applyEvent(id, { type: "Closed", data: null }, attempt);
  vi.advanceTimersByTime(120_000);
  expect(sess(id)).toMatchObject({ state: "closed", retry: null, attempt: attempt + 1 });
});

test("Cancel during the countdown stops the timer and keeps the session closed", () => {
  const id = drop();
  stopReconnect(id);
  expect(sess(id)).toMatchObject({ state: "closed", retry: null, attempt: 0 });
  expect(vi.getTimerCount()).toBe(0);
});

test("a view crash during a try, then Reload, ends the run (Pane's onReload; task R fix 7)", () => {
  const id = drop();
  vi.advanceTimersByTime(2000);
  // PanelBoundary's onCrash fails the session first, so Reload is never reachable while a try dials.
  fail(id, "Error");
  expect(sess(id)?.state).toBe("closed");
  st().reconnect(id);
  expect(sess(id)).toMatchObject({ state: "connecting", retry: null });
  expect(vi.getTimerCount()).toBe(0);
});

test("a remote desktop tab's drop is left to its own single retry", () => {
  const remote = { serverId: "s", serverName: "S", dataSource: "d", connectionId: "1", protocol: "rdp" };
  const id = st().open({ remote }, "Office RDP");
  st().markUp(id, null);
  st().applyEvent(id, { type: "Closed", data: { reason: "The desktop couldn't be reached.", hop: null } });
  expect(sess(id)?.retry).toBeNull();
  vi.advanceTimersByTime(60_000);
  expect(sess(id)?.state).toBe("closed");
});
