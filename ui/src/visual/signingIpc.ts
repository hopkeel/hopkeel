// Task 19: the mocked backend for the M3Signing scenes (visual/vaults.tsx): prod-db carries an unverified change
// waiting for review (its badge and tooltip, the tab's route card) and Settings › Security › Commit signing.
import type { HostSummary } from "../bindings";
import { NONE } from "./devicesIpc";
import { HOSTS } from "./ipc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const SIGNING = SCENE.startsWith("signing-");
export const SIGNING_TEXT =
  "A newer version, not signed by a member: address set to 10.20.1.50. Hopkeel keeps using the trusted version. " +
  "Review in Platform team › Changes.";

export function signingResult(cmd: string): unknown {
  if (!SIGNING) return NONE;
  if (cmd === "list_hosts")
    return HOSTS.map((h): HostSummary =>
      h.id === "h-prod-db" ? { ...h, unverified_change: SIGNING_TEXT, unverified_waiting: 1 } : h,
    );
  if (cmd === "commit_signing")
    return {
      algorithm: "ed25519",
      fingerprint: "SHA256:a9TmWq4L7yKdzE1sQx0pVb3nR8cJ2hLfYtUoMwEiGkA",
      vaults: [{ vault_id: "t1", vault: "Platform team", admins: "Priya (2 devices), You" }],
    };
  return NONE;
}
