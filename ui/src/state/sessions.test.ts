import { expect, test } from "vitest";
import type { HostSummary } from "../bindings";
import { useHosts } from "./hosts";
import { useSessions } from "./sessions";

const HOST_ROW: HostSummary = {
  id: "",
  label: "",
  folder: [],
  hostname: "",
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};

test("Closed twice is idempotent", () => {
  const { open, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h1" });
  applyEvent(id, { type: "Closed", data: { reason: "connection lost", hop: null } });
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
  useSessions.getState().markUp(id, "b");
  expect(useSessions.getState().sessions[id]?.state).toBe("up");
  applyEvent(id, { type: "Closed", data: null });
  useSessions.getState().markUp(id, "b");
  expect(useSessions.getState().sessions[id]?.state).toBe("closed");
});

test("stale attempt events are ignored after reconnect", () => {
  const { open, applyEvent, reconnect } = useSessions.getState();
  const id = open({ hostId: "h" });
  const a0 = useSessions.getState().sessions[id]?.attempt;
  reconnect(id);
  applyEvent(id, { type: "Closed", data: { reason: "old", hop: null } }, a0);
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

// Task 33: program titles (OSC 0/2) and the local foreground fallback.
const sess = (id: string) => useSessions.getState().sessions[id];
const upHost = () => {
  useHosts.setState({
    hosts: [{ ...HOST_ROW, id: "t33", label: "prod-db", hostname: "prod-db.example.net" }],
  });
  const id = useSessions.getState().open({ hostId: "t33" }, "prod-db");
  useSessions.getState().markUp(id, "b");
  return id;
};

test("a program title is sanitised and capped; an empty one clears it", () => {
  const id = upHost();
  const { setOscTitle } = useSessions.getState();
  setOscTitle(id, "  vim‮ app.toml\u0007 ");
  expect(sess(id)?.oscTitle).toBe("vim app.toml");
  setOscTitle(id, "x".repeat(300));
  expect(sess(id)?.oscTitle).toHaveLength(120);
  setOscTitle(id, "");
  expect(sess(id)?.oscTitle).toBeNull();
});

test("a title that only repeats the host is dropped", () => {
  const id = upHost();
  const { setOscTitle } = useSessions.getState();
  setOscTitle(id, "htop");
  for (const echo of ["prod-db", "prod-db.example.net", "deploy@prod-db: ~/app", "prod-db:/srv"]) {
    setOscTitle(id, echo);
    expect(sess(id)?.oscTitle, echo).toBeNull();
  }
});

test("an unchanged title does not touch the store", () => {
  const id = upHost();
  useSessions.getState().setOscTitle(id, "vim");
  const before = useSessions.getState().sessions;
  useSessions.getState().setOscTitle(id, " vim ");
  expect(useSessions.getState().sessions).toBe(before);
});

test("titles and the foreground clear on close, exit, failure and reconnect, and are dropped while closed", () => {
  const id = upHost();
  const { setOscTitle, applyEvent, reconnect, fail, markUp } = useSessions.getState();
  const set = () => {
    setOscTitle(id, "vim");
    applyEvent(id, { type: "Foreground", data: { name: "vim" } });
    expect(sess(id)?.oscTitle).toBe("vim");
    expect(sess(id)?.foreground).toBe("vim");
  };
  const cleared = () => {
    expect(sess(id)?.oscTitle).toBeNull();
    expect(sess(id)?.foreground).toBeNull();
  };
  set();
  applyEvent(id, { type: "Closed", data: null });
  cleared();
  // Batched output parsed after Closed can still carry a title.
  setOscTitle(id, "late");
  applyEvent(id, { type: "Foreground", data: { name: "late" } });
  cleared();
  reconnect(id);
  markUp(id, "b");
  set();
  reconnect(id);
  cleared();
  markUp(id, "b");
  set();
  applyEvent(id, { type: "Exit", data: 0 });
  cleared();
  reconnect(id);
  set();
  fail(id, { kind: "Ssh", message: "refused" });
  cleared();
});

test("a foreground name is sanitised and capped at 32", () => {
  const id = useSessions.getState().open({ local: true });
  useSessions.getState().applyEvent(id, { type: "Foreground", data: { name: `‮${"n".repeat(40)}` } });
  expect(sess(id)?.foreground).toBe("n".repeat(32));
  useSessions.getState().applyEvent(id, { type: "Foreground", data: { name: null } });
  expect(sess(id)?.foreground).toBeNull();
});

test("on a local session a foreground change clears a title set by a program that has since exited", () => {
  const { open, markUp, setOscTitle, applyEvent } = useSessions.getState();
  const id = open({ local: true });
  markUp(id, "b");
  applyEvent(id, { type: "Foreground", data: { name: "vim" } });
  setOscTitle(id, "vim notes.md");
  expect(sess(id)?.oscTitle).toBe("vim notes.md");
  applyEvent(id, { type: "Foreground", data: { name: null } });
  expect(sess(id)?.oscTitle).toBeNull();
  expect(sess(id)?.foreground).toBeNull();
});

test("backendId set on connect, cleared on reconnect", () => {
  const { open, markUp, reconnect } = useSessions.getState();
  const id = open({ hostId: "h1" });
  expect(useSessions.getState().sessions[id]?.backendId).toBeNull();
  markUp(id, "b1");
  expect(useSessions.getState().sessions[id]?.backendId).toBe("b1");
  reconnect(id);
  expect(useSessions.getState().sessions[id]?.backendId).toBeNull();
});

test("backendId is cleared when the session ends", () => {
  const { open, markUp, applyEvent } = useSessions.getState();
  const id = open({ hostId: "h1" });
  markUp(id, "b1");
  applyEvent(id, { type: "Closed", data: null });
  expect(useSessions.getState().sessions[id]?.backendId).toBeNull();
});

// Task R: a live session that drops names the hop it lost, taken from its route while it was up.
test("a drop records the lost hop's index and keeps it through the retries until up", () => {
  const { open, applyEvent, markUp, reconnect } = useSessions.getState();
  const id = open({ hostId: "h" });
  applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion-eu", state: { type: "Up" } } });
  applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "db-jump", state: { type: "Up" } } });
  applyEvent(id, { type: "Progress", data: { hop_index: 2, label: "prod-db", state: { type: "Up" } } });
  markUp(id, "b");
  expect(useSessions.getState().sessions[id]?.lost).toBeNull();
  applyEvent(id, { type: "Closed", data: { reason: "hop db-jump disconnected", hop: 1 } });
  expect(useSessions.getState().sessions[id]?.lost).toEqual({ hop: 1 });
  reconnect(id);
  expect(useSessions.getState().sessions[id]?.lost).toEqual({ hop: 1 });
  markUp(id, "b2");
  expect(useSessions.getState().sessions[id]?.lost).toBeNull();
});

