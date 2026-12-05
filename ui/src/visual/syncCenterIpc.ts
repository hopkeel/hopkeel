// Owner 2026-11-23 (board M3SyncCenter): the mocked backend for the Sync center scenes (visual/owner.tsx, "owner-sc-").
// Three vaults: Personal, "ARIA Team Vault" with changes to send (t1), "Infra Team" with changes that came in (t2).
// Answers list_vaults, ready_to_send, send_changes, list_changes, change_diff and accept_change, or `NONE`.
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const SC = SCENE.startsWith("owner-sc-");
/** How many changes came in to Infra Team. */
const IN = SCENE.startsWith("owner-sc-many") ? 12 : SCENE === "owner-sc-accept" ? 4 : 2;
const PROBLEM = SCENE === "owner-sc-problem";
const now = () => Math.floor(Date.now() / 1000);
const today = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  // Before that time of day (an early run): yesterday's, so it never lies in the future.
  return Math.min(Math.floor(d.getTime() / 1000), now() - 3 * 3600);
};
let sent = false;

const base = {
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  admin_only_secrets: false,
  helper_sign_in: false,
  secret_folders: [],
  admin_only_outdated: false,
};
const vaults = () => [
  {
    ...base,
    id: "v1",
    name: "Personal",
    remote: "git@git.example.com:you/hopkeel-personal.git",
    role: "owner",
    state: { type: "UpToDate" },
    unverified: 0,
    ready_to_send: 0,
  },
  {
    ...base,
    id: "t1",
    name: "ARIA Team Vault",
    remote: "git@git.aria.example:aria/hopkeel-vault.git",
    role: "admin",
    state: PROBLEM ? { type: "PushFailed", reason: "the server refused the sign-in" } : { type: "UpToDate" },
    unverified: 0,
    ready_to_send: sent ? 0 : 3,
  },
  {
    ...base,
    id: "t2",
    name: "Infra Team",
    remote: "https://git.infra.example/infra/vault.git",
    role: "member",
    state: { type: "WaitingForReview", unverified: IN },
    unverified: IN,
    ready_to_send: 0,
  },
];

const OUT = [
  {
    id: "a".repeat(40),
    text: "You changed the password of prod-db",
    detail: "Sealed for the 4 people who can read ARIA / DigitalOcean",
    time: today(9, 12),
  },
  {
    id: "b".repeat(40),
    text: "You added host ARIA-Utility-ATL2",
    detail: "198.51.100.31, in ARIA / DigitalOcean",
    time: today(9, 40),
    // owner-sc-edit: the host it added still exists, so the row's menu edits it (owner, 2026-12-05).
    ...(SCENE === "owner-sc-edit"
      ? {
          edits: [
            { kind: "host" as const, id: "h-aria-atl2", label: "ARIA-Utility-ATL2" },
            { kind: "folder" as const, folder: ["ARIA", "DigitalOcean"] },
          ],
        }
      : {}),
  },
  {
    id: "c".repeat(40),
    text: "You moved 2 hosts to ARIA / Staging",
    detail: "ARIA-Utility, ARIA-Utility ATL1",
    time: now() - 4 * 60,
  },
];

const LINES = [
  "infra/db-primary · address 10.0.4.12 → 10.0.4.20",
  "members · Sam added as a member",
  "infra/legacy · moved db-old-1, db-old-2, cache-old, mq-old",
  "infra/ci/build-runner-3 · added, 10.0.8.33",
  "infra/ci/build-runner-1 · user ci → deploy",
  "folder Infra / Stage renamed to Infra / Staging",
  "infra/ci/build-runner-4 · added, 10.0.8.34",
  "infra/old-bastion · removed (was 203.0.113.7)",
  "infra/db-replica · port 22 → 2222",
  "infra/db-primary · tunnel local 5432 → 127.0.0.1:5432",
  "infra/cache-1 · jump host bastion-eu",
  "infra/monitoring/metrics-2 · added, 10.0.6.12",
];
const incoming = () =>
  LINES.slice(0, IN)
    .map((line, i) => ({
      id: String(i + 1).padStart(40, "e"),
      short: String(i + 1).padStart(7, "e"),
      kind: "unverified",
      who: "Priya · laptop",
      reason: null,
      time: now() - 12 * 60,
      summary: [line],
      security: [],
      values: [],
      note: null,
      can_endorse: false,
      endorse_reason: "Only someone who can edit infra/ can endorse. Accept it for yourself, or ask Priya.",
      can_accept: true,
      accept_reason: null,
      too_large: false,
      ignored: false,
    }))
    .reverse();
const trusted = {
  id: "f".repeat(40),
  short: "fffffff",
  kind: "verified",
  who: "Priya · laptop",
  reason: null,
  time: now() - 3600,
  summary: ["infra/db-primary · tags + #primary"],
  security: [],
  values: [],
  note: null,
  can_endorse: false,
  endorse_reason: null,
  can_accept: false,
  accept_reason: null,
  too_large: false,
  ignored: false,
};

const DIFF = {
  change: { ...trusted, id: "c".repeat(40), short: "ccccccc", kind: "unverified" },
  parents: [{ short: "1234567", trusted: true }],
  files: [
    {
      host: "ARIA-Utility",
      path: "hosts/aria/staging/aria-utility.toml",
      security: false,
      rows: [
        {
          field: "hostname",
          trusted: "198.51.100.30",
          incoming: "198.51.100.30",
          changed: false,
          security: true,
          sealed: false,
        },
        { field: "user", trusted: "root", incoming: "root", changed: false, security: false, sealed: false },
        {
          field: "folder",
          trusted: "ARIA / DigitalOcean",
          incoming: "ARIA / Staging",
          changed: true,
          security: false,
          sealed: false,
        },
      ],
      file_diff: '-folder = ["ARIA", "DigitalOcean"]\n+folder = ["ARIA", "Staging"]',
    },
  ],
};

export function syncCenterResult(cmd: string, args: unknown): unknown {
  if (!SC) return NONE;
  const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>; // why: the mock's own args
  switch (cmd) {
    case "list_vaults":
      return vaults();
    case "ready_to_send":
      return a.vaultId === "t1" && !sent ? OUT : [];
    case "send_changes":
      sent = true;
      return { type: "UpToDate" };
    case "list_changes":
      return {
        changes: a.vaultId === "t2" ? [...incoming(), trusted] : [trusted],
        trusted: "fffffff",
        waiting: a.vaultId === "t2" ? IN : 0,
        me: "You · member",
        ignored: 0,
        accepted: [],
      };
    case "change_diff":
      return DIFF;
    case "accept_change":
      return null;
    case "accept_up_to":
      return IN;
    default:
      return NONE;
  }
}
