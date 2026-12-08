// Task 15u: the mocked backend for the devices, pairing and recovery scenes (visual/devices.tsx): M3Devices,
// M3Pairing and M3Recovery. `deviceResult` answers a command for those scenes, or `NONE` to fall through.
const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const NONE = Symbol("none");

/** The scenes this module serves (the members-* ones also go through the team-vault mocks). */
export const DV =
  SCENE.startsWith("devices-") ||
  SCENE.startsWith("pair-") ||
  SCENE.startsWith("firstrun-start") ||
  SCENE.startsWith("restore-") ||
  SCENE.startsWith("recover-") ||
  SCENE === "recovered-team" ||
  SCENE.startsWith("members-replace") ||
  SCENE === "members-oneadmin";
/** Scenes before unlock: the start screen (pairing) or the locked screen (recovery). */
export const PRE_UNLOCK = [
  "pair-new",
  "pair-check",
  "pair-done",
  "pair-expired",
  "pair-new-nearby",
  "pair-check-nearby",
  "devices-undo",
  "firstrun-start",
  "restore-repo",
  "restore-key",
  "restore-recent",
  "restore-running",
  "restore-done",
].includes(SCENE)
  ? "Setup"
  : SCENE.startsWith("recover-") || SCENE === "devices-backup-pick" || SCENE === "devices-restored"
    ? "Locked"
    : null;

const FP = {
  work: "SHA256:a9Tm Wq4L 7yKd zE1s",
  home: "SHA256:Lk2P 0vNa 8sGe qW5c",
  old: "SHA256:Zr7B mE3d Yx9u K1oT",
  studio: "SHA256:c4Nf 7hQa Rt2m Vx8e",
  priya: "SHA256:4dQk 9Fz2 mT7e Lw0a",
  marco: "SHA256:Pq6s Jd0w 3nLx Bv7r",
};
const at = (day: string) => Math.floor(Date.parse(`${day}T12:00:00`) / 1000);
const WORDS = ["lamp", "orbit", "cedar", "nine", "velvet", "harbor"];
/** A stand-in QR code for the board's frame (finders in three corners, a fixed pattern between). */
const QR_W = 25;
const finder = (x: number, y: number) =>
  (x < 7 && y < 7) || (x >= QR_W - 7 && y < 7) || (x < 7 && y >= QR_W - 7)
    ? (() => {
        const fx = x >= QR_W - 7 ? x - (QR_W - 7) : x;
        const fy = y >= QR_W - 7 ? y - (QR_W - 7) : y;
        const ring = Math.max(Math.abs(fx - 3), Math.abs(fy - 3));
        return ring !== 2;
      })()
    : null;
const QR_DARK = Array.from({ length: QR_W * QR_W }, (_, i) => {
  const x = i % QR_W;
  const y = Math.floor(i / QR_W);
  return finder(x, y) ?? (x * 7 + y * 13 + x * y) % 5 < 2;
});
const ROW = (vault_id: string, name: string, secrets: number, error: string | null = null) => ({
  vault_id,
  name,
  secrets,
  waiting: 0,
  error,
  state: null,
});
const REVOKE_ROTATE = [
  ["prod-deploy", "SSH key"],
  ["db-admin", "password"],
  ["bastion-eu", "password"],
  ["grafana", "API token"],
  ["ci-runner", "SSH key"],
  ["stg-db", "password"],
  ["stg-cache", "password"],
  ["vpn-eu", "password"],
  ["backup-s3", "API token"],
].map(([label, kind], i) => ({ secret: `r${i}`, label, kind }));
const RECOVERED_MSG = "This device was recovered. Ask an admin to re-add it — send them your key file.";

/** Plan 0.2 T3: seven daily backups, today's first, each in the morning. */
const midnight = new Date().setHours(0, 0, 0, 0);
const BACKUPS = [554, 532, 543, 631, 527, 560, 665].map((min, d) => ({
  at: Math.floor((midnight - d * 86_400_000 + min * 60_000) / 1000),
}));
// The note a restore leaves before its reload (board SafetyRestored).
if (SCENE === "devices-restored") sessionStorage.setItem("hopkeel-restored", String(BACKUPS[2]?.at ?? 0));

