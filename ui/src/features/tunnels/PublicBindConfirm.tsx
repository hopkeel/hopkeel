import { Confirm } from "../hosts/common";
import { startTunnel, useTunnels } from "./store";

/** The one way a non-loopback listener starts: every Start goes through `startTunnel`, which asks here. Mount once. */
export function PublicBindConfirm() {
  const r = useTunnels((s) => s.confirm);
  if (!r) return null;
  return (
    <Confirm
      title="Listen on all networks?"
      body="Anyone who can reach this computer can use this tunnel."
      action="Listen on all networks"
      onConfirm={async () => {
        await startTunnel(r, true);
        return null;
      }}
      onClose={() => useTunnels.setState({ confirm: null })}
    />
  );
}
