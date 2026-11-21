import type { VaultSummaryDto } from "../../bindings";
import { copyText } from "../../app/clipboard";
import type { MenuItem } from "../../app/ItemMenu";
import { requestEditor, setActive, useUi } from "../../state/ui";
import { openVault } from "./store";
import { runSyncNow } from "./sync";

/** Opens Settings › Vaults (the sync settings live there). */
export function openSyncSettings() {
  useUi.setState({ settingsFocus: "vaults" });
  useUi.getState().openTool("tool:settings");
}

/** Syncing needs a remote and is off while paused (a paused vault resumes from its popover). */
export const canSync = (v: VaultSummaryDto) => v.remote !== null && v.state.type !== "Paused";

/** The vault heading's menu, and Settings › Vaults' ⋯ (M3SyncStatus): the same list wherever it opens (A-09). */
export function vaultMenuItems(v: VaultSummaryDto): MenuItem[] {
  return [
    { id: "open", label: "Open vault", onClick: () => openVault(v.id) },
    ...(canSync(v)
      ? [
          {
            id: "sync",
            label: "Sync now",
            onClick: () => void runSyncNow(v.id),
          },
        ]
      : []),
    ...(v.remote
      ? [
          {
            id: "copy",
            label: "Copy remote URL",
            onClick: () => void copyText(v.remote ?? "").catch(() => {}),
          },
        ]
      : []),
    // The vault's settings hold the confirm (it names what was never synced).
    {
      id: "remove",
      label: "Remove from this computer…",
      danger: true,
      sep: true,
      onClick: () => openVault(v.id, "settings"),
    },
  ];
}

/** Settings › Vaults' ⋯ on the personal vault (M3PersonalRemote2 B, C): add a remote, or sync, copy and remove it.
 * Removing only stops syncing, so it is not styled as destructive. */
export function personalMenuItems(v: VaultSummaryDto, onRemove: () => void): MenuItem[] {
  if (!v.remote)
    return [
      {
        id: "add",
        label: "Add a remote…",
        onClick: () => requestEditor({ kind: "remote" }),
      },
      {
        id: "hosts",
        label: "Show in Hosts",
        sep: true,
        onClick: () => setActive("hosts"),
      },
    ];
  return [
    ...(canSync(v)
      ? [
          {
            id: "sync",
            label: "Sync now",
            onClick: () => void runSyncNow(v.id),
          },
        ]
      : []),
    {
      id: "copy",
      label: "Copy remote URL",
      onClick: () => void copyText(v.remote ?? "").catch(() => {}),
    },
    { id: "remove", label: "Remove remote…", sep: true, onClick: onRemove },
  ];
}

/** A footer row's right-click menu. */
export function rowMenuItems(v: VaultSummaryDto): MenuItem[] {
  return [
    ...(canSync(v)
      ? [
          {
            id: "sync",
            label: "Sync now",
            onClick: () => void runSyncNow(v.id),
          },
        ]
      : []),
    ...(v.role !== "owner" ? [{ id: "open", label: "Open vault", onClick: () => openVault(v.id) }] : []),
    { id: "settings", label: "Sync settings…", onClick: openSyncSettings },
  ];
}
