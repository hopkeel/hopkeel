import { flushSync } from "react-dom";
import { focusedOf } from "../features/panes/panes";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { requestEditor } from "../state/ui";
import { hostTarget, sessionEditItems, useEditScope } from "./editTargets";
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

/** Whether tab `tabId`'s card has a pencil: its focused pane's host, a jump host or (through the host) its identity
 * may be edited here. */
function cardEditable(tabId: string): boolean {
  const sid = focusedOf(tabId) ?? tabId;
  const hostId = useSessions.getState().sessions[sid]?.hostId;
  const h = hostId ? useHosts.getState().hosts.find((x) => x.id === hostId) : undefined;
  return !!h && [h.id, ...h.chain_ids].some((id) => sessionEditItems(id).length > 0);
}

/** Moves focus into tab `tabId`'s card, to its first pencil; false when it has none (the key does nothing). A card
 * dismissed with Esc comes back first (`show`, rendered at once), but only when it has a pencil to go to (review M4). */
export function enterCard(tabId: string, show: () => void): boolean {
  if (!cardEditable(tabId)) return false;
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
    // The destination by position and name both: a route changed under a live session never shifts it onto a jump.
    return index === h.chain_ids.length && label === h.label ? h.id : null;
  });
}

/** The pencil for saved host `hostId`: "Edit <name>…"; nothing when it is gone or its vault is read-only here. */
export function HostPen({ hostId, className = "route-edit" }: { hostId: string | null; className?: string }) {
  const label = useHosts((s) => (hostId ? s.hosts.find((x) => x.id === hostId)?.label : undefined));
  // Re-checked as vaults change (a vault turning read-only takes the pencil away).
  useEditScope();
  if (!hostId || label === undefined || !sessionEditItems(hostId).length) return null;
  return (
    <IconButton
      icon="edit"
      label={`Edit ${label}…`}
      className={className}
      onClick={() => requestEditor(hostTarget(hostId))}
    />
  );
}

/** The pencil for the identity host `hostId` signs in with: "Edit identity <name>…"; nothing while it has none or it
 * may not be edited here. */
export function IdentityPen({ hostId, className = "route-edit" }: { hostId: string | null; className?: string }) {
  const name = useHosts((s) => (hostId ? s.hosts.find((x) => x.id === hostId)?.identity : null));
  useEditScope();
  const edit = name ? sessionEditItems(hostId).find((x) => x.id === "edit-identity") : undefined;
  return edit ? (
    <IconButton icon="edit" label={`Edit identity ${name}…`} className={className} onClick={edit.onClick} />
  ) : null;
}

/** "Signs in as ops", with its pencil while that identity may be edited here. */
export function IdentityLine({ hostId }: { hostId: string | null }) {
  const name = useHosts((s) => (hostId ? s.hosts.find((x) => x.id === hostId)?.identity : null));
  if (!hostId || !name) return null;
  return (
    <span className="route-ident">
      Signs in as {name}
      <IdentityPen hostId={hostId} />
    </span>
  );
}
