import { setActive } from "../../state/ui";

type Revealer = (vaultId: string, folder: readonly string[]) => void;
const revealers = new Set<Revealer>();
type ServerRevealer = (serverId: string) => void;
const serverRevealers = new Set<ServerRevealer>();

/** The Hosts tab registers here to open a vault's folder; returns the unregister. */
export const onShowInHosts = (f: Revealer) => {
  revealers.add(f);
  return () => void revealers.delete(f);
};

/** Shows the Hosts tab on `folder` of vault `vaultId` (Activity's "Show hosts in Hosts"). */
export function showInHosts(vaultId: string, folder: readonly string[]) {
  setActive("hosts");
  revealers.forEach((f) => f(vaultId, folder));
}

/** The Hosts tab registers here to open a remote desktop server's folder; returns the unregister. */
export const onShowServerInHosts = (f: ServerRevealer) => {
  serverRevealers.add(f);
  return () => void serverRevealers.delete(f);
};

/** Shows the Hosts tab on remote desktop server `serverId` (a server just added, signing in; M3b G8). */
export function showServerInHosts(serverId: string) {
  setActive("hosts");
  serverRevealers.forEach((f) => f(serverId));
}
