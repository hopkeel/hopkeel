// Task 19: the mocked backend for the M3Signing scene (visual/vaults.tsx): Settings › Security › Commit signing.
// (The host badge and the route card's unverified line went with team review, owner 2026-11-23.)
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const SIGNING = SCENE.startsWith("signing-");

export function signingResult(cmd: string): unknown {
  if (!SIGNING) return NONE;
  if (cmd === "commit_signing")
    return {
      algorithm: "ed25519",
      fingerprint: "SHA256:a9TmWq4L7yKdzE1sQx0pVb3nR8cJ2hLfYtUoMwEiGkA",
      vaults: [{ vault_id: "t1", vault: "Platform team", admins: "Priya (2 devices), You" }],
    };
  return NONE;
}
