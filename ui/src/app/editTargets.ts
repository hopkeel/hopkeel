import type { EditRefDto } from "../bindings";
import { teamIds, useHosts } from "../state/hosts";
import { requestEditor, showItem, type EditorTarget } from "../state/ui";
import type { MenuItem } from "./ItemMenu";
import { MENU_ICON } from "./menuIcons";

/**
 * "Edit <thing>…" from wherever a thing is shown (owner, 2026-12-05): a session's host, its identity and folder, a
 * route's jump hosts, a change's or a credential's things. Each item opens the existing editor through
 * `requestEditor`, so a dirty editor still asks first. An item appears only while its thing exists and its vault is
 * not read-only here; nothing ever switches the open vault.
 */

/**
 * Subscribes a component to everything these items read (hosts, identities, keys, vaults, the vault in view), so a
 * shown item or ⋯ never outlives what allowed it: a vault turning read-only, a delete, a vault switch (review M5).
 */
export function useEditScope(): void {
  useHosts((s) => s.hosts);
  useHosts((s) => s.identities);
  useHosts((s) => s.keys);
  useHosts((s) => s.vaults);
  useHosts((s) => s.navVault);
}

const hostExists = (id: string | null | undefined) => !!id && useHosts.getState().hosts.some((h) => h.id === id);

/** This device may edit things in vault `id` (an unknown vault: no). */
const writable = (id: string) => {
  const v = useHosts.getState().vaults.find((x) => x.id === id);
  return v !== undefined && !v.read_only;
};

/** An existing host's target, shaped exactly as the Hosts list opens it (no needless discard ask on a repeat). */
export const hostTarget = (id: string, section?: "tunnels"): EditorTarget =>
  section ? { kind: "host", id, folder: [], section } : { kind: "host", id, folder: [] };

/** A folder's settings in vault `vaultId`; the personal vault is left implicit, as the folder tree opens it. */
const folderTarget = (folder: readonly string[], vaultId: string): EditorTarget =>
  teamIds(useHosts.getState().vaults).has(vaultId)
    ? { kind: "folder", folder: [...folder], vaultId }
    : { kind: "folder", folder: [...folder] };

/** Where focus goes back when the editor closes, read as the item is chosen (see `requestEditor`). */
type Back = () => HTMLElement | null | undefined;

const item = (id: string, label: string, to: EditorTarget, back?: Back): MenuItem => ({
  id,
  label,
  icon: MENU_ICON.edit,
  onClick: () => requestEditor(to, back?.()),
});

/**
 * A session's items (tab, pane title, terminal and rail menus): Edit host…, Edit <jump host>… for each saved jump
 * host in route order, Edit identity… (the identity it signs in with) and Edit folder settings… (the folder it sits
 * in). None for a local shell, a quick connect or a deleted host.
 */
export function sessionEditItems(hostId: string | null | undefined, back?: Back): MenuItem[] {
  const { hosts, identities } = useHosts.getState();
  const h = hostId ? hosts.find((x) => x.id === hostId) : undefined;
  if (!h || !writable(h.vault_id)) return [];
  const ident = h.identity_id ? identities.find((i) => i.id === h.identity_id) : undefined;
  // Jump hosts sit in the host's own vault (`chain_ids` lists no other), so they are writable with it.
  // Names need not be unique: two jump hosts both named "bastion" read "Edit bastion (10.0.0.5)…" (review M5).
  const twice = (label: string) => h.chain_labels.filter((l) => l === label).length > 1;
  const hops = h.chain_ids.flatMap((id) => {
    const j = hosts.find((x) => x.id === id);
    const name = j && twice(j.label) ? `${j.label} (${j.hostname})` : j?.label;
    return j ? [item(`edit-hop-${j.id}`, `Edit ${name}…`, hostTarget(j.id), back)] : [];
  });
  return [
    item("edit-host", "Edit host…", hostTarget(h.id), back),
    ...hops,
    ...(ident && writable(ident.vault_id)
      ? [item("edit-identity", "Edit identity…", { kind: "identity", id: ident.id }, back)]
      : []),
    ...(h.folder.length > 0
      ? [item("edit-folder", "Edit folder settings…", folderTarget(h.folder, h.vault_id), back)]
      : []),
  ];
}

