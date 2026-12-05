import { flushSync } from "react-dom";
import { useHosts } from "../state/hosts";
import { requestEditor } from "../state/ui";
import { hostTarget, sessionEditItems } from "./editTargets";
import { IconButton } from "./icons";

/**
 * The route card's edit affordances (owner, 2026-12-05): a pencil beside each jump host, the destination and the
 * identity line, shown on hover or keyboard focus. Only for a thing that exists in a vault this device may edit.
 */

/** A leave or blur from tab `tabId` into its card, or from the card back to the tab: the card stays. */
export function staysWithCard(to: EventTarget | null | undefined, tabId: string): boolean {
  if (!(to instanceof Node)) return false;
  const card = document.getElementById(`route-${tabId}`);
  const tab = document.getElementById(`tab-${tabId}`)?.parentElement;
  return !!card?.contains(to) || !!tab?.contains(to);
}

/** Moves focus into tab `tabId`'s card, to its first pencil; false when it has none (the key does nothing). A card
 * dismissed with Esc comes back first (`show`, rendered at once). */
export function enterCard(tabId: string, show: () => void): boolean {
  if (!document.getElementById(`route-${tabId}`)) flushSync(show);
  const first = document.getElementById(`route-${tabId}`)?.querySelector<HTMLElement>("button");
  first?.focus();
  return !!first;
}

/** Which saved host hop `index` (named `label`) of host `hostId`'s route is: a jump host while its name still matches,
 * the destination after the jumps; null when the route changed under the session. */
export function useHopHost(hostId: string | null, index: number, label: string): string | null {
  return useHosts((s) => {
    const h = hostId ? s.hosts.find((x) => x.id === hostId) : undefined;
    if (!h) return null;
    if (index < h.chain_ids.length) return h.chain_labels[index] === label ? (h.chain_ids[index] ?? null) : null;
    return index === h.chain_ids.length ? h.id : null;
  });
}

/** The pencil for saved host `hostId`: "Edit <name>…"; nothing when it is gone or its vault is read-only here. */
export function HostPen({ hostId }: { hostId: string | null }) {
  const label = useHosts((s) => (hostId ? s.hosts.find((x) => x.id === hostId)?.label : undefined));
  // Re-checked as vaults change (a vault turning read-only takes the pencil away).
  useHosts((s) => s.vaults);
  if (!hostId || label === undefined || !sessionEditItems(hostId).length) return null;
  return (
    <IconButton
      icon="edit"
      label={`Edit ${label}…`}
      className="route-edit"
      onClick={() => requestEditor(hostTarget(hostId))}
    />
  );
}

/** "Signs in as ops", with its pencil while that identity may be edited here. */
export function IdentityLine({ hostId }: { hostId: string | null }) {
  const name = useHosts((s) => (hostId ? s.hosts.find((x) => x.id === hostId)?.identity : null));
  useHosts((s) => s.identities);
  useHosts((s) => s.vaults);
  if (!hostId || !name) return null;
  const edit = sessionEditItems(hostId).find((x) => x.id === "edit-identity");
  return (
    <span className="route-ident">
      Signs in as {name}
      {edit && (
        <IconButton icon="edit" label={`Edit identity ${name}…`} className="route-edit" onClick={edit.onClick} />
      )}
    </span>
  );
}
