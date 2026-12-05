// Edit everywhere (owner, 2026-12-05): the mocked backend for visual/edit.tsx. prod-db's route through two saved jump
// hosts, its identity, and the personal vault this device may edit.
import type { HostSummary, IdentitySummary } from "../bindings";
import { NONE } from "./devicesIpc";
import { HOSTS } from "./ipc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const EDIT = SCENE.startsWith("edit-");

const jump = (id: string, label: string, hostname: string): HostSummary => ({
  ...(HOSTS[3] as HostSummary),
  id,
  label,
  hostname,
  folder: ["prod"],
  username: null,
});

export function editResult(cmd: string): unknown {
  if (!EDIT) return NONE;
  if (cmd === "list_hosts")
    return [
      ...HOSTS.map((h) =>
        h.id === "h-prod-db" ? { ...h, chain_ids: ["h-bastion-eu", "h-db-jump"], identity_id: "i-prod-deploy" } : h,
      ),
      jump("h-bastion-eu", "bastion-eu", "10.0.0.2"),
      jump("h-db-jump", "db-jump", "10.0.4.2"),
    ];
  if (cmd === "list_identities")
    return [
      { id: "i-prod-deploy", label: "prod-deploy", username: "deploy", auth_type: "key", vault_id: "v" },
    ] satisfies IdentitySummary[];
  if (cmd === "list_vaults")
    return [
      {
        id: "v",
        name: "Personal",
        remote: null,
        role: "owner",
        state: { type: "LocalOnly" },
        unverified: 0,
        conflicts: 0,
        read_only: false,
        attention: null,
        joining: null,
        ready_to_send: 0,
        admin_only_secrets: false,
        helper_sign_in: false,
        secret_folders: [],
        admin_only_outdated: false,
      },
    ];
  if (cmd === "vault_info") return { id: "v", name: "Personal" };
  return NONE;
}
