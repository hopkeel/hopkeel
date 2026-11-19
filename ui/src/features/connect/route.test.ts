import { expect, it } from "vitest";
import type { ChainProgressDto } from "../../bindings";
import { announce, routeNodes, routeText } from "./route";

const p = (hop_index: number, label: string, state: ChainProgressDto["state"]): ChainProgressDto => ({
  hop_index,
  label,
  state,
});
const states = (n: ReturnType<typeof routeNodes>) => n.map((x) => `${x.label}:${x.state}`);
const ROUTE = ["bastion-eu", "db-jump", "prod-db"];

it("before any event the route is the host's known hops, all idle", () => {
  expect(states(routeNodes(ROUTE, []))).toEqual(["bastion-eu:idle", "db-jump:idle", "prod-db:idle"]);
});

it("maps each ChainProgress state onto its node", () => {
  const n = routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Up" }), p(1, "db-jump", { type: "Authenticating" })]);
  expect(states(n)).toEqual(["bastion-eu:up", "db-jump:auth", "prod-db:idle"]);
  expect(states(routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Connecting" })]))[0]).toBe("bastion-eu:connecting");
});

it("a direct connection is a single node: one link from this device", () => {
  expect(states(routeNodes(["edge-switch"], [p(0, "edge-switch", { type: "Up" })]))).toEqual(["edge-switch:up"]);
});

it("the backend's flattened hop list wins over the guess (nested jumps)", () => {
  const n = routeNodes(
    ["outer-jump", "prod-db"],
    [p(0, "inner-jump", { type: "Up" }), p(1, "outer-jump", { type: "Up" }), p(2, "prod-db", { type: "Connecting" })],
  );
  expect(states(n)).toEqual(["inner-jump:up", "outer-jump:up", "prod-db:connecting"]);
});

it("mid-route through nested jumps, a jump host is never taken for the destination", () => {
  const n = routeNodes(
    ["outer-jump", "prod-db"],
    [p(0, "inner-jump", { type: "Up" }), p(1, "outer-jump", { type: "Up" })],
  );
  expect(states(n)).toEqual(["inner-jump:up", "outer-jump:up", "prod-db:idle"]);
  expect(announce(n)).toBe("outer-jump: connected");
});

it("a failure marks its node failed with the reason; the rest stays not reached", () => {
  const n = routeNodes(ROUTE, [
    p(0, "bastion-eu", { type: "Up" }),
    p(1, "db-jump", { type: "Failed", data: "io error: Connection refused" }),
  ]);
  expect(states(n)).toEqual(["bastion-eu:up", "db-jump:failed", "prod-db:idle"]);
  expect(n[1]?.failure).toBe("io error: Connection refused");
  expect(routeText(n, "prod-db", false)).toEqual({
    title: "Couldn’t reach prod-db",
    sub: "db-jump: io error: Connection refused · Retry or edit the route",
  });
});

it("titles and subtitles follow the board", () => {
  const n = routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Up" }), p(1, "db-jump", { type: "Authenticating" })]);
  expect(routeText(n, "prod-db", false)).toEqual({
    title: "Connecting to prod-db",
    sub: "through bastion-eu → db-jump · 3 hops",
  });
  // Reduced motion: no movement shows progress, so the subtitle says where it is.
  expect(routeText(n, "prod-db", true).sub).toBe("hop 2 of 3 · authenticating");
  expect(routeText(routeNodes(["edge-switch"], []), "edge-switch", false).sub).toBe("direct");
});

it("the live region names the furthest hop's state, then Connected", () => {
  expect(announce(routeNodes(ROUTE, []))).toBe("");
  expect(announce(routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Connecting" })]))).toBe("bastion-eu: connecting");
  expect(
    announce(routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Up" }), p(1, "db-jump", { type: "Authenticating" })])),
  ).toBe("db-jump: authenticating");
  expect(announce(routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Up" })]))).toBe("bastion-eu: connected");
  expect(announce(routeNodes(["edge"], [p(0, "edge", { type: "Up" })]))).toBe("Connected");
  expect(announce(routeNodes(ROUTE, [p(0, "bastion-eu", { type: "Failed", data: "timed out" })]))).toBe(
    "bastion-eu: failed, timed out",
  );
});
