import { expect, it } from "vitest";
import type { HostSummary } from "../../bindings";
import { matchesView, parseViewQuery } from "./viewQuery";

const h = (id: string, tags: string[], folder: string[] = ["prod"], label = id): HostSummary => ({
  id,
  label,
  folder,
  hostname: `${id}.example`,
  port: 22,
  tags,
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const hosts = [h("db-1", ["postgres"]), h("db-2", ["postgres", "eu"]), h("api-1", ["eu"]), h("web", [], ["staging"])];
const ids = (q: string, ctx: { connected: Set<string>; vault?: string }) =>
  hosts.filter((x) => matchesView(x, parseViewQuery(q), ctx)).map((x) => x.id);

it('viewQuery: "#postgres vault:Platform" matches only tagged hosts in that vault', () => {
  expect(ids("#postgres vault:Platform", { connected: new Set(), vault: "Platform" })).toEqual(["db-1", "db-2"]);
  expect(ids("#postgres vault:Platform", { connected: new Set(), vault: "personal" })).toEqual([]);
  expect(ids("folder:prod #EU db", { connected: new Set(), vault: "personal" })).toEqual(["db-2"]);
});

it("viewQuery: is:connected uses ctx", () => {
  expect(ids("is:connected", { connected: new Set(["api-1", "web"]) })).toEqual(["api-1", "web"]);
  expect(ids("is:connected", { connected: new Set() })).toEqual([]);
});

it("viewQuery unknown key matches nothing", () => {
  expect(ids("color:red", { connected: new Set() })).toEqual([]);
  expect(ids("is:sleeping", { connected: new Set(["web"]) })).toEqual([]);
});
