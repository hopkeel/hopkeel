import { setActive } from "../../state/ui";

type Revealer = (vaultId: string, folder: readonly string[]) => void;
const revealers = new Set<Revealer>();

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
