import { expect, it } from "vitest";
import { sideCtxFor } from "./useSidePane";

const target = (local: boolean) => ({ hostId: local ? null : "h1", quick: null, ...(local ? { local } : {}) });

it("the local tab's context has no SSH route, and local only while up (Task L)", () => {
  const up = { hostId: null, backendId: "b9", state: "up" as const, target: target(true) };
  expect(sideCtxFor("L", up)).toEqual({ tabId: "L", hostId: null, backendId: "b9", route: null, local: true });
  expect(sideCtxFor("L", { ...up, state: "connecting", backendId: null }).local).toBeUndefined();
  const ssh = { hostId: "h1", backendId: "b1", state: "up" as const, target: target(false) };
  expect(sideCtxFor("t", ssh)).toEqual({ tabId: "t", hostId: "h1", backendId: "b1", route: { Session: "b1" } });
});
