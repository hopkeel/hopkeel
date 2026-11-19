// Dev-only visual harness: fake backend for the mockup comparison. Loaded before the app so its first IPC call is mocked.
import { Channel } from "@tauri-apps/api/core";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { HostSummary } from "../bindings";

const host = (h: Partial<HostSummary> & Pick<HostSummary, "id" | "label" | "hostname">): HostSummary => ({
  folder: [],
  port: 22,
  tags: [],
  chain_labels: [],
  username: null,
  identity: null,
  auth: null,
  terminal: null,
  ...h,
});

export const HOSTS: HostSummary[] = [
  host({
    id: "h-prod-db",
    label: "prod-db",
    hostname: "10.0.4.12",
    folder: ["prod", "databases"],
    // "prod" gives the tab its PROD chip, as on the boards.
    tags: ["postgres", "eu-west", "prod"],
    chain_labels: ["bastion-eu", "db-jump"],
    username: "deploy",
    identity: "prod-deploy",
    auth: "key",
  }),
  host({
    id: "h-replica",
    label: "prod-db-replica",
    hostname: "10.0.4.13",
    folder: ["prod", "databases"],
    chain_labels: ["bastion-eu", "db-jump"],
    username: "deploy",
  }),
  host({ id: "h-staging", label: "staging-web", hostname: "10.2.0.8", folder: ["prod", "web"], tags: ["staging"] }),
  host({ id: "h-edge", label: "edge-switch", hostname: "192.168.1.2", folder: ["lab"], username: "admin" }),
];

// The Restore board's hosts (no env tags, its own routes).
const RESTORE_HOSTS: HostSummary[] = [
  host({ id: "r-prod", label: "prod-db", hostname: "10.0.4.12", chain_labels: ["bastion-eu", "db-jump"] }),
  host({ id: "r-bastion", label: "bastion-eu", hostname: "10.0.0.2" }),
  host({ id: "r-stg", label: "staging-web", hostname: "10.2.0.8", chain_labels: ["jump-stg"] }),
  host({ id: "r-api", label: "api-1", hostname: "10.2.0.9" }),
];

const SCREEN = [
  "deploy@prod-db:~$ uptime",
  " 10:02:41 up 41 days,  3:12,  2 users,  load average: 0.31, 0.27, 0.22",
  "deploy@prod-db:~$ ",
].join("\r\n");

let next = 0;
const enc = new TextEncoder();
const RESULTS: Record<string, unknown> = {
  app_status: "Unlocked",
  list_hosts: location.search.includes("s=restore") ? RESTORE_HOSTS : HOSTS,
  list_views: [],
  recent_hosts: [],
  list_identities: [],
  list_keys: [],
  list_known_hosts: [],
  vault_info: { id: "v1", name: "Personal" },
  vault_load_errors: [],
  "plugin:window|is_maximized": false,
};

mockWindows("main");
mockIPC(
  (cmd, args) => {
    if (cmd === "connect") {
      // The states scenario keeps staging-web connecting.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      if (a.hostId === "h-staging" && location.search.includes("s=states")) return new Promise(() => {});
      const data = a.onData;
      const bytes = enc.encode(SCREEN);
      if (data instanceof Channel) setTimeout(() => data.onmessage(bytes.buffer), 50);
      return `backend-${next++}`;
    }
    return RESULTS[cmd] ?? null;
  },
  { shouldMockEvents: true },
);