const RESULTS: Record<string, unknown> = {
  list_backups: BACKUPS,
  // Plan 0.2 T2: Reset this computer's loss list, and the first screen's Undo after one.
  last_reset: SCENE === "devices-undo" ? { at: at("2026-12-07"), until: at("2026-12-14") } : null,
  list_devices: [
    { id: "d-work", name: "work-laptop", fingerprint: FP.work, this: true, added: at("2026-09-03"), missing: [] },
    { id: "d-home", name: "home-desktop", fingerprint: FP.home, this: false, added: at("2026-10-12"), missing: [] },
    { id: "d-old", name: "old-laptop", fingerprint: FP.old, this: false, added: at("2026-03-02"), missing: [] },
  ],
  my_keys: { name: "You", devices: [], fingerprint: FP.work, recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT" },
  pending_recovery_updates: [],
  preview_revoke_device: {
    vaults: [ROW("v1", "Personal", 4), ROW("t1", "Platform team", 42)],
    rotate: REVOKE_ROTATE,
    tokens: [],
  },
  revoke_device: {
    vaults: [ROW("v1", "Personal", 4), ROW("t1", "Platform team", 42)],
    rotate: REVOKE_ROTATE,
    // Board UsabilityTokenFollows 3: the team vault's token old-laptop could open.
    tokens: [{ vault_id: "t1", name: "Platform team", url: "https://git.example.com/platform/vault.git", here: true }],
  },
  regenerate_recovery: {
    recovery_key: "AGE-SECRET-KEY-1K7F4Q9XM2HTWR8DNV3ZCL6PYB5GAX2JEM9URT4SKW7QDF1NHZ8CVP3LBG6YAD5M",
    vaults: [ROW("v1", "Personal", 4), ROW("t1", "Platform team", 42)],
    key_file_saved: true,
  },
  find_pairing:
    SCENE === "pair-add-wrong"
      ? []
      : [{ request_id: "r1", digest: "d1", words: WORDS, name: "studio-pc", os: "Linux", fingerprint: FP.studio }],
  approve_pairing: { vaults: [ROW("v1", "Personal", 4), ROW("t1", "Platform team", 42)], approved: true },
  start_pairing: {
    code: "K7F 4QX",
    words: WORDS,
    expires: Math.floor(Date.now() / 1000) + 552,
    qr_width: QR_W,
    qr_dark: QR_DARK,
  },
  pairing_status:
    SCENE === "pair-new" || SCENE === "pair-new-nearby"
      ? { state: "waiting" }
      : SCENE === "pair-expired"
        ? { state: "expired" }
        : { state: "approved", name: "work-laptop", fingerprint: FP.work },
  confirm_pairing: [],
  recovery_devices: [
    { id: "d-desk", name: "marco-desktop", fingerprint: FP.home, this: false, added: at("2026-08-09"), missing: [] },
    {
      id: "d-phone",
      name: "marco-phone",
      fingerprint: "SHA256:Bw9x 4mQe 1aTj Yz6k",
      this: false,
      added: at("2026-07-30"),
      missing: [],
    },
  ],
  preview_replace_devices: {
    digest: "dg1",
    person: "m-marco",
    name: "Marco",
    added: [{ name: "marco-laptop2", fingerprint: "SHA256:Hn3v Ct8y 2eRq Ud5m" }],
    removed: [
      { name: "marco-desktop", fingerprint: FP.home },
      { name: "marco-phone", fingerprint: "SHA256:Bw9x 4mQe 1aTj Yz6k" },
    ],
    recovery_changed: false,
    recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT",
    rotate: [],
  },
  "plugin:dialog|open": "/home/you/Downloads/marco.hopkeel-keys",
};

/** The team vault "Platform team" after this device was recovered (M3Recovery 3). */
export const RECOVERED_TEAM = {
  read_only: true,
  read_only_reason: { type: "Recovered", message: RECOVERED_MSG },
};
/** Members & access with only one admin (M3Recovery 7): you and Marco. */
export const ONE_ADMIN = SCENE === "members-oneadmin";

export function deviceResult(cmd: string): unknown {
  if (!DV) return NONE;
  if (cmd === "app_status" && PRE_UNLOCK) return PRE_UNLOCK;
  if (cmd === "restore_from_repository") return restoreResult();
  if (cmd === "recover")
    return Promise.reject({ kind: "OtherDevices", message: "Another of your devices is listed.", details: null });
  if (cmd === "approve_pairing" && SCENE === "pair-add-expired")
    return Promise.reject({
      kind: "Conflict",
      message: "this pairing request has expired: start again on the new device",
      details: null,
    });
  return cmd in RESULTS ? RESULTS[cmd] : NONE;
}

/** RestoreFromRepo 3, 5, 6: a device synced two days ago; the restore under way (it never ends); restored. */
function restoreResult(): unknown {
  if (SCENE === "restore-recent")
    return {
      type: "OtherDevices",
      data: [{ name: "work-laptop", last_change: Math.floor(Date.now() / 1000) - 2 * 86400 }],
    };
  if (SCENE === "restore-running") return new Promise(() => {});
  return {
    type: "Restored",
    data: {
      device: "home-pc",
      unopened: [{ label: "db-backup", kind: "password" }],
      teams: [{ name: "Platform team", server: "git.example.com", added: true, approvers: ["Marco"], note: null }],
      replaced: true,
    },
  };
}
