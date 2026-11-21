// Task 16: the mocked backend for the M3Review scenes (visual/vaults.tsx): Vault › Changes for an admin (A), one
// change's diff (B) and the same list for a viewer of prod/ (C). Answers list_changes and change_diff, or `NONE`.
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const REVIEW = SCENE.startsWith("review-");
/** Task 17 (M3Summaries A–B): the notices after a sync and Vault › Activity. */
export const SUMMARY = SCENE.startsWith("summary-");
const VIEWER = SCENE === "review-viewer";
/** The endorse of the merge is made here and not sent yet (it waits behind the snippet change). */
const QUEUED = SCENE === "review-queued";
/** A change holding a file too large for a vault sits on the remote. */
const BIG = SCENE === "review-toolarge";
const BLOCKED =
  "A newer change holds a file too large for a vault, so nothing fetched can be applied until it's removed.";
const EXTRA = { can_accept: true, accept_reason: BIG ? BLOCKED : null, too_large: false, ignored: false };
const today = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  return Math.floor(d.getTime() / 1000);
};
const why = (area: string) =>
  VIEWER ? `Only someone who can edit ${area} can endorse. Accept it for yourself, or ask Priya.` : null;
const MERGE = {
  id: "9c1e04a" + "1".repeat(33),
  short: "9c1e04a",
  kind: "unverified",
  who: null,
  reason: "Merged on the git server, not signed by a member",
  time: today(18, 2),
  summary: ["prod/api-1 · address, jump hosts, proxy password, tags changed"],
  security: ["address, jump hosts changed"],
  values: [
    { file: "prod/api-1", field: "address", before: "10.20.1.5", after: "10.20.1.50" },
    { file: "prod/api-1", field: "jump hosts", before: "bastion-eu", after: "bastion-eu › edge-2" },
  ],
  note: "Hopkeel keeps using the trusted version of prod/api-1 until someone who can edit prod/ endorses this change.",
  can_endorse: !VIEWER,
  endorse_reason: why("prod/"),
  ...EXTRA,
  ...(QUEUED
    ? {
        kind: "endorsed",
        can_endorse: false,
        can_accept: false,
        note: "Endorsed. It reaches the team once the other waiting changes are reviewed.",
      }
    : {}),
};
const SNIPPET = {
  id: "41b7d2e" + "2".repeat(33),
  short: "41b7d2e",
  kind: "unverified",
  who: null,
  reason: "File edited outside Hopkeel",
  time: today(17, 40),
  summary: ["snippets/rotate-logs · body changed"],
  security: [],
  values: [],
  note: null,
  can_endorse: !VIEWER,
  endorse_reason: why("snippets/"),
  ...EXTRA,
};
const PRIYA = {
  id: "e03aa91" + "3".repeat(33),
  short: "e03aa91",
  kind: "verified",
  who: "Priya · laptop-2",
  reason: null,
  time: today(16, 15),
  summary: ["Added host staging/worker", "Added tunnel stg-db"],
  security: [],
  values: [],
  note: null,
  can_endorse: false,
  endorse_reason: null,
  ...EXTRA,
  can_accept: false,
  accept_reason: null,
};
const TOO_LARGE = {
  id: "b16b16b" + "4".repeat(33),
  short: "b16b16b",
  kind: "unverified",
  who: null,
  reason: "Holds a file too large for a vault",
  time: today(18, 20),
  summary: ["Added snippet snippets/dump"],
  security: [],
  values: [],
  note: "It holds a file too large for a vault, so Hopkeel can't read or apply it. Ask whoever pushed it to remove it.",
  can_endorse: false,
  endorse_reason: null,
  can_accept: false,
  accept_reason: null,
  too_large: true,
  ignored: false,
};
const RESULTS: Record<string, unknown> = {
  list_changes: {
    changes: [...(BIG ? [TOO_LARGE] : []), MERGE, SNIPPET, PRIYA],
    trusted: "e03aa91",
    waiting: BIG ? 3 : QUEUED ? 1 : 2,
    me: VIEWER ? "You · viewer of prod/, editor of staging/" : "You · admin",
    ignored: 0,
    accepted: [],
  },
  change_diff: {
    change: MERGE,
    parents: [
      { short: "e03aa91", trusted: true },
      { short: "7b2f1c0", trusted: false },
    ],
    files: [
      {
        host: "prod/api-1",
        path: "hosts/prod/api-1.toml",
        security: true,
        rows: [
          {
            field: "hostname",
            trusted: "10.20.1.5",
            incoming: "10.20.1.50",
            changed: true,
            security: true,
            sealed: false,
          },
          {
            field: "jump",
            trusted: "bastion-eu",
            incoming: "bastion-eu › edge-2",
            changed: true,
            security: true,
            sealed: false,
          },
          {
            field: "proxy.password",
            trusted: "sealed",
            incoming: "changed",
            changed: true,
            security: false,
            sealed: true,
          },
          { field: "tags", trusted: "#api", incoming: "#api, #canary", changed: true, security: false, sealed: false },
          { field: "label", trusted: "api-1", incoming: "api-1", changed: false, security: false, sealed: false },
        ],
        file_diff: [
          '-hostname = "10.20.1.5"',
          '-jump = ["01HV7Q2M3K8R9T0BASTIONEU1"]',
          '-tags = ["#api"]',
          '+hostname = "10.20.1.50"',
          '+jump = ["01HV7Q2M3K8R9T0BASTIONEU1", "01J2C4D5E6F7G8H9EDGE20000"]',
          '+tags = ["#api", "#canary"]',
          "-[proxy]",
          '-password = "01HXA7B8C9D0E1F2G3H4J5K64C"',
          "+[proxy]",
          '+password = "01J3M4N5P6Q7R8S9T0V1W2X39A"',
        ].join("\n"),
      },
    ],
  },
  accept_change: null,
  endorse_change: "e".repeat(40),
  keep_ignoring: null,
};

const item = (file: string, text: string, security: boolean) => ({ file, text, security });
const group = (short: string, text: string, h: number, m: number, items: ReturnType<typeof item>[] = []) => ({
  id: short + "2".repeat(33),
  short,
  kind: "verified",
  text,
  time: today(h, m),
  items,
  security: items.filter((i) => i.security).length,
  folder: [text.includes("prod/") ? "prod" : "staging"],
});
/** M3Summaries B: two sync rounds, the first group the notice links to. */
export const ACTIVITY_LINK = "a41c9e2" + "2".repeat(33);
const ACTIVITY = {
  rounds: [
    {
      at: today(16, 16),
      groups: [
        group("a41c9e2", "Priya changed 3 hosts in prod/", 15, 52, [
          item("prod/api-2", "port 22 → 2222", true),
          item("prod/api-3", "jump through + edge-1", true),
          item("prod/db-1", "tags + #replica", false),
        ]),
        group("e03aa91", "Priya added host staging/worker", 16, 15),
      ],
    },
    { at: today(15, 35), groups: [group("5be0d17", "Marco added host staging/cache", 15, 30)] },
  ],
};

export function reviewResult(cmd: string): unknown {
  if (SUMMARY && cmd === "list_activity") return ACTIVITY;
  if (!REVIEW) return NONE;
  return cmd in RESULTS ? RESULTS[cmd] : NONE;
}
