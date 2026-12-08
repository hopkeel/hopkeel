// Dev-only visual harness: fake backend for the mockup comparison. Loaded before the app so its first IPC call is mocked.
import { DV, NONE, ONE_ADMIN, RECOVERED_TEAM, deviceResult } from "./devicesIpc";
import { nearbyResult } from "./nearbyIpc";
import { REVIEW, SUMMARY, reviewResult } from "./reviewIpc";
import { syncCenterResult } from "./syncCenterIpc";
import { signingResult } from "./signingIpc";
import { sessionsResult } from "./sessionsIpc";
import { remoteResult } from "./remoteIpc";
import { editResult } from "./editIpc";
import { TASK_OSC_SCREEN, TASK_SCREEN } from "./tasks";
import { Channel } from "@tauri-apps/api/core";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { HostSummary, LocalInfo, RemoteEntryDto, TunnelDto } from "../bindings";
import df from "../extensions/docker/fixtures/df.txt?raw";
import images from "../extensions/docker/fixtures/images.txt?raw";
import dfv from "../extensions/docker/fixtures/dfv.txt?raw";
import inspect from "../extensions/docker/fixtures/inspect.txt?raw";
import ps from "../extensions/docker/fixtures/ps.txt?raw";
import stats from "../extensions/docker/fixtures/stats.txt?raw";
import probe from "../extensions/hoststats/fixtures/procps.txt?raw";

const DOCKER_OUT: Record<string, string> = {
  probe,
  ps,
  stats,
  system_df: df,
  df_verbose: dfv,
  inspect,
  images,
  logs: "10:01:58  INFO  job queue=emails picked=24 ok=24 failed=0\n10:02:03  WARN  thumbs: source image too large\n",
};

/** Task D: the probe with its df section swapped for the scene's mounts (disk-<level>-<count>), the fullest at the
 * scene's level: 41% normal, 86% warn, 97% critical; the others below it. */
function diskProbe(scene: string): string {
  const [, level, count] = scene.split("-");
  const top = level === "crit" ? 97 : level === "warn" ? 86 : 41;
  const mounts: [string, number, number][] = [
    ["/var/lib/postgresql", top, 524288000],
    ["/", 45, 41943040],
    ["/boot", 23, 1048576],
    ["/home", 12, 209715200],
    ["/srv/backups/nightly", 8, 1073741824],
  ].slice(0, Number(count)) as [string, number, number][];
  const rows = mounts.map(
    ([m, p, kb], i) =>
      `/dev/sd${"abcde"[i]}1 ${kb} ${Math.round((kb * p) / 100)} ${kb - Math.round((kb * p) / 100)} ${p}% ${m}`,
  );
  return probe.replace(
    /@@df\n[^@]*/,
    `@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n${rows.join("\n")}\n`,
  );
}

const DOCKER_DENIED =
  "permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock: " +
  'Get "http://%2Fvar%2Frun%2Fdocker.sock/v1.47/containers/json": dial unix /var/run/docker.sock: connect: permission denied\n';

const host = (h: Partial<HostSummary> & Pick<HostSummary, "id" | "label" | "hostname">): HostSummary => ({
  folder: [],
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
    chain_ids: [],
    vault_id: "v",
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
    chain_ids: [],
    vault_id: "v",
    username: "deploy",
  }),
  host({
    id: "h-staging",
    label: "staging-web",
    hostname: "10.2.0.8",
    folder: ["prod", "web"],
    tags: ["staging"],
  }),
  host({
    id: "h-edge",
    label: "edge-switch",
    hostname: "192.168.1.2",
    folder: ["lab"],
    username: "admin",
  }),
];

// The Restore board's hosts (no env tags, its own routes).
const RESTORE_HOSTS: HostSummary[] = [
  host({
    id: "r-prod",
    label: "prod-db",
    hostname: "10.0.4.12",
    chain_labels: ["bastion-eu", "db-jump"],
  }),
  host({ id: "r-bastion", label: "bastion-eu", hostname: "10.0.0.2" }),
  host({
    id: "r-stg",
    label: "staging-web",
    hostname: "10.2.0.8",
    chain_labels: ["jump-stg"],
  }),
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
    proxy: null,
    no_proxy: false,
    jump: null,
    env: {},
    startup_snippet: null,
    tags: ["postgres", "eu-west", "prod"],
    terminal: null,
  },
  list_identities: [
    {
      id: "i-deploy",
      label: "deploy-ed25519",
      username: "deploy",
      auth_type: "key",
    },
  ],
};

// Task 32: the Security board's two-step views. The scan code is the real module matrix (from the core's qr_matrix)
// for otpauth://totp/Hopkeel:workstation?secret=JBSWY3DPEHPK3PXPQ4XA&issuer=Hopkeel, so the shot can be decoded;
// unlock-code* starts at the one-time code step.
const QR_ROWS = [
  "1111111001011010011000000110101111111",
  "1000001001110110010000110001101000001",
  "1011101011001000001011100001101011101",
  "1011101011010001111000101110001011101",
  "1011101010100101110110110001101011101",
  "1000001011011000010011000011101000001",
  "1111111010101010101010101010101111111",
  "0000000011101011011110010110100000000",
  "1011111000110000100110100010001111100",
  "0111100101111111011001101110011101010",
  "0111111101110001110110010111110010111",
  "1100010110110101000001000011010000001",
  "0110011100000101110100100110001010011",
  "0111100111110010000111010010000001011",
  "1101011010011111001011101001001011011",
  "0111100000010111100001111001001010000",
  "1100101001010011001110010101010011101",
  "0101000111101111100100000010110100010",
  "1011011101110010011110010001010010111",
  "1001110010110010100011100000110000010",
  "0110001100010000110000110110111110010",
  "0001010100101010111111111100110001001",
  "1011011100010111110001000011001000011",
  "0100100001111101111010100101111010000",
  "0100111000100111100000001001110110100",
  "1101010111011001001101100111100101100",
  "1001011010001011100110010011011000011",
  "1000000111111011000001100001001001001",
  "1010001011101011010010111111111110101",
  "0000000010100010101110110100100010001",
  "1111111001101011001011101000101010011",
  "1000001010000100000000110110100010011",
  "1011101010000011001011111101111110110",
  "1011101010100001100101000100111011010",
  "1011101010001000011111110000100100101",
  "1000001001001000100001000010011001001",
  "1111111010011010110000101110001101111",
];
const BOARD_QR = QR_ROWS.join("");
const TWO_STEP_ON = location.search.includes("s=security-on");
const TWO_STEP_RESULTS: Record<string, unknown> = {
  two_step_status: {
    on: TWO_STEP_ON,
    set_up_at: TWO_STEP_ON ? Date.UTC(2026, 10, 6, 12) / 1000 : null,
  },
  begin_two_step_setup: {
    key: "JBSW Y3DP EHPK 3PXP Q4XA",
    qr_width: QR_ROWS.length,
    qr_dark: [...BOARD_QR].map((c) => c === "1"),
  },
};

