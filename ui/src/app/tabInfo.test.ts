import { expect, it } from "vitest";
import type { ChainProgressDto } from "../bindings";
import type { Session } from "../state/sessions";
import { envTag, isDirect, routeLine, sessionStatus } from "./tabInfo";

const hop = (hop_index: number, state: ChainProgressDto["state"], label = `h${hop_index}`): ChainProgressDto => ({
  hop_index,
  label,
  state,
});
const s = (p: Partial<Session>): Session => ({
  tab: "t",
  title: "t",
  hostId: null,
  target: { hostId: null, quick: "t" },
  state: "connecting",
  progress: [],
  reason: null,
  error: null,
  attempt: 0,
  warnings: [],
  pinned: false,
  restored: false,
  termTheme: null,
  os: null,
  log: [],
  logStart: 0,
  logOpen: false,
  lost: null,
  oscTitle: null,
  foreground: null,
  backendId: null,
  dropped: false,
  retry: null,
  ...p,
});

it("envTag maps prod/production to PROD and staging/stg to STG", () => {
  expect(envTag(["web", "prod"])).toBe("PROD");
  expect(envTag(["Production"])).toBe("PROD");
  expect(envTag(["staging"])).toBe("STG");
  expect(envTag(["STG"])).toBe("STG");
  expect(envTag(["dev"])).toBeNull();
  expect(envTag([])).toBeNull();
  expect(envTag(["stg", "prod"])).toBe("PROD");
});

it("sessionStatus tells failed from plain closed", () => {
  expect(sessionStatus(s({ state: "up" }))).toBe("up");
  expect(sessionStatus(s({ state: "connecting" }))).toBe("connecting");
  expect(sessionStatus(s({ state: "closed", reason: "Session ended" }))).toBe("closed");
  expect(sessionStatus(s({ state: "closed", error: { kind: "Ssh", message: "refused" } }))).toBe("failed");
  expect(sessionStatus(s({ state: "closed", progress: [hop(0, { type: "Failed", data: "x" })] }))).toBe("failed");
});

it("a remote tab waiting on a sign-in is not connected, not failed; a removed server is failed", () => {
  const closed = (kind: string) => s({ state: "closed", error: { kind, message: "x" } });
  expect(sessionStatus(closed("SignedOut"))).toBe("idle");
  expect(sessionStatus(closed("SignInNeeded"))).toBe("idle");
  expect(sessionStatus(closed("ServerGone"))).toBe("failed");
});

it("routeLine words each state without inventing hops", () => {
  const up = { type: "Up" } as const;
  expect(routeLine(s({ state: "up", progress: [hop(0, up), hop(1, up), hop(2, up)] }), 3)).toBe(
    "Connected through 2 jumps",
  );
  expect(routeLine(s({ state: "up", progress: [hop(0, up), hop(1, up)] }), 0)).toBe("Connected through 1 jump");
  expect(routeLine(s({ state: "up", progress: [hop(0, up)] }), 0)).toBe("Connected · direct");
  expect(routeLine(s({}), 0)).toBe("Connecting");
  expect(routeLine(s({ progress: [hop(0, up), hop(1, { type: "Authenticating" })] }), 0)).toBe("Connecting · hop 2");
  expect(routeLine(s({ progress: [hop(0, up), hop(1, { type: "Authenticating" })] }), 3)).toBe(
    "Connecting · hop 2 of 3",
  );
  expect(
    routeLine(s({ state: "closed", progress: [hop(0, up), hop(1, { type: "Failed", data: "host key changed" })] }), 3),
  ).toBe("Failed at hop 2 · host key changed");
  expect(routeLine(s({ state: "closed", error: { kind: "Ssh", message: "refused" } }), 0)).toBe("Failed · refused");
  expect(routeLine(s({ state: "closed", reason: "Session ended" }), 0)).toBe("Closed · Session ended");
});

it("routeLine never counts hops on a direct connection", () => {
  const up = { type: "Up" } as const;
  expect(routeLine(s({ state: "up", progress: [hop(0, up)] }), 1)).toBe("Connected · direct");
  expect(routeLine(s({ progress: [hop(0, { type: "Authenticating" })] }), 1)).toBe("Connecting");
  expect(routeLine(s({ state: "closed", progress: [hop(0, { type: "Failed", data: "connection refused" })] }), 1)).toBe(
    "Failed · connection refused",
  );
  expect(isDirect(s({ progress: [hop(0, up)] }), 0)).toBe(true);
  expect(isDirect(s({}), 2)).toBe(false);
  expect(isDirect(s({ progress: [hop(0, up), hop(1, up)] }), 0)).toBe(false);
});

it("routeLine names a remote desktop, its protocol and its server", () => {
  const target = {
    hostId: null,
    quick: null,
    remote: { serverId: "s", serverName: "Work desktops", dataSource: "d", connectionId: "1", protocol: "rdp" },
  };
  expect(routeLine(s({ target, state: "up" }), 0)).toBe("Remote desktop · RDP · Work desktops");
  expect(routeLine(s({ target, state: "connecting" }), 0)).toBe("Connecting · RDP · Work desktops");
  expect(routeLine(s({ target: { ...target, remote: { ...target.remote, protocol: "ssh" } }, state: "up" }), 0)).toBe(
    "Remote desktop · SSH via Guacamole · Work desktops",
  );
  expect(routeLine(s({ target, state: "closed", reason: "The session ended." }), 0)).toBe(
    "Closed · The session ended.",
  );
});
