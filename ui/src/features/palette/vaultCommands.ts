import { useHosts } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { openVault } from "../vaults/store";
import { runSyncNow } from "../vaults/sync";
import { canSync } from "../vaults/vaultActions";
import type { Command } from "./commands";

/** F13 (board UsabilityPalette): each team vault's own commands, built on each listing (vaults come and go). Each also
 * has its place in the app; the palette is a shortcut, not the only way. */
export const vaultCommands = (): Command[] =>
  useHosts
    .getState()
    .vaults.filter((v) => v.role !== "owner")
    .flatMap((v): Command[] => [
      {
        id: `vault.open.${v.id}`,
        group: "Vaults",
        title: `Open ${v.name}`,
        keywords: ["vault", "team", "overview"],
        run: () => openVault(v.id),
      },
      {
        id: `vault.sync.${v.id}`,
        group: "Vaults",
        title: `Sync ${v.name} now`,
        keywords: ["vault", "sync", "repository", "remote"],
        disabled: () => !canSync(v),
        note: () => (canSync(v) ? undefined : v.remote === null ? "No repository yet" : "Sync is paused"),
        run: () => runSyncNow(v.id),
      },
      {
        id: `vault.settings.${v.id}`,
        group: "Vaults",
        title: `Vault settings: ${v.name}`,
        keywords: ["vault", "settings", "repository", "remote"],
        run: () => openVault(v.id, "settings"),
      },
      {
        id: `members.invite.${v.id}`,
        group: "Members",
        title: `Invite to ${v.name}…`,
        keywords: ["members", "invite", "person", "people", "add"],
        // The Members page says the exact reason; here, the common one.
        disabled: () => v.role !== "admin" || v.read_only,
        note: () => (v.read_only ? "Read-only here" : v.role !== "admin" ? "Only admins invite" : undefined),
        run: () => requestEditor({ kind: "invite", vaultId: v.id }),
      },
      {
        id: `members.open.${v.id}`,
        group: "Members",
        title: `Members & access: ${v.name}`,
        keywords: ["members", "people", "admins", "access", "roles"],
        run: () => openVault(v.id, "members"),
      },
    ]);