let next = 0;
const enc = new TextEncoder();
// Board 8's rows, through the harness's hosts.
const tunnel = (t: Partial<TunnelDto> & Pick<TunnelDto, "id" | "label">): TunnelDto => ({
  vault_id: "v",
  kind: "local",
  bind_addr: "127.0.0.1",
  bind_port: 15432,
  target_host: "127.0.0.1",
  target_port: 5432,
  auto_start: false,
  host_id: "h-prod-db",
  folder: null,
  through_host: "prod-db",
  run_id: null,
  state: "stopped",
  bound_port: null,
  error: null,
  up_since: null,
  up: 0,
  down: 0,
  ...t,
});
const TUNNELS: TunnelDto[] = [
  tunnel({
    id: "t1",
    label: "Postgres",
    auto_start: true,
    state: "up",
    run_id: "r1",
    down: 31e6,
    up: 7e6,
    up_since: Date.now() / 1000 - 8040,
  }),
  tunnel({
    id: "t2",
    label: "Admin",
    kind: "remote",
    bind_port: 9000,
    target_host: "localhost",
    target_port: 3000,
    state: "error",
    error: "Server refused the remote port (already in use)",
  }),
  tunnel({
    id: "t3",
    label: "Browse",
    kind: "dynamic",
    bind_port: 1080,
    target_host: null,
    target_port: null,
  }),
];

// Sidepane board's Files region (Task 10): /srv/app/releases, times relative to today as on the board.
const at = (daysAgo: number, h: number, m: number) => {
  const d = new Date();
  d.setDate(d.getDate() - daysAgo);
  d.setHours(h, m, 0, 0);
  return Math.floor(d.getTime() / 1000);
};
const entry = (name: string, kind: RemoteEntryDto["kind"], size: number, mtime: number): RemoteEntryDto => ({
  name,
  path: `/srv/app/releases/${name}`,
  kind,
  size,
  mtime,
  mode: kind.type === "Dir" ? 0o755 : 0o644,
});
const FILES: RemoteEntryDto[] = [
  entry("2026-11-18", { type: "Dir" }, 4096, at(0, 9, 41)),
  entry("2026-11-15", { type: "Dir" }, 4096, at(4, 16, 2)),
  entry("2026-11-12", { type: "Dir" }, 4096, at(6, 11, 20)),
  entry("current", { type: "Symlink", data: { target: "2026-11-18", to_dir: true } }, 10, at(0, 9, 41)),
  entry("deploy.log", { type: "File" }, 84_000, at(0, 9, 42)),
  entry(".env.production", { type: "File" }, 1200, at(20, 8, 2)),
];

const RESULTS: Record<string, unknown> = {
  sftp_open: { id: "sftp-1", home: "/srv/app/releases", warning: null },
  sftp_list: FILES,
  list_tunnels: TUNNELS,
  app_status: location.search.includes("s=unlock-code") ? "NeedsCode" : "Unlocked",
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
  list_vaults: [],
  vault_load_errors: [],
  local_info: LOCAL_INFO,
  "plugin:window|is_maximized": false,
};

