import type { EditRefDto } from "../bindings";
import { teamIds, useHosts } from "../state/hosts";
import { requestEditor, showItem, type EditorTarget } from "../state/ui";
import type { MenuItem } from "./ItemMenu";

/**
 * "Edit <thing>…" from wherever a thing is shown (owner, 2026-12-05): a session's host, its identity and folder, a
 * route's jump hosts, a change's or a credential's things. Each item opens the existing editor through
 * `requestEditor`, so a dirty editor still asks first. An item appears only while its thing exists and its vault is
 * not read-only here; nothing ever switches the open vault.
 */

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

const item = (id: string, label: string, to: EditorTarget): MenuItem => ({
  id,
  label,
  onClick: () => requestEditor(to),
});

/**
 * A session's items (tab, pane title, terminal and rail menus): Edit host…, Edit identity… (the identity it signs in
 * with) and Edit folder settings… (the folder it sits in). None for a local shell, a quick connect or a deleted host.
 */
export function sessionEditItems(hostId: string | null | undefined): MenuItem[] {
  const { hosts, identities } = useHosts.getState();
  const h = hostId ? hosts.find((x) => x.id === hostId) : undefined;
  if (!h || !writable(h.vault_id)) return [];
  const ident = h.identity_id ? identities.find((i) => i.id === h.identity_id) : undefined;
  return [
    item("edit-host", "Edit host…", hostTarget(h.id)),
    ...(ident && writable(ident.vault_id)
      ? [item("edit-identity", "Edit identity…", { kind: "identity", id: ident.id })]
      : []),
    ...(h.folder.length > 0 ? [item("edit-folder", "Edit folder settings…", folderTarget(h.folder, h.vault_id))] : []),
  ];
}

/** One "Edit <jump host>…" per hop of a route that still exists and may be edited. */
export function hopItems(hops: readonly { id: string; label: string }[]): MenuItem[] {
  const { hosts } = useHosts.getState();
  return hops.flatMap((p, i) => {
    const h = hosts.find((x) => x.id === p.id);
    return h && writable(h.vault_id) ? [item(`edit-hop-${i}`, `Edit ${h.label}…`, hostTarget(h.id))] : [];
  });
}

/** What opening `r` (a thing in vault `vaultId`) means; null when it can't open here. */
function refTarget(r: EditRefDto, vaultId: string): { label: string; open: () => void } | null {
  switch (r.kind) {
    case "host":
      return { label: `Edit host ${r.label}…`, open: () => requestEditor(hostTarget(r.id)) };
    case "identity":
      return { label: `Edit identity ${r.label}…`, open: () => requestEditor({ kind: "identity", id: r.id }) };
    case "folder":
      return {
        label: `Edit folder settings of ${r.folder.join("/")}…`,
        open: () => requestEditor(folderTarget(r.folder, vaultId)),
      };
    case "tunnel": {
      const { host, folder } = r;
      const to = host ? hostTarget(host, "tunnels") : folder ? folderTarget(folder, vaultId) : null;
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
    return t ? [{ id: `edit-${i}`, label: t.label, onClick: t.open }] : [];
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
  const exists = (id: string | null) => !!id && useHosts.getState().hosts.some((h) => h.id === id);
  const tunnel = t.folder?.length
    ? folderTarget(t.folder, t.vault_id)
    : exists(t.host_id) && t.host_id
      ? hostTarget(t.host_id, "tunnels")
      : null;
  return [
    ...(tunnel ? [item("edit-tunnel", "Edit tunnel…", tunnel)] : []),
    ...(t.host_id && exists(t.host_id) ? [item("edit-host", "Edit host…", hostTarget(t.host_id))] : []),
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
