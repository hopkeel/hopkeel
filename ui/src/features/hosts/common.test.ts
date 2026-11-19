import { expect, it } from "vitest";
import { inheritedJump, type Level } from "./common";

const empty = {
  identity: null,
  no_identity: false,
  proxy: null,
  no_proxy: false,
  jump: null,
  env: null,
  startup_snippet: null,
  terminal: null,
  detect_os: null,
  agent_forward: null,
};
it("inherited jump list containing the host is cut to the hops before it", () => {
  const chain: Level[] = [
    { path: [], s: empty },
    { path: ["prod"], s: { ...empty, jump: ["b1", "b2", "b3"] } },
  ];
  expect(inheritedJump(chain, "b2")).toEqual({ value: ["b1"], from: "prod" });
  expect(inheritedJump(chain, "other")).toEqual({ value: ["b1", "b2", "b3"], from: "prod" });
  expect(inheritedJump(chain, null)?.value).toEqual(["b1", "b2", "b3"]);
});