// Task V: the M2 screens' scenes (visual/m2.tsx). db-1 is the flyover's host; Keys has three keys, two identities.
const SCENE = new URLSearchParams(location.search).get("s") ?? "";
// The scenes that get this data, by name (connect-* and docker-logs need none of it).
const M2_SCENES = [
  "flyover-new",
  "flyover-new-min",
  "flyover-tunnels",
  "flyover-gone",
  "flyover-discard",
  "flyover-saving",
  "save-toasts",
  "xfer",
  "xfer-strip",
  "xfer-done",
  "xfer-cancel",
  "keys-rename",
  "keys-rename-hover",
  "keys-rename-edit",
  "keys-rename-error",
  "keys-menu",
  "clip-folder",
  "clip-host",
  "clip-blank",
  "clip-status",
  "clip-refused",
  "hosts-long",
  "status-run",
  "status-keys",
  "menu-host",
  "menu-folder",
  "menu-key",
  "menu-file",
  "menu-card",
  // Task L: the local tab's Host Stats and Docker cards.
  "local-tab-stats",
  "local-tab-docker",
  "local-tab-docker-missing",
  "local-tab-docker-denied",
  // Task D: Docker images and the Disk usage card.
  ...["images-remote", "images-local", "images-rm", "images-prune", "images-empty"],
  ...["ok", "warn", "crit"].flatMap((l) => [`disk-${l}-1`, `disk-${l}-5`]),
  // Task K: the palette over db-1's terminal.
  "palette",
  "palette-mid",
  // Task T: the paste warning on edge-switch and prod-db, the terminal's text menu, Settings › Terminal.
  ...["paste-ask", "paste-prod", "menu-term", "settings-terminal"],
  // Task E: the host editor's new sections, each at the 480 px and the 380 px flyover.
  ...[
    "ed-env-table",
    "ed-env-dialog",
    "ed-env-paste",
    "ed-route-steps",
    "ed-route-inherited",
    "ed-tunnel-local",
    "ed-tunnel-remote",
    "ed-tunnel-socks",
    "ed-tunnel-error",
    "ed-totp-tip",
  ].flatMap((s) => [s, `${s}-380`]),
];
const M2 = M2_SCENES.includes(SCENE);
// hosts-long: a pathological 80-character label (ellipsis in the list, whole in its title).
const LONG = host({
  id: "h-long",
  label: "analytics-warehouse-replica-eu-west-1b-postgres-16-readonly-standby-for-reports-2",
  hostname: "10.0.9.40",
  folder: ["prod", "databases"],
  tags: ["postgres"],
  chain_labels: ["bastion-eu"],
  chain_ids: [],
  vault_id: "v",
});
const DB1 = host({
  id: "h-db-1",
  label: "db-1",
  hostname: "10.0.4.21",
  folder: ["prod", "databases"],
  tags: ["postgres", "prod"],
  chain_labels: ["bastion-eu"],
  chain_ids: [],
  vault_id: "v",
  username: "deploy",
});
// Task E: db-1's jump hosts, its own variables (one sealed), and prod's inherited ones.
const ED = SCENE.startsWith("ed-");
const BASTION = host({
  id: "h-bastion",
  label: "bastion-eu",
  hostname: "203.0.113.10",
  username: "deploy",
});
const JUMP_DB = host({
  id: "h-jump-db",
  label: "jump-db",
  hostname: "10.0.2.5",
  username: "deploy",
});
const plain = (value: string) => ({ value, sealed: false, keep: null });
const ED_ENV = SCENE.startsWith("ed-env-paste")
  ? { PGHOST: plain("127.0.0.1") }
  : {
      PGDATABASE: plain("app"),
      PGHOST: plain("127.0.0.1"),
      PGPASSWORD: { value: null, sealed: true, keep: "s-pg" },
      PGSSLMODE: plain("require"),
      PGUSER: plain("readonly"),
    };
const ED_PROD = {
  env: { LANG: plain("en_US.UTF-8"), TZ: plain("Europe/Berlin") },
  jump: SCENE.startsWith("ed-route-inherited") ? [BASTION.id, JUMP_DB.id] : null,
};
const M2_RESULTS: Record<string, unknown> = {
  list_hosts: SCENE === "hosts-long" ? [...HOSTS, DB1, LONG] : ED ? [...HOSTS, DB1, BASTION, JUMP_DB] : [...HOSTS, DB1],
  list_snippets: [], // the palette lists snippets
  get_host: {
    ...(TOTP_RESULTS.get_host as object),
    id: "h-db-1",
    label: "db-1",
    hostname: "10.0.4.21",
    tags: ["postgres", "prod"],
    ...(ED
      ? {
          env: ED_ENV,
          jump: SCENE.startsWith("ed-route-steps") ? [BASTION.id, JUMP_DB.id] : null,
        }
      : {}),
  },
  get_folder_settings: {
    identity: null,
    no_identity: false,
    proxy: null,
    no_proxy: false,
    jump: null,
    env: null,
    startup_snippet: null,
    terminal: null,
  },
  list_tunnels: TUNNELS.map((t) => ({
    ...t,
    host_id: "h-db-1",
    through_host: "db-1",
  })),
  list_identities: [
    {
      id: "i-deploy",
      label: "deploy-ed25519",
      username: "deploy",
      auth_type: "key",
    },
    { id: "i-ops", label: "ops-admin", username: "ops", auth_type: "key" },
  ],
  list_keys: [
    {
      id: "k-ops",
      label: "ops-2024",
      key_type: "ssh-ed25519",
      fingerprint: "SHA256:q3VxR8mJp2kY7fLwT9nB4cZs1aHd6uEo0gNi5vXy9fPa",
      has_passphrase: true,
      vault: "v1",
      used_by: ["i-deploy", "i-ops"],
      hosts: 3,
      created: "2024-03-02",
    },
    {
      id: "k-legacy",
      label: "legacy-rsa-4096-from-the-old-build-laptop",
      key_type: "ssh-rsa",
      fingerprint: "SHA256:Lk2mW8xQe4rT1yUi9oPa3sDf6gHj7kLz0xCv5bNm2a7Rq",
      has_passphrase: false,
      vault: "v1",
      used_by: [],
      hosts: 0,
      created: "2021-06-14",
    },
  ],
  public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHq3VxR8mJp2kY7fLwT9nB4cZs1aHd6uEo0gNi5vXy9 ops-2024",
};
const keyStep = (host_id: string, step: unknown) => ({
  type: "Step",
  data: { host_id, step },
});

// Task 10b: the team-vault scenes (visual/vaults.tsx). A team vault "Platform team" beside the personal one; an
// identity for the ssh sign-in; the clone's first-sync rows; the overview and settings of an admin or a member.
const VS =
  SCENE.startsWith("vault-") ||
  SCENE.startsWith("sync-") ||
  SCENE.startsWith("remote-") ||
  SCENE.startsWith("reencrypt-") ||
  SCENE.startsWith("members-") ||
  SCENE.startsWith("join-") ||
  SCENE.startsWith("approve-") ||
  SCENE.startsWith("link-") ||
  SCENE === "share-keys" ||
  SCENE === "hosts-team" ||
  SCENE.startsWith("simple-") ||
  SCENE.startsWith("owner-") ||
  REVIEW ||
  SUMMARY ||
  DV;
