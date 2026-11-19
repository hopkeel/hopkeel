// Dev-only visual harness: fake backend for the mockup comparison. Loaded before the app so its first IPC call is mocked.
import { Channel } from "@tauri-apps/api/core";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { HostSummary, LocalInfo } from "../bindings";

const host = (h: Partial<HostSummary> & Pick<HostSummary, "id" | "label" | "hostname">): HostSummary => ({
  folder: [],
  port: 22,
  tags: [],
  chain_labels: [],
  totp: false,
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

// The OsGlyphs board's hosts (Task 27).
export const OS_HOSTS: HostSummary[] = [
  host({ id: "o-prod", label: "prod-db", hostname: "10.0.4.12" }),
  host({ id: "o-stg", label: "staging-web", hostname: "10.2.0.8" }),
  host({ id: "o-edge", label: "edge-proxy", hostname: "192.168.1.2" }),
  host({ id: "o-win", label: "build-win", hostname: "10.9.0.7" }),
  host({ id: "o-new", label: "new-box", hostname: "10.9.0.3" }),
];

const SCREEN = [
  "deploy@prod-db:~$ uptime",
  " 10:02:41 up 41 days,  3:12,  2 users,  load average: 0.31, 0.27, 0.22",
  "deploy@prod-db:~$ ",
].join("\r\n");

// LightTerminal board: the same session with coloured output (SGR 31/32/34), so the ANSI palette shows.
const G = (t: string) => `\x1b[32m${t}\x1b[0m`,
  B = (t: string) => `\x1b[34m${t}\x1b[0m`,
  R = (t: string) => `\x1b[31m${t}\x1b[0m`;
const PROMPT = `${G("deploy@prod-db")}:${B("~")}$ `;
const COLOUR_SCREEN = [
  `${PROMPT}ls -l /srv/app`,
  `drwxr-xr-x 4 deploy deploy 4096 Nov 18 09:41 ${B("releases")}`,
  `-rwxr-xr-x 1 deploy deploy  812 Nov 12 11:20 ${G("deploy.sh")}`,
  "-rw------- 1 deploy deploy 1204 Oct 30 08:02 .env.production",
  `-rw-r--r-- 1 deploy deploy    0 Nov 18 10:01 ${R("core.err")}`,
  `${PROMPT}git -C /srv/app status -sb`,
  `## ${G("main")}...${R("origin/main")} [behind 2]`,
  ` ${R("M")} config/app.toml`,
  PROMPT,
].join("\r\n");

// Task 29: this device, and its shell's first screen.
const LOCAL_INFO: LocalInfo = {
  os: {
    id: "fedora",
    id_like: [],
    pretty: "Fedora Linux 41 (Workstation Edition)",
    kernel: "Linux 6.11.4",
    arch: "x86_64",
  },
  shell: "/bin/zsh",
  home: "/home/ana",
};
const LOCAL_SCREEN = ["ana@workstation ~ % uname -sr", "Linux 6.11.4", "ana@workstation ~ % "].join("\r\n");

// Task 31: the TotpSsh board. prod-db has a one-time code of its own; its identity comes from the prod folder.
const TOTP = location.search.includes("s=totp");
if (TOTP) HOSTS[0] = { ...HOSTS[0], totp: true } as HostSummary; // HOSTS[0] is prod-db, defined above
const TOTP_RESULTS: Record<string, unknown> = {
  totp_code: {
    code: "482913",
    remaining: 18,
    digits: 6,
    period: 30,
    algorithm: "Sha1",
    from: { type: "Own" },
    autofill: true,
    auto_send: false,
  },
  get_host: {
    id: "h-prod-db",
    label: "prod-db",
    hostname: "10.0.4.12",
    port: null,
    username: "deploy",
    folder: ["prod", "databases"],
    identity: null,
    no_identity: false,
    jump: null,
    env: {},
    startup_snippet: null,
    tags: ["postgres", "eu-west", "prod"],
    terminal: null,
  },
  list_identities: [{ id: "i-deploy", label: "deploy-ed25519", username: "deploy", auth_type: "key" }],
};

let next = 0;
const enc = new TextEncoder();
const RESULTS: Record<string, unknown> = {
  app_status: "Unlocked",
  list_hosts: location.search.includes("s=restore")
    ? RESTORE_HOSTS
    : location.search.includes("s=os")
      ? OS_HOSTS
      : HOSTS,
  list_views: [],
  recent_hosts: [],
  list_identities: [],
  list_keys: [],
  list_known_hosts: [],
  vault_info: { id: "v1", name: "Personal" },
  vault_load_errors: [],
  local_info: LOCAL_INFO,
  "plugin:window|is_maximized": false,
};

mockWindows("main");
mockIPC(
  (cmd, args) => {
    if (cmd === "open_local_session") {
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const data = a.onData;
      if (data instanceof Channel) setTimeout(() => data.onmessage(enc.encode(LOCAL_SCREEN).buffer), 50);
      return `backend-${next++}`;
    }
    if (cmd === "passphrase_age_days") return 12;
    if (TOTP && cmd === "get_folder_settings") {
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const prod = Array.isArray(a.folder) && a.folder.length === 1 && a.folder[0] === "prod";
      return {
        identity: prod ? "i-deploy" : null,
        no_identity: false,
        jump: null,
        env: null,
        startup_snippet: null,
        terminal: null,
      };
    }
    if (TOTP && cmd in TOTP_RESULTS) return TOTP_RESULTS[cmd];
    if (cmd === "change_passphrase") {
      // Task 30: "wrong" as the current passphrase shows the wrong-current state.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      if (a.currentPassphrase === "wrong") {
        return Promise.reject({ kind: "WrongPassphrase", message: "Current passphrase is incorrect", details: null });
      }
      return null;
    }
    if (cmd === "connect") {
      // The states scenario keeps staging-web connecting.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      if (a.hostId === "h-staging" && location.search.includes("s=states")) return new Promise(() => {});
      if (a.hostId === "o-stg") return new Promise(() => {});
      // Task 28: the Connecting board's states stay connecting (or failed).
      if (location.search.includes("s=connect")) return new Promise(() => {});
      const data = a.onData;
      const bytes = enc.encode(location.search.includes("s=colour") ? COLOUR_SCREEN : SCREEN);
      if (data instanceof Channel) setTimeout(() => data.onmessage(bytes.buffer), 50);
      return `backend-${next++}`;
    }
    return RESULTS[cmd] ?? null;
  },
  { shouldMockEvents: true },
);