test("a drop with no hop to blame is lost with no hop; a close before up is not lost", () => {
  const { open, applyEvent, markUp } = useSessions.getState();
  const up = open({ hostId: "h" });
  markUp(up, "b");
  applyEvent(up, { type: "Closed", data: null });
  expect(useSessions.getState().sessions[up]?.lost).toEqual({ hop: null });
  const early = open({ hostId: "h" });
  applyEvent(early, { type: "Closed", data: { reason: "x", hop: 0 } });
  expect(useSessions.getState().sessions[early]?.lost).toBeNull();
});

test("keeps the quiet sign-in retry's lines per attempt", () => {
  const id = useSessions.getState().open({ hostId: "h" }, "db");
  useSessions.getState().applyEvent(id, { type: "SignIn", data: { type: "Refused", kind: "Password" } });
  useSessions.getState().applyEvent(id, { type: "SignIn", data: { type: "Retried", vault: "Platform" } });
  expect(useSessions.getState().sessions[id]?.signin).toEqual([
    { type: "Refused", kind: "Password" },
    { type: "Retried", vault: "Platform" },
  ]);
  useSessions.getState().reconnect(id);
  expect(useSessions.getState().sessions[id]?.signin).toEqual([]);
});

test("a remote desktop tab keeps its connection and is titled by it", () => {
  const remote = {
    serverId: "srv",
    serverName: "Work desktops",
    dataSource: "postgresql",
    connectionId: "7",
    protocol: "rdp",
  };
  const id = useSessions.getState().open({ remote }, "Office RDP");
  const s = useSessions.getState().sessions[id];
  expect(s?.target).toEqual({ hostId: null, quick: null, remote });
  expect(s?.title).toBe("Office RDP");
  expect(s?.hostId).toBeNull();
});