/** A member's view of the team vault (not an admin's): vault-settings-member, members-member. */
const MEMBER = SCENE.endsWith("-member");
// Task 12: the personal vault's remote (M3PersonalRemote2): set in the after-setup menu and the remove confirm.
const PERSONAL_REMOTE =
  SCENE === "remote-menu-set" || SCENE === "remote-confirm" ? "git@git.example.com:you/hopkeel-personal.git" : null;
// Task 11b: the team vault's sync state per sync-* scene (M3SyncStatus, M3SyncStates); the popover, menu and confirm
// scenes borrow the state they act on.
const SYNC_AT: Record<string, [unknown, unknown]> = {
  uptodate: [{ type: "UpToDate" }, null],
  syncing: [{ type: "UpToDate" }, null],
  offline: [{ type: "Offline", queued: 2 }, null],
  behind: [{ type: "Behind", incoming: 3 }, null],
  pushfailed: [
    { type: "PushFailed", reason: "the repository has changes you don't have yet", kind: "Ahead", said: null },
    null,
  ],
  untrusted: [{ type: "WaitingForReview", unverified: 2 }, null],
  conflict: [{ type: "Conflicts", paths: ["db-1"] }, null],
  paused: [{ type: "Paused" }, null],
  history: [{ type: "HistoryRewritten" }, null],
  refused: [
    {
      type: "LocalChangesRefused",
      count: 3,
      reason: "You no longer have write access to prod/",
    },
    null,
  ],
  signin: [{ type: "UpToDate" }, { type: "SignIn" }],
};
const SYNC_FOR: Record<string, string> = {
  "sync-conflict-resolve": "conflict",
  "sync-conflict-only": "conflict",
  "sync-popover": "pushfailed",
  "sync-popover-history": "history",
  "sync-confirm-push": "history",
  "sync-confirm-discard": "refused",
};
/** Task 18 (M3Conflicts): the Resolve conflict flyover over Hosts, whole host and conflicts only. */
const CONFLICT = SCENE.startsWith("sync-conflict-");
// Owner R3 (OwnerCopyMove): copy and move between vaults; the team vault gets a view-only staging/.
const R3 = SCENE.startsWith("owner-r3-");
/** What a move of Personal's prod/ into Platform team › prod would bring (the preview and the move alike). */
const r3Copy = (alsoCopy: readonly string[]) => ({
  hosts: 3 + alsoCopy.length,
  identities: 1,
  keys: 1,
  secrets: 2,
  not_copied: alsoCopy.length ? [] : [{ kind: "JumpHost", id: "h-bastion", label: "bastion-eu" }],
  reused: [],
  readers: [],
  still_used: SCENE === "owner-r3-f" ? ["identity prod-deploy: copied, still used by 1 host here"] : [],
  kept: null,
  encrypted_for: [{ folder: ["prod", "prod"], names: ["Priya", "Marco", "Ben"] }],
  readers_digest: "visual",
  waits: true,
  deferred: true,
});
const SYNC_NOW = SYNC_AT[SYNC_FOR[SCENE] ?? SCENE.slice(5)] ?? SYNC_AT.uptodate;
const TEAM = {
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:platform/hopkeel-vault.git",
  role: MEMBER || SCENE.startsWith("join-") ? "member" : "admin",
  state: SCENE.startsWith("sync-") ? SYNC_NOW?.[0] : MEMBER ? { type: "Paused" } : { type: "UpToDate" },
  attention: SCENE.startsWith("sync-") ? (SYNC_NOW?.[1] ?? null) : null,
  unverified: 2,
  conflicts: CONFLICT ? 1 : 0,
  read_only: SCENE.startsWith("join-"),
  joining:
    SCENE === "join-waiting" || SCENE.startsWith("join-nearby")
      ? "waiting"
      : SCENE === "join-declined"
        ? "declined"
        : null,
  ready_to_send: SCENE === "owner-r2-ready" ? 2 : SCENE === "owner-r3-d1" || SCENE === "owner-r3-d2" ? 1 : 0,
  helper_sign_in: SCENE === "owner-r2-helper",
  ...(SCENE === "recovered-team" ? RECOVERED_TEAM : {}),
  ...(SCENE === "vault-not-member" ? { read_only: true, read_only_reason: { type: "NotAMember" } } : {}),
  ...(SCENE === "simple-folder-access"
    ? {
        read_only: true,
        read_only_reason: {
          type: "FolderAccess",
          message: "This vault was made with a test build of Hopkeel that had folder access, so it opens read-only.",
        },
      }
    : {}),
};
const FIRST_USE = {
  vault_id: "t2",
  name: "Platform team",
  steps: [
    {
      label: "Connected to git.example.com",
      detail: "Signed in as git-deploy (Keychain)",
      state: "Done",
    },
    {
      label: "Downloaded the vault",
      detail: "1,284 objects · 4.2 MB",
      state: "Done",
    },
    {
      label: "Found you in the member list",
      detail: "Admin · this device's key matches members/you.toml",
      state: "Done",
    },
    { label: "Trust the vault's admins", detail: null, state: "Current" },
    {
      label: "Check the commits against the trusted list",
      detail: "Unverified ones wait for review; they never change what you use",
      state: "Pending",
    },
    {
      label: "Unlock the hosts you can read",
      detail: "14 hosts · 42 secrets encrypted to this device",
      state: "Pending",
    },
    { label: "Finish", detail: null, state: "Pending" },
  ],
  admins: [
    {
      name: "Priya",
      device: "laptop-2",
      fingerprint: "SHA256:4dQk 9Fz2 mT7e Lw0a",
      signed_anchor: true,
    },
    {
      name: "Priya",
      device: "desktop",
      fingerprint: "SHA256:Hc81 pX3v Qe6n 2RbJ",
      signed_anchor: false,
    },
    {
      name: "You",
      device: "this device",
      fingerprint: "SHA256:a9Tm Wq4L 7yKd zE1s",
      signed_anchor: false,
    },
  ],
  me: { name: "You", role: "admin" },
  commits: 212,
  hosts: 14,
  secrets: 42,
  recorded: { type: "Unrecorded" },
};
const CONFLICT_PATH = "hosts/prod/databases/db-1.toml";
const CONFLICT_HOSTS = [
  host({ id: "h-team-db1", label: "db-1", hostname: "10.0.4.21", folder: ["prod", "databases"], vault_id: "t1" }),
  host({ id: "h-team-db2", label: "db-2", hostname: "10.0.4.22", folder: ["prod", "databases"], vault_id: "t1" }),
];
const clock = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  return Math.floor(d.getTime() / 1000);
};
const cfField = (key: string, label: string, mine: string, theirs: string, pos: number, secret = false) => ({
  key: key.split("."),
  label,
  mine,
  theirs,
  mine_raw: secret ? null : mine,
  theirs_raw: secret ? null : theirs,
  secret,
  editable: !secret,
  pos,
});
const cfAuto = (key: string, label: string, value: string, from: string, pos: number) => ({
  key: [key],
  label,
  value,
  from,
  secret: false,
  pos,
});
const CONFLICT_RESULTS: Record<string, unknown> = {
  list_conflicts: [{ path: CONFLICT_PATH, label: "db-1", host_id: "h-team-db1" }],
  conflict_detail: {
    vault_id: "t1",
    path: CONFLICT_PATH,
    host_label: "db-1",
    place: "Platform team / prod / databases / db-1",
    whole_file: false,
    fields: [
      cfField("hostname", "Address", "10.0.4.20", "10.0.4.21", 1000),
      cfField("jump", "Jump through", "bastion-eu", "bastion-eu › db-jump", 4000),
      cfField("auth.secret", "Password", "changed", "changed", 6000, true),
    ],
    auto: [
      cfAuto("label", "Name", "db-1", "same", 0),
      cfAuto("port", "Port", "22", "theirs", 2000),
      cfAuto("tags", "Tags", "postgres, replica", "both", 8000),
      cfAuto("identity", "Identity", "prod-deploy", "you", 9000),
    ],
    mine_at: clock(17, 40),
    theirs_by: "Priya",
    theirs_own: false,
    theirs_at: clock(18, 2),
    earlier_mine: [],
    earlier_dropped: 0,
    seen: "visual",
  },
};
const V_RESULTS: Record<string, unknown> = {
  list_vaults: [
    {
      id: "v1",
      name: "Personal",
      remote: PERSONAL_REMOTE,
      role: "owner",
      state: PERSONAL_REMOTE ? { type: "UpToDate" } : { type: "LocalOnly" },
      unverified: 0,
      conflicts: 0,
      read_only: false,
      attention: null,
      ready_to_send: 0,
      helper_sign_in: false,
    },
    TEAM,
  ],
  ready_to_send: R3
    ? [
        {
          id: "c".repeat(40),
          text: "You added 3 hosts, identity prod-deploy and key prod-deploy",
          detail: "hosts prod-db, prod-db-replica, staging-web · 2 secrets",
          time: Math.floor(Date.now() / 1000) - 120,
        },
      ]
    : [
        {
          id: "a".repeat(40),
          text: "You added key ARIA-GPU-Deploy",
          detail: null,
          time: Math.floor(Date.now() / 1000) - 900,
        },
        {
          id: "b".repeat(40),
          text: "You added host ARIA-PROD-MI300x8-1536GB-ATL1",
          detail: "address 198.51.100.140",
          time: Math.floor(Date.now() / 1000) - 240,
        },
      ],
  first_secret: { vault: "Platform team", names: ["Priya", "Marco", "Ben"] },
  list_snippets: [],
  list_hosts: [
    ...HOSTS,
    host({
      id: "h-team-api",
      label: "api-1",
      hostname: "10.1.0.5",
      folder: ["prod"],
      vault_id: "t1",
      username: "deploy",
    }),
    ...(CONFLICT ? CONFLICT_HOSTS : []),
    ...(R3
      ? [host({ id: "h-team-stg", label: "stage-1", hostname: "10.1.2.5", folder: ["staging"], vault_id: "t1" })]
      : []),
    // owner-sc-edit: the host a waiting row added, still there, so its row offers to edit it (edit everywhere).
    ...(SCENE === "owner-sc-edit"
      ? [
          host({
            id: "h-aria-atl2",
            label: "ARIA-Utility-ATL2",
            hostname: "198.51.100.31",
            folder: ["ARIA", "DigitalOcean"],
            vault_id: "t1",
          }),
        ]
      : []),
  ],
  ...(CONFLICT ? CONFLICT_RESULTS : {}),
  list_identities: [
    {
      id: "i-git",
      vault_id: "v1",
      label: "git-deploy",
      username: "git",
      auth_type: "key",
    },
  ],
  vault_overview: {
    summary: TEAM,
    trusted_head: { id: "e03aa91", by: "Priya", time: 1_763_654_100 },
    unsynced: SCENE === "vault-remove" ? 2 : 0,
    members: [
      { name: "Priya", role: "admin", devices: 2 },
      { name: "You", role: TEAM.role, devices: 1 },
      { name: "Marco", role: "member", devices: 1 },
    ],
    hosts: 14,
    folders: 3,
    secrets: 42,
    format: "version 1",
  },
  vault_settings: {
    id: "7f3a9c1e-52b4-4d0a-9e61-b8c2d4a07e15",
    name: "Platform team",
    url: SCENE.startsWith("owner-r2-signs-in-as") ? "https://git.example.com/platform/hopkeel-vault.git" : TEAM.remote,
    auth:
      SCENE === "owner-r2-helper" || SCENE === "owner-r2-signs-in-as-helper"
        ? { type: "CredentialHelper" }
        : SCENE === "owner-r2-signs-in-as"
          ? { type: "Token" }
          : { type: "Identity", value: "i-git" },
    ca_pem: MEMBER ? "-----BEGIN CERTIFICATE-----" : null,
    paused: MEMBER,
    can_rename: !MEMBER,
    format: "version 1",
    ask_before_sending: SCENE === "owner-r2-settings",
    prefs_error: null,
    account: SCENE === "owner-r2-signs-in-as" ? "priya-ops" : SCENE === "owner-r2-signs-in-as-helper" ? "priya" : null,
  },
};
// Task 14b: Members & access (M3Members), the invite and join (M3Invite), Share my keys, the hopkeel:// confirms.
const FP = {
  priya: "SHA256:4dQk 9Fz2 mT7e Lw0a",
  you: "SHA256:a9Tm Wq4L 7yKd zE1s",
  marco: "SHA256:Pq6s Jd0w 3nLx Bv7r",
  desk: "SHA256:Lk2P 0vNa 8sGe qW5c",
};
const member = (id: string, name: string, role: string, devices: number, fingerprint: string) => ({
  id,
  name,
  role,
  you: id === "m-you",
  devices,
  fingerprint,
  fingerprints: Array.from({ length: devices }, (_, i) =>
    i === 0 ? fingerprint : `${fingerprint.slice(0, -4)}${i}x7Q`,
  ),
});
// The boards' Add person and Invite… frames show the list before Marco is in it.
const WITH_MARCO = !["members-add", "members-invite", "members-invite-created"].includes(SCENE);
const MARCO_BUNDLE = {
  name: "Marco",
  devices: [{ name: "marco-laptop", fingerprint: FP.marco }],
  fingerprint: FP.marco,
  recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT",
};
const INVITE_TEXT =
  "hopkeel://join?v=1&url=git%40git.example.com%3Aplatform%2Fhopkeel-vault.git&admin=SHA256%3A4dQk9Fz2mT7eLw0a&code=K7F4QX92MT";
