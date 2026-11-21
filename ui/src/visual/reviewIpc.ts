// Task 16: the mocked backend for the M3Review scenes (visual/vaults.tsx): Vault › Changes for an admin (A), one
// change's diff (B) and the same list for a viewer of prod/ (C). Answers list_changes and change_diff, or `NONE`.
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const REVIEW = SCENE.startsWith("review-");
const VIEWER = SCENE === "review-viewer";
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
};
const RESULTS: Record<string, unknown> = {
  list_changes: {
    changes: [MERGE, SNIPPET, PRIYA],
    trusted: "e03aa91",
    waiting: 2,
    me: VIEWER ? "You · viewer of prod/, editor of staging/" : "You · admin",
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
          { field: "hostname", trusted: "10.20.1.5", incoming: "10.20.1.50", changed: true, security: true },
          { field: "jump", trusted: "bastion-eu", incoming: "bastion-eu › edge-2", changed: true, security: true },
          { field: "proxy.password", trusted: "sealed", incoming: "changed", changed: true, security: false },
          { field: "tags", trusted: "#api", incoming: "#api, #canary", changed: true, security: false },
          { field: "label", trusted: "api-1", incoming: "api-1", changed: false, security: false },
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

export function reviewResult(cmd: string): unknown {
  if (!REVIEW) return NONE;
  return cmd in RESULTS ? RESULTS[cmd] : NONE;
}