/** What opening `r` (a thing in vault `vaultId`) means; null when it can't open here. */
function refTarget(r: EditRefDto, vaultId: string): { label: string; open: () => void } | null {
  switch (r.kind) {
    // A row lists what its change touched when it loaded; a host or identity deleted since is no longer offered.
    case "host":
      return hostExists(r.id) ? { label: `Edit host ${r.label}…`, open: () => requestEditor(hostTarget(r.id)) } : null;
    case "identity":
      return useHosts.getState().identities.some((i) => i.id === r.id)
        ? { label: `Edit identity ${r.label}…`, open: () => requestEditor({ kind: "identity", id: r.id }) }
        : null;
    case "folder":
      return {
        // The brief's label, then which folder (review M8).
        label: `Edit folder settings… (${r.folder.join("/")})`,
        open: () => requestEditor(folderTarget(r.folder, vaultId)),
      };
    case "tunnel": {
      const { host, folder } = r;
      // A folder tunnel's folder, never the top level's (which has no folder settings, review M10).
      const to = host
        ? hostExists(host)
          ? hostTarget(host, "tunnels")
          : null
        : folder?.length
          ? folderTarget(folder, vaultId)
          : null;
      return to && { label: `Edit tunnel ${r.label}…`, open: () => requestEditor(to) };
    }
    case "snippet":
      return { label: `Edit snippet ${r.label}…`, open: () => showItem("snippet", r.id) };
    case "key": {
      // The Keychain shows the open vault's keys only, and an edit never switches it.
      const { keys, navVault, vaults } = useHosts.getState();
      const k = keys.find((x) => x.id === r.id);
      const inView = navVault ? k?.vault_id === navVault : k !== undefined && !teamIds(vaults).has(k.vault_id);
      return inView ? { label: `Edit key ${r.label}…`, open: () => showItem("key", r.id) } : null;
    }
    default: {
      const never: never = r;
      return never;
    }
  }
}

/** A change's or a credential's things (vault pages), each named: "Edit host prod-db…". */
export function refItems(refs: readonly EditRefDto[] | null | undefined, vaultId: string): MenuItem[] {
  if (!refs?.length || !writable(vaultId)) return [];
  return refs.flatMap((r, i) => {
    const t = refTarget(r, vaultId);
    return t ? [{ id: `edit-${i}`, label: t.label, icon: MENU_ICON.edit, onClick: t.open }] : [];
  });
}

/** A tunnel row's items (Tunnels tab): Edit tunnel… (its host's settings at Tunnels, or its folder's settings) and
 * Edit host… (the host it runs through). */
export function tunnelEditItems(t: {
  readonly vault_id: string;
  readonly host_id: string | null;
  readonly folder: readonly string[] | null;
}): MenuItem[] {
  if (!writable(t.vault_id)) return [];
  const tunnel = t.folder?.length
    ? folderTarget(t.folder, t.vault_id)
    : hostExists(t.host_id) && t.host_id
      ? hostTarget(t.host_id, "tunnels")
      : null;
  return [
    ...(tunnel ? [item("edit-tunnel", "Edit tunnel…", tunnel)] : []),
    ...(t.host_id && hostExists(t.host_id) ? [item("edit-host", "Edit host…", hostTarget(t.host_id))] : []),
  ];
}

/** "Edit identity <name>…" for identity `id` (a key that one identity uses), while it exists and may be edited. */
export function identityEditItem(id: string | undefined): MenuItem[] {
  const i = id ? useHosts.getState().identities.find((x) => x.id === id) : undefined;
  return i && writable(i.vault_id)
    ? [item("edit-identity", `Edit identity ${i.label}…`, { kind: "identity", id: i.id })]
    : [];
}

/** "Edit host <name>…" for the one host in view that a saved host key belongs to (`host`, `port`); none when no host
 * or several match. */
export function knownHostEditItem(
  host: string,
  port: number,
  inView: (h: { vault_id: string }) => boolean,
): MenuItem[] {
  const hs = useHosts.getState().hosts.filter((h) => inView(h) && h.hostname === host && h.port === port);
  const h = hs.length === 1 ? hs[0] : undefined;
  return h && writable(h.vault_id) ? [item("edit-host", `Edit host ${h.label}…`, hostTarget(h.id))] : [];
}