// M3Rotation: Marco left; what he could read, all open (the list), at its last step (the dialog), or half done.
const ROT_DONE = SCENE === "members-rotate-done";
const rotItem = (secret: string, label: string, kind: string, over: Record<string, unknown> = {}) => ({
  secret,
  label,
  kind,
  variable: null,
  key_id: null,
  hosts: 1,
  done: false,
  changed_by: null,
  changed_by_you: false,
  changed_at: null,
  replaced: false,
  blocked: null,
  ...over,
});
const ROT_DONE_BY_YOU = {
  done: true,
  changed_by: "You",
  changed_by_you: true,
  changed_at: Math.floor(Date.now() / 1000),
};
/** Board M3SimpleTeam (owner 2026-11-23): the minimal team vault's scenes. */
const SIMPLE = SCENE.startsWith("simple-");
const ROTATION_LISTS = SCENE.startsWith("members-rotate")
  ? [
      {
        removal: "r1",
        name: "Marco",
        device: null,
        at: Math.floor(new Date(2026, 10, 22, 12).getTime() / 1000),
        left: ROT_DONE ? 2 : 4,
        items: [
          rotItem("s-key", "DigitalOcean-Generic", "SshKey", {
            key_id: "k-do",
            hosts: 4,
            replaced: SCENE === "members-rotate-dialog",
            ...(ROT_DONE ? ROT_DONE_BY_YOU : {}),
          }),
          rotItem("s-db", "prod-db", "Password", ROT_DONE ? ROT_DONE_BY_YOU : {}),
          rotItem("s-px", "bastion-eu", "ProxyPassword"),
          rotItem("s-totp", "ARIA-PROD-MI300x1-192GB-ATL1", "OneTimeCode"),
        ],
      },
    ]
  : SCENE === "simple-rotate"
    ? [
        {
          removal: "r1",
          name: "Marco",
          device: null,
          at: Math.floor(new Date(2026, 10, 22, 12).getTime() / 1000),
          left: 3,
          items: [
            rotItem("s-key", "DigitalOcean-Generic", "SshKey", { key_id: "k-do", hosts: 4 }),
            rotItem("s-db", "prod-db", "Password"),
            rotItem("s-px", "bastion-eu", "ProxyPassword"),
          ],
        },
      ]
    : [];
const M_RESULTS: Record<string, unknown> = {
  rotation_lists: ROTATION_LISTS,
  list_members: {
    members: [
      member("m-priya", "Priya", "admin", 2, FP.priya),
      member("m-you", "You", MEMBER ? "member" : "admin", 2, FP.you),
      // The rotation board's Marco has left.
      ...(WITH_MARCO && SCENE !== "simple-rotate" ? [member("m-marco", "Marco", "member", 1, FP.marco)] : []),
      ...(SIMPLE ? [member("m-ana", "Ana", "member", 3, "SHA256:Tq8v Nn3k 2HsW 9cLp")] : []),
    ],
    can_edit: !MEMBER,
    blocked: MEMBER ? { type: "NotAdmin", admins: ["Priya"] } : null,
  },
  list_invites: SCENE.startsWith("approve-confirm")
    ? [{ id: "i1", vault_id: "t1", created: 0, expires: 0, state: "pending", requests: [] }]
    : [],
  preview_access: { secrets: SCENE.startsWith("approve-") ? 46 : 12 },
  preview_remove: {
    secrets: 31,
    rotate: [
      ["prod-ro", "password"],
      ["staging-deploy", "SSH key"],
      ["stg-db", "password"],
      ["stg-cache", "password"],
      ["ci-runner", "SSH key"],
      ["grafana", "password"],
    ].map(([label, kind], i) => ({ secret: `s${i}`, label, kind })),
  },
  read_key_bundle: MARCO_BUNDLE,
  // Settings › Devices under Share my keys… (Task 15u's page).
  list_devices: [
    { id: "d-marco", name: "marco-laptop", fingerprint: FP.marco, this: true, added: 0, missing: [] },
    { id: "d-desk", name: "marco-desktop", fingerprint: FP.desk, this: false, added: 0, missing: [] },
  ],
  pending_recovery_updates: [],
  listed_team_vaults: [],
  "plugin:dialog|open": "/home/you/Downloads/marco.hopkeel-keys",
  create_invite: { id: "i1", code: "K7F4Q-X92MT", text: INVITE_TEXT, expires: 1_764_200_000 },
  read_invite: { url: "git@git.example.com:platform/hopkeel-vault.git", admin: FP.priya, ca: false },
  my_keys: {
    name: "Marco",
    devices: [
      { name: "marco-laptop", fingerprint: FP.marco },
      { name: "marco-desktop", fingerprint: FP.desk },
    ],
    fingerprint: FP.marco,
    recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT",
  },
  pending_deep_link:
    SCENE === "link-connect"
      ? {
          type: "Connect",
          vault_id: "t1",
          host_id: "h-team-api",
          label: "prod-db",
          vault: "Platform team",
          target: "deploy@10.0.4.20",
          via: "bastion-eu",
        }
      : SCENE === "link-nohost"
        ? { type: "Notice", message: "No host with this link in your vaults" }
        : null,
};
export const VISUAL_INVITE_TEXT = INVITE_TEXT;
const appError = (kind: string, message: string) => Promise.reject({ kind, message, details: null });

mockWindows("main");
mockIPC(
  (cmd, args) => {
    const nb = nearbyResult(cmd, args);
    if (nb !== NONE) return nb;
    const sc = syncCenterResult(cmd, args);
    if (sc !== NONE) return sc;
    const rv = reviewResult(cmd);
    if (rv !== NONE) return rv;
    const sg = signingResult(cmd);
    if (sg !== NONE) return sg;
    const ss = sessionsResult(cmd, args);
    if (ss !== NONE) return ss;
    const rd = remoteResult(cmd, args);
    if (rd !== NONE) return rd;
    const ed = editResult(cmd);
    if (ed !== NONE) return ed;
    const dv = deviceResult(cmd);
    if (dv !== NONE) return dv;
    if (ONE_ADMIN && cmd === "list_members") {
      const all = M_RESULTS.list_members as { members: { id: string }[] };
      return { ...all, members: all.members.filter((m) => m.id !== "m-priya") };
    }
    if (cmd === "open_local_session") {
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const data = a.onData;
      if (data instanceof Channel) setTimeout(() => data.onmessage(enc.encode(LOCAL_SCREEN).buffer), 50);
      return `backend-${next++}`;
    }
    if (cmd === "passphrase_age_days") return 12;
    // Saving… stays on the button: the save never settles.
    if (SCENE === "flyover-saving" && cmd === "save_host") return new Promise(() => {});
    if (M2 && cmd === "rename_key")
      return Promise.reject({
        kind: "Conflict",
        message: "A key named deploy-ed25519 already exists",
        details: null,
      });
    if (M2 && cmd === "install_key") {
      // Key steps: one host still going, one done, one failed; never Finished, so the table stays live.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const ch = a.onEvent;
      if (ch instanceof Channel) {
        ch.onmessage(keyStep("h-prod-db", { type: "Verifying" }));
        ch.onmessage(keyStep("h-replica", { type: "Added" }));
        ch.onmessage(
          keyStep("h-staging", {
            type: "Failed",
            data: "Permission denied (publickey,password)",
          }),
        );
      }
      return "run-1";
    }
    if (ED && cmd === "get_folder_settings") {
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const prod = Array.isArray(a.folder) && a.folder.length === 1 && a.folder[0] === "prod";
      return {
        ...(M2_RESULTS.get_folder_settings as object),
        ...(prod ? ED_PROD : {}),
      };
    }
    if (VS) {
      if (cmd === "add_team_vault") {
        if (SCENE === "vault-add-https") return appError("Auth", "sign-in refused");
        // UsabilityAutoAdd 1: the admins match the record, so the vault is added and the steps all tick.
        if (SCENE === "vault-add-auto")
          return {
            type: "Added",
            data: {
              vault: TEAM,
              steps: {
                ...FIRST_USE,
                recorded: { type: "Same", added_on: "work-laptop" },
                steps: FIRST_USE.steps.map((s) => ({
                  ...s,
                  state: "Done",
                  detail:
                    s.state === "Current"
                      ? "Added because its admins are the same as when it was added on work-laptop."
                      : s.detail,
                })),
              },
            },
          };
        // UsabilityAutoAdd 2: Sam is an admin the record doesn't hold.
        if (SCENE === "vault-add-changed")
          return {
            type: "Trust",
            data: {
              ...FIRST_USE,
              admins: [
                ...FIRST_USE.admins,
                { name: "Sam", device: "sam-laptop", fingerprint: "SHA256:Vb2r Kx8p Nw5t 3JdY", signed_anchor: false },
              ],
              recorded: { type: "Changed", added_on: "work-laptop", new_admins: ["SHA256:Vb2r Kx8p Nw5t 3JdY"] },
            },
          };
        return { type: "Trust", data: FIRST_USE };
      }
      if (cmd === "create_team_vault")
        return appError("NotEmpty", "that address isn't empty: choose an empty one, or clone it instead");
      // FirstRunVaultFound: the refused address holds Platform team; elsewhere it can't be read (the plain refusal).
      if (cmd === "found_team_vault")
        return SCENE === "vault-create-found"
          ? { name: "Platform team", admins: ["Priya", "Marco"] }
          : appError("Network", "the repository could not be reached");
      if (cmd === "set_personal_remote") return appError("NotEmpty", "That address must be empty");
      if (cmd === "vault_overview") {
        const a =
          args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
        if (a.vaultId === "v1")
          return {
            ...(V_RESULTS.vault_overview as object),
            hosts: 6,
            secrets: 4,
          };
      }
      if (cmd === "join_vault")
        return SCENE === "join-mismatch"
          ? appError("PinMismatch", "this vault was not created by the admin who sent the invite")
          : TEAM;
      if (cmd === "pending_moves")
        return SCENE === "owner-r3-unfinished"
          ? [
              {
                id: "m1",
                from: "v1",
                from_name: "Personal",
                to: "t1",
                to_name: "Platform team",
                hosts: [],
                folders: [["prod"]],
                moved: 3,
                change: "c".repeat(40),
                stuck: "The originals are still in Personal: Personal wouldn't let you remove host prod-db",
                source_at: "a".repeat(40),
                copied: [{ original: "h-prod-db", copy: "h-copy" }],
              },
            ]
          : [];
      if (R3 && (cmd === "copy_destinations" || cmd === "copy_to_vault")) {
        const a =
          args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
        if (cmd === "copy_destinations")
          return a.vaultId === "t1"
            ? [
                { path: [], refused: null },
                { path: ["prod"], refused: null },
                { path: ["staging"], refused: "You can view staging but not edit it" },
              ]
            : [
                { path: [], refused: null },
                { path: ["lab"], refused: null },
                { path: ["prod"], refused: null },
                { path: ["prod", "databases"], refused: null },
                { path: ["prod", "web"], refused: null },
              ];
        // E: the right to write into prod/ went away after it was chosen (a sync); refused before anything is written.
        if (SCENE === "owner-r3-e")
          return appError("Forbidden", "You can't add hosts to prod in Platform team. Only its editors can.");
        const form = a.form && typeof a.form === "object" && "also_copy" in a.form ? a.form.also_copy : [];
        return r3Copy(Array.isArray(form) ? form : []);
      }
      if (cmd in M_RESULTS) return M_RESULTS[cmd];
      if (cmd in V_RESULTS) return V_RESULTS[cmd];
    }
    if (M2 && cmd in M2_RESULTS) return M2_RESULTS[cmd];
    if (cmd === "ext_exec") {
      // Task 16: the Docker rows answer with the fixture's fake docker output.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const stdout = typeof a.command === "string" ? (DOCKER_OUT[a.command] ?? "") : "";
      // Task L: this computer without Docker (the runner's missing program), and with its socket refused.
      if (a.command === "images" && SCENE === "images-empty")
        return { stdout: "", exit: 0, truncated: false, warning: null };
      if (a.command === "probe" && SCENE.startsWith("disk-"))
        return {
          stdout: diskProbe(SCENE),
          exit: 0,
          truncated: false,
          warning: null,
        };
      if (a.command === "ps" && SCENE === "local-tab-docker-missing")
        return {
          stdout: "docker: command not found\n",
          exit: 127,
          truncated: false,
          warning: null,
        };
      if (a.command === "ps" && SCENE === "local-tab-docker-denied")
        return {
          stdout: DOCKER_DENIED,
          exit: 1,
          truncated: false,
          warning: null,
        };
      return { stdout, exit: 0, truncated: false, warning: null };
    }
    if (cmd in TWO_STEP_RESULTS) return TWO_STEP_RESULTS[cmd];
    // Settings › Security's recovery key (F13), in any scene that shows it.
    if (cmd === "my_keys") return { name: "You", devices: [], fingerprint: "", recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT" };
    if (cmd === "pending_recovery_updates") return [];
    if (cmd === "submit_unlock_code") {
      // Task 32: 000000 is wrong, 111111 locks out for 30 s, anything else unlocks.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      if (a.code === "000000") return { type: "Wrong" };
      if (a.code === "111111") return { type: "LockedOut", data: 30 };
      return { type: "Unlocked" };
    }
    // Board 7: prod-db's editor at its Tunnels section.
    if (location.search.includes("s=tunnels-editor") && cmd === "get_host") return TOTP_RESULTS.get_host;
    if ((TOTP || location.search.includes("s=tunnels-editor")) && cmd === "get_folder_settings") {
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      const prod = Array.isArray(a.folder) && a.folder.length === 1 && a.folder[0] === "prod";
      return {
        identity: prod ? "i-deploy" : null,
        no_identity: false,
        proxy: null,
        no_proxy: false,
        jump: null,
        env: null,
        startup_snippet: null,
        terminal: null,
      };
    }
    if (TOTP && cmd in TOTP_RESULTS) return TOTP_RESULTS[cmd];
    // The Sync center's From the team reads the activity log: none here.
    if (cmd === "list_activity") return { rounds: [] };
    if (cmd === "change_passphrase") {
      // Task 30: "wrong" as the current passphrase shows the wrong-current state.
      const a = args && !Array.isArray(args) && !ArrayBuffer.isView(args) && !(args instanceof ArrayBuffer) ? args : {};
      if (a.currentPassphrase === "wrong") {
        return Promise.reject({
          kind: "WrongPassphrase",
          message: "Current passphrase is incorrect",
          details: null,
        });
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
      // Task 33: prod-db's title arrives as real escape sequences through xterm. OSC 1 (the icon name) must not show.
      const osc =
        location.search.includes("s=titles") && a.hostId === "h-prod-db"
          ? "\x1b]1;icon-name\x07\x1b]2;vim app.toml\x07"
          : "";
      const screen = location.search.includes("s=task-osc")
        ? TASK_OSC_SCREEN
        : location.search.includes("s=task-highlights")
          ? TASK_SCREEN
          : location.search.includes("s=colour")
            ? COLOUR_SCREEN
            : SCREEN;
      const bytes = enc.encode(osc + screen);
      if (data instanceof Channel) setTimeout(() => data.onmessage(bytes.buffer), 50);
      return `backend-${next++}`;
    }
    return RESULTS[cmd] ?? null;
  },
  { shouldMockEvents: true },
);
